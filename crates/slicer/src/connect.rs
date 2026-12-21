// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-20, of the single-line, non-monotonic rectilinear
//! sweep in Bambu Studio v02.09.02.62, based on PrusaSlicer and Slic3r.
//! https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp
//!
//! The Infill port supplies object-aligned, clipped scanlines. Here we
//! intersect those rows with two offsets and walk the contour graph.
//! Insets and crossings stay on the working grid until the walk.
//! Extrusion chains use object-local micrometres. Whole-chain routing,
//! machine policy and G-code are independent downstream stages.
mod fit;
mod sweep;
pub(crate) use sweep::{BridgeGrid, GuideGrid, bridge_turns, fitted_turns, solid_turns};

use crate::{
    InfillPaths, Point, Regions, Segment, WallPaths,
    geometry::{FinePolygons, FineRegions},
    stages::Rectilinear,
};
use pipeline::{Artifact, LayerPort, Result, Stage};

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub enum InfillConnections {
    /// Studio's sparse policy. See Fill.cpp, make_fills.
    #[default]
    Studio,
    /// Preserve the original clipped strokes without constructing a graph.
    Separate,
    /// Local override of the contour length limit, in micrometres.
    Limited(u32),
}

impl InfillConnections {
    pub fn limit_um(self) -> Option<u32> {
        match self {
            Self::Studio => None,
            Self::Separate => Some(0),
            Self::Limited(um) => Some(um),
        }
    }
}

#[derive(Hash, Debug, PartialEq, Eq)]
pub struct ConnectedInfill {
    pub width_um: i64,
    /// Open polylines. Each consecutive pair is an extrusion, including turns.
    pub chains: Vec<Vec<Point>>,
    /// Count links explicitly. Grazing clips without inner crossings are skipped.
    pub turns: usize,
}

impl ConnectedInfill {
    pub fn segments(&self) -> impl Iterator<Item = Segment> + '_ {
        self.chains.iter().flat_map(|p| p.array_windows().copied())
    }

    pub(crate) fn ends(&self, index: usize) -> Segment {
        let path = &self.chains[index];
        [path[0], path[path.len() - 1]]
    }
}

#[derive(Hash)]
pub(crate) struct ConnectInfill {
    pub settings: InfillConnections,
    pub grid: Rectilinear,
    pub correction: Option<crate::classic::PitchCorrection>,
    pub overlap_um: i64,
    pub deviation_um: u32,
}

/// Reused by the contour walk and the next layer's bridge angle vote.
/// The two insets depend on pitch and fill area, independent of direction,
/// link length, wall simplification and the order of the finished paths.
#[derive(Hash)]
pub struct SparseContours {
    /// Both contours use the original 10 nm boundary when it projects
    /// exactly to this layer's sparse mask.
    pub classic_boundary: bool,
    outer: FineRegions,
    pub(crate) inner: Artifact<FineRegions>,
}

impl SparseContours {
    /// Counts for the Slices inspector, before projection to paths.
    pub fn rings(&self) -> (usize, usize) {
        (
            self.outer.working_rings().len(),
            self.inner.working_rings().len(),
        )
    }
    pub fn turns_fingerprint(&self) -> pipeline::Fingerprint {
        self.inner.fingerprint()
    }

    /// Project only the selected layer for inspection. Keep the two
    /// boundaries distinct even when an island has no viable return.
    pub fn free_end_edges(&self) -> impl Iterator<Item = Segment> + '_ {
        Self::project(&self.outer)
    }

    pub fn turn_edges(&self) -> impl Iterator<Item = Segment> + '_ {
        Self::project(&self.inner)
    }

    fn project(boundary: &FineRegions) -> impl Iterator<Item = Segment> + '_ {
        boundary
            .working_rings()
            .iter()
            .flat_map(|r| crate::geometry::edges(r))
            .map(|s| s.map(|p| p.map(|x| Inset::um(x).round() as i64)))
            .filter(|[a, b]| a != b)
    }
}

