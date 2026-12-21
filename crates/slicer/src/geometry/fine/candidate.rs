// SPDX-License-Identifier: AGPL-3.0-only
//! Shared scan events in the final bridge-seed intersection. Adapted from
//! Bambu Studio v02.09.02.62, Clipper 6.2.9 TopX, IntersectPoint and
//! BuildIntersectList (Angus Johnson and contributors).
//!
//! A closing offset can return to an existing vertex along a slightly
//! different edge. When the edges sort at the same X, a remote hole can
//! introduce a scan level where they separate. Clipper2 clamps their
//! intersection to that band. Studio allows it to land at their common top.
//! An actual input corner can give the *same* clipped path. Replay only
//! events supported by the two original incident edges.

use super::{Paths64, Point, Point64, object_grid};
use crate::geometry::{Segment, cross, crosses, twice_area};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

fn xy(p: Point64) -> Point {
    [p.x, p.y]
}

fn legacy_round(x: f64) -> i64 {
    (x + 0.5_f64.copysign(x)) as i64
}

#[derive(Clone, Copy)]
struct Edge {
    top: Point,
    bot: Point,
    dx: f64,
}

impl Edge {
    fn new(a: Point, b: Point) -> Self {
        let (top, bot) = if a[1] < b[1] { (a, b) } else { (b, a) };
        let dx = (top[0] - bot[0]) as f64 / (top[1] - bot[1]) as f64;
        Self { top, bot, dx }
    }

    fn displacement(self, y: i64) -> f64 {
        self.dx * (y - self.bot[1]) as f64
    }

    fn current_x(self, y: i64) -> i64 {
        if y == self.top[1] {
            return self.top[0];
        }
        self.bot[0] + self.displacement(y).round_ties_even() as i64
    }

    fn studio_x(self, y: i64) -> i64 {
        if y == self.top[1] {
            return self.top[0];
        }
        // Round the signed displacement *before* adding Bot.x.
        self.bot[0] + legacy_round(self.displacement(y))
    }

    // Even when the exact lines meet at top, evaluating IntersectPoint
    // on almost parallel edges can produce a different rounded coordinate.
    // Leave that ambiguous case to the existing intersection.
    fn meets_at_top(self, other: Self) -> bool {
        let intercept = |e: Self| e.bot[0] as f64 - e.bot[1] as f64 * e.dx;
        let y = (intercept(other) - intercept(self)) / (self.dx - other.dx);
        legacy_round(y) < self.top[1]
            || [legacy_round(self.dx * y + intercept(self)), legacy_round(y)] == self.top
    }

    fn half_even(self, y: i64) -> bool {
        // Only n/d = 2k + 1/2 can round differently. Products fit i128
        // at the mesh cut limit, including the 100x working scale.
        let n = i128::from(self.top[0].abs_diff(self.bot[0])) * i128::from(y.abs_diff(self.bot[1]));
        let d = i128::from(self.bot[1] - self.top[1]);
        (2 * n) % (4 * d) == d
    }
}

// One predecessor/successor pair per operand. Multiple occurrences make
// the support of an output vertex ambiguous, including at touching holes.
type Neighbours = [Option<[Point; 2]>; 2];

#[derive(Default)]
struct Sweep {
    vertices: BTreeMap<Point, Option<Neighbours>>,
    levels: BTreeSet<i64>,
}

impl Sweep {
    fn insert(&mut self, paths: &Paths64, side: usize) {
        for ring in paths {
            let n = ring.len();
            for (i, &v) in ring.iter().enumerate() {
                self.levels.insert(v.y);
                let entry = self.vertices.entry(xy(v)).or_insert(Some([None; 2]));
                if let Some(pair) = entry {
                    if pair[side].is_some() || n < 3 {
                        *entry = None;
                    } else {
                        pair[side] = Some([xy(ring[(i + n - 1) % n]), xy(ring[(i + 1) % n])]);
                    }
                }
            }
        }
    }

    // Follow consecutive output vertices p,v,r in either winding direction.
    // The two supporting edges must leave p on the same side of the material.
    fn event(&self, p: Point, v: Point, r: Point, dir: usize) -> Option<Change> {
        let [a, b] = (*self.vertices.get(&p)?)?;
        let (a, b) = (a?[dir], b?[dir]);
        let (q, t, side) = if p[1].abs_diff(a[1]) < p[1].abs_diff(b[1]) {
            (a, b, 0)
        } else {
            (b, a, 1)
        };
        if !(p[1].min(t[1]) < q[1] && q[1] < p[1].max(t[1])) || cross(p, q, t) == 0 {
            return None;
        }
        let far = Edge::new(p, t);
        if v[1] == q[1] && v[1] == r[1] {
            // Horizontal clipped by the longer edge. Only an exact half
            // tick on that edge can displace an existing endpoint.
            if !far.half_even(q[1]) || far.current_x(q[1]) != v[0] {
                return None;
            }
            let w = [far.studio_x(q[1]), q[1]];
            let h = (*self.vertices.get(&q)?)?[side]?[dir];
            if h[1] != q[1]
                || [v, w]
                    .iter()
                    .any(|u| *u != q && self.vertices.contains_key(u))
                || !crosses([p, t], [q, h])
                || w[0].abs_diff(v[0]) != 1
                || (v[0].cmp(&r[0]) != w[0].cmp(&r[0]))
                || w == r
                || ![v, w]
                    .iter()
                    .all(|u| (h[0].min(q[0])..=h[0].max(q[0])).contains(&u[0]))
            {
                return None;
            }
            return Some(Change::Shift {
                target: w,
                horizontal: [q, h],
                far: t,
            });
        }
        // Different scan bands meet only above the current band at p.
        // Clipper2 projects very shallow edges separately (AddNewIntersectNode).
        if r != q
            || !(p[1] < v[1] && v[1] < q[1])
            || self.vertices.contains_key(&v)
            || far.current_x(q[1]) != q[0]
        {
            return None;
        }
        let near = Edge::new(p, q);
        if near.dx.abs().max(far.dx.abs()) > 100. || near.dx.abs() == far.dx.abs() {
            return None;
        }
        let (clamp, other) = if near.dx.abs() < far.dx.abs() {
            (near, far)
        } else {
            (far, near)
        };
        if clamp.current_x(v[1]) != v[0] || !clamp.meets_at_top(other) {
            return None;
        }
        let first = self
            .levels
            .range(v[1]..q[1])
            .rev()
            .find(|&&y| near.current_x(y) != far.current_x(y));
        (first == Some(&v[1])).then_some(Change::Join { far: t })
    }
}

