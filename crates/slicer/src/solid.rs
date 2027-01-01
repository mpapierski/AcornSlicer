// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PrintObject::bridge_over_infill,
//! Fill.cpp::group_fills and FillFloatingConcentric.cpp (Bambu Lab,
//! Prusa Research and contributors). Distinguish the region, its centre
//! lines, and the portions of those lines that need bridge speed.
mod bands;
pub use bands::BandPaths;
mod concentric;
mod contact;
mod continuity;
mod floating;
mod grouping;
mod sub_top;
use crate::{
    BridgeAreas, Direction, FillAreas, Point, Regions, Ring, bead::Line, classic::PitchCorrection,
    geometry, stages::Normalize,
};
pub use continuity::SolidDraft;
pub(crate) use continuity::bottom;
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage, Window};

#[derive(Hash)]
pub struct BridgeRims {
    /// Contact domain for the next physical layer after reserving the rim.
    pub sparse_contact: Option<Artifact<geometry::FineRegions>>,
    /// The support strip before projection. Join this to the existing
    /// solid on its clipping grid, preserving the shared sloped edge.
    pub native_rim: Artifact<geometry::FineRegions>,
    pub rim: Artifact<Regions>,
    pub sparse: Artifact<Regions>,
}

#[derive(Hash)]
struct Rim {
    pitch_um: i64,
    correction: PitchCorrection,
}

type RimBank = (Artifact<FillAreas>, Artifact<Vec<geometry::FineRegions>>);

#[derive(Hash)]
struct RimInput {
    sparse_contact: Option<Artifact<geometry::FineRegions>>,
    sparse: Artifact<Regions>,
    // No adjacent span means that neither the outline nor the
    // partition of the current solids can affect the rim.
    bank: Option<RimBank>,
}
impl Stage for Rim {
    type Input = RimInput;
    type Output = BridgeRims;
    const NAME: &'static str = "Bridge rims";
    const VERSION: u32 = 7;
    fn settings(&self) -> String {
        format!(
            "Next internal span · {:.3} mm near walls",
            self.correction.spacing(self.pitch_um) / 1000.
        )
    }
    fn run(&self, input: &Self::Input) -> Result<BridgeRims> {
        let sparse = &input.sparse;
        let mut out = BridgeRims {
            sparse_contact: input.sparse_contact.clone(),
            native_rim: Artifact::default(),
            rim: Artifact::default(),
            sparse: sparse.clone(),
        };
        let Some((faces, spans)) = &input.bank else {
            return Ok(out);
        };
        // PrintObject.cpp 3640–3658. Offset the partition as a whole.
        // A split on a sloping edge can introduce a vertex absent from
        // the original outline. Losing it may leave a sliver of sparse
        // material between the rim and the wall.
        let partition = faces
            .sparse
            .iter()
            .chain(faces.top.iter())
            .chain(faces.bottom.iter())
            .chain(faces.internal.iter().flat_map(|area| area.iter()));
        let pitch = self.correction.spacing(self.pitch_um);
        let border = |area: geometry::FinePolygons| area.difference(&area.grow(-pitch)?);
        // PrintObject.cpp 3640–3647 shrinks each expanded span separately.
        // Unioning first erases the facing edges of touching candidates.
        let mut span_edge = geometry::FinePolygons::new(&[]);
        for span in spans.iter() {
            span_edge.append(border(span.polygons())?);
        }
        let perimeter = border(geometry::FinePolygons::from_rings(partition).safety()?)?;
        let edge = span_edge.intersection(&perimeter)?;
        if let Some(contact) = &input.sparse_contact {
            out.sparse_contact = Some(Artifact::new(contact.polygons().difference(&edge)?.grid()));
        }
        let material = geometry::FinePolygons::new(sparse);
        let native = edge.intersection(&material)?;
        let rim = native.projected_regions()?;
        if !rim.is_empty() {
            out.sparse = Artifact::new(material.difference(&edge)?.into_regions()?);
            out.native_rim = Artifact::new(native.grid());
            out.rim = Artifact::new(rim);
        }
        Ok(out)
    }
    fn bytes(out: &BridgeRims) -> usize {
        Normalize::bytes(&out.rim)
            + out.native_rim.bytes()
            + Normalize::bytes(&out.sparse)
            + out.sparse_contact.as_ref().map_or(0, |r| r.bytes())
    }
}

