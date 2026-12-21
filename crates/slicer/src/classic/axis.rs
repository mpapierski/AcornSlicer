// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, Geometry::MedialAxis and ExPolygon::medial_axis.
//! The segment sites of a hole have the opposite winding to its contour.
use crate::{
    Point, Regions, Ring, Segment,
    geometry::{self, FinePolygons, FineRegions, edges, sub},
};
use boostvoronoi::prelude::{Builder, BvError};
use std::collections::BTreeMap;

use crate::bead::Sample;
pub(super) type Chain = Vec<Sample>;
type Edge = [Sample; 2];

pub(super) fn xy(p: Point) -> [f64; 2] {
    p.map(|x| x as f64)
}
pub(super) fn length(a: Point, b: Point) -> f64 {
    let [x, y] = sub(xy(a), xy(b));
    x.hypot(y)
}

fn facing([a, b]: Segment, [c, d]: Segment) -> bool {
    let [x, y] = sub(xy(b), xy(a));
    let [u, v] = sub(xy(d), xy(c));
    x * u + y * v <= -std::f64::consts::FRAC_PI_8.cos() * x.hypot(y) * u.hypot(v)
}

fn skeleton(
    region: &[Ring],
    sites: &[Segment],
    min: f64,
    max: f64,
    epsilon: f64,
) -> Result<Vec<Edge>, BvError> {
    let diagram = Builder::<i64>::default()
        .with_segments(sites.iter().map(|&[[x, y], [u, v]]| [x, y, u, v]))?
        .build()?;
    let mut result = vec![];
    // Keep diagram order. A twin represents the same undirected edge.
    for edge in diagram.edges().iter().filter(|e| e.is_primary()) {
        let twin = diagram.edge(edge.twin()?)?;
        if edge.id() > twin.id() {
            continue;
        }
        let (Some(a), Some(b)) = (edge.vertex0(), twin.vertex0()) else {
            continue;
        };
        let left = diagram.cell(edge.cell()?)?;
        let right = diagram.cell(twin.cell()?)?;
        let sample = |v, cell: &boostvoronoi::diagram::Cell| -> Result<Sample, BvError> {
            let v = diagram.vertex(v)?;
            let pos = [v.x(), v.y()];
            let [a, b] = sites[cell.source_index().usize()].map(xy);
            let d2 = if cell.contains_segment() {
                geometry::distance2(pos, a, b)
            } else {
                let site = if cell.contains_segment_startpoint() {
                    a
                } else {
                    b
                };
                geometry::distance2(pos, site, site)
            };
            Ok(Sample {
                p: pos.map(|x| x.round() as i64),
                spacing: 2. * d2.sqrt(),
            })
        };
        let (a, b) = (sample(a, right)?, sample(b, left)?);
        if a.p == b.p
            || a.spacing.max(b.spacing) < min
            || a.spacing.min(b.spacing) > max
            || a.spacing.min(b.spacing) < epsilon
        {
            continue;
        }
        if left.contains_segment()
            && right.contains_segment()
            && length(a.p, b.p) >= min
            && !facing(
                sites[left.source_index().usize()],
                sites[right.source_index().usize()],
            )
        {
            continue;
        }
        // Curved edges become chords, as in Studio. Reject chords that
        // leave material even if both Voronoi vertices were inside.
        let mid = std::array::from_fn(|i| (a.p[i] + b.p[i]) / 2);
        if !geometry::contains(&region[0], mid)
            || region[1..].iter().any(|r| geometry::contains(r, mid))
            || sites.iter().any(|&s| geometry::crosses([a.p, b.p], s))
        {
            continue;
        }
        result.push([a, b]);
    }
    Ok(result)
}

// Studio's process_edge_neighbors walks the one remaining active edge.
// A junction can become unambiguous after an earlier chain consumed
// another branch. Resolve that before extending and pruning short arms.
struct Graph {
    edges: Vec<Option<Edge>>,
    adjacent: BTreeMap<Point, Vec<usize>>,
}
impl Graph {
    fn grow(&mut self, chain: &mut Chain) -> bool {
        loop {
            let point = chain.last().unwrap().p;
            if point == chain[0].p {
                return false;
            }
            let mut active = self.adjacent[&point]
                .iter()
                .copied()
                .filter(|&i| self.edges[i].is_some());
            let Some(i) = active.next() else {
                return true;
            };
            if active.next().is_some() {
                return false;
            }
            let [a, b] = self.edges[i].take().unwrap();
            chain.push(if a.p == point { b } else { a });
        }
    }
}

