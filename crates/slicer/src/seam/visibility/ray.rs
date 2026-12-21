// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, SeamPlacer.cpp,
//! Frame, sample_hemisphere_uniform and raycast_visibility. No negative
//! volumes in the classic single-mesh path. Tree traversal and ray
//! tests follow the same tag's AABBTreeIndirect.hpp (Prusa Research
//! and libigl contributors, Möller–Trumbore triangle intersection).
use super::super::index::select_median;
use super::{Sample, cross, unit};
use glam::{DVec3, Vec3, Vec3A};
use mesh::{Aabb, Mesh};

pub(super) fn cast(mesh: &Mesh, samples: &mut [Sample]) {
    let mut triangles: Vec<_> = mesh
        .positions
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| t.map(Vec3::from))
        .collect();
    let tree = Node::build(&mut triangles);
    // At a grazing edge the two sides of the folded hemisphere can
    // straddle a face. Keep all 25 samples and Studio's operation order.
    let directions: [_; 25] = std::array::from_fn(|i| {
        let step = |k: usize| k as f32 * 0.2 + 0.1;
        let (sin, cos) = (std::f32::consts::TAU * step(i / 5)).sin_cos();
        let y = step(i % 5);
        let r = 2. * (y - y * y).sqrt();
        Vec3::new(cos * r, sin * r, (1. - 2. * y).abs())
    });
    for sample in samples {
        sample.visibility = 1.;
        let z = unit(sample.normal);
        if z == Vec3::ZERO {
            // Collinear faces have no frame and cannot occlude a ray.
            continue;
        }
        let reference = if z.x.abs() > 0.99 { Vec3::Y } else { Vec3::X };
        let y = unit(cross(z, reference));
        let x = cross(y, z);
        let origin = sample.position + sample.normal * 0.01;
        for local in directions {
            let direction = x * local.x + y * local.y + z * local.z;
            let mut first = Hit {
                distance: f32::INFINITY,
                entering: false,
            };
            let ray = Ray::new(origin, direction);
            tree.trace(&triangles, &ray, &mut first);
            if first.entering {
                sample.visibility -= 1. / 25.;
            }
        }
        sample.visibility = sample.visibility.max(0.);
    }
}

#[test]
fn grazing_edge_blocks_only_one_of_two_folded_samples() {
    let mesh = Mesh::cuboid([-4., -1., 3.], [-3., 1., 4.01]);
    let mut samples = [Sample {
        position: Vec3::ZERO,
        normal: Vec3::Z,
        visibility: 1.,
    }];
    cast(&mesh, &mut samples);
    // At X = −3, rays 10 and 14 cross on opposite sides of the top face.
    assert_eq!(samples[0].visibility, 0.96);
}

type Triangle = [Vec3; 3];

struct Ray {
    origin: Vec3A,
    inverse: Vec3A,
    direction: DVec3,
}

impl Ray {
    fn new(origin: Vec3, direction: Vec3) -> Self {
        // Precompute reciprocal directions once per ray. Keep them finite
        // for parallel rays exactly on a slab (zero times infinity).
        let inverse = Vec3A::from(direction)
            .recip()
            .clamp(Vec3A::splat(-f32::MAX), Vec3A::splat(f32::MAX));
        Self {
            origin: origin.into(),
            inverse,
            direction: direction.as_dvec3(),
        }
    }
}

struct Node {
    min: Vec3A,
    max: Vec3A,
    children: Option<Box<[Node; 2]>>,
}

// AABBTreeIndirect.hpp, Tree::build_recursive and partition_input.
// A collapsed proxy can contain coincident, opposite-facing triangles.
// Studio keeps the first hit at a tied float distance, so retain its
// left-first partition order even inside a batched leaf.
fn partition(triangles: &mut [Triangle], bounds: Aabb) -> usize {
    let size = bounds.size();
    let mut axis = 0;
    for i in 1..3 {
        if size[i] > size[axis] {
            axis = i;
        }
    }
    let centroid = |[a, b, c]: &Triangle| (a[axis] + b[axis] + c[axis]) * (1. / 3.);
    select_median(triangles, centroid) + 1
}

fn order_leaf(triangles: &mut [Triangle], bounds: Aabb) {
    if triangles.len() <= 1 {
        return;
    }
    let mid = partition(triangles, bounds);
    let (left, right) = triangles.split_at_mut(mid);
    for part in [left, right] {
        if part.len() > 1 {
            let bounds = Aabb::from_points(part.iter().flatten().map(|p| p.to_array())).unwrap();
            order_leaf(part, bounds);
        }
    }
}

