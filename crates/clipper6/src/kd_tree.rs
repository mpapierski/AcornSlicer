// SPDX-License-Identifier: AGPL-3.0-only
//! Balanced 2D tree over point indices: Bambu Studio v02.09.02.62,
//! src/libslic3r/KDTreeIndirect.hpp (Prusa Research, Bambu Lab and contributors). Which of
//! equally close points is found depends on the partitioning and the visiting order.
use crate::point::{EPSILON, Vec2d};

const NPOS: usize = usize::MAX;

pub(crate) struct KdTree {
    points: Vec<Vec2d>,
    nodes: Vec<usize>,
}

impl KdTree {
    pub(crate) fn new(points: Vec<Vec2d>) -> Self {
        let mut tree = Self {
            points,
            nodes: Vec::new(),
        };
        if !tree.points.is_empty() {
            let mut input: Vec<usize> = (0..tree.points.len()).collect();
            tree.nodes = vec![NPOS; (input.len() + 1).next_power_of_two()];
            let right = input.len() - 1;
            tree.build_recursive(&mut input, 0, 0, 0, right);
        }
        tree
    }

    fn coordinate(&self, idx: usize, dimension: usize) -> f64 {
        let p = self.points[idx];
        if dimension == 0 { p.x } else { p.y }
    }

    fn build_recursive(
        &mut self,
        input: &mut [usize],
        node: usize,
        dimension: usize,
        left: usize,
        right: usize,
    ) {
        if left == right {
            self.nodes[node] = input[left];
            return;
        }
        let center = (left + right) / 2;
        self.partition_input(input, dimension, left, right, center);
        self.nodes[node] = input[center];
        if center > left {
            self.build_recursive(input, node * 2 + 1, 1 - dimension, left, center - 1);
        }
        self.build_recursive(input, node * 2 + 2, 1 - dimension, center + 1, right);
    }

    /// QuickSelect of the `k`th item of `left..=right`.
    fn partition_input(
        &self,
        input: &mut [usize],
        dimension: usize,
        mut left: usize,
        mut right: usize,
        k: usize,
    ) {
        while left < right {
            let center = (left + right) / 2;
            // Median of three.
            let mut left_value = self.coordinate(input[left], dimension);
            let mut center_value = self.coordinate(input[center], dimension);
            let mut right_value = self.coordinate(input[right], dimension);
            if left_value > center_value {
                input.swap(left, center);
                std::mem::swap(&mut left_value, &mut center_value);
            }
            if left_value > right_value {
                input.swap(left, right);
                right_value = left_value;
            }
            if center_value > right_value {
                input.swap(center, right);
                center_value = right_value;
            }
            let pivot = center_value;
            if right <= left + 2 {
                break;
            }
            let mut i = left;
            let mut j = right - 1;
            input.swap(center, j);
            loop {
                i += 1;
                while self.coordinate(input[i], dimension) < pivot {
                    i += 1;
                }
                j -= 1;
                while self.coordinate(input[j], dimension) > pivot && i < j {
                    j -= 1;
                }
                if i >= j {
                    break;
                }
                input.swap(i, j);
            }
            input.swap(i, right - 1);
            if k < i {
                right = i - 1;
            } else if k == i {
                break;
            } else {
                left = i + 1;
            }
        }
    }

    /// Index of the closest point that passes the filter. The last visited one wins a tie.
    pub(crate) fn find_closest_point(
        &self,
        point: Vec2d,
        filter: impl FnMut(usize) -> bool,
    ) -> Option<usize> {
        let mut search = Search {
            tree: self,
            point,
            filter,
            best: (NPOS, f64::MAX),
        };
        search.visit(0, 0);
        (search.best.0 != NPOS).then_some(search.best.0)
    }
}

struct Search<'a, F> {
    tree: &'a KdTree,
    point: Vec2d,
    filter: F,
    best: (usize, f64),
}

impl<F: FnMut(usize) -> bool> Search<'_, F> {
    fn visit(&mut self, node: usize, dimension: usize) {
        let Some(&idx) = self.tree.nodes.get(node) else {
            return;
        };
        if idx == NPOS {
            return;
        }
        let (dx, dy) = (
            self.point.x - self.tree.coordinate(idx, 0),
            self.point.y - self.tree.coordinate(idx, 1),
        );
        if (self.filter)(idx) {
            let dist = dy.mul_add(dy, dx * dx);
            if dist <= self.best.1 {
                self.best = (idx, dist);
            }
        }
        let dist = if dimension == 0 { dx } else { dy };
        let both = dist * dist < self.best.1 + EPSILON;
        if both || dist <= 0.0 {
            self.visit(node * 2 + 1, 1 - dimension);
        }
        if both || dist > 0.0 {
            self.visit(node * 2 + 2, 1 - dimension);
        }
    }
}
