// SPDX-License-Identifier: AGPL-3.0-only
//! Rays from the surface that look for something in their way: Bambu Studio v02.09.02.62,
//! `raycast_visibility()` of src/libslic3r/GCode/SeamPlacer.cpp and AABBTreeIndirect.hpp (Prusa
//! Research, Bambu Lab, Alec Jacobson, Tomas Möller and contributors).
use super::{Sample, Triangle, cross, dot, face_normal, normalized};
use crate::seam::Point3;

type Vec3d = [f64; 3];

/// `sqr_rays_per_sample_point`
const RAYS: usize = 5;

pub(super) fn cast(mesh: &[Triangle], samples: &mut [Sample]) {
    let tree = Tree::new(mesh);
    let directions = directions();
    for sample in samples {
        let normal = sample.normal;
        // `Frame::set_from_z()`
        let z = normalized(normal);
        let up = if z[0].abs() > 0.99 { [0., 1., 0.] } else { [1., 0., 0.] };
        let y = normalized(cross(z, up));
        let x = cross(y, z);
        let start: Vec3d =
            std::array::from_fn(|i| f64::from(sample.position[i] + normal[i] * 0.01));
        for [a, b, c] in directions {
            let ray: Point3 = std::array::from_fn(|i| a * x[i] + b * y[i] + c * z[i]);
            if let Some(hit) = tree.first_hit(start, ray.map(f64::from))
                && dot(face_normal(&mesh[hit]), ray) <= 0.
            {
                sample.visibility -= 1. / (RAYS * RAYS) as f32;
            }
        }
    }
}

/// `sample_hemisphere_uniform()` on a grid.
fn directions() -> [Point3; RAYS * RAYS] {
    let step = 1. / RAYS as f32;
    let at = |i: usize| (f64::from(i as f32 * step) + f64::from(step) / 2.) as f32;
    std::array::from_fn(|i| {
        let (x, y) = (at(i / RAYS), at(i % RAYS));
        let turn = std::f32::consts::TAU * x;
        let radius = 2. * (-y).mul_add(y, y).sqrt();
        [turn.cos() * radius, turn.sin() * radius, 2_f32.mul_add(-y, 1.).abs()]
    })
}

#[derive(Clone, Copy)]
struct Node {
    /// `INNER` if it has children.
    triangle: usize,
    min: Point3,
    max: Point3,
}

const INNER: usize = usize::MAX;

/// `AABBTreeIndirect::Tree`: a balanced tree of boxes. Its shape decides between hits at the
/// same distance.
struct Tree<'a> {
    mesh: &'a [Triangle],
    /// Children of the node `i` are `2 i + 1` and `2 i + 2`.
    nodes: Vec<Node>,
}

struct Ray {
    start: Vec3d,
    direction: Vec3d,
    inverse: Vec3d,
}

impl<'a> Tree<'a> {
    fn new(mesh: &'a [Triangle]) -> Self {
        let mut input: Vec<_> = mesh
            .iter()
            .enumerate()
            .map(|(triangle, corners)| {
                let [a, b, c] = corners;
                let pick = |f: fn(f32, f32) -> f32| -> Point3 {
                    std::array::from_fn(|i| f(f(a[i], b[i]), c[i]))
                };
                let node = Node { triangle, min: pick(f32::min), max: pick(f32::max) };
                let third = (1. / 3.) as f32;
                (node, std::array::from_fn(|i| third * (a[i] + b[i] + c[i])))
            })
            .collect();
        let mut nodes = Vec::new();
        if !input.is_empty() {
            nodes = vec![input[0].0; input.len().next_power_of_two() * 2 - 1];
            build(&mut nodes, &mut input, 0);
        }
        Self { mesh, nodes }
    }

    /// `intersect_ray_first_hit()`
    fn first_hit(&self, start: Vec3d, direction: Vec3d) -> Option<usize> {
        let ray = Ray { start, direction, inverse: direction.map(|v| 1. / v) };
        let hit = if self.nodes.is_empty() { None } else { self.hit(0, &ray, f64::INFINITY) };
        hit.map(|(triangle, _)| triangle)
    }

