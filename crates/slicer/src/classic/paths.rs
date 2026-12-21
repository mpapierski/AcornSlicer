// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, VariableWidth::thick_polyline_to_extrusion_paths_2.
//! Keep joined width runs in one reversible path until motion planning.
use super::axis::{Chain, length};
use crate::{Ring, Segment, WallStart, wall_starts};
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
    pub thin_wall: bool,
    /// Capture closure before the seam gap opens a loop.
    pub from_loop: bool,
    pub points: Ring,
    /// One physical extrusion width per edge in forward order.
    pub widths_um: Vec<i64>,
}
impl GapPath {
    pub fn segments(&self) -> impl DoubleEndedIterator<Item = (Segment, i64)> + '_ {
        self.points
            .array_windows()
            .copied()
            .zip(self.widths_um.iter().copied())
    }
    pub fn length_um(&self) -> f64 {
        self.segments().map(|([a, b], _)| length(a, b)).sum()
    }
    pub fn fill(&self) -> crate::Fill {
        if self.thin_wall {
            crate::Fill::ThinWall
        } else {
            crate::Fill::Gap
        }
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
                })
                .sum::<usize>()
    }
}

pub(super) fn extrusion(mut chain: Chain, extra: i64, thin_wall: bool) -> Option<GapPath> {
    // MedialAxis::build prepends the backward arm. Graph::grow appends
    // it after reversing the seed, leaving the points in reverse order.
    // The 50 µm grouping in VariableWidth is directional. Measure in
    // Studio's seed direction, then put the widths back on the traversal
    // already chosen by the local axis, including its loop orientation.
    chain.reverse();
    let (mut points, mut widths_um) = crate::bead::variable(&chain, extra)?;
    points.reverse();
    widths_um.reverse();
    Some(GapPath {
        from_loop: points.first() == points.last(),
        points,
        widths_um,
        thin_wall,
    })
}

/// Finalize the object-space geometry after coverage. Closed loops use
/// nearby wall exits. Open gaps keep their ends and every width transition.
#[derive(Hash)]
pub(crate) struct StartLoops {
    pub gap_um: u32,
    pub resolution_um: u32,
    pub direction: crate::LoopDirection,
}
impl Stage for StartLoops {
    type Input = (Artifact<GapPaths>, Artifact<Vec<WallStart>>);
    type Output = GapPaths;
    const NAME: &'static str = "Gap starts";
    const VERSION: u32 = 6;
    fn settings(&self) -> String {
        format!(
            "Project wall exits · {} µm loop gap · {:?} winding · {} µm open path fit",
            self.gap_um, self.direction, self.resolution_um
        )
    }
    fn run(&self, (paths, starts): &Self::Input) -> Result<GapPaths> {
        let mut result = GapPaths {
            top_count: paths.top_count,
            ..Default::default()
        };
        for p in &paths.paths {
            if p.points.first() != p.points.last() || p.widths_um.len() < 3 {
                result.paths.push(super::arcs::fit(p, self.resolution_um));
                continue;
            }
            let ring = &p.points[..p.widths_um.len()];
            let (edge, entry) = starts
                .iter()
                .map(|s| {
                    let (i, q) = wall_starts::project(ring, s.exit);
                    (length(q, s.exit), i, q)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map_or((0, ring[0]), |(_, i, q)| (i, q));
            let start = WallStart::new(ring, edge, entry, self.gap_um, self.direction);
            let mut out = GapPath {
                thin_wall: p.thin_wall,
                from_loop: true,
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

#[test]
fn reversed_gap_retains_each_source_width_across_the_clipped_seam() {
    let path = GapPath {
        thin_wall: false,
        from_loop: true,
        points: vec![[0, 0], [2000, 0], [2000, 1000], [0, 1000], [0, 0]],
        widths_um: vec![410, 420, 430, 440],
    };
    let inputs = (
        Artifact::new(GapPaths {
            paths: vec![path],
            top_count: 0,
        }),
        Artifact::new(vec![WallStart {
            edge: 0,
            entry: [1000, -100],
            exit: [1000, -100],
            segments: 4,
            reversed: false,
        }]),
    );
    let result = StartLoops {
        gap_um: 60,
        resolution_um: 0,
        direction: crate::LoopDirection::Clockwise,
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
    let path = extrusion(chain, 43, false).unwrap();
    assert_eq!(path.points, [[0, 0], [1000, 0], [2000, 0], [3000, 0]]);
    assert_eq!(path.widths_um, [556, 593, 593]);
    assert_eq!(
        path.segments().next_back(),
        Some(([[2000, 0], [3000, 0]], 593))
    );
}