pub(crate) fn rims(
    areas: &LayerPort<BridgeAreas>,
    partition: &LayerPort<FillAreas>,
    shell: Option<&LayerPort<crate::ShellPartition>>,
    pitch_um: i64,
    correction: PitchCorrection,
) -> LayerPort<BridgeRims> {
    // Look ahead at geometry only. Depending on bridge *paths* here
    // would introduce a cycle through their sparse landing search.
    let above = areas
        .select("Expanded bridge spans", |a| &a.rim_spans)
        .window(1..=1, Boundary::Empty)
        .unwrap();
    let contact = contact::build(areas, partition, shell);
    areas
        .select("Residual sparse area", |a| &a.sparse)
        .zip(&contact)
        .zip(&partition.zip(&above))
        .derive("Bridge rim inputs", |(sparse, context)| {
            let (sparse, contact) = &**sparse;
            let (faces, above) = &**context;
            let bank = above
                .at(1)
                .filter(|span| {
                    !span.is_empty()
                        && (!sparse.is_empty() || contact.as_ref().is_some_and(|p| !p.is_empty()))
                })
                .map(|span| (faces.clone(), span.clone()));
            RimInput {
                sparse_contact: (**contact).clone(),
                sparse: sparse.clone(),
                bank,
            }
        })
        .map(Rim {
            pitch_um,
            correction,
        })
}

#[derive(Hash)]
pub struct SolidAreas {
    /// Bridge masks were applied on the 10 nm grid before narrow detection.
    pub grouped_bridges: bool,
    pub top: Artifact<Regions>,
    pub bottom: Artifact<Regions>,
    pub narrow: Artifact<Regions>,
    /// Covered rows on the original solid grid, separate from exposed skin.
    pub internal: Artifact<Regions>,
    row_contours: Artifact<grouping::SourceContours>,
    band_contours: Artifact<grouping::SourceContours>,
}

impl SolidAreas {
    pub fn native_band_islands(&self) -> usize {
        self.band_contours.len()
    }
    pub fn native_row_islands(&self) -> usize {
        self.row_contours.len()
    }
}

const NARROW_RADIUS_UM: i64 = 3000;

fn trim_end(points: &mut Ring, mut amount: f64) {
    while points.len() > 1 && amount > 0. {
        let n = points.len();
        let (a, b) = (points[n - 2], points[n - 1]);
        let length = ((a[0] - b[0]) as f64).hypot((a[1] - b[1]) as f64);
        if length > amount {
            let p = std::array::from_fn(|i| {
                b[i] + ((a[i] - b[i]) as f64 * amount / length).round() as i64
            });
            if p != a {
                points[n - 1] = p;
                break;
            }
        }
        points.pop();
        amount -= length;
    }
}

// With explicit surface roles only the buried material participates in
// narrow detection. Keep the same neighbour-based pass for projected masks.
#[derive(Hash)]
struct Classified {
    detect_narrow: bool,
}
impl Stage for Classified {
    type Input = (Artifact<Areas>, Artifact<grouping::Covered>);
    type Output = SolidAreas;
    const NAME: &'static str = "Internal solids";
    const VERSION: u32 = 6;
    fn settings(&self) -> String {
        if self.detect_narrow {
            "Buried material · bridge cuts and rims · 3 mm inset on 10 nm grid"
        } else {
            "Buried material · bridge cuts and rims · rectilinear only"
        }
        .into()
    }
    fn run(&self, (skins, covered): &Self::Input) -> Result<SolidAreas> {
        let (all, source) = covered.group()?;
        let (narrow, contours, bands) = grouping::classify(&all, source, self.detect_narrow)?;
        let internal = if narrow.is_empty() {
            all
        } else {
            geometry::difference(&all, &narrow)?
        };
        Ok(SolidAreas {
            grouped_bridges: covered.has_cuts(),
            row_contours: Artifact::new(contours),
            band_contours: Artifact::new(bands),
            top: skins.0.clone(),
            bottom: skins.1.clone(),
            narrow: Artifact::new(narrow),
            internal: Artifact::new(internal),
        })
    }
    fn bytes(out: &SolidAreas) -> usize {
        Narrow::bytes(out)
            + out
                .row_contours
                .iter()
                .chain(out.band_contours.iter())
                .map(|(mask, rim)| {
                    size_of::<(Regions, Artifact<geometry::FineRegions>)>()
                        + Normalize::bytes(mask)
                        + rim.bytes()
                })
                .sum::<usize>()
    }
}

