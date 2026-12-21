// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-20, of the single-line, non-monotonic rectilinear
//! sweep in Bambu Studio v02.09.02.62, based on PrusaSlicer and Slic3r.
//! https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Fill/FillRectilinear.cpp
//!
//! The Infill port supplies object-aligned, clipped scanlines. Here we
//! intersect those rows with two offsets and walk the contour graph.
//! Coordinates stay in the local micrometre kernel. Whole-chain routing,
//! machine policy and G-code are independent downstream stages.
mod sweep;
pub(crate) use sweep::{bridge_turns, solid_turns};

use crate::{InfillPaths, Point, Regions, Segment, WallPaths, stages::Rectilinear};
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
    pub overlap_um: i64,
    pub deviation_um: u32,
}

type Bounds = Artifact<(Artifact<Regions>, Artifact<WallPaths>)>;

impl ConnectInfill {
    pub fn build(
        clips: &LayerPort<InfillPaths>,
        area: &LayerPort<Regions>,
        walls: &LayerPort<WallPaths>,
        first: Self,
        rest: Self,
    ) -> LayerPort<ConnectedInfill> {
        if rest.settings == InfillConnections::Separate {
            return clips.map(SeparateStrokes);
        }
        // A single stroke still needs both offsets. Only empty layers
        // can ignore the boundary and simplified walls altogether.
        clips
            .zip(&area.zip(walls))
            .derive("Turn candidates", |(paths, bounds)| {
                (
                    paths.clone(),
                    (!paths.segments.is_empty()).then(|| bounds.clone()),
                )
            })
            .map_first(first, rest)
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

impl ConnectInfill {
    fn limit(&self) -> Option<f64> {
        match self.settings {
            InfillConnections::Studio if self.grid.density.percent() > 80 => {
                Some(3. * self.grid.line.pitch_um as f64)
            }
            cap => cap.limit_um().map(f64::from),
        }
    }

    fn offsets(&self) -> (i64, i64) {
        // The sparse mask already includes wall overlap. The two distances
        // are successive offsets from that boundary, not absolute insets.
        let pitch = self.grid.line.pitch_um;
        ((pitch + 10) / 20, (9 * pitch + 10) / 20)
    }
}

impl Stage for ConnectInfill {
    type Input = (Artifact<InfillPaths>, Option<Bounds>);
    type Output = ConnectedInfill;
    const NAME: &'static str = "Connect infill";
    const VERSION: u32 = 2;

    fn settings(&self) -> String {
        let cap = self
            .limit()
            .map_or_else(|| "uncapped".into(), |v| format!("≤ {:.3} mm", v / 1000.));
        let (outer, inner) = self.offsets();
        format!(
            "Contour turns {cap} · free ends {} µm · turns {} µm",
            outer,
            outer + inner
        )
    }

    fn run(&self, (lines, bounds): &Self::Input) -> Result<Self::Output> {
        let Some(bounds) = bounds else {
            return SeparateStrokes.run(lines);
        };
        sweep::connect(self, lines, &bounds.0, &bounds.1)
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

    fn stage(density: u8) -> ConnectInfill {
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
