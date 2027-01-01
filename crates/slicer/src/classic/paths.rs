// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, VariableWidth::thick_polyline_to_extrusion_paths_2.
//! Keep joined width runs in one reversible path until motion planning.
use super::axis::{Chain, length};
use crate::{Point, Ring, Segment, WallPaths, WallStart, geometry, wall_starts};
use pipeline::{Artifact, Result, Stage};

#[derive(Default, Hash, Clone, Debug, PartialEq, Eq)]
pub struct GapPaths {
    pub paths: Vec<GapPath>,
    /// Trailing tracks owned by monotonic top fill. They share the gap
    /// extrusion role, but stay attached to their rows through routing.
    pub top_count: usize,
}

#[derive(Hash, Clone, Debug, PartialEq, Eq)]
pub struct GapPath {
    /// `Fill::Gap`, `Fill::ThinWall` or `Fill::Brim`.
    pub fill: crate::Fill,
    /// Capture closure before the seam gap opens a loop.
    pub from_loop: bool,
    pub points: Ring,
    /// One physical extrusion width per edge in forward order.
    pub widths_um: Vec<i64>,
    /// Interior vertex indices between distinct open Classic gap paths
    /// with equal rounded widths. Sorted in forward traversal order.
    pub equal_width_breaks: Vec<usize>,
}
impl GapPath {
    pub(crate) fn width_runs(&self) -> impl DoubleEndedIterator<Item = &[i64]> {
        let splits = &self.equal_width_breaks;
        (0..=splits.len()).flat_map(move |i| {
            let from = if i == 0 { 0 } else { splits[i - 1] };
            let to = splits.get(i).copied().unwrap_or(self.widths_um.len());
            self.widths_um[from..to].chunk_by(|a, b| a == b)
        })
    }

    pub(super) fn reverse(&mut self) {
        self.points.reverse();
        self.widths_um.reverse();
        self.equal_width_breaks.reverse();
        for entry in &mut self.equal_width_breaks {
            *entry = self.widths_um.len() - *entry;
        }
    }

    pub fn segments(&self) -> impl DoubleEndedIterator<Item = (Segment, i64)> + '_ {
        self.points
            .array_windows()
            .copied()
            .zip(self.widths_um.iter().copied())
    }
    pub fn length_um(&self) -> f64 {
        self.segments().map(|([a, b], _)| length(a, b)).sum()
    }
}
impl GapPaths {
    pub(crate) fn bytes(&self) -> usize {
        self.paths.capacity() * size_of::<GapPath>()
            + self
                .paths
                .iter()
                .map(|p| {
                    p.points.capacity() * size_of::<crate::Point>()
                        + p.widths_um.capacity() * size_of::<i64>()
                        + p.equal_width_breaks.capacity() * size_of::<usize>()
                })
                .sum::<usize>()
    }
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Thin,
    Top,
}

pub(super) fn extrusion(mut chain: Chain, extra: i64, kind: Kind) -> Option<GapPath> {
    // MedialAxis::build prepends the backward arm. Graph::grow appends
    // it after reversing the seed, leaving the points in reverse order.
    // The 50 µm grouping in VariableWidth is directional. Measure in
    // Studio's seed direction, then put the widths back on the traversal
    // already chosen by the local axis, including its loop orientation.
    chain.reverse();
    let (points, widths_um) = crate::bead::variable(&chain, extra)?;
    let mut gap = GapPath {
        from_loop: points.first() == points.last(),
        points,
        widths_um,
        equal_width_breaks: vec![],
        fill: if matches!(kind, Kind::Thin) { crate::Fill::ThinWall } else { crate::Fill::Gap },
    };
    gap.reverse();
    Some(gap)
}

// GCode::extrude_loop opens gap loops at the last deposited point.
// In Classic traverse_loops a contour follows all its children and a
// hole precedes them. Thus the exterior wall finishes an island's normal
// wall pass. Use that local exit for all routers, before any fill order.
// A hole around a smaller island must not claim its gap.
fn exterior(gap: &[Point], walls: &WallPaths) -> Option<usize> {
    let mut min = gap[0];
    let mut max = gap[0];
    for p in gap {
        for i in 0..2 {
            min[i] = min[i].min(p[i]);
            max[i] = max[i].max(p[i]);
        }
    }
    let mut enclosing = Vec::new();
    for (i, w) in walls.loops.iter().enumerate().filter(|(_, w)| w.depth == 0) {
        // Reject touches and crossings, including a chord through a concavity.
        if geometry::edges(&w.points)
            .filter(|[a, b]| (0..2).all(|k| a[k].max(b[k]) >= min[k] && a[k].min(b[k]) <= max[k]))
            .any(|a| geometry::edges(gap).any(|b| geometry::closer_than(a, b, 1)))
        {
            return None;
        }
        if geometry::contains(&w.points, gap[0]) {
            let area = geometry::twice_area(&w.points);
            enclosing.push((area.abs(), area.signum(), i));
        }
    }
    enclosing.sort_unstable();
    // Require a uniquely nested, alternating set of material boundaries.
    if enclosing.len().is_multiple_of(2)
        || enclosing.iter().enumerate().any(|(i, &(size, sign, _))| {
            let expected = if i.is_multiple_of(2) { 1 } else { -1 };
            sign != expected || (i > 0 && enclosing[i - 1].0 == size)
        })
    {
        return None;
    }
    Some(enclosing[0].2)
}

