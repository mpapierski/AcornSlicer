// SPDX-License-Identifier: AGPL-3.0-only
//! Nearest anchor for PrintObject's direction vote. Adapted from
//! Bambu Studio v02.09.02.62, AABBTreeLines and AABBTreeIndirect
//! (Bambu Lab, Prusa Research and contributors).
use crate::{Segment, geometry};
type XY = [f64; 2];

struct Node {
    lo: XY,
    hi: XY,
    item: Item,
}

enum Item {
    Strand([XY; 2]),
    Branch(usize),
}

impl Node {
    fn distance2(&self, p: XY) -> f64 {
        let d = |i: usize| p[i] - p[i].clamp(self.lo[i], self.hi[i]);
        d(0).powi(2) + d(1).powi(2)
    }
}

// Flat preorder storage. The left subtree always follows its parent.
pub(super) struct Index(Vec<Node>);

impl Index {
    pub(super) fn new(segments: &[Segment]) -> Self {
        Self::with_scale(segments, 1.)
    }

    pub(super) fn from_grid(segments: &[Segment]) -> Self {
        Self::with_scale(segments, geometry::FinePolygons::UNITS_PER_UM as f64)
    }

    fn with_scale(segments: &[Segment], scale: f64) -> Self {
        let mut index = Self(Vec::with_capacity(2 * segments.len()));
        if !segments.is_empty() {
            index.build(&mut segments.to_vec(), scale);
        }
        index
    }

    fn build(&mut self, segments: &mut [Segment], scale: f64) {
        let mut lo = segments[0][0];
        let mut hi = lo;
        for p in segments.iter().flatten() {
            for j in 0..2 {
                lo[j] = lo[j].min(p[j]);
                hi[j] = hi[j].max(p[j]);
            }
        }
        let xy = |p: crate::Point| p.map(|v| v as f64 / scale);
        let item = if segments.len() == 1 {
            Item::Strand(segments[0].map(xy))
        } else {
            // Split the longest side at the median strand midpoint.
            let axis = usize::from(hi[1] - lo[1] > hi[0] - lo[0]);
            let left_len = segments.len().div_ceil(2);
            segments.select_nth_unstable_by_key(left_len - 1, |[a, b]| (a[axis] + b[axis], *a, *b));
            Item::Branch(self.0.len() + 2 * left_len)
        };
        self.0.push(Node {
            lo: xy(lo),
            hi: xy(hi),
            item,
        });
        if segments.len() > 1 {
            let (left, right) = segments.split_at_mut(segments.len().div_ceil(2));
            self.build(left, scale);
            self.build(right, scale);
        }
    }

    pub(super) fn nearest(&self, p: XY) -> Option<[XY; 2]> {
        if self.0.is_empty() {
            return None;
        }
        let mut best = (f64::INFINITY, None);
        self.visit(0, p, &mut best);
        best.1
    }

    fn visit(&self, i: usize, p: XY, best: &mut (f64, Option<[XY; 2]>)) {
        match self.0[i].item {
            Item::Strand([a, b]) => {
                let d = geometry::distance2(p, a, b);
                if d < best.0 {
                    *best = (d, Some([a, b]));
                }
            }
            Item::Branch(right) => {
                let left = i + 1;
                let l = self.0[left].distance2(p);
                let r = self.0[right].distance2(p);
                // At a shared turn two incident strands can be exactly
                // equidistant. Studio visits containing boxes left first,
                // otherwise the nearer child, breaking exterior ties right.
                let order = if l == 0. || l < r {
                    [(left, l), (right, r)]
                } else {
                    [(right, r), (left, l)]
                };
                for (id, dist) in order {
                    if dist < best.0 {
                        self.visit(id, p, best);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_turn_uses_search_order_even_if_the_input_is_reversed() {
        let left = [[0, 0], [0, 4000]];
        let right = [[0, 4000], [6000, 4000]];
        for segments in [[left, right], [right, left]] {
            let index = Index::new(&segments);
            // Both bounds contain the exact corner.
            assert_eq!(index.nearest([0., 4000.]), Some([[0., 0.], [0., 4000.]]));
            // Outside both boxes, both nearest points are the corner.
            assert_eq!(
                index.nearest([-300., 4100.]),
                Some([[0., 4000.], [6000., 4000.]])
            );
        }
    }

    #[test]
    fn uneven_tree_matches_an_exhaustive_segment_search() {
        assert!(Index::new(&[]).nearest([0., 0.]).is_none());
        let segments: Vec<_> = (0..37)
            .map(|k| {
                let x = k * 187 - 3500;
                let y = k * k % 13 * 111;
                [[x, y], [x + 700, 1000 - y]]
            })
            .collect();
        let index = Index::new(&segments);
        for x in -18..=19 {
            for y in -4..=8 {
                let p = [x as f64 * 232.25, y as f64 * 212.75];
                let nearest = segments
                    .iter()
                    .map(|s| {
                        let [a, b] = s.map(|xy| xy.map(|v| v as f64));
                        geometry::distance2(p, a, b)
                    })
                    .min_by(f64::total_cmp)
                    .unwrap();
                let [a, b] = index.nearest(p).unwrap();
                assert_eq!(geometry::distance2(p, a, b), nearest);
            }
        }
    }
}