fn narrow_components(area: &Regions) -> Result<Regions> {
    let mut narrow = vec![];
    for part in geometry::components(area) {
        if geometry::Insets::new(&part)
            .at(NARROW_RADIUS_UM)?
            .is_empty()
        {
            narrow.extend(part);
        }
    }
    geometry::normalize(&narrow)
}

#[derive(Hash)]
struct Narrow;
type Areas = (Artifact<Regions>, Artifact<Regions>);
impl Stage for Narrow {
    type Input = (
        Artifact<Areas>,
        Artifact<(Artifact<Regions>, Artifact<Window<Regions>>)>,
    );
    type Output = SolidAreas;
    const NAME: &'static str = "Narrow solids";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Internal components · 3 mm inset · preserve exposed faces".into()
    }
    fn run(&self, (skins, context): &Self::Input) -> Result<SolidAreas> {
        let (rim, neighbours) = &**context;
        let (top, bottom) = &**skins;
        let mut candidate = (**rim).clone();
        // Internal fill is covered on both sides, unlike exposed skins.
        // The rim already lies under a bridge and is internal by construction.
        if (!top.is_empty() || !bottom.is_empty())
            && let (Some(below), Some(above)) = (neighbours.at(-1), neighbours.at(1))
        {
            let mut dense = (**top).clone();
            dense.extend(bottom.iter().cloned());
            candidate.extend(geometry::intersection(
                &geometry::intersection(&dense, above)?,
                below,
            )?);
        }
        let narrow = narrow_components(&geometry::normalize(&candidate)?)?;
        let mut full_top = top.clone();
        if !rim.is_empty() {
            let mut all = (**top).clone();
            all.extend(rim.iter().cloned());
            full_top = Artifact::new(geometry::normalize(&all)?);
        }
        let remainder = |area: &Artifact<Regions>| -> Result<_> {
            if narrow.is_empty() || area.is_empty() {
                Ok(area.clone())
            } else {
                Ok(Artifact::new(geometry::difference(area, &narrow)?))
            }
        };
        // Keep the entire raster together. Splitting a mixed mask would
        // change its grid phase, moving lines on the visible surface.
        let mut top = remainder(&full_top)?;
        let mut internal = Artifact::default();
        if !top.is_empty()
            && let (Some(below), Some(above)) = (neighbours.at(-1), neighbours.at(1))
            && geometry::difference(&top, above)?.is_empty()
            && geometry::difference(&top, below)?.is_empty()
        {
            std::mem::swap(&mut top, &mut internal);
        }
        Ok(SolidAreas {
            grouped_bridges: false,
            row_contours: Artifact::default(),
            band_contours: Artifact::default(),
            top,
            bottom: remainder(bottom)?,
            narrow: Artifact::new(narrow),
            internal,
        })
    }
    fn bytes(out: &SolidAreas) -> usize {
        Normalize::bytes(&out.top)
            + Normalize::bytes(&out.bottom)
            + Normalize::bytes(&out.narrow)
            + Normalize::bytes(&out.internal)
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct SolidPath {
    pub points: Ring,
    /// Empty for a uniform line. Otherwise indexed like `floating`, one
    /// value per original edge even when traversed in reverse.
    pub widths_um: Vec<i64>,
    pub width_um: i64,
    /// An independent fill component. Its passes move as an ordered unit.
    /// A projected skin without component information keeps its fixed order.
    pub component: Option<usize>,
    /// Opaque layer-local ID for the strip, transverse fill or raster
    /// that produced these strokes. Ordering cannot cross a pass boundary.
    pub pass: usize,
    /// An internal component overlapping lower sparse fill has its own rate.
    pub vertical: bool,
    /// A monotonic pass has fixed stroke order and direction, including
    /// the first and last fragments when routing adjacent islands.
    pub monotonic: bool,
    /// The source contour was closed before leaving the nozzle-sized seam gap.
    pub from_loop: bool,
    /// Edge indices for bridge speed. A speed change never breaks a chain.
    pub floating: Vec<bool>,
}
impl SolidPath {
    pub(crate) fn reversible(&self) -> bool {
        !self.from_loop && !self.monotonic
    }

    pub fn edge_width_um(&self, edge: usize) -> i64 {
        if self.widths_um.is_empty() {
            self.width_um
        } else {
            self.widths_um[edge]
        }
    }

    pub(crate) fn segments(&self) -> impl Iterator<Item = (crate::Segment, i64)> + '_ {
        self.points
            .array_windows()
            .enumerate()
            .map(|(i, &s)| (s, self.edge_width_um(i)))
    }
}
#[derive(Default, Clone, Debug, Hash, PartialEq, Eq)]
pub struct SolidPaths {
    pub paths: Vec<SolidPath>,
    /// Multi-bead components where shorter transverse spans replaced loops.
    pub transverse_islands: usize,
}
impl SolidPaths {
    fn raster(area: &Regions, direction: Direction, line: Line) -> Result<Self> {
        let segments = geometry::lines(
            area,
            direction == Direction::Vertical,
            line,
            geometry::Pattern::Solid,
        )?;
        Ok(Self {
            transverse_islands: 0,
            paths: segments
                .into_iter()
                .map(|s| SolidPath {
                    component: None,
                    widths_um: Vec::new(),
                    points: s.to_vec(),
                    width_um: line.width_um,
                    pass: 0,
                    vertical: false,
                    monotonic: false,
                    from_loop: false,
                    floating: vec![false],
                })
                .collect(),
        })
    }

