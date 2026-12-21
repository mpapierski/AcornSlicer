// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PrintObject::bridge_over_infill,
//! LayerRegion::process_external_surfaces and FillRectilinear.cpp
//! (Bambu Lab, Prusa Research, Alessandro Ranellucci and contributors).
//! Sparse guides precede bridge expansion. Final sparse paths follow
//! expansion and rim placement, so there is no feedback edge.
mod anchoring;
mod candidates;
mod expansion;
pub use expansion::DirectionGuides;
mod raster;
use crate::{
    ConnectedInfill, FillAreas, InfillPaths, Point, Regions, Ring, WallPaths, bead::Line, geometry,
    stages::Normalize,
};
pub use candidates::BridgeCandidates;
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage};
pub use raster::BridgeDraft;
use raster::SpanLines;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BridgeSettings {
    pub enabled: bool,
    /// Diameter of the selected tool, independent of solid line width.
    pub nozzle_um: u32,
    pub flow_permille: u32,
    /// Zero selects automatic direction, 180 selects the X axis.
    pub angle_degrees: u16,
    /// Internal strands are always round. Open-air strands can be thin.
    pub thick_external: bool,
}

impl Default for BridgeSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            nozzle_um: 400,
            flow_permille: 1000,
            angle_degrees: 0,
            thick_external: false,
        }
    }
}

impl BridgeSettings {
    pub(crate) fn round_line(self) -> Line {
        let diameter =
            (f64::from(self.nozzle_um) * (f64::from(self.flow_permille) / 1000.).sqrt()).round() as i64;
        Line {
            width_um: diameter,
            pitch_um: diameter + 50,
        }
    }
    pub(crate) fn external_flow(self) -> ExternalFlow {
        if self.enabled && self.thick_external {
            ExternalFlow::Round
        } else {
            ExternalFlow::Thin(if self.enabled { self.flow_permille } else { 1000 })
        }
    }
}

#[derive(Clone, Copy, Debug, Hash)]
pub(crate) enum ExternalFlow {
    Thin(u32),
    Round,
}

// Use even-odd crossings on canonical rings, including their boundaries.
fn supported([x, y]: Point, regions: &Regions) -> bool {
    let mut inside = false;
    for ring in regions {
        for (&[ax, ay], &[bx, by]) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            if y < ay.min(by) || y > ay.max(by) {
                continue;
            }
            let cross = i128::from(bx - ax) * i128::from(y - ay) - i128::from(by - ay) * i128::from(x - ax);
            if cross == 0 && (ax.min(bx)..=ax.max(bx)).contains(&x) {
                return true;
            }
            if (ay > y) != (by > y) && (cross > 0) == (by > ay) {
                inside = !inside;
            }
        }
    }
    inside
}

/// An unoriented axis in thousandths of a degree. Preserve the angle through
/// both the anchor construction and final raster, including rotated objects.
#[derive(Clone, Copy, Hash, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct BridgeDirection(pub u32);

impl BridgeDirection {
    fn radians(angle: f64) -> Self {
        Self((angle.to_degrees() * 1000.).round().rem_euclid(180_000.) as u32)
    }
    fn override_angle(deg: u16) -> Result<Option<Self>> {
        match deg {
            0 => Ok(None),
            1..=180 => Ok(Some(Self(u32::from(deg % 180) * 1000))),
            _ => Err("Bridge angle exceeds 180 degrees".into()),
        }
    }
    fn frame(self) -> Frame {
        let (sin, cos) = (self.0 as f64 / 1000.).to_radians().sin_cos();
        Frame { sin, cos }
    }
}

struct Frame {
    sin: f64,
    cos: f64,
}

impl Frame {
    fn project(&self, [x, y]: Point) -> Point {
        let (x, y) = (x as f64, y as f64);
        [
            (self.cos * x + self.sin * y).round() as i64,
            (self.cos * y - self.sin * x).round() as i64,
        ]
    }
    fn reversed(mut self, reverse: bool) -> Self {
        if reverse {
            self.sin = -self.sin;
            self.cos = -self.cos;
        }
        self
    }
    fn restore(&self, p: Point) -> Point {
        Self {
            sin: -self.sin,
            cos: self.cos,
        }
        .project(p)
    }
    fn project_area(&self, area: &Regions) -> Regions {
        area.iter()
            .map(|r| r.iter().map(|&p| self.project(p)).collect())
            .collect()
    }
}

