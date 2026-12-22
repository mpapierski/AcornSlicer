// SPDX-License-Identifier: AGPL-3.0-only
//! Greedy chaining of points and segments: Bambu Studio v02.09.02.62,
//! src/libslic3r/ShortestPath.cpp, chain_segments_greedy*, chain_segments_closest_point
//! and chain_points, with src/libslic3r/MutablePriorityQueue.hpp (Prusa Research, Bambu
//! Lab and contributors).
use crate::kd_tree::KdTree;
use crate::point::{Point, Vec2d};

const NONE: usize = usize::MAX;

/// End point of a segment. The two ends of one segment are neighbours, `idx ^ 1`.
struct EndPoint {
    pos: Vec2d,
    /// Chain of the end point, zero if unassigned.
    chain_id: usize,
    /// The closest currently valid end point.
    edge_out: usize,
    distance_out: f64,
    heap_idx: usize,
}

/// Chain IDs that were merged remember a lower equivalent one.
struct EquivalentChains(Vec<usize>);

impl EquivalentChains {
    fn next(&mut self) -> usize {
        self.0.push(self.0.len());
        self.0.len() - 1
    }

    fn get(&mut self, chain_id: usize) -> usize {
        let mut last = chain_id;
        while self.0[last] != last {
            last = self.0[last];
        }
        self.0[chain_id] = last;
        last
    }

    fn merge(&mut self, chain_id1: usize, chain_id2: usize) -> usize {
        let chain_id = self.get(chain_id1).min(self.get(chain_id2));
        self.0[chain_id1] = chain_id;
        self.0[chain_id2] = chain_id;
        chain_id
    }
}

/// `MutablePriorityQueue` of end points by `distance_out`. Equal ones do get swapped.
#[derive(Default)]
struct Queue(Vec<usize>);

impl Queue {
    fn swap(&mut self, points: &mut [EndPoint], a: usize, b: usize) {
        self.0.swap(a, b);
        points[self.0[a]].heap_idx = a;
        points[self.0[b]].heap_idx = b;
    }

    fn less(&self, points: &[EndPoint], a: usize, b: usize) -> bool {
        points[self.0[a]].distance_out < points[self.0[b]].distance_out
    }

    fn push(&mut self, points: &mut [EndPoint], item: usize) {
        let idx = self.0.len();
        self.0.push(item);
        points[item].heap_idx = idx;
        self.update_heap_up(points, idx);
    }

    fn pop(&mut self, points: &mut [EndPoint]) -> usize {
        let top = self.0.swap_remove(0);
        if let Some(&front) = self.0.first() {
            points[front].heap_idx = 0;
            self.update_heap_down(points, 0);
        }
        top
    }

    fn remove(&mut self, points: &mut [EndPoint], idx: usize) {
        self.0.swap_remove(idx);
        if idx < self.0.len() {
            points[self.0[idx]].heap_idx = idx;
            self.update_heap_down(points, idx);
            self.update_heap_up(points, idx);
        }
    }

    fn update(&mut self, points: &mut [EndPoint], idx: usize) {
        let item = self.0[idx];
        self.remove(points, idx);
        self.push(points, item);
    }

    /// Goes on to the root even where nothing is to be swapped.
    fn update_heap_up(&mut self, points: &mut [EndPoint], mut child: usize) {
        while child != 0 {
            let parent = (child - 1) >> 1;
            if !self.less(points, parent, child) {
                self.swap(points, parent, child);
            }
            child = parent;
        }
    }

    fn update_heap_down(&mut self, points: &mut [EndPoint], mut parent: usize) {
        loop {
            let mut child = (parent << 1) + 1;
            if child >= self.0.len() {
                break;
            }
            if child + 1 < self.0.len() && !self.less(points, child, child + 1) {
                child += 1;
            }
            if self.less(points, parent, child) {
                return;
            }
            self.swap(points, parent, child);
            parent = child;
        }
    }
}

