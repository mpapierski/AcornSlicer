// SPDX-License-Identifier: AGPL-3.0-only
//! Transient XY search for SeamPlacer's adjacent-layer and loop queries.
//! The query is always projected onto the candidate layer's slice plane.
use super::Candidate;
use glam::Vec2;

pub(super) struct Index<'a> {
    points: &'a [Candidate],
    order: Vec<usize>,
}

impl<'a> Index<'a> {
    pub fn new(points: &'a [Candidate]) -> Self {
        fn partition(points: &[Candidate], ids: &mut [usize], axis: usize) {
            if ids.len() < 2 {
                return;
            }
            let (left, _, right) = ids.select_nth_unstable_by(ids.len() / 2, |&a, &b| {
                points[a].xy_mm[axis]
                    .total_cmp(&points[b].xy_mm[axis])
                    .then(a.cmp(&b))
            });
            partition(points, left, 1 - axis);
            partition(points, right, 1 - axis);
        }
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
        let (left, rest) = ids.split_at(ids.len() / 2);
        let id = rest[0];
        let delta = self.xy - Vec2::from(points[id].xy_mm);
        let d2 = delta.length_squared();
        if self.radius2.is_none_or(|r2| d2 < r2) && (self.accept)(id) && (d2, id) < self.best {
            self.best = (d2, id);
        }
        let right = &rest[1..];
        let (near, far) = if delta[axis] < 0. {
            (left, right)
        } else {
            (right, left)
        };
        self.visit(points, near, 1 - axis);
        if delta[axis] * delta[axis] <= self.radius2.unwrap_or(self.best.0) {
            self.visit(points, far, 1 - axis);
        }
    }
}