#[derive(Hash, Clone)]
pub struct BridgeSurface {
    /// Optional air mask on the clipping grid. The coarse footprint is
    /// authoritative for classifying material and support on later layers.
    pub detail: Option<Artifact<geometry::FineRegions>>,
    pub area: Artifact<Regions>,
    pub direction: BridgeDirection,
    /// The direction is an axis, but the first corner used by Studio's
    /// rectilinear walk depends on the full turn of the original angle.
    pub reverse_sweep: bool,
}

type Surfaces = Vec<BridgeSurface>;

fn bounds(area: &Regions) -> [Point; 2] {
    let mut lo = [i64::MAX; 2];
    let mut hi = [i64::MIN; 2];
    for p in area.iter().flatten() {
        for j in 0..2 {
            lo[j] = lo[j].min(p[j]);
            hi[j] = hi[j].max(p[j]);
        }
    }
    [lo, hi]
}

// Studio's ClipperUtils defaults use mitered polygon offsets, with
// a miter limit of 3. Round joins leave small artificial corner skins.
fn grow(area: &[Ring], distance: i64) -> Result<Regions> {
    geometry::Insets::with_miter_limit(area, 3.).at(-distance)
}
fn footprint(surfaces: &[BridgeSurface]) -> Result<Regions> {
    let area: Regions = surfaces
        .iter()
        .flat_map(|s| s.area.iter().cloned())
        .collect();
    geometry::normalize(&area)
}
fn surface_bytes(surfaces: &[BridgeSurface]) -> usize {
    size_of_val(surfaces)
        + surfaces
            .iter()
            .map(|s| Normalize::bytes(&s.area) + s.detail.as_ref().map_or(0, |p| p.bytes()))
            .sum::<usize>()
}

#[derive(Hash)]
pub struct BridgeAreas {
    /// Residual sparse mask before rounding the internal bridge cut.
    /// Used for narrow-shell contact only. Printable strokes keep the
    /// same object-grid mask as the other fill roles.
    pub sparse_contact: Option<Artifact<crate::geometry::FineRegions>>,
    /// Projected dense material for the coverage audit. Internal solids
    /// cut the source partition on the section grid before grouping.
    pub solid: Artifact<Regions>,
    pub top: Artifact<Regions>,
    pub bottom: Artifact<Regions>,
    pub sparse: Artifact<Regions>,
    pub internal: Artifact<Regions>,
    pub external: Artifact<Regions>,
    pub landings: Artifact<Regions>,
    /// Segments remaining after clipping the provisional sparse guides
    /// on the preceding physical layer to this layer's anchor bank.
    pub guide_segments: usize,
    /// Nearest-anchor votes before adjacent spans share an angle.
    /// A fixed direction bypasses the vote, but still uses the guides.
    pub direction_samples: usize,
    pub internal_surfaces: Artifact<Surfaces>,
    pub external_surfaces: Artifact<Surfaces>,
    // Only the footprints within the round bead depth enter the next key.
    history: Artifact<Vec<Artifact<Regions>>>,
}

#[derive(Clone, Hash)]
pub struct BridgePath {
    pub points: Ring,
    pub width_um: i64,
}

#[derive(Clone, Default, Hash)]
pub struct BridgeLines {
    /// Each chain has one fitted width. Routing may reverse a whole chain.
    pub paths: Vec<BridgePath>,
}
impl BridgeLines {
    pub fn segments(&self) -> impl Iterator<Item = (crate::Segment, i64)> + '_ {
        self.paths
            .iter()
            .flat_map(|p| p.points.array_windows().map(|&s| (s, p.width_um)))
    }
    pub(crate) fn stroke(&self, i: usize) -> (&[Point], i64) {
        let path = &self.paths[i];
        (&path.points, path.width_um)
    }
    pub(crate) fn bytes(&self) -> usize {
        self.paths.capacity() * size_of::<BridgePath>()
            + self
                .paths
                .iter()
                .map(|p| p.points.capacity() * size_of::<Point>())
                .sum::<usize>()
    }
}