/// Always goes on with the closest neighbour. Works even if some segments cannot reverse.
fn chain_segments_closest_point(
    end_points: &mut [EndPoint],
    kdtree: &KdTree,
    could_reverse: &impl Fn(usize) -> bool,
    first_point_idx: usize,
) -> Vec<(usize, bool)> {
    let num_segments = end_points.len() / 2;
    for ep in end_points.iter_mut() {
        ep.chain_id = 0;
    }
    let mut out = Vec::with_capacity(num_segments);
    out.push((first_point_idx / 2, first_point_idx & 1 != 0));
    end_points[first_point_idx].chain_id = 1;
    let mut this_idx = first_point_idx ^ 1;
    for _ in 1..num_segments {
        end_points[this_idx].chain_id = 1;
        let next_idx = kdtree.find_closest_point(end_points[this_idx].pos, |idx| {
            (idx ^ this_idx) > 1
                && end_points[idx].chain_id == 0
                && (idx & 1 == 0 || could_reverse(idx >> 1))
        });
        let next_idx = next_idx.expect("a free end point remains");
        end_points[next_idx].chain_id = 1;
        out.push((next_idx / 2, next_idx & 1 != 0));
        this_idx = next_idx ^ 1;
    }
    out
}

/// Follows the edges from an end point, to `None` if it has to reverse a segment that
/// cannot be reversed.
fn follow_edges(
    end_points: &[EndPoint],
    mut first_point: usize,
    could_reverse: &impl Fn(usize) -> bool,
) -> Option<Vec<(usize, bool)>> {
    let mut out = Vec::with_capacity(end_points.len() / 2);
    while first_point != NONE {
        let (segment, reverse) = (first_point >> 1, first_point & 1 != 0);
        if reverse && !could_reverse(segment) {
            return None;
        }
        out.push((segment, reverse));
        first_point = end_points[first_point ^ 1].edge_out;
    }
    Some(out)
}