// Stop at the first boundary, including the near side of a hole.
fn extend(tip: Point, from: Point, sites: &[Segment], max: f64) -> Point {
    let cross = |[x, y]: [f64; 2], [u, v]: [f64; 2]| x * v - y * u;
    let d = sub(xy(tip), xy(from));
    let mut best = f64::INFINITY;
    for &[a, b] in sites {
        let e = sub(xy(b), xy(a));
        let offset = sub(xy(a), xy(tip));
        let det = cross(d, e);
        if det == 0. {
            continue;
        }
        let t = cross(offset, e) / det;
        let s = cross(offset, d) / det;
        if t >= 0. && (0.0..=1.).contains(&s) {
            best = best.min(t);
        }
    }
    if best * length(tip, from) <= max {
        geometry::along(xy(tip), d, best).map(|x| x.round() as i64)
    } else {
        tip
    }
}

pub(super) fn trace(region: &Regions, min: f64, max: f64) -> pipeline::Result<Vec<Chain>> {
    trace_grid(region, min, max, 1)
}
/// Segment sites, points and spacing are all on the 10 nm grid.
pub(super) struct WorkingChain(pub(super) Chain);

pub(super) fn trace_working(
    region: &FineRegions,
    min: f64,
    max: f64,
) -> pipeline::Result<Vec<WorkingChain>> {
    let raw = trace_grid(region.working_rings(), min, max, FinePolygons::UNITS_PER_UM)?;
    Ok(raw.into_iter().map(WorkingChain).collect())
}

pub(super) fn trace_fine(region: &FineRegions, min: f64, max: f64) -> pipeline::Result<Vec<Chain>> {
    let factor = FinePolygons::UNITS_PER_UM as f64;
    let chains = trace_working(region, min, max)?;
    Ok(chains
        .into_iter()
        .filter_map(|WorkingChain(mut chain)| {
            for s in &mut chain {
                s.p = s.p.map(|x| (x as f64 / factor).round() as i64);
                s.spacing /= factor;
            }
            chain.dedup_by_key(|s| s.p);
            (chain.len() > 1).then_some(chain)
        })
        .collect())
}

fn trace_grid(region: &[Ring], min: f64, max: f64, scale: i64) -> pipeline::Result<Vec<Chain>> {
    let factor = scale as f64;
    let (min, max) = (min * factor, max * factor);
    let sites: Vec<_> = region
        .iter()
        .flat_map(|r| edges(r))
        .filter(|[a, b]| a != b)
        .collect();
    if sites.is_empty() {
        return Ok(vec![]);
    }
    let edges = skeleton(region, &sites, min, max, 0.1 * factor)
        .map_err(|e| format!("Classic medial axis: {e}"))?;
    let mut graph = Graph {
        edges: Vec::with_capacity(edges.len()),
        adjacent: BTreeMap::new(),
    };
    let mut widest: f64 = 0.;
    for edge in edges {
        for v in edge {
            widest = widest.max(v.spacing);
            graph
                .adjacent
                .entry(v.p)
                .or_default()
                .push(graph.edges.len());
        }
        graph.edges.push(Some(edge));
    }
    let mut chains = vec![];
    let mut removed = false;
    for i in 0..graph.edges.len() {
        let Some(edge) = graph.edges[i].take() else {
            continue;
        };
        let mut path = edge.to_vec();
        let start = graph.grow(&mut path);
        path.reverse();
        let end = graph.grow(&mut path);
        let last = path.len() - 1;
        if path[0].p != path[last].p && (start || end) {
            let a = path[0].p;
            let b = path[last].p;
            let before = path[last - 1].p;
            if start {
                path[0].p = extend(a, path[1].p, &sites, max);
            }
            if end {
                path[last].p = extend(b, before, &sites, max);
            }
            if path
                .array_windows()
                .map(|[a, b]| length(a.p, b.p))
                .sum::<f64>()
                < 2. * widest
            {
                removed = true;
                continue;
            }
        }
        chains.push(path);
    }
    if removed {
        // ExPolygon::medial_axis appends the second surviving strand to
        // the first in Studio seed order. Graph::grow stores both in
        // reverse. Restore seed order just for the greedy reconnection,
        // or the directional width grouping will process each join backwards.
        for chain in &mut chains {
            chain.reverse();
        }
        reconnect(&mut chains);
        for chain in &mut chains {
            chain.reverse();
        }
    }
    Ok(chains)
}