/// One fit per surviving chain in BridgePaths::lines. Trimming a free
/// end or reversing a chain preserves both width and pitch.
#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq)]
pub struct BridgeFit {
    pub width_nm: i64,
    pub segments: usize,
    pub(crate) nominal: Line,
}

impl BridgeFit {
    pub fn spacing_nm(&self) -> i64 {
        self.width_nm - (self.nominal.width_um - self.nominal.pitch_um) * 1000
    }
}

#[derive(Clone, Hash, Default)]
pub struct BridgePaths {
    pub lines: Artifact<BridgeLines>,
    pub fits: Artifact<Vec<BridgeFit>>,
    pub directions: Vec<BridgeDirection>,
    /// Geometric estimate only. Sparse strands are deliberately excluded.
    pub without_two_landings: usize,
    /// Chosen contour links removed because a corner lacked support.
    pub split_turns: usize,
    pub adjusted_ends: usize,
    pub omitted_extensions: usize,
    /// Only accepted tracks followed by another internal pass leave this
    /// layer. A gap between passes breaks the landing scan.
    next_bank: Artifact<BridgeLines>,
}

impl BridgePaths {
    fn bytes(&self) -> usize {
        size_of::<BridgePaths>()
            + self.lines.bytes()
            + self.fits.capacity() * size_of::<BridgeFit>()
            + self.directions.capacity() * size_of::<BridgeDirection>()
    }
}

pub struct BridgeBranch {
    pub candidates: LayerPort<BridgeCandidates>,
    pub guide_lines: LayerPort<InfillPaths>,
    pub guide_contours: Option<LayerPort<crate::SparseContours>>,
    pub guide_walks: Option<LayerPort<crate::SparseWalk>>,
    pub guides: LayerPort<ConnectedInfill>,
    pub direction_guides: Option<LayerPort<DirectionGuides>>,
    pub areas: LayerPort<BridgeAreas>,
    pub internal_area: LayerPort<Regions>,
    pub external_area: LayerPort<Regions>,
    pub proposed: LayerPort<BridgeDraft>,
    pub air_draft: LayerPort<BridgeDraft>,
    pub internal: LayerPort<BridgePaths>,
    pub external: LayerPort<BridgePaths>,
}

impl BridgeBranch {
    pub fn guide_node(&self) -> &pipeline::Node {
        self.guide_walks
            .as_ref()
            .map_or(&self.guides.node, |walk| &walk.node)
    }
}

pub(crate) struct Preparation {
    pub candidates: LayerPort<BridgeCandidates>,
    pub guide_lines: LayerPort<InfillPaths>,
    pub guide_contours: Option<LayerPort<crate::SparseContours>>,
    pub guide_walks: Option<LayerPort<crate::SparseWalk>>,
    pub guides: LayerPort<ConnectedInfill>,
    pub direction_guides: Option<LayerPort<DirectionGuides>>,
    pub areas: LayerPort<BridgeAreas>,
    pub round: Line,
    pub external: Line,
}

pub(crate) struct Detection {
    pub guide_grid: Option<LayerPort<crate::connect::SparseGrid>>,
    pub settings: BridgeSettings,
    pub solid: Line,
    pub bead_shape: crate::BeadShape,
    pub layer_um: u32,
    pub over_sparse: bool,
    pub walls: u8,
    pub outer: Line,
    pub inner: Line,
}