impl Node {
    // Median split by centroid on the longest axis. Every subtree
    // addresses a contiguous part of the same triangle array.
    fn build(triangles: &mut [Triangle]) -> Self {
        let bounds = Aabb::from_points(triangles.iter().flatten().map(|p| p.to_array())).unwrap();
        let children = if triangles.len() > 6 {
            let mid = partition(triangles, bounds);
            let (left, right) = triangles.split_at_mut(mid);
            Some(Box::new([Node::build(left), Node::build(right)]))
        } else {
            order_leaf(triangles, bounds);
            None
        };
        // Be conservative at a shared edge. A ray parallel to a slab
        // can start exactly on it, including on zero-thickness boxes.
        let min = Vec3A::from(bounds.min);
        let max = Vec3A::from(bounds.max);
        let pad = (min.abs().max(max.abs()) + Vec3A::ONE) * f32::EPSILON;
        Self {
            min: min - pad,
            max: max + pad,
            children,
        }
    }

    fn trace(&self, triangles: &[Triangle], ray: &Ray, first: &mut Hit) {
        let a = (self.min - ray.origin) * ray.inverse;
        let b = (self.max - ray.origin) * ray.inverse;
        let near = a.min(b).max_element().max(0.);
        let far = a.max(b).min_element();
        if near > far || near > first.distance {
            return;
        }
        if let Some(children) = &self.children {
            let (left, right) = triangles.split_at(triangles.len().div_ceil(2));
            children[0].trace(left, ray, first);
            children[1].trace(right, ray, first);
        } else {
            for &tri in triangles {
                first.intersect(tri, ray.origin.as_dvec3(), ray.direction);
            }
        }
    }
}

struct Hit {
    distance: f32,
    entering: bool,
}

impl Hit {
    // Two-sided Möller–Trumbore. Retain the facing of the *first*
    // intersection, even if a later face would have occluded the ray.
    fn intersect(&mut self, triangle: Triangle, origin: DVec3, direction: DVec3) {
        let [a, b, c] = triangle.map(|p| p.as_dvec3());
        let (ab, ac) = (b - a, c - a);
        let p = direction.cross(ac);
        let det = ab.dot(p);
        // AABBTreeIndirect::intersect_ray_first_hit uses this fixed
        // determinant cutoff for both sides, before dividing by det.
        if det.abs() <= 1e-6 {
            return;
        }
        let offset = origin - a;
        let u = offset.dot(p) * det.signum();
        if !(0.0..=det.abs()).contains(&u) {
            return;
        }
        let q = offset.cross(ab);
        let v = direction.dot(q) * det.signum();
        if v < 0. || u + v > det.abs() {
            return;
        }
        // igl::Hit stores t as a float. Resolve equal distances in
        // traversal order after this conversion.
        let t = ac.dot(q) * det.recip();
        if t > 0. && (t as f32) < self.distance {
            self.distance = t as f32;
            self.entering = det > 0.;
        }
    }
}

#[test]
fn parallel_ray_on_box_boundary_keeps_the_nearest_back_face() {
    let mut triangles = [
        [Vec3::Z, Vec3::Z + Vec3::Y, Vec3::Z + Vec3::X],
        [Vec3::ZERO, Vec3::X, Vec3::Y],
    ];
    let tree = Node::build(&mut triangles);
    let ray = Ray::new(Vec3::new(0.5, 0., -1.), Vec3::Z);
    let mut first = Hit {
        distance: f32::INFINITY,
        entering: false,
    };
    tree.trace(&triangles, &ray, &mut first);
    assert_eq!(first.distance, 1.);
    assert!(!first.entering);
}

#[test]
fn nearly_parallel_hits_use_the_same_strict_cutoff_from_both_sides() {
    let cutoff = 1e-6_f64;
    for z in [cutoff.next_down(), cutoff, cutoff.next_up()] {
        for (a, b) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::X)] {
            let mut first = Hit {
                distance: f32::INFINITY,
                entering: false,
            };
            first.intersect(
                [Vec3::ZERO, a, b],
                DVec3::new(-0.75, 0.25, -z),
                DVec3::new(1., 0., z),
            );
            assert_eq!(first.distance.is_finite(), z > cutoff);
            assert_eq!(first.entering, z > cutoff && a == Vec3::Y);
        }
    }
}

#[test]
fn tied_float_hits_keep_the_first_centroid_before_testing_facing() {
    // At t=1 the back face is slightly farther, but its centroid
    // puts it in the left subtree. Only a distinct f32 hit can win.
    for dz in [0., f32::EPSILON / 4., f32::EPSILON] {
        let back = [
            Vec3::new(-2., -1., dz),
            Vec3::new(1., -1., dz),
            Vec3::new(0., 1., dz),
        ];
        let front = [
            Vec3::new(-1., -1., 0.),
            Vec3::new(0., 1., 0.),
            Vec3::new(2., -1., 0.),
        ];
        for mut triangles in [[front, back], [back, front]] {
            let tree = Node::build(&mut triangles);
            let mut first = Hit {
                distance: f32::INFINITY,
                entering: false,
            };
            tree.trace(&triangles, &Ray::new(-Vec3::Z, Vec3::Z), &mut first);
            assert_eq!(first.distance, 1.);
            assert_eq!(first.entering, dz == f32::EPSILON);
        }
    }
}