    /// `intersect_ray_recursive_first_hit()`
    fn hit(&self, node: usize, ray: &Ray, mut nearest: f64) -> Option<(usize, f32)> {
        let Node { triangle, min, max } = self.nodes[node];
        if !crosses(ray, min, max, nearest) {
            return None;
        }
        if triangle != INNER {
            let distance = ray.distance(&self.mesh[triangle])?;
            return (distance > 0.).then_some((triangle, distance as f32));
        }
        let left = node * 2 + 1;
        let first = self.hit(left, ray, nearest).filter(|hit| f64::from(hit.1) < nearest);
        if let Some((_, distance)) = first {
            nearest = distance.into();
        }
        let second = self.hit(left + 1, ray, nearest).filter(|hit| f64::from(hit.1) < nearest);
        second.or(first)
    }
}

/// `build_recursive()`
fn build(nodes: &mut [Node], input: &mut [(Node, Point3)], at: usize) {
    if let [(only, _)] = input {
        nodes[at] = *only;
        return;
    }
    let (first, rest) = input.split_first().expect("a node has triangles");
    let mut bounds = first.0;
    for (node, _) in rest {
        bounds.min = std::array::from_fn(|i| bounds.min[i].min(node.min[i]));
        bounds.max = std::array::from_fn(|i| bounds.max[i].max(node.max[i]));
    }
    let size: Point3 = std::array::from_fn(|i| bounds.max[i] - bounds.min[i]);
    let axis = (1..3).fold(0, |best, i| if size[i] > size[best] { i } else { best });
    let center = (input.len() - 1) / 2;
    super::super::tree::select(input, center, |(_, center)| center[axis]);
    nodes[at] = Node { triangle: INNER, ..bounds };
    let (left, right) = input.split_at_mut(center + 1);
    build(nodes, left, at * 2 + 1);
    build(nodes, right, at * 2 + 2);
}

/// `ray_box_intersect_invdir()`. Comparisons with the products of zero and infinity fail.
fn crosses(ray: &Ray, min: Point3, max: Point3, nearest: f64) -> bool {
    let side = |i: usize| {
        let ends = [min[i], max[i]].map(|v| (f64::from(v) - ray.start[i]) * ray.inverse[i]);
        if ray.inverse[i] < 0. { [ends[1], ends[0]] } else { ends }
    };
    let ([mut near, mut far], [y0, y1]) = (side(0), side(1));
    if near > y1 || y0 > far {
        return false;
    }
    if y0 > near {
        near = y0;
    }
    if y1 < far {
        far = y1;
    }
    let [z0, z1] = side(2);
    if z0 > far || near > z1 {
        return false;
    }
    if z0 > near {
        near = z0;
    }
    if z1 < far {
        far = z1;
    }
    near < nearest && far > 0.
}

impl Ray {
    /// `intersect_triangle()`
    fn distance(&self, triangle: &Triangle) -> Option<f64> {
        /// Of the determinant.
        const EPSILON: f64 = 0.000001;
        let sub = |a: Vec3d, b: Vec3d| -> Vec3d { std::array::from_fn(|i| a[i] - b[i]) };
        let cross = |a: Vec3d, b: Vec3d| -> Vec3d {
            let minor = |i: usize, j: usize| a[i].mul_add(b[j], -(a[j] * b[i]));
            [minor(1, 2), minor(2, 0), minor(0, 1)]
        };
        // Two doubles fit a packet, so these add from the start.
        let dot = |a: Vec3d, b: Vec3d| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let [a, b, c] = triangle.map(|corner| corner.map(f64::from));
        let edges = [sub(b, a), sub(c, a)];
        let p = cross(self.direction, edges[1]);
        let determinant = dot(edges[0], p);
        if !(determinant > EPSILON || determinant < -EPSILON) {
            return None;
        }
        let sign = determinant.signum();
        let outside = |v: f64| v * sign < 0.;
        let offset = sub(self.start, a);
        let u = dot(offset, p);
        if outside(u) || u * sign > determinant * sign {
            return None;
        }
        let q = cross(offset, edges[0]);
        let v = dot(self.direction, q);
        if outside(v) || (u + v) * sign > determinant * sign {
            return None;
        }
        Some(dot(edges[1], q) * (1. / determinant))
    }
}