#[derive(Hash)]
struct Inset {
    outer: i64,
    core: i64,
}

impl Inset {
    fn um(distance: i64) -> f64 {
        distance as f64 / FinePolygons::UNITS_PER_UM as f64
    }
}

#[derive(Hash)]
enum Boundary {
    Object(Artifact<Regions>),
    Classic(Artifact<FineRegions>),
}

impl Stage for Inset {
    type Input = Boundary;
    type Output = SparseContours;
    const NAME: &'static str = "Sparse contours";
    fn settings(&self) -> String {
        format!(
            "Free ends {:.2} µm · turns {:.2} µm · 10 nm grid",
            Self::um(self.outer),
            Self::um(self.core)
        )
    }
    fn run(&self, boundary: &Boundary) -> Result<SparseContours> {
        let area = match boundary {
            Boundary::Object(area) => FinePolygons::new(area),
            Boundary::Classic(area) => area.polygons(),
        };
        let outer = area.grow(-Self::um(self.outer))?;
        let inner = outer.grow(-Self::um(self.core - self.outer))?;
        Ok(SparseContours {
            classic_boundary: matches!(boundary, Boundary::Classic(_)),
            outer: outer.grid(),
            inner: Artifact::new(inner.grid()),
        })
    }
    fn bytes(out: &SparseContours) -> usize {
        size_of::<SparseContours>() + out.outer.bytes() + out.inner.bytes()
    }
}

/// A walk selected on the two offsets before simplification, as used
/// for bridge direction and shell start scoring. The fallback endpoints
/// are part of the artifact. Two equal paths can have different anchors.
#[derive(Hash)]
pub struct SparseWalk {
    pub paths: Artifact<ConnectedInfill>,
    returns: Vec<Return>,
}

#[derive(Hash, Clone, Copy)]
struct Return {
    chain: usize,
    first: usize,
    last: usize,
    anchors: Segment,
}

impl SparseWalk {
    /// Ordered pairs of free ends restored if a whole turn is vetoed.
    pub fn anchors(&self) -> impl Iterator<Item = (usize, Segment)> + '_ {
        self.returns.iter().map(|r| (r.chain, r.anchors))
    }
}

/// No printed walls or guard settings enter this cache key.
#[derive(Hash)]
struct Walk {
    max_step: i64,
    limit_um: Option<u32>,
    inset: i64,
    line: crate::bead::Line,
}

impl Stage for Walk {
    type Input = (Artifact<InfillPaths>, Option<Artifact<SparseContours>>);
    type Output = SparseWalk;
    const NAME: &'static str = "Sparse walk";
    fn settings(&self) -> String {
        let cap = self.limit_um.map_or_else(
            || "uncapped".into(),
            |v| format!("≤ {:.3} mm", v as f64 / 1000.),
        );
        format!("Contour turns {cap} · before clearance")
    }
    fn run(&self, (lines, bounds): &Self::Input) -> Result<Self::Output> {
        let mut returns = Vec::new();
        let paths = match bounds {
            Some(contours) => sweep::walk_sparse(self, lines, contours, None, Some(&mut returns))?,
            None => SeparateStrokes.run(lines)?,
        };
        Ok(SparseWalk {
            paths: Artifact::new(paths),
            returns,
        })
    }
    fn bytes(out: &SparseWalk) -> usize {
        size_of::<SparseWalk>()
            + ConnectInfill::bytes(&out.paths)
            + out.returns.capacity() * size_of::<Return>()
    }
}

type Bounds = Artifact<(Artifact<SparseContours>, Artifact<WallPaths>)>;

pub(crate) struct SparseLines {
    pub clips: LayerPort<InfillPaths>,
    pub connected: LayerPort<ConnectedInfill>,
    pub walk: Option<LayerPort<SparseWalk>>,
    pub contours: Option<LayerPort<SparseContours>>,
}

