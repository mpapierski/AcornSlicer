// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, FillRectilinear.cpp
//! (Bambu Lab, Prusa Research, Alessandro Ranellucci and contributors).
//! See the parent module for provenance. Use indices into immutable rows
//! rather than cross-linked pointers. Only the walk owns consumption state.

use super::{ConnectInfill, ConnectedInfill};
use crate::{
    InfillPaths, Point, Regions, Ring, WallPaths,
    geometry::{self, Insets},
};
use pipeline::Result;

#[derive(Clone, Copy)]
struct Sweep {
    vertical: bool,
}

impl Sweep {
    // At 0° Studio rotates into the scan frame by -90° and -180° on
    // alternating layers. Keeping signs matters for the left-to-right walk.
    fn local(self, [x, y]: Point) -> Point {
        if self.vertical { [-x, -y] } else { [y, -x] }
    }

    fn object(self, [x, y]: Point) -> Point {
        if self.vertical { [-x, -y] } else { [-y, x] }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Id {
    row: usize,
    index: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quality {
    Valid,
    TooLong,
    Invalid,
}

#[derive(Clone, Copy)]
struct Link {
    to: Id,
    quality: Quality,
}

#[derive(Clone, Copy)]
struct Hit {
    y: i64,
    ring: usize,
    // Index of the vertex at the end of the edge in winding order.
    edge: usize,
    low: bool,
    vertex: bool,
    // Only the two extreme inner crossings of a stroke are traversable.
    stroke: Option<usize>,
    links: [Option<Link>; 2],
}

struct Row {
    x: i64,
    hits: Vec<Hit>,
}

struct Stroke {
    ends: [Id; 2],
    anchors: [Point; 2],
}

struct Graph {
    rows: Vec<Row>,
    rings: Vec<Ring>,
    n_outer: usize,
    strokes: Vec<Stroke>,
}

pub(super) fn connect(
    stage: &ConnectInfill,
    clips: &InfillPaths,
    area: &Regions,
    walls: &WallPaths,
) -> Result<ConnectedInfill> {
    let first = clips.segments[0];
    let sweep = Sweep {
        vertical: first[0][0] == first[1][0],
    };
    let (outer, inner) = stage.offsets();
    let mut rings = Insets::new(area).at(outer)?;
    let inside = Insets::new(&rings).at(inner)?;
    // ExPolygonWithOffset filters out offset debris smaller than 1% of
    // the squared inset. Area is twice the signed area in our kernel.
    let significant =
        |ring: &Ring| geometry::twice_area(ring).abs() * 50 >= i128::from(outer + inner).pow(2);
    rings.retain(significant);
    let n_outer = rings.len();
    rings.extend(inside.into_iter().filter(significant));
    for point in rings.iter_mut().flatten() {
        *point = sweep.local(*point);
    }
    let mut rows = Vec::new();
    for &[a, _] in &clips.segments {
        let x = sweep.local(a)[0];
        if rows.last().is_none_or(|r: &Row| r.x != x) {
            rows.push(Row {
                x,
                hits: Vec::new(),
            });
        }
    }
    if sweep.vertical {
        rows.reverse();
    }
    let mut graph = Graph {
        rows,
        rings,
        n_outer,
        strokes: Vec::new(),
    };
    graph.intersect()?;
    graph.link(stage, sweep, walls);
    Ok(graph.walk(sweep, clips.width_um))
}

impl Graph {
    fn hit(&self, id: Id) -> &Hit {
        &self.rows[id.row].hits[id.index]
    }

    fn point(&self, id: Id) -> Point {
        [self.rows[id.row].x, self.hit(id).y]
    }

    // slice_region_by_vertical_lines. Intersect both contours on the
    // same rows. Skip tangencies, keep endpoint identity for vertical
    // edges, and round signed rational crossings half away from zero.
    fn intersect(&mut self) -> Result<()> {
        let n_outer = self.n_outer;
        for (ring, points) in self.rings.iter().enumerate() {
            let n = points.len();
            for edge in 0..n {
                let [x0, y0] = points[(edge + n - 1) % n];
                let [x1, y1] = points[edge];
                if x0 == x1 {
                    continue;
                }
                let lo = self.rows.partition_point(|r| r.x < x0.min(x1));
                let hi = self.rows.partition_point(|r| r.x <= x0.max(x1));
                for row in &mut self.rows[lo..hi] {
                    let x = row.x;
                    if (x == x0
                        && (points[(edge + n - 2) % n][0] - x).signum() == (x1 - x).signum())
                        || (x == x1
                            && (points[(edge + 1) % n][0] - x).signum() == (x0 - x).signum())
                    {
                        continue;
                    }
                    let q = i128::from((x1 - x0).abs());
                    let p = i128::from(y0) * q + i128::from((x - x0).abs()) * i128::from(y1 - y0);
                    row.hits.push(Hit {
                        y: ((p + p.signum() * (q / 2)) / q) as i64,
                        ring,
                        edge,
                        low: x1 > x0,
                        vertex: x == x0 || x == x1,
                        stroke: None,
                        links: [None; 2],
                    });
                }
            }
        }
        for (row, line) in self.rows.iter_mut().enumerate() {
            let hits = &mut line.hits;
            hits.sort_by_key(|h| (h.y, h.ring, !h.low));
            // A scan coincident with an edge has two endpoint events.
            // Keep the outside end. Vertices hit by both incident edges
            // contribute a single event.
            hits.dedup_by(|b, a| {
                if a.ring != b.ring || !a.vertex || !b.vertex {
                    return false;
                }
                if a.y == b.y {
                    return true;
                }
                if a.low == b.low {
                    if !a.low {
                        *a = *b;
                    }
                    return true;
                }
                false
            });
            // Rounding can put two distinct contours at the same coordinate.
            // Restore outer low, (inner low, inner high)*, outer high order.
            let mut inside = false;
            let mut inner = false;
            let mut begin = 0;
            for i in 0..hits.len() {
                let valid = |h: &Hit| match (inside, inner) {
                    (false, _) => h.ring < n_outer && h.low,
                    (true, false) => (h.ring >= n_outer) == h.low,
                    (true, true) => h.ring >= n_outer && !h.low,
                };
                if !valid(&hits[i]) {
                    let Some(j) = (i + 1..hits.len())
                        .take_while(|&j| hits[j].y == hits[i].y)
                        .find(|&j| valid(&hits[j]))
                    else {
                        return Err("Invalid sparse contour intersection order".into());
                    };
                    hits.swap(i, j);
                }
                if hits[i].ring >= n_outer {
                    inner = hits[i].low;
                    continue;
                }
                inside = hits[i].low;
                if inside {
                    begin = i;
                } else if begin + 1 < i {
                    // Outer-only chords graze the boundary and are consumed
                    // without extrusion. Interior inner pairs stay on one row.
                    let ends = [begin + 1, i - 1].map(|index| Id { row, index });
                    for end in ends {
                        hits[end.index].stroke = Some(self.strokes.len());
                    }
                    let anchors = [begin, i].map(|k| [line.x, hits[k].y]);
                    self.strokes.push(Stroke { ends, anchors });
                }
            }
            if inside {
                return Err("Unclosed sparse contour intersection".into());
            }
        }
        Ok(())
    }

    // Visit exactly the intervening contour vertices, including across
    // the seam. Both distance measurement and extrusion use this iterator.
    fn arc(&self, from: Id, to: Id, right: bool) -> impl Iterator<Item = Point> + '_ {
        let a = self.hit(from);
        let b = self.hit(to);
        let ring = &self.rings[a.ring];
        let n = ring.len();
        let forward = a.low == right;
        let len = edge_distance(a.edge, b.edge, n, forward);
        (0..len)
            .map(move |i| {
                ring[if forward {
                    (a.edge + i) % n
                } else {
                    (a.edge + n - 1 - i) % n
                }]
            })
            .chain(std::iter::once(self.point(to)))
    }

    fn length(&self, from: Id, to: Id, right: bool) -> f64 {
        let mut p = self.point(from);
        self.arc(from, to, right)
            .map(|q| {
                let d = ((p[0] - q[0]) as f64).hypot((p[1] - q[1]) as f64);
                p = q;
                d
            })
            .sum()
    }

    // connect_segment_intersections_by_contours. Rank by *edge count*
    // along the winding, before testing length. An equal-distance hit
    // on an adjacent row wins over a return to the same row.
    fn candidate(&self, from: Id, right: bool, max_step: i64) -> Option<Link> {
        let a = self.hit(from);
        let n = self.rings[a.ring].len();
        let other = if right {
            Some(from.row + 1)
        } else {
            from.row.checked_sub(1)
        };
        let mut best = None;
        let mut cost = usize::MAX;
        for row in other.into_iter().chain([from.row]) {
            let Some(line) = self.rows.get(row) else {
                continue;
            };
            // Empty rows aren't stored by the clipping port. Never bridge
            // an absent scanline by treating its neighbours as consecutive.
            if (self.rows[from.row].x - line.x).abs() > max_step {
                continue;
            }
            let same = row == from.row;
            for (index, b) in line.hits.iter().enumerate() {
                if a.ring != b.ring || (a.low == b.low) == same {
                    continue;
                }
                let d = edge_distance(a.edge, b.edge, n, a.low == right);
                if d < cost {
                    cost = d;
                    best = Some(Id { row, index });
                }
            }
        }
        let to = best?;
        let mut quality = Quality::Valid;
        if from.row == to.row {
            // An outside return may skip outer crossings only.
            let (lo, hi) = (from.index.min(to.index), from.index.max(to.index));
            if self.rows[from.row].hits[lo + 1..hi]
                .iter()
                .any(|h| h.ring >= self.n_outer)
            {
                quality = Quality::Invalid;
            }
        }
        Some(Link { to, quality })
    }

    fn link(&mut self, stage: &ConnectInfill, sweep: Sweep, walls: &WallPaths) {
        let step = if stage.grid.density.percent() == 100 {
            (stage.grid.step_nm * 6 + 2) / 5
        } else {
            stage.grid.step_nm
        };
        let max_step = (step + 999) / 1000;
        for row in 0..self.rows.len() {
            for index in 0..self.rows[row].hits.len() {
                let from = Id { row, index };
                if self.hit(from).ring < self.n_outer {
                    continue;
                }
                let mut links = [false, true].map(|right| self.candidate(from, right, max_step));
                // Both directions return to the same side of one line.
                if let [Some(a), Some(b)] = links
                    && a.to.row == row
                    && b.to.row == row
                    && (a.to.index < index) == (b.to.index < index)
                {
                    for link in links.iter_mut().flatten() {
                        link.quality = Quality::Invalid;
                    }
                }
                for (side, slot) in links.iter_mut().enumerate() {
                    let Some(link) = slot else { continue };
                    if link.quality == Quality::Invalid {
                        continue;
                    }
                    let right = side == 1;
                    if stage
                        .limit()
                        .is_some_and(|max| self.length(from, link.to, right) > max)
                    {
                        link.quality = Quality::TooLong;
                    } else if self.hit(from).stroke.is_some()
                        && self.hit(link.to).stroke.is_some()
                        && !self.clear_walls(from, link.to, right, stage, sweep, walls)
                    {
                        link.quality = Quality::Invalid;
                    }
                }
                self.rows[row].hits[index].links = links;
            }
            // Same-line invalidation is symmetric. Both ends index the
            // same side, as the crossing direction changes on the return.
            for index in 0..self.rows[row].hits.len() {
                for (side, link) in self.rows[row].hits[index].links.into_iter().enumerate() {
                    if let Some(link) = link
                        && link.to.row == row
                        && link.quality == Quality::Invalid
                        && let Some(back) = &mut self.rows[row].hits[link.to.index].links[side]
                    {
                        back.quality = Quality::Invalid;
                    }
                }
            }
        }
    }

    // Local geometry guard. This slicer can simplify the already printed
    // walls independently of the mask. Veto a link if that shifted a wall
    // into the connector, without replacing the link with a chord.
    fn clear_walls(
        &self,
        from: Id,
        to: Id,
        right: bool,
        stage: &ConnectInfill,
        sweep: Sweep,
        walls: &WallPaths,
    ) -> bool {
        let mut start = sweep.object(self.point(from));
        self.arc(from, to, right).all(|p| {
            let end = sweep.object(p);
            let edge = [start, end];
            start = end;
            walls.loops.iter().all(|w| {
                let combined = (w.width_um + stage.grid.line.width_um + 1) / 2;
                let spacing = combined - (stage.grid.line.width_um - stage.grid.line.pitch_um);
                // Allow the configured simplification deviation and the
                // independent rounding of the wall and the two insets.
                let gap = (spacing - stage.overlap_um - i64::from(stage.deviation_um) - 2)
                    .max((w.width_um.max(stage.grid.line.width_um) + 1) / 2);
                geometry::edges(&w.points).all(|wall| !geometry::closer_than(edge, wall, gap))
            })
        })
    }

    // traverse_graph_generate_polylines. A stroke consumes the whole
    // interval between its outer crossings. Only its first and last
    // inner crossings can be entered from another row.
    fn walk(&self, sweep: Sweep, width_um: i64) -> ConnectedInfill {
        let mut result = ConnectedInfill {
            width_um,
            chains: Vec::new(),
            turns: 0,
        };
        let mut used = vec![false; self.strokes.len()];
        let mut right_used: Vec<_> = self
            .rows
            .iter()
            .map(|r| vec![false; r.hits.len()])
            .collect();
        for (start, stroke) in self.strokes.iter().enumerate() {
            if used[start] {
                continue;
            }
            let mut path = vec![stroke.anchors[0]];
            let mut enter = stroke.ends[0];
            loop {
                let id = self.hit(enter).stroke.unwrap();
                used[id] = true;
                let run = &self.strokes[id];
                let end = usize::from(self.hit(enter).low);
                let from = run.ends[end];
                let mut choice = None;
                let mut shortest = f64::INFINITY;
                let mut outside = None;
                for (side, link) in self.hit(from).links.iter().enumerate() {
                    let Some(Link { to, quality }) = *link else {
                        continue;
                    };
                    let right = side == 1;
                    let dest = self.hit(to);
                    if to.row == from.row {
                        if (to.index > from.index) == (end == 1)
                            && quality != Quality::Invalid
                            && dest.stroke.is_some_and(|s| !used[s])
                        {
                            outside = Some((to, right, quality));
                        }
                        continue;
                    }
                    // Both incident horizontal edges are consumed even
                    // when only one is selected. Store each at its left end.
                    let left = if right { from } else { to };
                    let taken = std::mem::replace(&mut right_used[left.row][left.index], true);
                    if taken || quality != Quality::Valid || !dest.stroke.is_some_and(|s| !used[s])
                    {
                        continue;
                    }
                    let length = self.length(from, to, right);
                    if length < shortest {
                        shortest = length;
                        choice = Some((to, right, quality));
                    }
                }
                // Horizontal first. Only if neither is usable can we
                // continue on the same scanline around e.g. a hole.
                let Some((to, right, quality)) = choice.or(outside) else {
                    path.push(run.anchors[end]);
                    finish(&mut result, path, sweep);
                    break;
                };
                path.push(self.point(from));
                if quality == Quality::TooLong {
                    finish(&mut result, path, sweep);
                    path = vec![self.point(to)];
                } else {
                    path.extend(self.arc(from, to, right));
                    result.turns += 1;
                }
                enter = to;
            }
        }
        result
    }
}

fn edge_distance(a: usize, b: usize, n: usize, forward: bool) -> usize {
    if forward {
        (b + n - a) % n
    } else {
        (a + n - b) % n
    }
}

fn finish(result: &mut ConnectedInfill, mut path: Vec<Point>, sweep: Sweep) {
    path.dedup();
    if path.len() > 1 {
        for p in &mut path {
            *p = sweep.object(*p);
        }
        result.chains.push(path);
    }
}
