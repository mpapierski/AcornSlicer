// SPDX-License-Identifier: AGPL-3.0-only
//! Fill.cpp, generate_sparse_infill_polylines_for_anchoring, and
//! FillRectilinear.cpp, slice_region_by_vertical_lines. See parent for
//! Studio attribution. Keep the scan positions on the working grid through
//! the contour walk. A shift transverse to a row also moves crossings
//! along a sloping contour, sometimes across the clip boundary.
use super::super::{
    ConnectInfill, ConnectedInfill, InfillPaths, NativeWalk, RowFrame, SparseContours, SparseWalk,
};
use super::{Graph, Row, Rows, Sweep, Turns, offset_graph, scan_rows};
use crate::{Ring, WallPaths, bead::Line, geometry::FinePolygons, stages::Direction};

const SCALE: i64 = FinePolygons::UNITS_PER_UM;
const NM_PER_UNIT: i64 = 1000 / SCALE;

#[derive(Clone, Copy, Hash)]
struct SparsePattern {
    step: i64,
    inset: i64,
    limit: Option<i64>,
    line: Line,
}

#[derive(Clone, Copy, Hash)]
pub(crate) struct SparseGrid {
    pattern: SparsePattern,
    vertical: bool,
    // The section grid restores its origin in 10 nm units. Clipping
    // restores the same origin in whole µm. Keep both in the scan frame.
    origin: i64,
    clip_origin: i64,
}

impl ConnectInfill {
    fn sparse_pattern(&self) -> SparsePattern {
        SparsePattern {
            step: self.grid.step_nm / NM_PER_UNIT,
            inset: self.inset().core,
            limit: self.limit().map(|um| (um * SCALE as f64) as i64),
            line: self.grid.line,
        }
    }
}

impl SparsePattern {
    fn at(self, (axis, center_nm): (Direction, i64), center: crate::Point) -> SparseGrid {
        let vertical = axis == Direction::Vertical;
        let clip = center_nm / NM_PER_UNIT;
        let native = center[usize::from(!vertical)];
        SparseGrid {
            pattern: self,
            vertical,
            origin: if vertical { -native } else { native },
            clip_origin: if vertical { -clip } else { clip },
        }
    }
}

impl SparseGrid {
    pub(crate) fn build(
        grid: &pipeline::LayerPort<(Direction, i64)>,
        center: crate::Point,
        first: ConnectInfill,
        normal: ConnectInfill,
    ) -> pipeline::LayerPort<Self> {
        // FillBase::infill_direction anchors the pattern on the centre of
        // the unplaced source object.
        let patterns = [first.sparse_pattern(), normal.sparse_pattern()];
        let pattern = grid.context("Sparse pitch", move |_, layer| {
            patterns[usize::from(layer.0 != 0)]
        });
        grid.zip(&pattern)
            .derive("Sparse lattice", move |(origin, pattern)| {
                pattern.at(**origin, center)
            })
    }

    pub(crate) fn pitch_nm(self) -> i64 {
        self.pattern.step * NM_PER_UNIT
    }

    // Clip segments are on the object grid. Recover their exact column
    // using the same signed origin and pitch as Rectilinear::run. Missing
    // rows stay missing. Graph::candidate checks physical adjacency.
    fn printed_rows(self, clips: &InfillPaths) -> Option<Vec<Row>> {
        let step = self.pattern.step;
        if clips.segments.is_empty() || step <= 0 {
            return None;
        }
        let (sweep, mut rows) = scan_rows(Rows::Object(&clips.segments), SCALE);
        if sweep.vertical != self.vertical || rows.len() > 100_000 {
            return None;
        }
        for row in &mut rows {
            let index = (row.x - self.clip_origin + step / 2).div_euclid(step);
            if row.x.abs_diff(self.clip_origin + index * step) > (SCALE / 2) as u64 {
                return None;
            }
            row.x = self.origin + index * step;
        }
        rows.array_windows().all(|[a, b]| a.x < b.x).then_some(rows)
    }

    fn guide_rows(self, outer: &[Ring], sweep: Sweep) -> Option<Vec<Row>> {
        let p = self.pattern;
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
        Some(
            (start..=hi)
                .step_by(p.step as usize)
                .map(|x| Row {
                    x,
                    hits: Vec::new(),
                })
                .collect(),
        )
    }

