// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, KDTreeIndirect.hpp (Bambu
//! Lab, Prusa Research and contributors). The order matters: a closed
//! loop contributes two *coincident* endpoints to the chain search.
use crate::Point;
use crate::planning::squared;

pub(super) struct Index<'a> {
    points: &'a [Point],
    order: Vec<usize>,
}

impl<'a> Index<'a> {
    pub fn new(points: &'a [Point]) -> Self {
        let mut order: Vec<_> = (0..points.len()).collect();
        build(&mut order, points, 0);
        Self { points, order }
    }

    pub fn nearest(&self, p: Point, accept: impl Fn(usize) -> bool) -> usize {
        let mut best = (i128::MAX, usize::MAX);
        self.visit(&self.order, 0, p, &accept, &mut best);
        // Callers query only when at least one free end remains.
        debug_assert_ne!(best.1, usize::MAX);
        best.1
    }

    fn visit(
        &self,
        ids: &[usize],
        axis: usize,
        p: Point,
        accept: &impl Fn(usize) -> bool,
        best: &mut (i128, usize),
    ) {
        if ids.is_empty() {
            return;
        }
        let (left, rest) = ids.split_at((ids.len() - 1) / 2);
        let id = rest[0];
        let q = self.points[id];
        if accept(id) {
            let d = squared(p, q);
            // lower_bound in find_closest_points replaces the earlier tie.
            if d <= best.0 {
                *best = (d, id);
            }
        }
        let delta = i128::from(p[axis]) - i128::from(q[axis]);
        // KDTreeIndirect::descent_mask adds EPSILON to the squared search
        // radius in Studio's 10 nm units. Only a tangent split can be
        // affected. At large radii the increment rounds away in f64, so
        // the search visits only the near subtree even for an exact tie.
        let plane = delta * delta;
        let both = plane < best.0
            || (plane == best.0 && {
                const UNITS_PER_UM: f64 = crate::geometry::FinePolygons::UNITS_PER_UM as f64;
                const EPSILON: f64 = 1e-4;
                let radius2 = best.0 as f64 * UNITS_PER_UM * UNITS_PER_UM;
                radius2 < radius2 + EPSILON
            });
        if both || delta < 0 {
            self.visit(left, 1 - axis, p, accept, best);
        }
        if both || delta > 0 {
            self.visit(&rest[1..], 1 - axis, p, accept, best);
        }
    }
}

// Median-of-three quickselect with the lower middle as the root, including
// Studio's partition of equal coordinates. The two subtrees stay contiguous.
fn build(ids: &mut [usize], points: &[Point], axis: usize) {
    if ids.len() < 2 {
        return;
    }
    let (mut lo, mut hi) = (0, ids.len() - 1);
    let mid = hi / 2;
    let coord = |i: usize| points[i][axis];
    while lo < hi {
        let c = (lo + hi) / 2;
        for (i, j) in [(lo, c), (lo, hi), (c, hi)] {
            if coord(ids[i]) > coord(ids[j]) {
                ids.swap(i, j);
            }
        }
        if hi - lo <= 2 {
            break;
        }
        let pivot = coord(ids[c]);
        let (mut i, mut j) = (lo, hi - 1);
        ids.swap(c, j);
        loop {
            i += 1;
            while coord(ids[i]) < pivot {
                i += 1;
            }
            j -= 1;
            while coord(ids[j]) > pivot && i < j {
                j -= 1;
            }
            if i >= j {
                break;
            }
            ids.swap(i, j);
        }
        ids.swap(i, hi - 1);
        match mid.cmp(&i) {
            std::cmp::Ordering::Less => hi = i - 1,
            std::cmp::Ordering::Greater => lo = i + 1,
            std::cmp::Ordering::Equal => break,
        }
    }
    build(&mut ids[..mid], points, 1 - axis);
    build(&mut ids[mid + 1..], points, 1 - axis);
}
