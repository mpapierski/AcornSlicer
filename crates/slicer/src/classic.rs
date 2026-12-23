// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PerimeterGenerator::process_classic,
//! Geometry/MedialAxis.cpp, ExPolygon.cpp and VariableWidth.cpp (Bambu Lab,
//! Prusa Research and contributors). Cache the fine offset boundaries privately.
//! Paths and inspectable masks use the object’s micrometre grid.
mod arcs;
pub(crate) use arcs::{WallArc, fine_wall_arcs, follows, wall_arcs};
mod axis;
mod band;
pub use band::BandBoundary;
pub(crate) use band::BandLimit;
mod detail;
pub(crate) use detail::WallDetail;
use detail::WallScan;
mod paths;
mod trace;
pub use trace::GapTrace;
pub(crate) use trace::{GapAnchors, NativeRun};
mod top;
use crate::{
    Perimeters, Regions, Wall, WallPaths,
    bead::Line,
    geometry::{self, FinePolygons, FineRegions},
    stages::{Classic, Normalize},
};
pub use paths::{GapPath, GapPaths};
pub(crate) use paths::{StartLoops, exits};
use pipeline::{Artifact, LayerPort, Result, Stage};
pub use top::{TopOneWall, TopWallAreas, TopWallBranch};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClassicSettings {
    pub top_one_wall: TopOneWall,
    pub top_area_threshold_percent: u16,
    pub only_one_wall_first_layer: bool,
    /// Optional single tracks where even the outer loop cannot fit.
    pub detect_thin_wall: bool,
    /// Apply the bridge strand to full overhangs independently of feed settings.
    pub detect_overhang_wall: bool,
    /// Minimum gap path length after extending and pruning the skeleton.
    pub filter_out_gap_fill_um: u32,
}

impl Default for ClassicSettings {
    fn default() -> Self {
        Self {
            detect_thin_wall: false,
            detect_overhang_wall: true,
            filter_out_gap_fill_um: 0,
            top_one_wall: TopOneWall::Off,
            top_area_threshold_percent: 200,
            only_one_wall_first_layer: false,
        }
    }
}

#[derive(Hash, Clone, Copy)]
pub(crate) struct OffsetSettings {
    pub correction: PitchCorrection,
    pub thin_nozzle_um: Option<u32>,
    pub resolution: u32,
    pub min_width_um: i64,
}

#[derive(Clone, Hash, Default)]
pub(crate) struct Residual {
    // Residuals are still needed after the last wall is chosen. Delay
    // rounding to the object grid until the medial axis is measured.
    between: Vec<FineRegions>,
    thin: Regions,
}
impl Residual {
    pub fn bytes(&self) -> usize {
        self.between.capacity() * size_of::<FineRegions>()
            + self.between.iter().map(FineRegions::bytes).sum::<usize>()
            + Normalize::bytes(&self.thin)
    }
}

fn inset(region: &Regions, um: f64) -> Result<Regions> {
    geometry::Insets::with_miter_limit(region, 3.).at_um(um)
}

fn collapse(region: &Regions, distance: f64, radius: f64) -> Result<Regions> {
    inset(&inset(region, distance + radius)?, -radius)
}

/// Studio's Flow::scaled_spacing truncates at 10 nm. For integral widths
/// the fractional part is shared by every supported line on the layer.
/// Only precise offsets need this correction. Other stages reuse integer lines.
#[derive(Clone, Copy, Hash, Default)]
pub(crate) struct PitchCorrection(i64);

impl PitchCorrection {
    pub fn new(shape: crate::BeadShape, height_um: u32) -> Self {
        let pitch = shape.spacing_um(i64::from(height_um), height_um);
        let scale = FinePolygons::UNITS_PER_UM;
        Self((pitch * scale as f64).floor() as i64 - pitch.round() as i64 * scale)
    }

    pub(crate) fn scaled(self, pitch_um: i64) -> i64 {
        pitch_um * FinePolygons::UNITS_PER_UM + self.0
    }

    pub(crate) fn spacing(self, pitch_um: i64) -> f64 {
        self.scaled(pitch_um) as f64 / FinePolygons::UNITS_PER_UM as f64
    }

    fn offsets_um(self, previous: i64, inner: i64) -> (f64, f64) {
        let scale = FinePolygons::UNITS_PER_UM as f64;
        let distance = (self.scaled(previous) + self.scaled(inner)) / 2;
        // PerimeterGenerator::process_classic. The opening admits 40%
        // overlap. Remove one Studio grid unit from the half spacing.
        let min_spacing = self.scaled(inner) * 3 / 5;
        (
            distance as f64 / scale,
            (min_spacing as f64 * 0.5 - 1.) / scale,
        )
    }
}

