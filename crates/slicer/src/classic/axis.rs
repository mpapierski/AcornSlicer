// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, Geometry::MedialAxis and ExPolygon::medial_axis.
//! The segment sites of a hole have the opposite winding to its contour.
use crate::{
    Point, Regions, Segment,
    geometry::{self, edges, sub},
};
use boostvoronoi::prelude::{Builder, BvError};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub p: Point,
    pub spacing: f64,
}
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

fn skeleton(region: &Regions, sites: &[Segment], min: f64, max: f64) -> Result<Vec<Edge>, BvError> {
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
            || a.spacing.min(b.spacing) < 0.1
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

// Preserve the original degree until pruning. On our integer grid a
// tiny fold can add a short spur to a ring. Pairing it with half of
// the ring as soon as the first arm is visited would break the loop.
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
            if self.adjacent[&point].len() > 2 {
                return false;
            }
            let Some(&i) = self.adjacent[&point]
                .iter()
                .find(|&&i| self.edges[i].is_some())
            else {
                return true;
            };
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
    let sites: Vec<_> = region
        .iter()
        .flat_map(|r| edges(r))
        .filter(|[a, b]| a != b)
        .collect();
    if sites.is_empty() {
        return Ok(vec![]);
    }
    let edges =
        skeleton(region, &sites, min, max).map_err(|e| format!("Classic medial axis: {e}"))?;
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
        reconnect(&mut chains);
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
                if b != c && b != d {
                    chains[i].reverse();
                }
                if ends(&chains[i]).1 == d {
                    other.reverse();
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