fn reconnect(chains: &mut Vec<Chain>) {
    let mut i = 0;
    while i < chains.len() {
        let ends = |p: &Chain| (p[0].p, p.last().unwrap().p);
        let (a, b) = ends(&chains[i]);
        let mut joined = false;
        if a != b {
            for j in i + 1..chains.len() {
                let (c, d) = ends(&chains[j]);
                if c == d || (a != c && a != d && b != c && b != d) {
                    continue;
                }
                let mut other = chains.remove(j);
                if b == d {
                    other.reverse();
                } else if a == d {
                    chains[i].reverse();
                    other.reverse();
                } else if a == c {
                    chains[i].reverse();
                }
                chains[i].extend(other.into_iter().skip(1));
                joined = true;
                break;
            }
        }
        if !joined {
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pruning_a_short_spur_joins_surviving_arms_in_seed_order() {
        // A 400 µm slot with a 100 µm spur. ExPolygon::medial_axis
        // joins bottom to top after dropping the short fork. Check the
        // direction in which paths::extrusion receives spacing samples.
        let slot = vec![vec![
            [-200, 2000],
            [-200, -2000],
            [200, -2000],
            [200, -200],
            [300, -200],
            [300, 200],
            [200, 200],
            [200, 2000],
        ]];
        let chains = trace(&slot, 54., 814.).unwrap();
        assert_eq!(chains.len(), 1);
        assert_eq!(
            chains[0].iter().rev().map(|s| s.p).collect::<Vec<_>>(),
            [[0, -2000], [0, -200], [50, 0], [0, 200], [0, 2000]]
        );
    }

    #[test]
    fn pruning_a_branch_does_not_turn_its_junction_into_a_tip() {
        // Two short crossbars joined by a 200 µm neck below the origin.
        // The third seed reaches the upper crossbar at [0, 0]. Studio's
        // reverse_polyline.clear() leaves the previous seed's tip flag set,
        // extending a roughly 632 µm junction spacing through the narrow neck.
        let slot = vec![vec![
            [400, -800],
            [400, -500],
            [100, -500],
            [100, -300],
            [400, -300],
            [400, 300],
            [100, 300],
            [100, 2400],
            [-100, 2400],
            [-100, 300],
            [-400, 300],
            [-400, -300],
            [-100, -300],
            [-100, -500],
            [-400, -500],
            [-400, -800],
        ]];
        let paths = trace(&slot, 54., 814.).unwrap();
        assert_eq!(paths.len(), 1);
        // Keep the full upper stem in either traversal direction. Its axis
        // must stop at the junction, never extending into the pruned neck.
        let stem = &paths[0];
        assert!(stem.iter().all(|s| s.p[1] >= 0));
        let mut ends = [stem[0].p, stem.last().unwrap().p];
        ends.sort_unstable();
        assert_eq!(ends, [[0, 0], [0, 2400]]);
    }

    #[test]
    fn width_is_measured_before_rounding_the_outline() {
        let area = vec![vec![[0, 0], [4_000, 0], [4_000, 389], [0, 389]]];
        // Growing both boundaries by 0.35 µm leaves their projections
        // unchanged but adds 0.7 µm to the medial spacing.
        let fine = crate::geometry::FinePolygons::new(&area)
            .grow(0.35)
            .unwrap()
            .grid();
        assert_eq!(fine.polygons().into_regions().unwrap(), area);
        let chain = trace_fine(&fine, 54., 814.).unwrap();
        assert_eq!(chain.len(), 1);
        assert!(chain[0].iter().all(|s| (s.spacing - 389.7).abs() < 0.02));
    }

    #[test]
    fn only_a_single_remaining_branch_can_continue_a_chain() {
        let [left, hub, right, spur] =
            [[-500, 0], [0, 0], [500, 0], [0, 90]].map(|p| Sample { p, spacing: 180. });
        let mut graph = Graph {
            edges: vec![Some([left, hub]), Some([right, hub]), Some([hub, spur])],
            adjacent: BTreeMap::from([
                (hub.p, vec![0, 1, 2]),
                (left.p, vec![0]),
                (right.p, vec![1]),
                (spur.p, vec![2]),
            ]),
        };
        let mut first = graph.edges[0].take().unwrap().to_vec();
        // Two unvisited arms. This is a junction, not a tip to extend.
        assert!(!graph.grow(&mut first));
        assert_eq!(first.len(), 2);

        let mut second = graph.edges[1].take().unwrap().to_vec();
        assert!(graph.grow(&mut second));
        assert_eq!(
            second.iter().map(|s| s.p).collect::<Vec<_>>(),
            [right.p, hub.p, spur.p]
        );
        assert!(graph.edges.iter().all(Option::is_none));
    }
}