struct InnerStep {
    centres: FineRegions,
    paths: Regions,
    gaps: FineRegions,
}

/// Apply the same opening to actual walls and the virtual wall used to
/// find gaps. Retain the fine grid through Studio's 0.1 µm clipping guard.
fn inner_step(
    last: &FineRegions,
    previous: i64,
    pitch: i64,
    correction: PitchCorrection,
) -> Result<InnerStep> {
    let (distance, radius) = correction.offsets_um(previous, pitch);
    // Keep the entire sequence on Studio's grid. The next offset must
    // use the actual previous centres, including the sub-micrometre part.
    let centres = last
        .polygons()
        .miter(-distance - radius)?
        .miter(radius)?
        .grid();
    let next = centres.polygons().into_regions()?;
    let half = distance / 2.;
    let gaps = last
        .polygons()
        .grow(-half)?
        .difference(&centres.polygons().grow(half + 0.1)?)?
        .grid();
    Ok(InnerStep {
        centres,
        paths: next,
        gaps,
    })
}

pub(crate) fn perimeters(
    c: &Classic,
    s: OffsetSettings,
    layer: &Regions,
    detail: &FineRegions,
) -> Result<Perimeters> {
    c.outer.validate()?;
    if c.count > 1 {
        c.inner.validate()?;
    }
    let width = c.outer.width_um as f64;
    let pitch = c.outer.pitch_um as f64;
    let mut residual = Residual::default();
    let mut walls = WallScan::default();
    let mut last = vec![];
    // Small-loop eligibility is per island. A large neighbour must not
    // prevent a detached sliver from receiving a reduced outer width.
    let base = if detail.is_empty() {
        FineRegions::from_regions(layer)
    } else {
        detail.clone()
    };
    for precise in base.simplified(f64::from(s.resolution) / 5.)?.components() {
        let island = precise.polygons().into_regions()?;
        let (outer, width_um, centres) = if let Some(nozzle) = s.thin_nozzle_um {
            if nozzle == 0 {
                return Err("Thin walls require a positive nozzle diameter".into());
            }
            let outer = collapse(&island, width / 2., 0.3 * pitch)?;
            let remainder = geometry::difference(&island, &inset(&outer, -width / 2. - 1.)?)?;
            residual
                .thin
                .extend(collapse(&remainder, 0., f64::from(nozzle) / 6.)?);
            let centres = FineRegions::from_regions(&outer);
            (outer, c.outer.width_um, centres)
        } else {
            let area = island.iter().map(|r| geometry::twice_area(r)).sum::<i128>() as f64 / 2.;
            let narrow = area < (width + 0.78 * pitch) * 10_000.
                && inset(&island, width / 2. + 0.39 * pitch)?.is_empty();
            let w = if narrow {
                (width - 0.11 * pitch).round() as i64
            } else {
                c.outer.width_um
            };
            let w = w.max(s.min_width_um);
            let centres = precise.polygons().miter(-(w as f64) / 2.)?.grid();
            let outer = centres.polygons().into_regions()?;
            if narrow {
                walls.append(&outer, &centres, 0, w)?;
                continue;
            }
            (outer, w, centres)
        };
        // Keep masks canonical. Wall traversal and inner seam ownership
        // use the opening returned by the polygon scan, even for holes.
        walls.append(&outer, &centres, 0, width_um)?;
        last.push(centres);
    }
    inner_walls(
        c.outer,
        c.inner,
        c.count,
        walls,
        FineRegions::combine(last),
        residual,
        s.correction,
    )
}

fn inner_walls(
    outer: Line,
    inner: Line,
    count: u8,
    mut walls: WallScan,
    mut centres: FineRegions,
    mut residual: Residual,
    correction: PitchCorrection,
) -> Result<Perimeters> {
    if count > 1 {
        inner.validate()?;
    }
    let mut last = centres.polygons().into_regions()?;
    for depth in 1..count {
        if last.is_empty() {
            break;
        }
        let prev = if depth == 1 { outer } else { inner };
        let step = inner_step(&centres, prev.pitch_um, inner.pitch_um, correction)?;
        centres = step.centres;
        if !step.gaps.is_empty() {
            residual.between.push(step.gaps);
        }
        walls.append(&step.paths, &centres, depth, inner.width_um)?;
        last = step.paths;
    }
    Ok(Perimeters {
        centres: Artifact::new(centres),
        last_pitch_um: if count == 1 {
            outer.pitch_um
        } else {
            inner.pitch_um
        },
        walls: Artifact::new(WallPaths { loops: walls.loops }),
        wall_detail: Artifact::new(walls.detail),
        interior: Artifact::new(last),
        residual: Artifact::new(residual),
    })
}

