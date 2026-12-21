// SPDX-License-Identifier: AGPL-3.0-only
//! Fill.cpp, generate_sparse_infill_polylines_for_anchoring, and
//! FillRectilinear.cpp, slice_region_by_vertical_lines. See parent for
//! Studio attribution. Keep the voting copy on the working grid through
//! the contour walk. A shift transverse to a row also moves crossings
//! along a sloping contour, sometimes across the clip boundary.
use super::super::{ConnectInfill, ConnectedInfill, SparseContours};
use super::{Rows, Sweep, Turns, offset_graph};
use crate::{Ring, WallPaths, bead::Line, geometry::FinePolygons, stages::Direction};

const SCALE: i64 = FinePolygons::UNITS_PER_UM;
const NM_PER_UNIT: i64 = 1000 / SCALE;

#[derive(Clone, Copy, Hash)]
struct GuidePattern {
    step: i64,
    inset: i64,
    limit: Option<i64>,
    line: Line,
}

#[derive(Clone, Copy, Hash)]
pub(crate) struct GuideGrid {
    pattern: GuidePattern,
    vertical: bool,
    origin: i64,
}

impl ConnectInfill {
    fn guide_pattern(&self) -> GuidePattern {
        GuidePattern {
            step: self.grid.step_nm / NM_PER_UNIT,
            inset: self.inset().core,
            limit: self.limit().map(|um| (um * SCALE as f64) as i64),
            line: self.grid.line,
        }
    }
}

impl GuidePattern {
    fn at(self, (axis, center_nm): (Direction, i64)) -> GuideGrid {
        let vertical = axis == Direction::Vertical;
        let center = center_nm / NM_PER_UNIT;
        GuideGrid {
            pattern: self,
            vertical,
            origin: if vertical { -center } else { center },
        }
    }
}

impl GuideGrid {
    pub(crate) fn build(
        grid: &pipeline::LayerPort<(Direction, i64)>,
        first: ConnectInfill,
        normal: ConnectInfill,
    ) -> pipeline::LayerPort<Self> {
        let patterns = [first.guide_pattern(), normal.guide_pattern()];
        let pattern = grid.context("Guide pitch", move |_, layer| {
            patterns[usize::from(layer.0 != 0)]
        });
        grid.zip(&pattern)
            .derive("Provisional sparse lattice", |(origin, pattern)| {
                pattern.at(**origin)
            })
    }

    pub(crate) fn pitch_nm(self) -> i64 {
        self.pattern.step * NM_PER_UNIT
    }

