// SPDX-License-Identifier: AGPL-3.0-only
//! Balanced tree over points in space: Bambu Studio v02.09.02.62,
//! src/libslic3r/KDTreeIndirect.hpp (Prusa Research, Bambu Lab and contributors). Its shape
//! decides which of equally close points is found, and in which order neighbours are summed.
use super::Point3;

const NONE: usize = usize::MAX;

#[derive(Clone, Default)]
pub(super) struct PointTree {
    points: Vec<Point3>,
    /// Children of the node `i` are `2 i + 1` and `2 i + 2`.
    nodes: Vec<usize>,
}

impl PointTree {
    pub fn new(points: Vec<Point3>) -> Self {
        let mut tree = Self { points, nodes: Vec::new() };
        if !tree.points.is_empty() {
            let mut input: Vec<usize> = (0..tree.points.len()).collect();
            tree.nodes = vec![NONE; (input.len() + 1).next_power_of_two()];
            let right = input.len() - 1;
            tree.build(&mut input, 0, 0, 0, right);
        }
        tree
    }

    pub fn points(&self) -> &[Point3] {
        &self.points
    }

    fn build(&mut self, input: &mut [usize], node: usize, axis: usize, left: usize, right: usize) {
        if left == right {
            self.nodes[node] = input[left];
            return;
        }
        let center = (left + right) / 2;
        let points = &self.points;
        select(&mut input[left..=right], center - left, |&index| points[index][axis]);
        self.nodes[node] = input[center];
        let next = (axis + 1) % 3;
        if center > left {
            self.build(input, node * 2 + 1, next, left, center - 1);
        }
        self.build(input, node * 2 + 2, next, center + 1, right);
    }

    /// `find_closest_point()`: the last visited one wins a tie.
    pub fn closest(&self, to: Point3) -> usize {
        let mut best = (NONE, f32::MAX);
        self.visit(0, 0, to, &mut |index, squared| {
            if squared <= best.1 {
                best = (index, squared);
            }
            best.1
        });
        best.0
    }

    /// `find_nearby_points()`: those closer than the distance, in the order of the tree.
    pub fn nearby(&self, to: Point3, distance: f32) -> Vec<usize> {
        let limit = distance * distance;
        let mut found = Vec::new();
        self.visit(0, 0, to, &mut |index, squared| {
            if squared < limit {
                found.push(index);
            }
            limit
        });
        found
    }

    /// Calls `look` with each point and its squared distance. It returns the squared radius
    /// within which to go on.
    fn visit(&self, node: usize, axis: usize, to: Point3, look: &mut impl FnMut(usize, f32) -> f32) {
        /// `CoordType(EPSILON)`
        const EPSILON: f32 = 1e-4;
        let Some(&index) = self.nodes.get(node).filter(|&&index| index != NONE) else { return };
        let point = self.points[index];
        let [x, y, z]: [f32; 3] = std::array::from_fn(|i| to[i] - point[i]);
        let radius = look(index, z.mul_add(z, y.mul_add(y, x * x)));
        let distance = to[axis] - point[axis];
        let both = distance * distance < radius + EPSILON;
        let next = (axis + 1) % 3;
        if both || distance <= 0. {
            self.visit(node * 2 + 1, next, to, look);
        }
        if both || distance > 0. {
            self.visit(node * 2 + 2, next, to, look);
        }
    }
}

/// `partition_input()`: moves the `k`th item by the key to its place, with lower ones before it.
pub(super) fn select<T>(input: &mut [T], k: usize, key: impl Fn(&T) -> f32) {
    let (mut left, mut right) = (0, input.len() - 1);
    while left < right {
        let center = (left + right) / 2;
        let mut keys = [left, center, right].map(|i| key(&input[i]));
        if keys[0] > keys[1] {
            input.swap(left, center);
            keys.swap(0, 1);
        }
        if keys[0] > keys[2] {
            input.swap(left, right);
            keys[2] = keys[0];
        }
        if keys[1] > keys[2] {
            input.swap(center, right);
            keys[1] = keys[2];
        }
        let pivot = keys[1];
        if right <= left + 2 {
            break;
        }
        let (mut i, mut j) = (left, right - 1);
        input.swap(center, j);
        loop {
            i += 1;
            while key(&input[i]) < pivot {
                i += 1;
            }
            j -= 1;
            while key(&input[j]) > pivot && i < j {
                j -= 1;
            }
            if i >= j {
                break;
            }
            input.swap(i, j);
        }
        input.swap(i, right - 1);
        match k.cmp(&i) {
            std::cmp::Ordering::Less => right = i - 1,
            std::cmp::Ordering::Equal => break,
            std::cmp::Ordering::Greater => left = i + 1,
        }
    }
}