pub struct GapBranch {
    pub areas: LayerPort<GapAreas>,
    pub axes: LayerPort<GapTrace>,
    pub paths: LayerPort<GapTrace>,
    pub coverage: LayerPort<Regions>,
    pub(crate) boundary: LayerPort<FillBoundary>,
}

impl GapBranch {
    /// Producer of the unexpanded fill mask and its precise offset boundary.
    pub fn boundary_node(&self) -> &crate::Node {
        &self.boundary.node
    }

    pub(crate) fn build(
        perimeters: &LayerPort<Perimeters>,
        settings: ClassicSettings,
        planning: &crate::Planning,
        density: crate::Density,
        tops: Option<&TopWallBranch>,
        lines: impl Fn(bool) -> (Line, Line, PitchCorrection, u32),
    ) -> (Self, LayerPort<Regions>) {
        let last = perimeters.derive("Last wall centres", |p| {
            (p.centres.clone(), p.last_pitch_um)
        });
        let cap = match tops {
            Some(tops) => tops.zones.select("Single wall top fill", |z| &z.fill),
            None => perimeters.context("No single wall fill", |_, _| Regions::new()),
        };
        let residual = perimeters.select("Wall residuals", |p| &p.residual);
        let resolution = planning.wall_resolution.max_deviation_um;
        // Only the two zero crossings affect geometry. The actual density
        // belongs to sparse fill and the positive rate belongs to Speed.
        let enabled = planning.machine.speed.gap_mm_s > crate::Speed::ZERO;
        let stages = |first| {
            let (outer, inner, correction, height_um) = lines(first);
            let trial = enabled && density > crate::Density::NONE;
            let find = FindGaps {
                correction: if enabled {
                    correction
                } else {
                    PitchCorrection::default()
                },
                enabled,
                trial,
                inner,
                resolution,
            };
            let thin = settings
                .detect_thin_wall
                .then_some((planning.bridges.nozzle_um, outer));
            (
                find,
                Trace {
                    bead: trace::GapBead::new(planning.bead_shape, height_um),
                    inner,
                    thin,
                    correction,
                },
                Interior(resolution),
            )
        };
        let (first, first_axis, first_inset) = stages(true);
        let (rest, axis, inset) = stages(false);
        let areas = last.zip(&residual).map_first(first, rest);
        let axes = areas.map_first(first_axis, axis);
        let paths = axes.map(Filter(settings.filter_out_gap_fill_um));
        let coverage = paths
            .select("Gap coverage paths", |t| &t.geometry)
            .map(Coverage);
        let boundary = last.zip(&coverage.zip(&cap)).map_first(first_inset, inset);
        let interior = boundary.select("Unexpanded fill", |b| &b.raw);
        (
            Self {
                areas,
                axes,
                paths,
                coverage,
                boundary,
            },
            interior,
        )
    }
}

#[derive(Hash)]
pub struct GapAreas {
    /// Object-grid preview of the same regions used by the tracing stage.
    pub gaps: Regions,
    detail: FineRegions,
    pub thin: Regions,
}

#[derive(Hash)]
struct FindGaps {
    correction: PitchCorrection,
    enabled: bool,
    trial: bool,
    inner: Line,
    resolution: u32,
}

