// SPDX-License-Identifier: AGPL-3.0-only
//! Nearest anchor for PrintObject's direction vote. Adapted from
//! Bambu Studio v02.09.02.62, AABBTreeLines and AABBTreeIndirect
//! (Bambu Lab, Prusa Research, Alec Jacobson's libigl and contributors).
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

// Line.hpp::distance_to_squared. Subtract the query from the offset
// in the local frame. Adding a large origin back before subtraction
// breaks ties between symmetric sloped segments.
fn strand_distance2(p: XY, a: XY, b: XY) -> f64 {
    let v = geometry::sub(b, a);
    let va = geometry::sub(p, a);
    let norm = |[x, y]: XY| x * x + y * y;
    let len = norm(v);
    let dot = va[0] * v[0] + va[1] * v[1];
    if len == 0. || dot <= 0. {
        norm(va)
    } else if dot >= len {
        norm(geometry::sub(p, b))
    } else {
        let t = dot / len;
        norm([t * v[0] - va[0], t * v[1] - va[1]])
    }
}

// Flat preorder storage. The left subtree always follows its parent.
pub(super) struct Index(Vec<Node>);

impl Index {
    pub(super) fn from_um(segments: &[Segment]) -> Self {
        let mut scaled: Vec<_> = segments
            .iter()
            .map(|s| s.map(|p| p.map(|x| x * geometry::FinePolygons::UNITS_PER_UM)))
            .collect();
        Self::from_grid_mut(&mut scaled)
    }

    pub(super) fn from_grid(segments: &[Segment]) -> Self {
        Self::from_grid_mut(&mut segments.to_vec())
    }

    fn from_grid_mut(segments: &mut [Segment]) -> Self {
        let mut index = Self(Vec::with_capacity(2 * segments.len()));
        if !segments.is_empty() {
            index.build(segments);
        }
        index
    }

    fn build(&mut self, segments: &mut [Segment]) {
        let mut lo = segments[0][0];
        let mut hi = lo;
        for p in segments.iter().flatten() {
            for j in 0..2 {
                lo[j] = lo[j].min(p[j]);
                hi[j] = hi[j].max(p[j]);
            }
        }
        let xy = |p: crate::Point| p.map(|v| v as f64);
        let item = if segments.len() == 1 {
            Item::Strand(segments[0].map(xy))
        } else {
            // AABBTreeLines.hpp truncates its integer centroid toward
            // zero. Equal keys keep Studio's partition order, which can
            // decide the winning strand at an equidistant corner.
            let axis = usize::from(hi[1] - lo[1] > hi[0] - lo[0]);
            let left_len = geometry::select_median(segments, |[a, b]| (a[axis] + b[axis]) / 2) + 1;
            Item::Branch(self.0.len() + 2 * left_len)
        };
        self.0.push(Node {
            lo: xy(lo),
            hi: xy(hi),
            item,
        });
        if segments.len() > 1 {
            let (left, right) = segments.split_at_mut(segments.len().div_ceil(2));
            self.build(left);
            self.build(right);
        }
    }

    /// Input and output positions are on Studio's 10 nm grid.
    pub(super) fn nearest_grid(&self, p: crate::Point) -> Option<[XY; 2]> {
        if self.0.is_empty() {
            return None;
        }
        let mut best = (f64::INFINITY, None);
        self.visit(0, p.map(|v| v as f64), &mut best);
        best.1
    }

    fn visit(&self, i: usize, p: XY, best: &mut (f64, Option<[XY; 2]>)) {
        match self.0[i].item {
            Item::Strand([a, b]) => {
                let d = strand_distance2(p, a, b);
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

    // Existing exhaustive controls work in micrometres.
    fn nearest_um(index: &Index, p: XY) -> Option<[XY; 2]> {
        let scale = geometry::FinePolygons::UNITS_PER_UM as f64;
        index
            .nearest_grid(p.map(|v| (v * scale).round() as i64))
            .map(|pair| pair.map(|point| point.map(|v| v / scale)))
    }

    #[test]
    fn equal_centroids_retain_the_studio_partition_at_an_exterior_tie() {
        for sign in [-1, 1] {
            let left = [[-400, 0], [-400, sign * 1000]];
            // Both ±500.5 and ±500 truncate to the same centroid key.
            let right = [[0, sign * 500], [500, sign * 501]];
            for order in [[left, right], [right, left]] {
                let index = Index::from_grid(&order);
                for (y, expected) in [(99, left), (100, order[1]), (101, right)] {
                    assert_eq!(
                        index.nearest_grid([0, y * sign]),
                        Some(expected.map(|p| p.map(|v| v as f64)))
                    );
                }
            }
        }
    }

    #[test]
    fn distance_ties_use_working_units_and_local_projection() {
        // Dividing by 100 before the distance comparison perturbs the
        // tie on the first pair. Computing a global projection does
        // the same for the second pair of sloping strands.
        for (pair, queries, expected) in [
            (
                [[[1, 6], [6, 6]], [[-3, 1], [-3, 11]]],
                [[1, 1], [1, 2], [1, 3]],
                [1, 1, 0],
            ),
            (
                [
                    [[-39994, 10001], [10001, 69995]],
                    [[10001, 69995], [59996, 10001]],
                ],
                [[10000, 10001], [10001, 10001], [10002, 10001]],
                [0, 0, 1],
            ),
        ] {
            let index = Index::from_grid(&pair);
            for (p, id) in queries.into_iter().zip(expected) {
                assert_eq!(
                    index.nearest_grid(p),
                    Some(pair[id].map(|pt| pt.map(|v| v as f64)))
                );
            }
        }
    }

    #[test]
    fn a_shared_turn_uses_search_order_even_if_the_input_is_reversed() {
        let left = [[0, 0], [0, 4000]];
        let right = [[0, 4000], [6000, 4000]];
        for segments in [[left, right], [right, left]] {
            let index = Index::from_um(&segments);
            // Both bounds contain the exact corner.
            assert_eq!(
                nearest_um(&index, [0., 4000.]),
                Some([[0., 0.], [0., 4000.]])
            );
            // Outside both boxes, both nearest points are the corner.
            assert_eq!(
                nearest_um(&index, [-300., 4100.]),
                Some([[0., 4000.], [6000., 4000.]])
            );
        }
    }

    #[test]
    fn uneven_tree_matches_an_exhaustive_segment_search() {
        assert!(Index::from_um(&[]).nearest_grid([0, 0]).is_none());
        let segments: Vec<_> = (0..37)
            .map(|k| {
                let x = k * 187 - 3500;
                let y = k * k % 13 * 111;
                [[x, y], [x + 700, 1000 - y]]
            })
            .collect();
        let index = Index::from_um(&segments);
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
                let [a, b] = nearest_um(&index, p).unwrap();
                assert_eq!(geometry::distance2(p, a, b), nearest);
            }
        }
    }
}