    /// Voting detail only. Keep the original paths for bridge construction,
    /// landing checks and all subsequent extrusion planning.
    pub(crate) fn chains(
        self,
        contours: &SparseContours,
        original: &ConnectedInfill,
    ) -> Option<Vec<Ring>> {
        let outer = contours.outer.working_rings();
        let inner = contours.inner.working_rings();
        let p = self.pattern;
        let sweep = Sweep {
            vertical: self.vertical,
        };
        let (lo, hi) = outer
            .iter()
            .flatten()
            .map(|&v| sweep.local(v)[0])
            .fold((i64::MAX, i64::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)));
        if lo > hi || p.step <= 0 {
            return None;
        }
        let start = lo + (self.origin - lo).rem_euclid(p.step);
        // Same budget as geometry::lines. Keep empty rows between islands
        // so their neighbours cannot acquire a spurious turn.
        if start > hi || (hi - start) / p.step >= 100_000 {
            return None;
        }
        let rows = (start..=hi)
            .step_by(p.step as usize)
            .map(|x| super::Row {
                x,
                hits: Vec::new(),
            })
            .collect();
        let (mut graph, _) = offset_graph(
            Rows::Lattice(sweep, rows),
            outer.to_vec(),
            inner.to_vec(),
            p.inset,
            1,
        )
        .ok()?;
        let turns = Turns {
            landing: None,
            line: p.line,
            max_step: p.step,
            limit: p.limit.map(|q| q as f64),
            allowance: 0,
            fit_um: 0,
            same_row: true,
            monotonic: false,
        };
        graph
            .link(&turns, sweep, &WallPaths { loops: vec![] })
            .ok()?;
        let paths = graph.walk(sweep, p.line.width_um, None, None);
        // A grazing line can appear or disappear at working resolution.
        // Fall back to the original guides if the walk counts differ.
        (paths.turns == original.turns && paths.chains.len() == original.chains.len())
            .then_some(paths.chains)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Point, Regions};
    use pipeline::Artifact;

    #[test]
    fn both_outer_anchors_and_inner_returns_intersect_the_signed_lattice() {
        let pattern = GuidePattern {
            step: 271_386,
            inset: 20_353,
            limit: None,
            line: Line {
                width_um: 450,
                pitch_um: 407,
            },
        };
        // Closed contours in µm. In the first row the free end crosses
        // a 10:1 slope; the return passes through a contour corner.
        let outer = [
            [-200, 5000],
            [4000, 5000],
            [4000, 5400],
            [5000, 5500],
            [10000, 5700],
            [10000, 8550],
            [-200, 8550],
        ];
        let inner = [
            [0, 5200],
            [3800, 5200],
            [3800, 5610],
            [9800, 5900],
            [9800, 8350],
            [0, 8350],
            [-100, 7000],
        ];
        for (axis, center) in [
            (Direction::Horizontal, 0),
            (Direction::Horizontal, -12000),
            (Direction::Vertical, -17000),
        ] {
            let frame = |[x, y]: Point, unit| {
                let y = y + center * unit;
                if axis == Direction::Horizontal {
                    [x, y]
                } else {
                    [-y, x]
                }
            };
            let rings =
                |ring: &[Point]| -> Regions { vec![ring.iter().map(|&v| frame(v, 1)).collect()] };
            let contours = SparseContours {
                classic_boundary: false,
                outer: FinePolygons::new(&rings(&outer)).grid(),
                inner: Artifact::new(FinePolygons::new(&rings(&inner)).grid()),
            };
            let grid = pattern.at((
                axis,
                if axis == Direction::Horizontal {
                    center
                } else {
                    -center
                } * 1000,
            ));
            let original = ConnectedInfill {
                width_um: 450,
                turns: 1,
                chains: rings(&[
                    [4280, 5428],
                    [-13, 5428],
                    [-100, 7000],
                    [-15, 8142],
                    [10000, 8142],
                ]),
            };
            let expected = [
                [427720, 542772],
                [-1265, 542772],
                [-10000, 700000],
                [-1544, 814158],
                [1000000, 814158],
            ]
            .map(|p| frame(p, SCALE));
            let chains = grid.chains(&contours, &original).unwrap();
            assert_eq!(chains.len(), 1);
            assert_eq!(chains[0], expected);
            assert_eq!(original.chains[0][0], frame([4280, 5428], 1));
            let split = ConnectedInfill {
                turns: 0,
                ..original
            };
            assert!(grid.chains(&contours, &split).is_none());
        }
    }
    #[test]
    fn the_same_row_return_around_a_hole_keeps_both_fractional_offsets() {
        let pattern = GuidePattern {
            step: 271_386,
            inset: 20_353,
            limit: None,
            line: Line {
                width_um: 450,
                pitch_um: 407,
            },
        };
        let area = FinePolygons::new(&[
            vec![[-5400, -4000], [5400, -4000], [5400, 4000], [-5400, 4000]],
            vec![[-800, -2800], [-800, 2800], [800, 2800], [800, -2800]],
        ]);
        let outer = area.grow(-20.35).unwrap();
        let inner = outer.grow(-183.18).unwrap();
        let contours = SparseContours {
            classic_boundary: false,
            outer: outer.grid(),
            inner: Artifact::new(inner.grid()),
        };
        // Tagged FillRectilinear.cpp, traverse_graph_generate_polylines.
        // Six strokes and five links, including the upper edge of the hole.
        let expected = vec![
            [537965, -271386],
            [100353, -271386],
            [100353, 0],
            [519647, 0],
            [519647, 271386],
            [100353, 271386],
            [100353, 300353],
            [-100353, 300353],
            [-100353, 271386],
            [-519647, 271386],
            [-519647, 0],
            [-100353, 0],
            [-100353, -271386],
            [-537965, -271386],
        ];
        let original = ConnectedInfill {
            width_um: 450,
            turns: 5,
            chains: vec![
                expected
                    .iter()
                    .map(|p| p.map(|x| (x as f64 / 100.).round() as i64))
                    .collect(),
            ],
        };
        let grid = pattern.at((Direction::Horizontal, 0));
        assert_eq!(grid.chains(&contours, &original).unwrap(), [expected]);
    }
}