impl Stage for FindGaps {
    type Input = (Artifact<(Artifact<FineRegions>, i64)>, Artifact<Residual>);
    type Output = GapAreas;
    const NAME: &'static str = "Perimeter gaps";
    const VERSION: u32 = 7;
    fn settings(&self) -> String {
        if !self.enabled {
            return "Gap fill off · retain detected thin walls".into();
        }
        format!(
            "{} · {:.0}–{:.2} µm · simplify {:.1} µm",
            if self.trial {
                "Between and after walls"
            } else {
                "Between walls only"
            },
            self.inner.width_um as f64 * 0.12,
            self.correction.spacing(self.inner.pitch_um) * 2.,
            self.resolution as f64 / 5.
        )
    }
    fn run(&self, (boundary, residual): &Self::Input) -> Result<GapAreas> {
        let (last, last_pitch) = &**boundary;
        let mut detail = FineRegions::default();
        if self.enabled || !residual.thin.is_empty() {
            self.inner.validate()?;
        }
        if self.enabled {
            let mut parts = residual.between.clone();
            if self.trial && !last.is_empty() {
                let step = inner_step(last, *last_pitch, self.inner.pitch_um, self.correction)?;
                if !step.gaps.is_empty() {
                    parts.push(step.gaps);
                }
            }
            if !parts.is_empty() {
                let all = FineRegions::combine(parts).polygons();
                let minimum = self.inner.width_um as f64 * 0.06;
                let maximum = self.correction.spacing(self.inner.pitch_um);
                let low = all.grow(-minimum)?.grow(minimum)?;
                let high = all.grow(-maximum)?.grow(maximum + 0.1)?;
                detail = low
                    .difference(&high)?
                    .grid()
                    .simplified(f64::from(self.resolution) / 5.)?;
            }
        }
        Ok(GapAreas {
            gaps: detail.polygons().into_regions()?,
            detail,
            thin: residual.thin.clone(),
        })
    }
    fn bytes(out: &GapAreas) -> usize {
        Normalize::bytes(&out.gaps) + Normalize::bytes(&out.thin) + out.detail.bytes()
    }
}

#[derive(Hash)]
struct Trace {
    bead: trace::GapBead,
    correction: PitchCorrection,
    inner: Line,
    thin: Option<(u32, Line)>,
}
impl Stage for Trace {
    type Input = GapAreas;
    type Output = GapTrace;
    const NAME: &'static str = "Variable width paths";
    const VERSION: u32 = 9;
    fn settings(&self) -> String {
        let mut label = format!(
            "Segment Voronoi · {} · 50 µm width tolerance · 10 nm gap endpoints",
            self.inner
        );
        if let trace::GapBead::Rounded(height) = self.bead {
            label.push_str(&format!(" · rounded at {height} µm"));
        }
        if let Some((nozzle, _)) = self.thin {
            label.push_str(&format!(" · thin walls from {:.0} µm", nozzle as f64 / 3.));
        }
        label
    }
    fn run(&self, areas: &GapAreas) -> Result<GapTrace> {
        let mut out = trace::Builder::default();
        if let Some((nozzle, outer)) = self.thin {
            let extra = self.inner.width_um - self.inner.pitch_um;
            let high = outer.width_um as f64 + (outer.pitch_um + self.inner.pitch_um) as f64 / 2.;
            for component in geometry::components(&areas.thin) {
                for chain in axis::trace(&component, nozzle as f64 / 3., high)? {
                    if let Some(path) = paths::extrusion(chain, extra, paths::Kind::Thin) {
                        out.thin(path);
                    }
                }
            }
        }
        let low = self.inner.width_um as f64 * 0.12;
        let high = self.correction.spacing(self.inner.pitch_um) * 2.;
        for component in areas.detail.components() {
            for chain in axis::trace_working(&component, low, high)? {
                out.perimeter(chain, self.bead);
            }
        }
        Ok(out.finish())
    }
    fn bytes(out: &GapTrace) -> usize {
        out.bytes()
    }
}

/// Monotonic line residuals use the solid pitch for both bounds.
/// Their medial axes use the same physical width conversion as wall gaps.
pub(crate) fn surface_gaps(
    area: &FineRegions,
    line: Line,
    step_nm: i64,
    minimum_um: u32,
) -> Result<GapPaths> {
    let mut result = GapPaths::default();
    // FillMonotonicLineWGapFill uses scaled_spacing() for both the
    // opening and the axis, simplifying each island at 0.1 × resolution.
    let pitch = step_nm as f64 / 1000.;
    let simplified = area.clone().simplified(1.25)?;
    for island in simplified.components() {
        for chain in axis::trace_fine(&island, 0.12 * pitch, 2. * pitch)? {
            if let Some(path) =
                paths::extrusion(chain, line.width_um - line.pitch_um, paths::Kind::Top)
                && path.length_um() >= f64::from(minimum_um)
            {
                result.paths.push(path);
            }
        }
    }
    Ok(result)
}

