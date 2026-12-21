// SPDX-License-Identifier: AGPL-3.0-only
//! Port of Bambu Studio v02.09.02.62, ShortestPath.cpp
//! (chain_segments_greedy_constrained_reversals_) and
//! MutablePriorityQueue.hpp. Bambu Lab, Prusa Research and contributors.
use super::index::{Index, SearchPoint};
use crate::{Point, classic::NativeRun};

#[derive(Clone, Copy)]
pub(super) struct Ends {
    start: SearchPoint,
    end: SearchPoint,
    reversible: bool,
}

impl Ends {
    pub fn from_um(start: Point, end: Point, reversible: bool) -> Self {
        Self {
            start: SearchPoint::from_um(start),
            end: SearchPoint::from_um(end),
            reversible,
        }
    }

    pub fn point(p: Point) -> Self {
        Self::from_um(p, p, true)
    }

    pub fn gap(run: NativeRun) -> Self {
        Self {
            start: SearchPoint::native(run.start),
            end: SearchPoint::native(run.end),
            reversible: true,
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Link {
    distance: i128,
    target: usize,
    slot: usize,
}

// Remove both ends of a successful link in logarithmic time. Equal costs
// rise on insertion and descend to the right on removal. This also
// determines which end of an unanchored island tour Studio visits first.
struct Queue {
    links: Vec<Link>,
    heap: Vec<usize>,
}

impl Queue {
    fn new(n: usize) -> Self {
        Self {
            links: vec![Link::default(); n],
            heap: Vec::with_capacity(n),
        }
    }
    fn top(&self) -> usize {
        self.heap[0]
    }
    fn less(&self, a: usize, b: usize) -> bool {
        self.links[self.heap[a]].distance < self.links[self.heap[b]].distance
    }
    fn swap(&mut self, a: usize, b: usize) {
        self.heap.swap(a, b);
        self.links[self.heap[a]].slot = a;
        self.links[self.heap[b]].slot = b;
    }
    fn up(&mut self, mut i: usize) {
        while i > 0 {
            let parent = (i - 1) / 2;
            if !self.less(parent, i) {
                self.swap(parent, i);
            }
            i = parent;
        }
    }
    fn push(&mut self, id: usize, target: usize, distance: i128) {
        let slot = self.heap.len();
        self.links[id] = Link {
            distance,
            target,
            slot,
        };
        self.heap.push(id);
        self.up(slot);
    }
    fn remove(&mut self, id: usize) {
        let slot = self.links[id].slot;
        self.heap.swap_remove(slot);
        if slot == self.heap.len() {
            return;
        }
        self.links[self.heap[slot]].slot = slot;
        let mut i = slot;
        while 2 * i + 1 < self.heap.len() {
            let mut child = 2 * i + 1;
            if child + 1 < self.heap.len() && !self.less(child, child + 1) {
                child += 1;
            }
            if self.less(i, child) {
                break;
            }
            self.swap(i, child);
            i = child;
        }
        self.up(slot);
    }
}

/// A directed permutation of indivisible extrusion entities. A point has
/// two free ends too, even though its orientation is discarded by callers.
pub(super) fn order(items: &[Ends], near: Option<Point>) -> Vec<(usize, bool)> {
    let near = near.map(SearchPoint::from_um);
    match items {
        [] => return vec![],
        [p] => {
            return vec![(
                0,
                p.reversible && near.is_some_and(|q| q.squared(p.end) < q.squared(p.start)),
            )];
        }
        _ => {}
    }
    let points: Vec<_> = items.iter().flat_map(|p| [p.start, p.end]).collect();
    let n = points.len();
    let index = Index::new(&points);
    let allowed = |i: usize| i.is_multiple_of(2) || items[i / 2].reversible;
    let entry = near.map(|p| index.nearest(p, allowed));
    let mut next = vec![None; n];
    // For each free end, keep the other free end of the same chain.
    // Joining two chains changes only the two surviving entries.
    let mut mate: Vec<_> = (0..n).map(|i| i ^ 1).collect();
    let mut queue = Queue::new(n);
    let propose = |q: &mut Queue, i: usize, mate: &[usize], next: &[Option<usize>]| {
        let j = index.nearest(points[i], |j| {
            Some(j) != entry && i != j && j != mate[i] && next[j].is_none()
        });
        q.push(i, j, points[i].squared(points[j]));
    };
    for i in 0..n {
        if entry != Some(i) {
            propose(&mut queue, i, &mate, &next);
        }
    }
    let mut remaining = items.len() - 1;
    while remaining > 0 {
        let i = queue.top();
        let j = queue.links[i].target;
        queue.remove(i);
        if next[j].is_some() || mate[i] == j {
            // Lazy refresh after the nearest end was consumed or became
            // part of this chain. Closing a cycle would strand another path.
            propose(&mut queue, i, &mate, &next);
            continue;
        }
        queue.remove(j);
        let (a, b) = (mate[i], mate[j]);
        mate[a] = b;
        mate[b] = a;
        next[i] = Some(j);
        next[j] = Some(i);
        remaining -= 1;
    }
    let first = entry.unwrap_or_else(|| queue.top());
    let mut result = Vec::with_capacity(items.len());
    for start in [first, mate[first]] {
        let mut cursor = Some(start);
        while let Some(i) = cursor {
            if !allowed(i) {
                break;
            }
            result.push((i / 2, i % 2 == 1));
            cursor = next[i ^ 1];
        }
        if result.len() == items.len() {
            return result;
        }
        if entry.is_some() {
            break;
        }
        result.clear();
    }
    // A locked collection would run backwards. Studio restarts at the
    // requested entry and greedily visits only legal directed endpoints.
    result.clear();
    let mut seen = vec![false; items.len()];
    let mut i = entry.unwrap_or(0);
    loop {
        result.push((i / 2, i % 2 == 1));
        seen[i / 2] = true;
        if result.len() == items.len() {
            return result;
        }
        i = index.nearest(points[i ^ 1], |j| !seen[j / 2] && allowed(j));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn studio_equal_distance_and_coincident_endpoints() {
        // Direction bits on zero-length entities are intentionally retained
        // here. They disambiguate equal heap entries in the C++ traversal.
        let points = [[0, 0], [4, 0], [0, 4], [4, 4]].map(Ends::point);
        assert_eq!(
            order(&points, None),
            [(0, true), (1, false), (3, true), (2, false)]
        );
        assert_eq!(
            order(&[Ends::point([0, 0]); 3], None),
            [(1, true), (2, false), (0, true)]
        );
    }

    #[test]
    fn tangent_split_at_a_shared_start_uses_studio_distance_units() {
        // Both arms meet at the origin. At 2^40 squared native units the
        // search epsilon becomes smaller than half an f64 spacing.
        let arms = [
            Ends::from_um([0, 1000], [0, 0], true),
            Ends::from_um([0, 0], [1000, 0], true),
        ];
        assert_eq!(order(&arms, Some([-10485, 0])), [(1, false), (0, true)]);
        assert_eq!(order(&arms, Some([-10486, 0])), [(0, true), (1, false)]);
    }

    #[test]
    fn single_run_prices_the_exit_in_the_same_units_as_its_endpoints() {
        // The printed endpoints tie. In native units the end is 10 nm closer.
        let near = Some([1000, 0]);
        let printed = Ends::from_um([500, 0], [1500, 0], true);
        let native = Ends::gap(NativeRun {
            start: [49_999, 0],
            end: [150_000, 0],
        });
        assert_eq!(order(&[printed], near), [(0, false)]);
        assert_eq!(order(&[native], near), [(0, true)]);
    }

    #[test]
    fn reverse_strokes_but_never_a_locked_collection() {
        let line = |start, end, reversible| Ends::from_um([start, 0], [end, 0], reversible);
        let lines = [
            line(0, 2, false),
            line(5, 3, true),
            line(6, 8, false),
            line(10, 12, false),
        ];
        assert_eq!(
            order(&lines, Some([0, 0])),
            [(0, false), (1, true), (2, false), (3, false)]
        );
        assert_eq!(order(&lines[..1], Some([2, 0])), [(0, false)]);
        for n in 2..40 {
            let paths: Vec<_> = (0..n)
                .map(|i| line(i % 4, (3 * i) % 7, i % 3 == 0))
                .collect();
            for near in [None, Some([1, 0])] {
                let result = order(&paths, near);
                let mut seen = vec![false; paths.len()];
                assert_eq!(result.len(), seen.len());
                for (i, reverse) in result {
                    assert!(!seen[i]);
                    seen[i] = true;
                    assert!(!reverse || paths[i].reversible);
                }
            }
        }
    }
}
