// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PrintObject::bridge_over_infill,
//! Fill.cpp::group_fills and FillFloatingConcentric.cpp (Bambu Lab,
//! Prusa Research and contributors). Distinguish the region, its centre
//! lines, and the portions of those lines that need bridge speed.
mod bands;
mod concentric;
mod continuity;
mod floating;
use crate::{
    BridgeAreas, Direction, Point, Regions, Ring, bead::Line, geometry, stages::Normalize,
};
pub use continuity::SolidDraft;
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage, Window};

#[derive(Hash)]
pub struct BridgeRims {
    pub rim: Artifact<Regions>,
    pub sparse: Artifact<Regions>,
}

#[derive(Hash)]
pub(crate) struct Rim(pub i64);
type RimInput = (Artifact<Regions>, Artifact<Regions>);
impl Stage for Rim {
    type Input = (Artifact<RimInput>, Artifact<Window<Regions>>);
    type Output = BridgeRims;
    const NAME: &'static str = "Bridge rims";
    fn settings(&self) -> String {
        format!(
            "Next internal span · {:.3} mm near walls",
            self.0 as f64 / 1000.
        )
    }
    fn run(&self, (layer, above): &Self::Input) -> Result<BridgeRims> {
        let (sparse, interior) = &**layer;
        let mut out = BridgeRims {
            rim: Artifact::default(),
            sparse: sparse.clone(),
        };
        let Some(span) = above.at(1).filter(|s| !s.is_empty() && !sparse.is_empty()) else {
            return Ok(out);
        };
        let border =
            |area: &Regions| geometry::difference(area, &geometry::Insets::new(area).at(self.0)?);
        let edge = geometry::intersection(&border(span)?, &border(interior)?)?;
        let rim = geometry::intersection(&edge, sparse)?;
        if !rim.is_empty() {
            out.sparse = Artifact::new(geometry::difference(sparse, &rim)?);
            out.rim = Artifact::new(rim);
        }
        Ok(out)
    }
    fn bytes(out: &BridgeRims) -> usize {
        Normalize::bytes(&out.rim) + Normalize::bytes(&out.sparse)
    }
}

pub(crate) fn rims(
    areas: &LayerPort<BridgeAreas>,
    interior: &LayerPort<Regions>,
    pitch: i64,
) -> LayerPort<BridgeRims> {
    // Look ahead at geometry only. Depending on bridge *paths* here
    // would introduce a cycle through their sparse landing search.
    let above = areas
        .select("Bridge footprint", |a| &a.internal)
        .window(1..=1, Boundary::Empty)
        .unwrap();
    areas
        .select("Residual sparse area", |a| &a.sparse)
        .zip(interior)
        .zip(&above)
        .map(Rim(pitch))
}

#[derive(Hash)]
pub struct SolidAreas {
    pub top: Artifact<Regions>,
    pub bottom: Artifact<Regions>,
    pub narrow: Artifact<Regions>,
    /// Covered rows on the original solid grid, separate from exposed skin.
    pub internal: Artifact<Regions>,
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
        let mut narrow = vec![];
        for part in geometry::components(&geometry::normalize(&candidate)?) {
            if geometry::Insets::new(&part)
                .at(NARROW_RADIUS_UM)?
                .is_empty()
            {
                narrow.extend(part);
            }
        }
        let narrow = geometry::normalize(&narrow)?;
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
    pub width_um: i64,
    /// Opaque layer-local ID for the strip, transverse fill or raster
    /// that produced these strokes. Ordering cannot cross a pass boundary.
    pub pass: usize,
    /// An internal component overlapping lower sparse fill has its own rate.
    pub vertical: bool,
    /// The source contour was closed before leaving the nozzle-sized seam gap.
    pub from_loop: bool,
    /// Edge indices for bridge speed. A speed change never breaks a chain.
    pub floating: Vec<bool>,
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
                    points: s.to_vec(),
                    width_um: line.width_um,
                    pass: 0,
                    vertical: false,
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
                .map(|p| p.points.capacity() * size_of::<Point>() + p.floating.capacity())
                .sum::<usize>()
    }
}