#[derive(Hash)]
struct Filter(u32);
impl Stage for Filter {
    type Input = GapTrace;
    type Output = GapTrace;
    const VERSION: u32 = 2;
    const NAME: &'static str = "Gap length";
    fn settings(&self) -> String {
        format!(
            "Keep gaps at least {:.3} mm · retain thin walls",
            self.0 as f64 / 1000.
        )
    }
    fn run(&self, input: &GapTrace) -> Result<GapTrace> {
        Ok(input.filtered(self.0))
    }
    fn bytes(out: &GapTrace) -> usize {
        out.bytes()
    }
}

#[derive(Hash)]
struct Coverage;
impl Stage for Coverage {
    type Input = GapPaths;
    type Output = Regions;
    const NAME: &'static str = "Gap coverage";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        "Gap width runs · flat ends · before seam trimming".into()
    }
    fn run(&self, input: &GapPaths) -> Result<Regions> {
        let mut covered = vec![];
        for path in input.paths.iter().filter(|p| p.fill != crate::Fill::ThinWall) {
            let mut first = 0;
            for run in path.width_runs() {
                let end = first + run.len();
                covered.extend(FinePolygons::gap_footprint(
                    &path.points[first..=end],
                    run[0],
                )?);
                first = end;
            }
        }
        geometry::normalize(&covered)
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

/// Subtract deposited material before taking the half-pitch inset. A
/// rejected skeleton must not cut a hole in a neighbouring solid surface.
#[derive(Hash)]
struct Interior(u32);

#[derive(Hash)]
pub(crate) struct FillBoundary {
    /// Public mask for inspection, connection tests and vertical projection.
    raw: Artifact<Regions>,
    /// Retain the pre-inset boundary. Offsetting a snapped half-pitch inset
    /// outwards again would change corners and discard narrow regions.
    remainder: FineRegions,
    cap: Artifact<Regions>,
    pitch_um: i64,
}

impl crate::Report {
    /// Read the unexpanded mask from its producer even if no downstream
    /// shell, band or skin requested the micrometre projection by itself.
    pub fn raw_interior(
        &self,
        branch: &crate::Branch,
        id: crate::LayerId,
    ) -> Option<&Artifact<Regions>> {
        match &branch.gap_fill {
            Some(gaps) => Some(&self.run.layer_output(&gaps.boundary, id)?.raw),
            None => self.run.layer_output(&branch.raw_interior, id),
        }
    }
}

impl Stage for Interior {
    type Input = (
        Artifact<(Artifact<FineRegions>, i64)>,
        Artifact<(Artifact<Regions>, Artifact<Regions>)>,
    );
    type Output = FillBoundary;
    const NAME: &'static str = "Fill area";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        format!(
            "After gap fill · simplify outer and hole contours · half of last wall spacing · {} µm resolution",
            self.0
        )
    }
    fn run(&self, (boundary, masks): &Self::Input) -> Result<FillBoundary> {
        let (last, pitch) = &**boundary;
        let (covered, cap) = &**masks;
        let remainder = last
            .polygons()
            .difference(&FinePolygons::new(covered))?
            .grid()
            .simplified_fill(f64::from(self.0))?;
        let mut fill = remainder
            .polygons()
            .grow(-(*pitch as f64) / 2.)?
            .into_regions()?;
        if !cap.is_empty() {
            fill.extend(cap.iter().cloned());
            fill = geometry::normalize(&fill)?;
        }
        Ok(FillBoundary {
            raw: Artifact::new(fill),
            remainder,
            cap: cap.clone(),
            pitch_um: *pitch,
        })
    }
    fn bytes(out: &FillBoundary) -> usize {
        size_of::<FillBoundary>() + Normalize::bytes(&out.raw) + out.remainder.bytes()
    }
}

/// Remove residual slits that cannot hold solid infill even after overlap.
/// Keep the unexpanded projection available for shells and connection tests.
#[derive(Clone, Copy, Hash)]
pub(crate) struct Finish {
    pub overlap_percent: u8,
    pub solid_pitch_um: i64,
    pub correction: PitchCorrection,
}
impl Stage for Finish {
    type Input = FillBoundary;
    type Output = FineRegions;
    const NAME: &'static str = "Classic fill area";
    const VERSION: u32 = 6;
    fn settings(&self) -> String {
        format!(
            "{}% overlap · collapse below {:.1} µm",
            self.overlap_percent,
            self.correction.spacing(self.solid_pitch_um) * 0.6
        )
    }
    fn run(&self, input: &Self::Input) -> Result<FineRegions> {
        Ok(self.outline(input, Limit::Full)?.grid())
    }
    fn bytes(out: &FineRegions) -> usize {
        out.bytes()
    }
}