impl ConnectInfill {
    pub fn build(
        clips: &LayerPort<InfillPaths>,
        area: &LayerPort<Regions>,
        walls: Option<&LayerPort<WallPaths>>,
        classic: Option<&LayerPort<FineRegions>>,
        interior: &LayerPort<Regions>,
        first: Self,
        rest: Self,
    ) -> SparseLines {
        if rest.settings == InfillConnections::Separate {
            return SparseLines {
                clips: clips.clone(),
                connected: clips.map(SeparateStrokes),
                walk: None,
                contours: None,
            };
        }
        // A single stroke still needs both offsets. Only empty layers
        // can ignore the boundary and simplified walls altogether.
        let demanded = area.zip(clips).derive("Contour demand", |(area, clips)| {
            if clips.segments.is_empty() {
                Artifact::default()
            } else {
                area.clone()
            }
        });
        // Keep the original overlap outline only if no subsequent shell,
        // skin, gap or bridge has changed its micrometre projection. A
        // clipped mask has its own edges and must never regain a cut.
        let boundary = if let Some(classic) = classic {
            demanded
                .select("Sparse boundary", |r| r)
                .zip(&interior.zip(classic))
                .derive("Sparse outline", |(mask, source)| {
                    if !mask.is_empty() && mask.fingerprint() == source.0.fingerprint() {
                        Boundary::Classic(source.1.clone())
                    } else {
                        Boundary::Object(mask.clone())
                    }
                })
        } else {
            demanded.derive("Sparse outline", |mask| Boundary::Object(mask.clone()))
        };
        let contours = boundary.map_first(first.inset(), rest.inset());
        let Some(walls) = walls else {
            let walk = clips
                .zip(&contours)
                .derive("Walk candidates", |(paths, contours)| {
                    (
                        paths.clone(),
                        (!paths.segments.is_empty()).then(|| contours.clone()),
                    )
                })
                .map_first(first.walk(), rest.walk());
            return SparseLines {
                clips: clips.clone(),
                connected: walk.select("Contour paths", |w| &w.paths),
                walk: Some(walk),
                contours: Some(contours),
            };
        };
        let connected = clips
            .zip(&contours.zip(walls))
            .derive("Turn candidates", |(paths, bounds)| {
                (
                    paths.clone(),
                    (!paths.segments.is_empty()).then(|| bounds.clone()),
                )
            })
            .map_first(first, rest);
        SparseLines {
            clips: clips.clone(),
            connected,
            walk: None,
            contours: Some(contours),
        }
    }
}

// With turns disabled, even lazy requests for just the chains need only
// the clips. In particular there is no edge to wall simplification.
#[derive(Hash)]
struct SeparateStrokes;

impl Stage for SeparateStrokes {
    type Input = InfillPaths;
    type Output = ConnectedInfill;
    const NAME: &'static str = ConnectInfill::NAME;

    fn settings(&self) -> String {
        "Separate sparse strokes".into()
    }

    fn run(&self, lines: &InfillPaths) -> Result<Self::Output> {
        Ok(ConnectedInfill {
            width_um: lines.width_um,
            chains: lines.segments.iter().map(|s| s.to_vec()).collect(),
            turns: 0,
        })
    }

    fn bytes(out: &ConnectedInfill) -> usize {
        ConnectInfill::bytes(out)
    }
}

fn clears_walls(walls: &WallPaths, edge: Segment, line: crate::bead::Line, allowance: i64) -> bool {
    walls.loops.iter().all(|w| {
        let combined = (w.width_um + line.width_um + 1) / 2;
        let spacing = combined - (line.width_um - line.pitch_um);
        // Allow the configured simplification deviation and the
        // independent rounding of the wall and the two insets.
        let gap = (spacing - allowance - 2).max((w.width_um.max(line.width_um) + 1) / 2);
        crate::geometry::edges(&w.points).all(|wall| !crate::geometry::closer_than(edge, wall, gap))
    })
}

impl ConnectInfill {
    pub(crate) fn limit(&self) -> Option<f64> {
        match self.settings {
            InfillConnections::Studio if self.grid.density.percent() > 80 => {
                Some(3. * self.grid.line.pitch_um as f64)
            }
            cap => cap.limit_um().map(f64::from),
        }
    }