    fn graph(
        self,
        contours: &SparseContours,
        clips: Option<&InfillPaths>,
    ) -> Option<(Graph, Sweep)> {
        let outer = contours.outer.working_rings();
        let inner = contours.inner.working_rings();
        let p = self.pattern;
        let sweep = Sweep {
            vertical: self.vertical,
        };
        let rows = match clips {
            Some(clips) => self.printed_rows(clips)?,
            None => self.guide_rows(outer, sweep)?,
        };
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
        Some((graph, sweep))
    }

    pub(in crate::connect) fn printed(
        self,
        contours: &SparseContours,
        clips: &InfillPaths,
    ) -> Option<SparseWalk> {
        let (graph, sweep) = self.graph(contours, Some(clips))?;
        // Inset strokes may appear or disappear at a grazing edge. Check
        // each projected stroke including its free anchors against a single
        // original interval. Equal stroke counts cannot detect a hole crossing.
        let along = usize::from(sweep.vertical);
        let across = 1 - along;
        let shift = self.clip_origin - self.origin;
        let shift = if self.vertical { -shift } else { shift };
        let frame = RowFrame { across, shift };
        for stroke in &graph.strokes {
            let [a, b] = stroke.anchors.map(|p| frame.project(sweep.object(p)));
            let (lo, hi) = (a[along].min(b[along]), a[along].max(b[along]));
            let end = clips
                .segments
                .partition_point(|[v, _]| (v[across], v[along]) <= (a[across], lo));
            let [start, finish] = *clips.segments.get(end.checked_sub(1)?)?;
            if start[across] != a[across] || finish[along] < hi || lo == hi {
                return None;
            }
        }
        let mut returns = Vec::new();
        let paths = graph.walk(sweep, clips.width_um, None, Some(&mut returns));
        NativeWalk {
            paths,
            returns,
            frame,
        }
        .into_walk()
    }

    /// Voting detail only. Keep the original paths for bridge construction,
    /// landing checks and all subsequent extrusion planning.
    pub(crate) fn chains(
        self,
        contours: &SparseContours,
        original: &ConnectedInfill,
    ) -> Option<Vec<Ring>> {
        let (graph, sweep) = self.graph(contours, None)?;
        let paths = graph.walk(sweep, self.pattern.line.width_um, None, None);
        // A grazing line can appear or disappear at working resolution.
        // Fall back to the original guides if the walk counts differ.
        (paths.turns == original.turns && paths.chains.len() == original.chains.len())
            .then_some(paths.chains)
    }
}

impl RowFrame {
    pub(in crate::connect) fn project(self, p: crate::Point) -> crate::Point {
        // Keep the entire turn in the same transverse frame as its two
        // rows. geometry::lines rounds half steps towards +∞.
        let mut q = [0; 2];
        q[self.across] = (p[self.across] + self.shift + SCALE / 2).div_euclid(SCALE);
        let u = p[1 - self.across];
        q[1 - self.across] = (u + u.signum() * (SCALE / 2)) / SCALE;
        q
    }

    /// The same deduplication defines both anchor and fitted-span indices.
    pub(in crate::connect) fn indexed(
        self,
        path: &[crate::Point],
    ) -> impl Iterator<Item = (usize, crate::Point)> {
        let mut previous = None;
        let mut index = 0;
        path.iter().map(move |&p| {
            let q = self.project(p);
            if previous.replace(q).is_some_and(|last| last != q) {
                index += 1;
            }
            (index, q)
        })
    }
}