impl Detection {
    pub fn build(
        self,
        regions: &LayerPort<Regions>,
        interior: &LayerPort<Regions>,
        partition: &LayerPort<FillAreas>,
        projected: &LayerPort<FillAreas>,
        sparse: &LayerPort<Regions>,
        provisional: impl FnOnce(&LayerPort<Regions>) -> crate::connect::SparseLines,
    ) -> Preparation {
        let round = self.settings.round_line();
        let candidates = candidates::build(&self, regions, interior, partition, projected);
        let above = candidates.window(1..=1, Boundary::Empty).unwrap();
        let needed = sparse
            .zip(&above)
            .derive("Sparse anchor demand", |(sparse, above)| {
                if above.at(1).is_some_and(|c| !c.internal.is_empty()) {
                    sparse.clone()
                } else {
                    Artifact::default()
                }
            })
            .select("Sparse before bridges", |s| s);
        let pass = provisional(&needed);
        let direction_guides = expansion::direction_guides(&pass, self.guide_grid.as_ref());
        let areas = expansion::build(
            &self,
            &candidates,
            &pass,
            direction_guides.as_ref(),
            partition,
            round,
        );
        let crate::connect::SparseLines {
            clips: guide_lines,
            connected: guides,
            contours: guide_contours,
            walk: guide_walks,
        } = pass;
        Preparation {
            candidates,
            guide_lines,
            guide_contours,
            guide_walks,
            guides,
            direction_guides,
            areas,
            round,
            external: if self.settings.thick_external {
                round
            } else {
                self.solid
            },
        }
    }
}
impl Preparation {
    pub(crate) fn finish(
        self,
        walls: &LayerPort<WallPaths>,
        infill: &LayerPort<ConnectedInfill>,
        solid: &LayerPort<crate::SolidPaths>,
        optional: &LayerPort<Regions>,
        resolution: u32,
    ) -> BridgeBranch {
        let Self {
            candidates,
            guide_lines,
            guide_contours,
            guide_walks,
            guides,
            direction_guides,
            areas,
            round,
            external: air,
        } = self;
        let internal_area = areas.select("Internal span", |a| &a.internal);
        let external_area = areas.select("Air span", |a| &a.external);
        let support = areas.select("Bridge landings", |a| &a.landings);
        let spans = |surface: &LayerPort<Surfaces>, area: &LayerPort<Regions>, line| {
            surface.zip(area).map(SpanLines(line))
        };
        let proposed = spans(
            &areas.select("Internal directions", |a| &a.internal_surfaces),
            &internal_area,
            round,
        );
        let internal = anchoring::plan(&proposed, walls, infill, solid, &support, optional);
        let air_faces = candidates
            .select("Air contours", |c| &c.external)
            .zip(&areas.select("Air directions", |a| &a.external_surfaces))
            .derive("Air row inputs", |(detected, assigned)| {
                let mut surfaces = (**assigned).clone();
                if detected.len() == surfaces.len() {
                    for (dst, src) in surfaces.iter_mut().zip(detected.iter()) {
                        dst.detail = src.detail.clone();
                    }
                } else if let [merged] = surfaces.as_mut_slice() {
                    // A forced angle merges the detected groups. The row
                    // stage unions their touching boundaries before fitting.
                    let faces = detected
                        .iter()
                        .filter_map(|s| s.detail.as_deref().cloned())
                        .collect::<Vec<_>>();
                    if faces.len() == detected.len() {
                        merged.detail = Some(Artifact::new(geometry::FineRegions::combine(faces)));
                    }
                }
                surfaces
            });
        let air_draft = spans(&air_faces, &external_area, air);
        // Test the actual bead footprints of wall tracks when a turn's
        // centre lies beyond the solid bank. Keep the two-layer read
        // local to active air passes, downstream of angle and row fitting.
        let wall_banks = walls.window(-1..=0, Boundary::Empty).unwrap();
        let external = air_draft
            .zip(&support)
            .zip(&wall_banks)
            .derive("Air turn contacts", move |(spans, walls)| {
                let (draft, banks) = &**spans;
                (
                    draft.clone(),
                    (draft.islands() > 0).then(|| (banks.clone(), walls.clone(), resolution)),
                )
            })
            .map(raster::Air);
        BridgeBranch {
            air_draft,
            candidates,
            guide_lines,
            guide_contours,
            guide_walks,
            guides,
            direction_guides,
            areas,
            internal_area,
            external_area,
            proposed,
            internal,
            external,
        }
    }
}