enum Limit {
    Full,
    Bands,
}

impl Finish {
    fn outline(&self, input: &FillBoundary, limit: Limit) -> Result<FinePolygons> {
        // PerimeterGenerator::process_classic. Truncate both half spacings
        // before taking their percentage, then apply both offsets to the
        // original boundary. Only the result is snapped to the object grid.
        let solid = self.correction.scaled(self.solid_pitch_um);
        let wall = self.correction.scaled(input.pitch_um) / 2;
        let overlap = (wall + solid / 2) * i64::from(self.overlap_percent) / 100;
        if overlap > wall {
            return Err("Infill overlap exceeds the innermost wall centre".into());
        }
        let grid = FinePolygons::UNITS_PER_UM as f64;
        let minimum = solid * 3 / 5;
        let radius = minimum as f64 / (2. * grid);
        let source = input.remainder.polygons();
        // PerimeterGenerator.cpp 1437–1448. Both masks start at the
        // same contracted wall. The band return truncates the half
        // spacing before subtracting overlap, unlike the full return.
        let mut fill = match limit {
            Limit::Bands if minimum / 2 <= overlap => source.miter(-(wall as f64) / grid)?,
            _ => {
                let restore = match limit {
                    Limit::Full => radius,
                    Limit::Bands => (minimum / 2 - overlap) as f64 / grid,
                };
                source
                    .miter((overlap - wall) as f64 / grid - radius)?
                    .miter(restore)?
            }
        };
        if !input.cap.is_empty() {
            let cap = FinePolygons::new(&input.cap);
            let extra = match limit {
                Limit::Full => cap.grow(overlap as f64 / grid)?,
                Limit::Bands => cap,
            };
            fill = fill.union(&extra)?;
        }
        Ok(fill)
    }
}

/// Keep sub-micrometre wall changes out of the keys of object-grid consumers.
#[derive(Hash)]
pub(crate) struct ProjectFill;
impl Stage for ProjectFill {
    type Input = FineRegions;
    type Output = Regions;
    const NAME: &'static str = "Interior";
    fn settings(&self) -> String {
        "Project the Classic fill boundary to 1 µm".into()
    }
    fn run(&self, input: &Self::Input) -> Result<Regions> {
        input.polygons().into_regions()
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

#[cfg(test)]
mod tests {
    use super::PitchCorrection;
    use crate::BeadShape;

    #[test]
    fn classic_opening_uses_scaled_spacing_for_real_and_trial_walls() {
        let round = PitchCorrection::new(BeadShape::Rounded, 200);
        assert_eq!(round.offsets_um(377, 407), (392.07, 122.11));
        assert_eq!(round.offsets_um(407, 407), (407.07, 122.11));
        // Two layer heights can give the same integer line pitch.
        let taller = PitchCorrection::new(BeadShape::Rounded, 201);
        assert_eq!(taller.offsets_um(377, 407), (391.86, 122.045));
        let flat = PitchCorrection::new(BeadShape::Rectangular, 200);
        assert_eq!(flat.offsets_um(420, 450), (435., 134.99));
    }
}

#[cfg(test)]
mod gap_coverage_tests {
    use super::{Coverage, GapPath, GapPaths};
    use pipeline::Stage;

    #[test]
    fn coverage_stops_at_each_width_change_and_ignores_thin_walls() {
        let path = GapPath {
            points: vec![[0, 0], [2000, 0], [3000, 0]],
            widths_um: vec![400, 600],
            fill: crate::Fill::Gap,
            from_loop: false,
            equal_width_breaks: vec![],
        };
        let thin = GapPath {
            points: vec![[4000, 0], [5000, 0]],
            widths_um: vec![400],
            fill: crate::Fill::ThinWall,
            from_loop: false,
            equal_width_breaks: vec![],
        };
        let mut paths = GapPaths {
            paths: vec![path, thin],
            top_count: 0,
        };
        let expected = vec![vec![
            [0, -200],
            [2000, -200],
            [2000, -300],
            [3000, -300],
            [3000, 300],
            [2000, 300],
            [2000, 200],
            [0, 200],
        ]];
        assert_eq!(Coverage.run(&paths).unwrap(), expected);
        paths.paths[0].points.reverse();
        paths.paths[0].widths_um.reverse();
        assert_eq!(Coverage.run(&paths).unwrap(), expected);
    }
}