    pub(crate) fn bytes(&self) -> usize {
        self.paths.capacity() * size_of::<SolidPath>()
            + self
                .paths
                .iter()
                .map(|p| {
                    p.points.capacity() * size_of::<Point>()
                        + p.floating.capacity()
                        + p.widths_um.capacity() * size_of::<i64>()
                })
                .sum::<usize>()
    }
}

pub struct SolidBranch {
    pub rims: Option<LayerPort<BridgeRims>>,
    pub rim: LayerPort<Regions>,
    pub areas: Option<LayerPort<SolidAreas>>,
    /// Whole solid islands supporting a broad top on the next layer.
    pub sub_top: Option<LayerPort<Regions>>,
    pub narrow: Option<LayerPort<Regions>>,
    /// Classic wall limit on layers with fitted narrow solids.
    pub band_boundary: Option<LayerPort<crate::BandBoundary>>,
    pub band_interior: Option<LayerPort<Regions>>,
    /// Widths and centrelines before lower-layer support classification.
    pub bands: Option<LayerPort<BandPaths>>,
    /// Generated strokes and the material assigned to each eligible pass.
    pub draft: Option<LayerPort<SolidDraft>>,
    /// Continuous, reversible chains, before seams or floating speed splits.
    pub paths: LayerPort<SolidPaths>,
    pub seamed: LayerPort<SolidPaths>,
    pub marked: LayerPort<SolidPaths>,
    pub detect_floating: bool,
}

/// Keep the allowed bead overlap separate from the maximum deviation of
/// a projected Classic contour. Changing either can invalidate a turn.
#[derive(Clone, Copy, Default, Hash)]
pub(crate) struct TurnClearance {
    pub allowance_um: i64,
    pub fit_um: u32,
}