    fn walk(&self) -> Walk {
        let step = if self.grid.density.percent() == 100 {
            (self.grid.step_nm * 6 + 2) / 5
        } else {
            self.grid.step_nm
        };
        Walk {
            max_step: (step + 999) / 1000,
            limit_um: self.limit().map(|v| v as u32),
            inset: self.inset().core,
            line: self.grid.line,
        }
    }

    fn inset(&self) -> Inset {
        // FillRectilinear.cpp, ExPolygonWithOffset. Convert both absolute
        // distances to scaled coordinates before subtracting them. Wall
        // overlap has already been included in the input boundary.
        let pitch = self.grid.line.pitch_um;
        if let Some(correction) = self.correction {
            let scaled = correction.scaled(pitch);
            Inset {
                outer: scaled / 20,
                core: scaled / 2,
            }
        } else {
            // The object-grid overlap stage uses integer pitch offsets.
            let outer = (pitch + 10) / 20;
            let turn = (9 * pitch + 10) / 20;
            Inset {
                outer: outer * FinePolygons::UNITS_PER_UM,
                core: (outer + turn) * FinePolygons::UNITS_PER_UM,
            }
        }
    }
}

impl Stage for ConnectInfill {
    type Input = (Artifact<InfillPaths>, Option<Bounds>);
    type Output = ConnectedInfill;
    const NAME: &'static str = "Connect infill";
    const VERSION: u32 = 5;

    fn settings(&self) -> String {
        let cap = self
            .limit()
            .map_or_else(|| "uncapped".into(), |v| format!("≤ {:.3} mm", v / 1000.));
        format!("Contour turns {cap} · {}", self.inset().settings())
    }

    fn run(&self, (lines, bounds): &Self::Input) -> Result<Self::Output> {
        let Some(bounds) = bounds else {
            return SeparateStrokes.run(lines);
        };
        sweep::walk_sparse(
            &self.walk(),
            lines,
            &bounds.0,
            Some((&bounds.1, self.overlap_um + i64::from(self.deviation_um))),
            None,
        )
    }

    fn bytes(out: &ConnectedInfill) -> usize {
        size_of::<ConnectedInfill>()
            + out.chains.capacity() * size_of::<Vec<Point>>()
            + out
                .chains
                .iter()
                .map(|p| p.capacity() * size_of::<Point>())
                .sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Density, Ring, Wall, bead::Line};

    pub(super) fn stage(density: u8) -> ConnectInfill {
        ConnectInfill {
            settings: InfillConnections::Studio,
            grid: Rectilinear::new(
                Density::new(density).unwrap(),
                Line {
                    width_um: 400,
                    pitch_um: 400,
                },
                400.,
            ),
            correction: Default::default(),
            overlap_um: 0,
            deviation_um: 0,
        }
    }