/// Orders segments by the multi-fragment algorithm: the shortest link that forms neither a
/// bifurcation nor a loop is taken first. Returns indices of the segments and whether to
/// reverse them. `end_point(i, true)` is the first point of the segment `i`.
pub fn chain_segments_greedy_constrained_reversals(
    end_point: impl Fn(usize, bool) -> Point,
    could_reverse: impl Fn(usize) -> bool,
    num_segments: usize,
    start_near: Option<Point>,
) -> Vec<(usize, bool)> {
    if num_segments == 0 {
        return Vec::new();
    }
    if num_segments == 1 {
        let reverse = could_reverse(0)
            && start_near.is_some_and(|near| {
                let distance = |first| (end_point(0, first) - near).cast().squared_norm();
                distance(false) < distance(true)
            });
        return vec![(0, reverse)];
    }
    let positions: Vec<Vec2d> = (0..num_segments)
        .flat_map(|i| [end_point(i, true).cast(), end_point(i, false).cast()])
        .collect();
    let unlinked = |&pos: &Vec2d| EndPoint {
        pos,
        chain_id: 0,
        edge_out: NONE,
        distance_out: f64::MAX,
        heap_idx: NONE,
    };
    let mut end_points: Vec<EndPoint> = positions.iter().map(unlinked).collect();
    let kdtree = KdTree::new(positions);
    let mut chains = EquivalentChains(vec![0]);

    let mut first_point = NONE;
    if let Some(near) = start_near {
        // Do not start with a reversed segment if it cannot be reversed.
        let allowed = |idx: usize| idx & 1 == 0 || could_reverse(idx >> 1);
        first_point = kdtree
            .find_closest_point(near.cast(), allowed)
            .expect("not empty");
        end_points[first_point].distance_out = 0.0;
        end_points[first_point].chain_id = chains.next();
    }
    let initial_point = first_point;

    let distance = |end_points: &[EndPoint], a: usize, b: usize| {
        (end_points[b].pos - end_points[a].pos).squared_norm()
    };
    for this_idx in 0..end_points.len() {
        if this_idx != first_point {
            // No end point may connect to the first one.
            let next_idx = kdtree
                .find_closest_point(end_points[this_idx].pos, |idx| {
                    idx != first_point && (idx ^ this_idx) > 1
                })
                .expect("there is another segment");
            end_points[this_idx].edge_out = next_idx;
            end_points[this_idx].distance_out = distance(&end_points, this_idx, next_idx);
        }
    }
    let mut queue = Queue::default();
    for idx in 0..end_points.len() {
        if idx != first_point {
            queue.push(&mut end_points, idx);
        }
    }

    // Take the (num_segments - 1) shortest valid links.
    let last_point;
    let mut links = num_segments - 1;
    loop {
        let point1 = queue.0[0];
        let point2 = end_points[point1].edge_out;
        let mut valid = end_points[point2].chain_id == 0;
        let (mut other1, mut other2) = (0, 0);
        if valid {
            other1 = chains.get(end_points[point1 ^ 1].chain_id);
            other2 = chains.get(end_points[point2 ^ 1].chain_id);
            // The edge must not close a loop.
            valid = other1 != other2 || other1 == 0;
        }
        if valid {
            queue.pop(&mut end_points);
            let heap_idx = end_points[point2].heap_idx;
            queue.remove(&mut end_points, heap_idx);
            end_points[point2].edge_out = point1;
            end_points[point2].distance_out = end_points[point1].distance_out;
            let chain_id = match (other1, other2) {
                (0, 0) => chains.next(),
                (0, id) | (id, 0) => id,
                _ => chains.merge(other1, other2),
            };
            end_points[point1].chain_id = chain_id;
            end_points[point2].chain_id = chain_id;
            links -= 1;
            if links == 0 {
                // One or two end points wait to be connected.
                if first_point == NONE {
                    first_point = queue.pop(&mut end_points);
                    end_points[first_point].edge_out = NONE;
                }
                last_point = queue.pop(&mut end_points);
                end_points[last_point].edge_out = NONE;
                break;
            }
        } else {
            let next_idx = kdtree
                .find_closest_point(end_points[point1].pos, |idx| {
                    if (idx ^ point1) <= 1 || end_points[idx].chain_id != 0 {
                        return false;
                    }
                    let chain1 = chains.get(end_points[point1 ^ 1].chain_id);
                    let chain2 = chains.get(end_points[idx ^ 1].chain_id);
                    chain1 != chain2 || chain1 == 0
                })
                .expect("a valid link remains");
            end_points[point1].edge_out = next_idx;
            end_points[point1].distance_out = distance(&end_points, point1, next_idx);
            let heap_idx = end_points[point1].heap_idx;
            queue.update(&mut end_points, heap_idx);
        }
    }

    let mut out = follow_edges(&end_points, first_point, &could_reverse);
    if out.is_none() && start_near.is_none() {
        // Try the opposite direction.
        out = follow_edges(&end_points, last_point, &could_reverse);
    }
    out.unwrap_or_else(|| {
        let start = if initial_point == NONE {
            0
        } else {
            initial_point
        };
        chain_segments_closest_point(&mut end_points, &kdtree, &could_reverse, start)
    })
}

/// All the segments can be reversed.
pub fn chain_segments_greedy(
    end_point: impl Fn(usize, bool) -> Point,
    num_segments: usize,
    start_near: Option<Point>,
) -> Vec<(usize, bool)> {
    chain_segments_greedy_constrained_reversals(end_point, |_| true, num_segments, start_near)
}

/// Order in which to visit the points.
pub fn chain_points(points: &[Point], start_near: Option<Point>) -> Vec<usize> {
    let ordered = chain_segments_greedy(|idx, _| points[idx], points.len(), start_near);
    ordered.into_iter().map(|(idx, _)| idx).collect()
}