pub(crate) struct SolidOptions {
    pub center_um: Point,
    pub monotonic_sub_top: bool,
    pub allowance: [TurnClearance; 2],
    pub narrow: bool,
    pub floating: bool,
    pub nozzle_um: u32,
    pub first: Line,
    pub normal: Line,
}
impl SolidOptions {
    pub fn build(self, input: SolidInput<'_>) -> SolidBranch {
        let SolidInput {
            band_limit,
            regions,
            interior,
            walls,
            top,
            bottom,
            surfaces,
            bridges,
            rims,
            sparse,
            sparse_contact,
            direction,
            connected,
            seam_walks,
        } = input;
        let rim = match &rims {
            Some(port) => port.select("Bridge rim", |r| &r.rim),
            None => regions.context("No rim", |_, _| vec![]),
        };
        let fitted = surfaces.is_some();
        if !self.narrow && !fitted {
            let paths = if rims.is_some() {
                rim.zip(direction)
                    .map_first(Raster(self.first), Raster(self.normal))
            } else {
                regions.context("No internal loops", |_, _| SolidPaths::default())
            };
            return SolidBranch {
                rims,
                rim,
                areas: None,
                narrow: None,
                band_boundary: None,
                band_interior: None,
                sub_top: None,
                bands: None,
                draft: None,
                seamed: paths.clone(),
                marked: paths.clone(),
                paths,
                detect_floating: false,
            };
        }
        let areas = if let Some(faces) = surfaces {
            // The object-grid outline authorizes the transfer from
            // sparse material. Only that transfer has a native rim.
            let support = match &rims {
                Some(rims) => rim
                    .zip(&rims.select("Rim detail", |r| &r.native_rim))
                    .derive("Fitted support rim", |(outline, native)| {
                        if outline.is_empty() {
                            Artifact::default()
                        } else {
                            native.clone()
                        }
                    }),
                None => rim.derive("No support rim", |_| Artifact::default()),
            };
            let covered = grouping::covered(faces, &support, bridges);
            top.zip(bottom).zip(&covered).map(Classified {
                detect_narrow: self.narrow,
            })
        } else {
            let adjacent = regions.window(-1..=1, Boundary::Empty).unwrap();
            top.zip(bottom).zip(&rim.zip(&adjacent)).map(Narrow)
        };
        let narrow = areas.select("Narrow area", |a| &a.narrow);
        let previous = sparse.window(-1..=-1, Boundary::Empty).unwrap();
        let contours = |line| concentric::Generate {
            fitted,
            line,
            nozzle_um: self.nozzle_um,
        };
        let internal = areas.select("Covered fill", |a| &a.internal);
        let band_boundary = band_limit
            .filter(|_| self.narrow && fitted)
            .map(|limit| limit.build(&narrow));
        let band_interior = band_boundary
            .as_ref()
            .map(|b| b.select("Band mask", |b| &b.projected));
        let bands = self.narrow.then(|| {
            let masks = narrow.zip(band_interior.as_ref().unwrap_or(interior));
            let material = if let Some(boundary) = &band_boundary {
                let detail = boundary
                    .select("Band limit detail", |b| &b.native)
                    .zip(&areas.select("Band contours", |a| &a.band_contours));
                masks
                    .zip(&detail)
                    .derive("Narrow material", |(masks, detail)| {
                        bands::Material::select(masks, Some(detail.clone()))
                    })
            } else {
                masks.derive("Narrow material", |masks| {
                    bands::Material::select(masks, None)
                })
            };
            material.map_first(
                bands::Build(contours(self.first)),
                bands::Build(contours(self.normal)),
            )
        });
        let band_paths = bands
            .clone()
            .unwrap_or_else(|| regions.context("No narrow infill", |_, _| BandPaths::default()));
        let strands = connected.window(-1..=-1, Boundary::Empty).unwrap();
        // A contact can be smaller than one object-grid cell. Only fitted
        // bands need it. Keep the rounded mask for strand and seam tests.
        let below = if let Some(port) = sparse_contact.filter(|_| fitted && self.narrow) {
            let contact = port.window(-1..=-1, Boundary::Empty).unwrap();
            previous
                .zip(&contact)
                .derive("Lower fill", |(below, fine)| {
                    below
                        .at(-1)
                        .map(|mask| (mask.clone(), fine.at(-1).and_then(|f| (**f).clone())))
                })
        } else {
            previous.derive("Lower fill", |below| {
                below.at(-1).map(|mask| (mask.clone(), None))
            })
        };
        let draft = band_paths
            .zip(&below.zip(&strands))
            .zip(&internal.zip(direction).zip(interior))
            .derive("Solid inputs", move |(context, raster)| {
                let (bands, support) = &**context;
                let (below, strands) = &**support;
                let has_bands = !bands.groups.is_empty();
                let lower = below.as_ref().filter(|_| has_bands);
                let ((area, direction), interior) = (&*raster.0, &raster.1);
                (has_bands || !area.is_empty()).then(|| concentric::Inputs {
                    bands: bands.raw.clone(),
                    groups: bands.groups.clone(),
                    interior: (!fitted && !area.is_empty()).then(|| interior.clone()),
                    lower: lower.map(|r| r.0.clone()),
                    contact: lower.and_then(|r| r.1.clone()),
                    strands: if fitted
                        && lower.is_some_and(|r| !r.0.is_empty())
                        && bands.raw.may_span_sparse()
                    {
                        strands.at(-1).cloned()
                    } else {
                        None
                    },
                    rows: (!area.is_empty()).then(|| (area.clone(), **direction)),
                })
            })
            .map_first(contours(self.first), contours(self.normal));
        let sub_top = (fitted && self.monotonic_sub_top)
            .then(|| sub_top::build(&internal, top, [self.first.pitch_um, self.normal.pitch_um]));
        let paths = continuity::build(
            &draft,
            sub_top.as_ref(),
            &areas.select("Fitted row contours", |a| &a.row_contours),
            interior,
            walls,
            [self.first, self.normal],
            self.allowance,
        );
        // Fill.cpp generates anchoring polylines before simplify_path.
        // Score loop openings on that walk. The long-span check above
        // still needs contact with the actual printed sparse chords.
        let raw = seam_walks.map(|walks| walks.window(-1..=-1, Boundary::Empty).unwrap());
        let seamed = floating::seams(
            &paths,
            &band_paths.select("Original loop junctions", |b| &b.openings),
            &previous,
            raw.as_ref().unwrap_or(&strands),
            self.nozzle_um,
            self.center_um,
        );
        let detect_floating = self.floating && self.narrow;
        let marked = if detect_floating {
            floating::mark(&seamed, &previous)
        } else {
            seamed.clone()
        };
        SolidBranch {
            rims,
            rim,
            areas: Some(areas),
            narrow: Some(narrow),
            band_boundary,
            band_interior,
            sub_top,
            bands,
            draft: Some(draft),
            paths,
            seamed,
            marked,
            detect_floating,
        }
    }
}
pub(crate) struct SolidInput<'a> {
    pub band_limit: Option<crate::classic::BandLimit<'a>>,
    pub regions: &'a LayerPort<Regions>,
    pub interior: &'a LayerPort<Regions>,
    pub walls: &'a LayerPort<crate::WallPaths>,
    pub top: &'a LayerPort<Regions>,
    pub bottom: &'a LayerPort<Regions>,
    pub surfaces: Option<&'a LayerPort<FillAreas>>,
    pub bridges: Option<&'a crate::bridge::Preparation>,
    pub rims: Option<LayerPort<BridgeRims>>,
    pub sparse: &'a LayerPort<Regions>,
    pub sparse_contact: Option<LayerPort<Option<Artifact<geometry::FineRegions>>>>,
    pub direction: &'a LayerPort<Direction>,
    pub connected: &'a LayerPort<crate::ConnectedInfill>,
    pub seam_walks: Option<&'a LayerPort<crate::ConnectedInfill>>,
}