    fn rect(lo: Point, hi: Point) -> Ring {
        vec![lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]]
    }

    fn rows(area: Regions, walls: Vec<Wall>) -> ConnectedInfill {
        let clips = InfillPaths {
            runs: Vec::new(),
            width_um: 400,
            segments: vec![[[0, 1000], [6000, 1000]], [[0, 3000], [6000, 3000]]],
        };
        sweep::connect(&stage(20), &clips, &area, &WallPaths { loops: walls }).unwrap()
    }

    #[test]
    fn fitted_rows_test_the_half_micron_before_projecting_the_turn() {
        let line = Line {
            width_um: 420,
            pitch_um: 377,
        };
        let area = vec![rect([0, 0], [1000, 4000])];
        let walks = |x| {
            let clips = InfillPaths {
                runs: vec![],
                width_um: line.width_um,
                segments: vec![[[434, 0], [434, 4000]], [[x, 0], [x, 4000]]],
            };
            fitted_turns(
                &clips,
                &area,
                &WallPaths { loops: vec![] },
                line,
                line,
                crate::solid::TurnClearance::default(),
                false,
            )
            .unwrap()
        };
        // The contour at x = 811.5 µm lies between the two possible rows.
        let inside = walks(811);
        assert_eq!(inside.turns, 1);
        assert!(inside.segments().any(|[a, b]| a[0] == 811 && b[0] == 811));
        let outside = walks(812);
        assert_eq!(outside.turns, 0);
        assert!(outside.segments().all(|[a, b]| a[0] == 434 && b[0] == 434));
    }

    #[test]
    fn studio_limit_is_only_active_above_eighty_percent() {
        assert_eq!(stage(80).limit(), None);
        assert_eq!(stage(81).limit(), Some(1200.));
        assert_eq!(stage(100).limit(), Some(1200.));
    }

    #[test]
    fn disjoint_islands_and_necks_lost_on_inset_never_join() {
        for area in [
            vec![rect([0, 0], [6000, 1900]), rect([0, 2100], [6000, 4000])],
            vec![vec![
                [0, 0],
                [6000, 0],
                [6000, 1500],
                [3150, 1500],
                [3150, 2500],
                [6000, 2500],
                [6000, 4000],
                [0, 4000],
                [0, 2500],
                [2850, 2500],
                [2850, 1500],
                [0, 1500],
            ]],
        ] {
            let paths = rows(area, vec![]);
            assert_eq!(paths.turns, 0);
            assert_eq!(paths.chains.len(), 2);
        }
    }

    #[test]
    fn keeps_an_acute_sparse_return_between_the_two_miter_limits() {
        // The narrow end of this pocket has a miter ratio of sqrt(5).
        // A limit of two would bevel it into a pair of different guides.
        let area = vec![vec![
            [0, 2000],
            [4000, 0],
            [6000, 0],
            [6000, 4000],
            [4000, 4000],
        ]];
        let clips = InfillPaths {
            runs: Vec::new(),
            width_um: 400,
            segments: vec![[[2000, 1000], [6000, 1000]], [[2000, 3000], [6000, 3000]]],
        };
        let paths =
            sweep::connect(&stage(20), &clips, &area, &WallPaths { loops: vec![] }).unwrap();
        assert_eq!(paths.turns, 1);
        assert!(paths.chains[0].contains(&[447, 2000]));
    }

    #[test]
    fn follows_the_recess_even_on_a_steep_return() {
        let area = vec![vec![
            [0, 0],
            [6000, 0],
            [6000, 4000],
            [0, 4000],
            [0, 2300],
            [800, 2000],
            [0, 1700],
        ]];
        let paths = rows(area.clone(), vec![]);
        assert_eq!(paths.turns, 1);
        assert!(paths.chains[0].iter().any(|&[x, _]| x > 800 && x < 2000));
        for segment in paths.segments() {
            assert!(crate::geometry::covers(&area, segment).unwrap());
        }
    }

    #[test]
    fn check_the_middle_of_the_turn_against_actual_simplified_walls() {
        let area = vec![rect([0, 0], [6000, 4000])];
        let open = rows(area.clone(), vec![]);
        assert_eq!(
            open.chains,
            [vec![[5980, 1000], [200, 1000], [200, 3000], [5980, 3000]]]
        );
        let wall = Wall {
            depth: 1,
            width_um: 400,
            points: rect([-300, 1800], [-100, 2200]),
        };
        let blocked = rows(area, vec![wall]);
        assert_eq!(blocked.turns, 0);
        assert_eq!(blocked.chains.len(), 2);
    }

    #[test]
    fn grazing_rows_are_consumed_without_a_deposit() {
        let clips = InfillPaths {
            runs: Vec::new(),
            width_um: 400,
            segments: vec![[[0, 100], [6000, 100]], [[0, 2100], [6000, 2100]]],
        };
        let area = vec![rect([0, 0], [6000, 4000])];
        let paths =
            sweep::connect(&stage(20), &clips, &area, &WallPaths { loops: vec![] }).unwrap();
        assert_eq!(paths.turns, 0);
        assert_eq!(paths.chains, [vec![[5980, 2100], [20, 2100]]]);
    }
}