impl NativeWalk {
    // Restore the projected indices of actual turns (including turns
    // which now touch). Keep the original chain and return indices for
    // the arc fitter, including the free anchors needed after a split.
    pub(in crate::connect) fn into_walk(self) -> Option<SparseWalk> {
        let mut returns = self.returns.clone();
        let mut links = returns.iter_mut().peekable();
        let mut indices = Vec::new();
        let mut chains = Vec::with_capacity(self.paths.chains.len());
        for (chain, path) in self.paths.chains.iter().enumerate() {
            indices.clear();
            let mut projected = Ring::with_capacity(path.len());
            for (index, q) in self.frame.indexed(path) {
                if projected.len() == index {
                    projected.push(q);
                }
                indices.push(index);
            }
            if projected.len() < 2 {
                return None;
            }
            while let Some(link) = links.next_if(|r| r.chain == chain) {
                link.first = *indices.get(link.first)?;
                link.last = *indices.get(link.last)?;
                link.anchors = link.anchors.map(|p| self.frame.project(p));
                if link.first == 0 || link.last == projected.len() - 1 || link.first == link.last {
                    return None;
                }
            }
            chains.push(projected);
        }
        if links.next().is_some() {
            return None;
        }
        Some(SparseWalk {
            paths: pipeline::Artifact::new(ConnectedInfill {
                width_um: self.paths.width_um,
                turns: returns.len(),
                chains,
            }),
            native: (!returns.is_empty()).then(|| Box::new(self)),
            returns,
            on_lattice: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::{Boundary, Inset};
    use crate::{Point, Regions};
    use pipeline::{Artifact, Stage};

    fn pattern(step: i64) -> SparsePattern {
        SparsePattern {
            step,
            inset: 20_353,
            limit: None,
            line: Line {
                width_um: 450,
                pitch_um: 407,
            },
        }
    }

    fn detail(rings: &[Ring]) -> crate::geometry::FineRegions {
        // Fixture coordinates are already in working units.
        FinePolygons::new(rings)
            .project(|p| p.map(|x| x / SCALE))
            .grid()
    }

    fn inset(rings: &[Ring]) -> SparseContours {
        Inset {
            outer: 2035,
            core: 20_353,
        }
        .run(&Boundary::Classic(Artifact::new(detail(rings))))
        .unwrap()
    }

    fn vertical(xs: &[i64]) -> InfillPaths {
        InfillPaths {
            runs: vec![],
            width_um: 450,
            segments: xs.iter().map(|&x| [[x, -3000], [x, 3000]]).collect(),
        }
    }

    #[test]
    fn shallow_corner_in_first_inset_preserves_equal_return_costs() {
        // Studio FillRectilinear.cpp and Clipper 6.2.9. Scan-frame µm.
        // On row 3, the two lower-bank links are both 27,139 ticks high.
        // A direct analytic miter moves the corner three ticks and breaks the tie.
        let frame = |[x, y]: Point| [-x, -y];
        let material = vec![
            [
                [-1000, 1200],
                [11000, 0],
                [12000, -70],
                [12000, 5000],
                [-1000, 5000],
            ]
            .map(frame)
            .to_vec(),
            [[1400, 1800], [1400, 3500], [6700, 3500], [6700, 1800]]
                .map(frame)
                .to_vec(),
        ];
        let bounds = Inset {
            outer: 2035,
            core: 20_353,
        }
        .run(&Boundary::Object(Artifact::new(material)))
        .unwrap();
        assert!(
            bounds
                .outer
                .working_rings()
                .iter()
                .flatten()
                .any(|&p| p == frame([1_100_175, 2028]))
        );
        let grid = pattern(271_386).at((Direction::Vertical, 0), [0; 2]);
        let (graph, sweep) = grid.graph(&bounds, None).unwrap();
        let paths = graph.walk(sweep, 450, None, None);
        assert_eq!(
            paths.chains.iter().map(Vec::len).collect::<Vec<_>>(),
            [12, 2]
        );
        assert_eq!(
            paths.chains[0][7..9],
            [[814158, 49039], [542772, 76178]].map(frame)
        );
    }

    #[test]
    fn native_turn_compares_the_two_rounded_intersections_even_on_one_edge() {
        // Tagged FillRectilinear, five columns with a sloping bank and
        // a rectangular hole. At rise 5080 the native costs tie, but a
        // comparison after projection to µm would choose the next column.
        for (rise, expected) in [
            (4998, [10, 4]),
            (5000, [12, 2]),
            (5002, [12, 2]),
            (5080, [12, 2]),
        ] {
            let frame = |[x, y]: Point| [-x, -y];
            let pair = |b| {
                detail(&[
                    [
                        [-50_000 + b, b],
                        [450_000 - b, b + rise],
                        [450_000 - b, 400_000 - b],
                        [-50_000 + b, 400_000 - b],
                    ]
                    .map(frame)
                    .to_vec(),
                    [
                        [50_000 - b, 100_000 - b],
                        [50_000 - b, 300_000 + b],
                        [250_000 + b, 300_000 + b],
                        [250_000 + b, 100_000 - b],
                    ]
                    .map(frame)
                    .to_vec(),
                ])
            };
            let contours = SparseContours {
                classic_boundary: false,
                solid_first: None,
                outer: pair(-16_667),
                inner: Artifact::new(pair(0)),
            };
            let grid = pattern(100_000).at((Direction::Vertical, 0), [0; 2]);
            let (graph, sweep) = grid.graph(&contours, None).unwrap();
            let paths = graph.walk(sweep, 450, None, None);
            assert_eq!(
                paths.chains.iter().map(Vec::len).collect::<Vec<_>>(),
                expected,
                "rise {rise}"
            );
        }
    }

    #[test]
    fn a_fractional_mesh_centre_controls_grazing_but_not_projected_clip_positions() {
        let p = pattern(271_386);
        for center in [3751, 3749, 3700, -3749, 1_003_751] {
            let clip = (center + 50_i64).div_euclid(SCALE);
            let grid = p.at((Direction::Vertical, clip * 1000), [center, 0]);
            let x = center + p.step;
            let col = clip + (p.step + SCALE / 2) / SCALE;
            for delta in [-1, 0, 1] {
                let (l, r, m) = (x - 120_000, x + 120_000, x - 2035 + delta);
                let contours = inset(&[vec![
                    [l, -300_000],
                    [r, -300_000],
                    [r, 300_000],
                    [l, 300_000],
                    [l, 90_000],
                    [m, 90_000],
                    [m, -90_000],
                    [l, -90_000],
                ]]);
                let walk = grid.printed(&contours, &vertical(&[col])).unwrap();
                assert!(walk.on_lattice);
                let path = &walk.paths.chains[0];
                assert_eq!(
                    path.len(),
                    if delta < 0 { 2 } else { 6 },
                    "{center} {delta}"
                );
                assert_eq!(path[0][0], col);
                assert_eq!(path.last().unwrap()[0], col);
            }
        }
    }

    #[test]
    fn rounded_hits_share_a_return_index_and_free_ends_cannot_cross_a_void() {
        let grid = pattern(100_000).at((Direction::Vertical, 0), [0; 2]);
        let clips = vertical(&[-1000, 0, 1000]);
        for (h, counts) in [(22_634, vec![2, 2]), (22_646, vec![5]), (22_696, vec![6])] {
            let contours = inset(&[vec![
                [-200_000, -120_000],
                [0, -h],
                [200_000, -120_000],
                [200_000, 120_000],
                [0, h],
                [-200_000, 120_000],
            ]]);
            let walk = grid.printed(&contours, &clips).unwrap();
            assert_eq!(
                walk.paths.chains.iter().map(Vec::len).collect::<Vec<_>>(),
                counts
            );
            if h == 22_646 {
                let ranges = walk
                    .returns
                    .iter()
                    .map(|r| (r.first, r.last))
                    .collect::<Vec<_>>();
                assert_eq!(ranges, [(1, 2), (2, 3)]);
                let mut split = vertical(&[-1000, 0, 0, 1000]);
                split.segments[1][1][1] = -10;
                split.segments[2][0][1] = 10;
                assert!(grid.printed(&contours, &split).is_none());
            }
        }
    }

    #[test]
    fn negative_half_steps_use_the_clippers_signed_rounding() {
        let grid = pattern(271_386).at((Direction::Vertical, 0), [0; 2]);
        let x = -25 * grid.pattern.step;
        let contours = inset(&[vec![
            [x - 100_000, -100_000],
            [x + 100_000, -100_000],
            [x + 100_000, 100_000],
            [x - 100_000, 100_000],
        ]]);
        let walk = grid.printed(&contours, &vertical(&[-67_846])).unwrap();
        assert_eq!(walk.paths.chains[0][0][0], -67_846);
        assert!(grid.printed(&contours, &vertical(&[-67_847])).is_none());
    }

    #[test]
    fn both_outer_anchors_and_inner_returns_intersect_the_signed_lattice() {
        let pattern = pattern(271_386);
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
                solid_first: None,
                outer: FinePolygons::new(&rings(&outer)).grid(),
                inner: Artifact::new(FinePolygons::new(&rings(&inner)).grid()),
            };
            let grid = pattern.at(
                (
                    axis,
                    if axis == Direction::Horizontal {
                        center
                    } else {
                        -center
                    } * 1000,
                ),
                [-center * SCALE, center * SCALE],
            );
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
        let pattern = pattern(271_386);
        let area = FinePolygons::new(&[
            vec![[-5400, -4000], [5400, -4000], [5400, 4000], [-5400, 4000]],
            vec![[-800, -2800], [-800, 2800], [800, 2800], [800, -2800]],
        ]);
        let outer = area.grow(-20.35).unwrap();
        let inner = outer.grow(-183.18).unwrap();
        let contours = SparseContours {
            classic_boundary: false,
            solid_first: None,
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
        let grid = pattern.at((Direction::Horizontal, 0), [0; 2]);
        assert_eq!(grid.chains(&contours, &original).unwrap(), [expected]);
    }
}