#[derive(Clone, Copy)]
enum Change {
    Join {
        far: Point,
    },
    Shift {
        target: Point,
        horizontal: Segment,
        far: Point,
    },
}

// A third contour must not cross, lie in, or touch the triangle swept
// by the change. The two unchanged vertices may have incident edges.
fn clear([a, b, c]: [Point; 3], [u, v]: Segment) -> bool {
    let sides = [[a, b], [b, c], [c, a]];
    for p in [u, v] {
        if p == a || p == b || p == c {
            continue;
        }
        let signs = sides.map(|[x, y]| cross(x, y, p).signum());
        if !signs.contains(&1) || !signs.contains(&-1) {
            return false;
        }
    }
    // A tangent through an existing corner can miss all proper crossings.
    ![a, b, c].into_iter().any(|p| {
        p != u
            && p != v
            && cross(u, v, p) == 0
            && (0..2).all(|axis| (u[axis].min(v[axis])..=u[axis].max(v[axis])).contains(&p[axis]))
    }) && !sides.into_iter().any(|side| crosses(side, [u, v]))
}

fn safe(paths: [&[Vec<Point64>]; 3], [p, v, r]: [Point; 3], change: Change) -> bool {
    let (end, flat, t) = match change {
        Change::Join { far } => (r, None, far),
        Change::Shift {
            target,
            horizontal,
            far,
        } => (target, Some(horizontal), far),
    };
    let patch = [p, v, end];
    let coarse = patch.map(object_grid);
    if cross(p, v, end) == 0
        || (end != r && coarse[1] != coarse[2] && [coarse[0], object_grid(r)].contains(&coarse[2]))
    {
        return false;
    }
    // Decline a self-contact or junction at an edit. A moved endpoint
    // cannot coincide with another output vertex.
    let mut seen = [false; 3];
    for (set, rings) in paths.into_iter().enumerate() {
        for ring in rings {
            for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                let edge = [xy(a), xy(b)];
                if set == 2 {
                    if let Some(i) = [p, v, r].iter().position(|&x| x == edge[0]) {
                        if std::mem::replace(&mut seen[i], true) {
                            return false;
                        }
                    } else if edge[0] == end {
                        return false;
                    }
                }
                if [edge, [edge[1], edge[0]]].iter().any(|&e| {
                    (set == 2 && (e == [p, v] || e == [v, r]))
                        || (set != 2 && (Some(e) == flat || e == [p, t]))
                }) {
                    continue;
                }
                if !clear(patch, edge)
                    || (set == 2
                        && cross(coarse[0], coarse[1], coarse[2]) != 0
                        && !clear(coarse, edge.map(object_grid)))
                {
                    return false;
                }
            }
        }
    }
    true
}

pub(super) fn restore(subject: &Paths64, clip: &Paths64, output: &mut [Vec<Point64>]) {
    if output.is_empty() {
        return;
    }
    let mut sweep = Sweep::default();
    sweep.insert(subject, 0);
    sweep.insert(clip, 1);
    // A clamped point can itself hide a horizontal intersection.
    sweep.replay(subject, clip, output, Pass::SharedTop);
    sweep.replay(subject, clip, output, Pass::Horizontal);
}

#[derive(Clone, Copy)]
enum Pass {
    SharedTop,
    Horizontal,
}

impl Sweep {
    fn replay(&self, subject: &Paths64, clip: &Paths64, output: &mut [Vec<Point64>], pass: Pass) {
        'contour: for k in 0..output.len() {
            let ring = &output[k];
            let n = ring.len();
            let mut edits = BTreeMap::new();
            for (i, &vertex) in ring.iter().enumerate() {
                let v = xy(vertex);
                let prev = xy(ring[(i + n - 1) % n]);
                let next = xy(ring[(i + 1) % n]);
                for (p, r, dir) in [(prev, next, 1), (next, prev, 0)] {
                    if matches!(pass, Pass::Horizontal) != (v[1] == r[1]) {
                        continue;
                    }
                    let Some(event) = self.event(p, v, r, dir) else {
                        continue;
                    };
                    if !safe([subject, clip, output], [p, v, r], event) {
                        continue;
                    }
                    if edits.insert(i, event).is_some() {
                        continue 'contour;
                    }
                }
            }
            if edits.is_empty() || edits.keys().any(|i| edits.contains_key(&((i + 1) % n))) {
                continue;
            }
            let updated: Vec<_> = ring
                .iter()
                .enumerate()
                .filter_map(|(i, &v)| match edits.get(&i) {
                    None => Some(v),
                    Some(Change::Join { .. }) => None,
                    Some(Change::Shift { target: [x, y], .. }) => Some(Point64::new(*x, *y)),
                })
                .collect();
            let winding =
                |r: &[Point64]| twice_area(&r.iter().copied().map(xy).collect::<Vec<_>>()).signum();
            if updated.len() >= 3 && winding(ring) == winding(&updated) {
                output[k] = updated;
            }
        }
    }
}