#[derive(Hash)]
struct Raster(Line);
impl Stage for Raster {
    type Input = (Artifact<Regions>, Artifact<Direction>);
    type Output = SolidPaths;
    const NAME: &'static str = "Internal solid lines";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!("Narrow detection off · {}", self.0)
    }
    fn run(&self, (area, direction): &Self::Input) -> Result<SolidPaths> {
        SolidPaths::raster(area, **direction, self.0)
    }
    fn bytes(out: &SolidPaths) -> usize {
        out.bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_anchor_changes_only_the_rim_one_layer_below() {
        use pipeline::{Engine, LayerId, LayerSchedule, LayerStack, Port};
        use std::sync::atomic::AtomicBool;
        let rect = |lo, hi| vec![vec![[0, lo], [8000, lo], [8000, hi], [0, hi]]];
        let schedule = LayerSchedule::new(vec![200, 400, 600]).unwrap();
        let sparse = Artifact::new(rect(2750, 8000));
        let faces = Artifact::new(FillAreas {
            sparse: sparse.clone(),
            internal: Some(Artifact::default()),
            top: Artifact::default(),
            bottom: Artifact::default(),
        });
        let partition = Port::source(
            "Faces",
            Artifact::new(LayerStack::new(schedule.clone(), vec![faces; 3]).unwrap()),
        )
        .layers();
        let engine = Engine::new(1 << 20);
        for (lo, misses, supported) in [
            (3400, [1, 1, 1], false),
            (2950, [0, 1, 0], true),
            (3400, [0, 0, 0], false),
        ] {
            let layer = |i| {
                let mut area = BridgeAreas::default();
                area.sparse = sparse.clone();
                area.internal = Artifact::new(rect(3400, 7000));
                area.rim_spans = Artifact::new(vec![geometry::FineRegions::from_regions(&rect(
                    if i == 2 { lo } else { 3200 },
                    7000,
                ))]);
                Artifact::new(area)
            };
            let stack = LayerStack::new(schedule.clone(), (0..3).map(layer).collect()).unwrap();
            let areas = Port::source("Areas", Artifact::new(stack)).layers();
            let result = rims(
                &areas,
                &partition,
                None,
                377,
                PitchCorrection::new(crate::bead::BeadShape::Rounded, 200),
            );
            for (i, misses) in misses.into_iter().enumerate() {
                let run = engine
                    .evaluate(&result.at(LayerId(i)), &AtomicBool::new(false))
                    .unwrap();
                assert_eq!(run.stats(&result.node).computed, misses);
                let at = |p| run.value.rim.iter().any(|r| geometry::contains(r, p));
                assert_eq!(at([4000, 3000]), supported && i == 1);
                // The native edge at y=3126.97 rounds to 3127 on the
                // object grid. Boundary points are included.
                assert_eq!(at([4000, 3127]), supported && i == 1);
                assert!(!at([4000, 3128]));
                assert!(
                    geometry::intersection(&run.value.rim, &run.value.sparse)
                        .unwrap()
                        .is_empty()
                );
            }
        }
    }

    #[test]
    fn touching_spans_retain_their_shared_edge_near_a_lower_perimeter() {
        let square = |x| vec![vec![[x, 0], [x + 4000, 0], [x + 4000, 8000], [x, 8000]]];
        let sparse = Artifact::new(vec![vec![[0, 2500], [8000, 2500], [8000, 8000], [0, 8000]]]);
        let faces = Artifact::new(FillAreas {
            sparse: sparse.clone(),
            internal: Some(Artifact::default()),
            top: Artifact::default(),
            bottom: Artifact::default(),
        });
        let spans = [0, 4000].map(|x| geometry::FineRegions::from_regions(&square(x)));
        let result = Rim {
            pitch_um: 400,
            correction: PitchCorrection::default(),
        }
        .run(&RimInput {
            bank: Some((faces, Artifact::new(Vec::from(spans)))),
            sparse,
            sparse_contact: None,
        })
        .unwrap();
        assert!(
            result
                .rim
                .iter()
                .any(|r| geometry::contains(r, [3950, 2650]))
        );
        assert!(
            !result
                .rim
                .iter()
                .any(|r| geometry::contains(r, [3950, 3100]))
        );
    }

    #[test]
    fn narrow_contact_survives_rounding_but_cannot_extend_through_a_rim() {
        let square = vec![vec![[0, 0], [6000, 0], [6000, 6000], [0, 6000]]];
        let domain = geometry::FinePolygons::new(&square);
        // A sparse remnant 0.2 µm wide survives a bridge cut on the
        // physical layer below. It has no printable 1 µm raster.
        let sliver = domain
            .difference(&domain.grow(-0.2).unwrap())
            .unwrap()
            .grid();
        let sparse = Artifact::new(sliver.polygons().into_regions().unwrap());
        assert!(sparse.is_empty());
        let probe = vec![vec![[2500, 5700], [3500, 5700], [3500, 6000], [2500, 6000]]];
        let touches = |r: &BridgeRims| {
            geometry::BandContact::from_grid(r.sparse_contact.as_ref().unwrap())
                .touches(&probe)
                .unwrap()
        };
        let rim = Rim {
            pitch_um: 400,
            correction: PitchCorrection::default(),
        };
        let mut input = RimInput {
            sparse,
            sparse_contact: Some(Artifact::new(sliver)),
            bank: None,
        };
        let before = rim.run(&input).unwrap();
        assert!(touches(&before));
        let faces = Artifact::new(FillAreas {
            sparse: Artifact::new(square),
            internal: None,
            top: Artifact::default(),
            bottom: Artifact::default(),
        });
        let span = Artifact::new(vec![vec![
            [2000, 4000],
            [4000, 4000],
            [4000, 6000],
            [2000, 6000],
        ]]);
        input.bank = Some((
            faces,
            Artifact::new(vec![geometry::FineRegions::from_regions(&span)]),
        ));
        let after = rim.run(&input).unwrap();
        assert!(!touches(&after));
        assert_eq!(before.sparse.fingerprint(), after.sparse.fingerprint());
        assert_ne!(
            before.sparse_contact.unwrap().fingerprint(),
            after.sparse_contact.unwrap().fingerprint()
        );
    }

    #[test]
    fn rim_uses_the_exterior_of_all_faces_without_following_internal_splits() {
        // The sparse island and the solid share an edge. A bridge above
        // follows this edge up to the sloping outside of the part.
        let sparse = Artifact::new(vec![vec![[4000, 0], [8000, 0], [8000, 6000], [4000, 5800]]]);
        let faces = Artifact::new(FillAreas {
            sparse: sparse.clone(),
            top: Artifact::default(),
            bottom: Artifact::default(),
            internal: Some(Artifact::new(vec![vec![
                [0, 0],
                [4000, 0],
                [4000, 5800],
                [0, 5600],
            ]])),
        });
        let span = Artifact::new(vec![vec![
            [4000, 2000],
            [6000, 2000],
            [6000, 6100],
            [4000, 6100],
        ]]);
        let stage = Rim {
            pitch_um: 400,
            correction: PitchCorrection::default(),
        };
        let mut input = RimInput {
            sparse,
            sparse_contact: None,
            bank: None,
        };
        let plain = stage.run(&input).unwrap();
        assert_eq!(plain.sparse.fingerprint(), input.sparse.fingerprint());
        assert!(plain.rim.is_empty());
        input.bank = Some((
            faces,
            Artifact::new(vec![geometry::FineRegions::from_regions(&span)]),
        ));
        let out = stage.run(&input).unwrap();
        assert!(out.rim.iter().any(|r| geometry::contains(r, [4200, 5750])));
        assert!(
            out.sparse
                .iter()
                .any(|r| geometry::contains(r, [4200, 3500]))
        );
        assert!(
            geometry::intersection(&out.rim, &out.sparse)
                .unwrap()
                .is_empty()
        );
        let delta = geometry::area_mm2(&input.sparse)
            - geometry::area_mm2(&out.rim)
            - geometry::area_mm2(&out.sparse);
        assert!(delta.abs() < 0.001);
    }
}