pub struct SolidBranch {
    pub rims: Option<LayerPort<BridgeRims>>,
    pub rim: LayerPort<Regions>,
    pub areas: Option<LayerPort<SolidAreas>>,
    pub narrow: Option<LayerPort<Regions>>,
    /// Generated strokes and the material assigned to each eligible pass.
    pub draft: Option<LayerPort<SolidDraft>>,
    /// Continuous, reversible chains, before seams or floating speed splits.
    pub paths: LayerPort<SolidPaths>,
    pub seamed: LayerPort<SolidPaths>,
    pub marked: LayerPort<SolidPaths>,
    pub detect_floating: bool,
}

pub(crate) struct SolidOptions {
    pub narrow: bool,
    pub floating: bool,
    pub nozzle_um: u32,
    pub first: Line,
    pub normal: Line,
}
impl SolidOptions {
    pub fn build(self, input: SolidInput<'_>) -> SolidBranch {
        let SolidInput {
            regions,
            interior,
            walls,
            top,
            bottom,
            rims,
            sparse,
            direction,
            connected,
        } = input;
        let rim = match &rims {
            Some(port) => port.select("Bridge rim", |r| &r.rim),
            None => regions.context("No rim", |_, _| vec![]),
        };
        if !self.narrow {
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
                draft: None,
                seamed: paths.clone(),
                marked: paths.clone(),
                paths,
                detect_floating: false,
            };
        }
        let adjacent = regions.window(-1..=1, Boundary::Empty).unwrap();
        let areas = top.zip(bottom).zip(&rim.zip(&adjacent)).map(Narrow);
        let narrow = areas.select("Narrow area", |a| &a.narrow);
        let previous = sparse.window(-1..=-1, Boundary::Empty).unwrap();
        let contours = |line| concentric::Generate {
            line,
            nozzle_um: self.nozzle_um,
        };
        let internal = areas.select("Covered fill", |a| &a.internal);
        let draft = narrow
            .zip(interior)
            .zip(&previous)
            .zip(&internal.zip(direction))
            .derive("Solid inputs", |(bands, raster)| {
                let ((narrow, interior), below) = (&*bands.0, &bands.1);
                let (area, direction) = &**raster;
                (!narrow.is_empty() || !area.is_empty()).then(|| concentric::Inputs {
                    narrow: narrow.clone(),
                    interior: interior.clone(),
                    lower: if narrow.is_empty() {
                        None
                    } else {
                        below.at(-1).cloned()
                    },
                    rows: (!area.is_empty()).then(|| (area.clone(), **direction)),
                })
            })
            .map_first(contours(self.first), contours(self.normal));
        let paths = continuity::build(&draft, interior, walls, self.first, self.normal);
        let seamed = floating::seams(&paths, &previous, connected, self.nozzle_um);
        let marked = if self.floating {
            floating::mark(&seamed, &previous)
        } else {
            seamed.clone()
        };
        SolidBranch {
            rims,
            rim,
            areas: Some(areas),
            narrow: Some(narrow),
            draft: Some(draft),
            paths,
            seamed,
            marked,
            detect_floating: self.floating,
        }
    }
}
pub(crate) struct SolidInput<'a> {
    pub regions: &'a LayerPort<Regions>,
    pub interior: &'a LayerPort<Regions>,
    pub walls: &'a LayerPort<crate::WallPaths>,
    pub top: &'a LayerPort<Regions>,
    pub bottom: &'a LayerPort<Regions>,
    pub rims: Option<LayerPort<BridgeRims>>,
    pub sparse: &'a LayerPort<Regions>,
    pub direction: &'a LayerPort<Direction>,
    pub connected: &'a LayerPort<crate::ConnectedInfill>,
}

#[derive(Hash)]
struct Raster(Line);
impl Stage for Raster {
    type Input = (Artifact<Regions>, Artifact<Direction>);
    type Output = SolidPaths;
    const NAME: &'static str = "Solid rim lines";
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