pub(crate) type GapExits = Option<(Artifact<WallPaths>, Vec<Point>)>;

/// Project wall geometry only on layers where a loop needs opening.
pub(crate) fn exits(
    gaps: &GapPaths,
    walls: &Artifact<WallPaths>,
    starts: &[WallStart],
) -> GapExits {
    gaps.paths
        .iter()
        .any(|p| p.points.first() == p.points.last() && p.widths_um.len() >= 3)
        .then(|| (walls.clone(), starts.iter().map(|s| s.exit).collect()))
}

/// Finalize object-space geometry after coverage. Open gaps keep their
/// ends and every width transition.
#[derive(Hash)]
pub(crate) struct StartLoops {
    pub gap_um: u32,
    pub resolution_um: u32,
    pub direction: Option<crate::LoopDirection>,
}
impl Stage for StartLoops {
    type Input = (Artifact<GapPaths>, GapExits);
    type Output = GapPaths;
    const NAME: &'static str = "Gap starts";
    const VERSION: u32 = 9;
    fn settings(&self) -> String {
        format!(
            "Island wall exits · {} µm loop gap · {:?} winding · {} µm open path fit",
            self.gap_um, self.direction, self.resolution_um
        )
    }
    fn run(&self, (paths, starts): &Self::Input) -> Result<GapPaths> {
        let mut result = GapPaths {
            top_count: paths.top_count,
            ..Default::default()
        };
        for (index, p) in paths.paths.iter().enumerate() {
            if p.points.first() != p.points.last() || p.widths_um.len() < 3 {
                result.paths.push(super::arcs::fit(p, self.resolution_um));
                continue;
            }
            let ring = &p.points[..p.widths_um.len()];
            let (walls, exits) = starts.as_ref().ok_or("Missing gap loop exits")?;
            if walls.loops.len() != exits.len() {
                return Err("Wall exit count mismatch".into());
            }
            let owner = if p.fill != crate::Fill::ThinWall && index < paths.paths.len() - paths.top_count {
                exterior(ring, walls)
            } else {
                None
            };
            let (edge, entry) = if let Some(i) = owner {
                wall_starts::project(ring, exits[i])
            } else {
                // Preserve the nearest-wall fallback for thin paths,
                // top residuals and incomplete or ambiguous containment.
                exits
                    .iter()
                    .map(|&exit| {
                        let (i, q) = wall_starts::project(ring, exit);
                        (length(q, exit), i, q)
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map_or((0, ring[0]), |(_, i, q)| (i, q))
            };
            let start = WallStart::new(ring, edge, entry, self.gap_um, self.direction);
            let mut out = GapPath {
                fill: p.fill,
                from_loop: true,
                equal_width_breaks: vec![],
                points: vec![entry],
                widths_um: vec![],
            };
            for i in 0..start.segments {
                out.points.push(start.piece(ring, i)[1]);
                out.widths_um.push(p.widths_um[start.source_edge(ring, i)]);
            }
            result.paths.push(out);
        }
        Ok(result)
    }
    fn bytes(out: &GapPaths) -> usize {
        out.bytes()
    }
}

#[cfg(test)]
fn square(min: i64, max: i64, hole: bool) -> crate::Wall {
    let mut points = vec![[min, min], [max, min], [max, max], [min, max]];
    if hole {
        points.reverse();
    }
    crate::Wall {
        depth: 0,
        width_um: 420,
        points,
    }
}

#[test]
fn gap_owner_follows_islands_inside_holes_and_rejects_ambiguous_contours() {
    let mut walls = WallPaths {
        loops: vec![
            square(4000, 16000, false),
            square(2000, 18000, true),
            square(22000, 32000, false),
            square(0, 20000, false),
            square(6000, 14000, true),
        ],
    };
    let owner = |a, b| exterior(&square(a, b, false).points, &walls);
    assert_eq!(owner(1000, 19000), Some(3));
    assert_eq!(owner(5000, 15000), Some(0));
    assert_eq!(owner(23000, 31000), Some(2));
    assert_eq!(owner(3000, 17000), None); // cavity
    assert_eq!(owner(33000, 34000), None); // no surrounding wall
    assert_eq!(owner(1000, 2000), None); // touches the hole
    assert_eq!(owner(1000, 3000), None); // crosses the hole
    walls.loops.push(square(4500, 15500, false));
    assert_eq!(exterior(&square(5000, 15000, false).points, &walls), None);
}

#[test]
fn closed_perimeter_gap_uses_exterior_exit_even_when_hole_is_nearer() {
    let walls = Artifact::new(WallPaths {
        loops: vec![square(1200, 8800, true), square(0, 10000, false)],
    });
    let starts = Some((walls.clone(), vec![[8800, 5000], [0, 4000]]));
    let entry = |fill, top_count| {
        let mut points = square(900, 9100, false).points;
        points.push(points[0]);
        let gaps = Artifact::new(GapPaths {
            paths: vec![GapPath {
                fill,
                from_loop: true,
                equal_width_breaks: vec![],
                points,
                widths_um: vec![410; 4],
            }],
            top_count,
        });
        let stage = StartLoops {
            gap_um: 60,
            resolution_um: 0,
            direction: Some(crate::LoopDirection::Clockwise),
        };
        stage.run(&(gaps, starts.clone())).unwrap().paths[0].points[0]
    };
    assert_eq!(entry(crate::Fill::Gap, 0), [900, 4000]);
    assert_eq!(entry(crate::Fill::ThinWall, 0), [9100, 5000]); // thin wall
    assert_eq!(entry(crate::Fill::Gap, 1), [9100, 5000]); // top residual
    let open = GapPaths {
        paths: vec![GapPath {
            fill: crate::Fill::Gap,
            from_loop: false,
            equal_width_breaks: vec![],
            points: vec![[0, 0], [1000, 0]],
            widths_um: vec![400],
        }],
        top_count: 0,
    };
    assert!(exits(&open, &walls, &[]).is_none());
}

#[test]
fn reversed_gap_retains_each_source_width_across_the_clipped_seam() {
    let path = GapPath {
        fill: crate::Fill::Gap,
        from_loop: true,
        equal_width_breaks: vec![],
        points: vec![[0, 0], [2000, 0], [2000, 1000], [0, 1000], [0, 0]],
        widths_um: vec![410, 420, 430, 440],
    };
    let inputs = (
        Artifact::new(GapPaths {
            paths: vec![path],
            top_count: 0,
        }),
        Some((
            Artifact::new(WallPaths {
                loops: vec![crate::Wall {
                    depth: 0,
                    width_um: 420,
                    points: vec![[-500, -100], [2500, -100], [2500, 1200], [-500, 1200]],
                }],
            }),
            vec![[1000, -100]],
        )),
    );
    let result = StartLoops {
        gap_um: 60,
        resolution_um: 0,
        direction: Some(crate::LoopDirection::Clockwise),
    }
    .run(&inputs)
    .unwrap();
    let gap = &result.paths[0];
    assert!(gap.from_loop);
    assert_eq!(
        gap.points,
        [
            [1000, 0],
            [0, 0],
            [0, 1000],
            [2000, 1000],
            [2000, 0],
            [1060, 0]
        ]
    );
    assert_eq!(gap.widths_um, [410, 440, 430, 420, 410]);
}

#[cfg(test)]
fn perimeter(mut chain: Chain) -> GapPath {
    let factor = geometry::FinePolygons::UNITS_PER_UM;
    for s in &mut chain {
        s.p = s.p.map(|x| x * factor);
        s.spacing *= factor as f64;
    }
    let mut builder = super::trace::Builder::default();
    builder.perimeter(
        super::axis::WorkingChain(chain),
        super::trace::GapBead::Rounded(200),
    );
    builder.finish().geometry.paths[0].clone()
}

#[test]
fn the_seed_direction_sets_width_breaks_but_leaves_the_axis_reversible() {
    // Four spacing samples spanning 75 µm. Either end can start a two-edge
    // width run, but grouping them from the other end moves the split 1 mm.
    let chain: Chain = (0..4)
        .map(|i| crate::bead::Sample {
            p: [i * 1000, 0],
            spacing: 500. + 25. * i as f64,
        })
        .collect();
    let path = perimeter(chain);
    assert_eq!(path.points, [[0, 0], [1000, 0], [2000, 0], [3000, 0]]);
    // The short run averages 512.5 µm before the 42.920... µm correction.
    assert_eq!(path.widths_um, [555, 593, 593]);
    assert_eq!(
        path.segments().next_back(),
        Some(([[2000, 0], [3000, 0]], 593))
    );
}

#[test]
fn separate_open_runs_survive_rounding_and_seed_reversal() {
    // At 410 → 290 the first 40 µm subdivision averages 390.0.
    // The preceding two edges average 390.44. Both project to 433.
    let chain: Chain = [(0, 390.), (1950, 390.), (2040, 410.), (2250, 290.)]
        .into_iter()
        .rev()
        .map(|(x, spacing)| crate::bead::Sample { p: [x, 0], spacing })
        .collect();
    let mut gap = perimeter(chain.clone());
    assert_eq!(gap.widths_um, [353, 393, 433, 433, 433]);
    assert_eq!(gap.equal_width_breaks, [3]);
    gap.reverse();
    assert_eq!(gap.equal_width_breaks, [2]);
    assert_eq!(
        gap.width_runs().map(<[_]>::len).collect::<Vec<_>>(),
        [2, 1, 1, 1]
    );
    for kind in [Kind::Thin, Kind::Top] {
        assert!(
            extrusion(chain.clone(), 43, kind)
                .unwrap()
                .equal_width_breaks
                .is_empty()
        );
    }
}
