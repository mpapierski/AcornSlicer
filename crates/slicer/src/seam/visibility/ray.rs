// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, SeamPlacer.cpp,
//! Frame, sample_hemisphere_uniform and raycast_visibility. No negative
//! volumes in the classic single-mesh path.
use super::Sample;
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
    // Folding the 5×5 sphere grid over the equator gives duplicate
    // elevations. Cast the 15 unique directions with multiplicities 2,2,1.
    let directions: [_; 15] = std::array::from_fn(|i| {
        let azimuth = std::f32::consts::TAU * ((i / 3) as f32 + 0.5) / 5.;
        let (sin, cos) = azimuth.sin_cos();
        let z = [0.8_f32, 0.4, 0.][i % 3];
        let r = (1. - z * z).sqrt();
        (Vec3::new(cos * r, sin * r, z), if z == 0. { 1 } else { 2 })
    });
    for sample in samples {
        let z = sample.normal;
        let reference = if z.x.abs() > 0.99 { Vec3::Y } else { Vec3::X };
        let y = z.cross(reference).normalize();
        let x = y.cross(z);
        let origin = sample.position + z * 0.01;
        let mut blocked = 0;
        for (local, count) in directions {
            let direction = x * local.x + y * local.y + z * local.z;
            let mut first = Hit {
                distance: f64::INFINITY,
                entering: false,
            };
            let ray = Ray::new(origin, direction);
            tree.trace(&triangles, &ray, &mut first);
            if first.entering {
                blocked += count;
            }
        }
        sample.visibility = (25 - blocked) as f32 / 25.;
    }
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

impl Node {
    // Median split by centroid on the longest axis. Every subtree
    // addresses a contiguous part of the same triangle array.
    fn build(triangles: &mut [Triangle]) -> Self {
        let bounds = Aabb::from_points(triangles.iter().flatten().map(|p| p.to_array())).unwrap();
        let children = (triangles.len() > 6).then(|| {
            let size = bounds.size();
            let axis = (0..3).max_by(|&a, &b| size[a].total_cmp(&size[b])).unwrap();
            let center = |t: &Triangle| t[0][axis] + t[1][axis] + t[2][axis];
            let mid = triangles.len() / 2;
            triangles.select_nth_unstable_by(mid, |a, b| center(a).total_cmp(&center(b)));
            let (left, right) = triangles.split_at_mut(mid);
            Box::new([Node::build(left), Node::build(right)])
        });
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
        if near > far || f64::from(near) > first.distance {
            return;
        }
        if let Some(children) = &self.children {
            let (left, right) = triangles.split_at(triangles.len() / 2);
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
    distance: f64,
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
        if det == 0. {
            return;
        }
        let offset = origin - a;
        let u = offset.dot(p) / det;
        if !(0.0..=1.0).contains(&u) {
            return;
        }
        let q = offset.cross(ab);
        let v = direction.dot(q) / det;
        if v < 0. || u + v > 1. {
            return;
        }
        let t = ac.dot(q) / det;
        if t > 0. && t < self.distance {
            self.distance = t;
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
        distance: f64::INFINITY,
        entering: false,
    };
    tree.trace(&triangles, &ray, &mut first);
    assert_eq!(first.distance, 1.);
    assert!(!first.entering);
}
