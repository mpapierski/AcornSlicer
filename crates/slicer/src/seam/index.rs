// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, based on PrusaSlicer and
//! Slic3r. KDTreeIndirect.hpp (build_recursive, partition_input,
//! visit_recursive, find_nearby_points and find_closest_points).
use super::Candidate;
use glam::Vec2;

pub(super) struct Index<'a> {
    points: &'a [Candidate],
    order: Vec<usize>,
}

// All candidates and the projected query share one slice Z. Studio still
// partitions on Z every third level, permuting points with equal keys.
// Keep that order even for duplicate XYs, since it breaks search ties.
fn partition(points: &[Candidate], ids: &mut [usize], axis: usize) {
    if ids.len() < 2 {
        return;
    }
    let coordinate = |&id: &usize| {
        if axis == 2 {
            0.
        } else {
            points[id].xy_mm[axis]
        }
    };
    let mid = select_median(ids, coordinate);
    let next = (axis + 1) % 3;
    partition(points, &mut ids[..mid], next);
    partition(points, &mut ids[mid + 1..], next);
}

// KDTreeIndirect.hpp and AABBTreeIndirect.hpp use the same lower
// median selection. Its ordering of equal values breaks traversal ties.
pub(super) fn select_median<T>(items: &mut [T], coordinate: impl Fn(&T) -> f32) -> usize {
    debug_assert!(!items.is_empty());
    let mid = (items.len() - 1) / 2;
    let (mut lo, mut hi) = (0, items.len() - 1);
    // Studio's median-of-three quickselect. The two outer samples bound
    // the scan, and the pivot is temporarily parked just below the last.
    while lo < hi {
        let center = (lo + hi) / 2;
        for (a, b) in [(lo, center), (lo, hi), (center, hi)] {
            if coordinate(&items[a]) > coordinate(&items[b]) {
                items.swap(a, b);
            }
        }
        if hi - lo <= 2 {
            break;
        }
        let pivot = coordinate(&items[center]);
        let (mut i, mut j) = (lo, hi - 1);
        items.swap(center, j);
        loop {
            i += 1;
            while coordinate(&items[i]) < pivot {
                i += 1;
            }
            j -= 1;
            while i < j && coordinate(&items[j]) > pivot {
                j -= 1;
            }
            if i >= j {
                break;
            }
            items.swap(i, j);
        }
        items.swap(i, hi - 1);
        match mid.cmp(&i) {
            std::cmp::Ordering::Less => hi = i - 1,
            std::cmp::Ordering::Greater => lo = i + 1,
            std::cmp::Ordering::Equal => break,
        }
    }
    mid
}

impl<'a> Index<'a> {
    pub fn new(points: &'a [Candidate]) -> Self {
        let mut order: Vec<_> = (0..points.len()).collect();
        partition(points, &mut order, 0);
        Self { points, order }
    }

    /// Visit every point strictly inside a fixed radius, returning the
    /// nearest accepted one. Without a radius only seek the nearest point.
    pub fn nearest(
        &self,
        xy: Vec2,
        radius: Option<f32>,
        mut accept: impl FnMut(usize) -> bool,
    ) -> Option<usize> {
        let mut query = Query {
            xy,
            radius2: radius.map(|r| r * r),
            best: (f32::INFINITY, usize::MAX),
            accept: &mut accept,
        };
        query.visit(self.points, &self.order, 0);
        (query.best.1 != usize::MAX).then_some(query.best.1)
    }
}

struct Query<'a> {
    xy: Vec2,
    radius2: Option<f32>,
    best: (f32, usize),
    accept: &'a mut dyn FnMut(usize) -> bool,
}

impl Query<'_> {
    fn visit(&mut self, points: &[Candidate], ids: &[usize], axis: usize) {
        if ids.is_empty() {
            return;
        }
        let (left, rest) = ids.split_at((ids.len() - 1) / 2);
        let id = rest[0];
        let delta = self.xy - Vec2::from(points[id].xy_mm);
        let d2 = delta.length_squared();
        // Alignment keeps the first tied point. The inset query uses
        // find_closest_points<1>, whose lower_bound replaces equal distances.
        if self.radius2.is_none_or(|r2| d2 < r2)
            && (self.accept)(id)
            && (d2 < self.best.0 || (self.radius2.is_none() && d2 == self.best.0))
        {
            self.best = (d2, id);
        }
        // Decide both branches before descending. Studio visits the left
        // subtree first and uses EPSILON only to prune, never for admission.
        let d = if axis == 2 { 0. } else { delta[axis] };
        let both = d * d < self.radius2.unwrap_or(self.best.0) + 1e-4;
        let next = (axis + 1) % 3;
        if both || d <= 0. {
            self.visit(points, left, next);
        }
        if both || d > 0. {
            self.visit(points, &rest[1..], next);
        }
    }
}

#[test]
fn projected_ties_follow_tree_order_and_exclude_the_exact_radius() {
    // Triangle corners equidistant from the bottom-edge projection.
    let points = [[0.25, 0.], [-0.25, 0.], [0., 0.5]].map(|xy_mm| Candidate {
        xy_mm,
        perimeter: 0,
        angle_rad: 0.,
        midpoint: false,
    });
    let index = Index::new(&points);
    let mut order = Vec::new();
    let first = index.nearest(Vec2::ZERO, Some(1.), |id| {
        order.push(id);
        true
    });
    assert_eq!(order, [2, 1, 0]);
    assert_eq!(first, Some(1));
    assert_eq!(index.nearest(Vec2::ZERO, None, |_| true), Some(0));
    assert_eq!(index.nearest(Vec2::ZERO, Some(0.25), |_| true), None);
    assert_eq!(index.nearest(Vec2::ZERO, Some(0.5), |i| i != 1), Some(0));
}
