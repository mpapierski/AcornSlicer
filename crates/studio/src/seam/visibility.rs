// SPDX-License-Identifier: AGPL-3.0-only
//! How well each part of the surface is seen: Bambu Studio v02.09.02.62,
//! src/libslic3r/GCode/SeamPlacer.cpp (`compute_global_occlusion()`, `raycast_visibility()`,
//! `calculate_point_visibility()`) and TriangleSetSampling.cpp (Prusa Research, Bambu Lab and
//! contributors), for models without negative volumes.
use super::tree::PointTree;
use super::{Point3, dot, norm, normalized, sub};
use crate::random::Mt19937;
use std::hash::{Hash, Hasher};

mod collapse;
mod ray;

/// `raycasting_visibility_samples_count`
const SAMPLES: usize = 30000;
/// `fast_decimation_triangle_count_target`
const TRIANGLES: usize = 16000;
/// The seed of both `sample_its_uniform_parallel()` and `its_short_edge_collpase()`.
const SEED: u64 = 27_644_437;

type Triangle = [Point3; 3];

fn cross(a: Point3, b: Point3) -> Point3 {
    let minor = |i: usize, j: usize| a[i].mul_add(b[j], -(a[j] * b[i]));
    [minor(1, 2), minor(2, 0), minor(0, 1)]
}

/// `its_face_normal()`
fn face_normal([a, b, c]: &Triangle) -> Point3 {
    normalized(normalized(cross(sub(*b, *a), sub(*c, *b))))
}

/// A point on the surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub position: Point3,
    pub normal: Point3,
    /// From 0 for hidden to 1 for seen from everywhere.
    pub visibility: f32,
}

/// `GlobalModelInfo`
pub struct Visibility {
    samples: Vec<Sample>,
    tree: PointTree,
    radius: f32,
}

impl Hash for Visibility {
    fn hash<H: Hasher>(&self, h: &mut H) {
        // The tree is that of the samples.
        let Self { samples, tree: _, radius } = self;
        radius.to_bits().hash(h);
        for Sample { position, normal, visibility } in samples {
            (position.map(f32::to_bits), normal.map(f32::to_bits), visibility.to_bits()).hash(h);
        }
    }
}

impl Visibility {
    /// Of a mesh in the frame of the model. `shift` moves it to that of the layers.
    pub fn new(vertices: &[Point3], triangles: &[[u32; 3]], shift: [f64; 3]) -> Self {
        let mut mesh = collapse::collapse(vertices, triangles, TRIANGLES);
        for vertex in mesh.as_flattened_mut() {
            *vertex = std::array::from_fn(|i| (f64::from(vertex[i]) + shift[i]) as f32);
        }
        let (mut samples, area) = sample(&mesh);
        let tree = PointTree::new(samples.iter().map(|s| s.position).collect());
        // The area that holds four samples nine times out of ten.
        let density = SAMPLES as f32 / area;
        let searched = 4. / (-0.9_f32.ln() * density);
        let radius = (f64::from(searched) / std::f64::consts::PI).sqrt() as f32;
        ray::cast(&mesh, &mut samples);
        Self { samples, tree, radius }
    }

    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }

    /// `calculate_point_visibility()`: that of the samples around, closer ones count more.
    pub fn at(&self, position: Point3) -> f32 {
        let near = self.tree.nearby(position, self.radius);
        if near.is_empty() {
            return 1.;
        }
        let (mut total, mut weights) = (0_f32, 0_f32);
        for i in near {
            let sample = &self.samples[i];
            let offset = sub(position, sample.position);
            let mut weight = self.radius - dot(offset, sample.normal).abs();
            weight += self.radius - norm(offset);
            total = weight.mul_add(sample.visibility, total);
            weights += weight;
        }
        total / weights
    }
}

/// `sample_its_uniform_parallel()`: points spread evenly over the surface, and its area.
fn sample(mesh: &[Triangle]) -> (Vec<Sample>, f32) {
    let mut area = 0_f32;
    // The last triangle for each sum of areas.
    let mut sums: Vec<(f64, usize)> = Vec::with_capacity(mesh.len());
    for (i, &[a, b, c]) in mesh.iter().enumerate() {
        let own = 0.5 * f64::from(norm(cross(sub(b, a), sub(c, a))));
        area = (f64::from(area) + own) as f32;
        let sum = f64::from(area);
        match sums.last_mut() {
            Some(last) if last.0 == sum => last.1 = i,
            _ => sums.push((sum, i)),
        }
    }
    if area.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater) {
        return (Vec::new(), area);
    }
    let mut random = Mt19937::new(SEED);
    let samples = std::iter::repeat_with(|| {
        let [at, u, v] = std::array::from_fn(|_| random.canonical());
        let at = at * f64::from(area);
        let (_, triangle) = sums[sums.partition_point(|&(sum, _)| sum <= at).min(sums.len() - 1)];
        let [a, b, c] = mesh[triangle];
        let u = u.sqrt();
        let weights = [1. - u, u * (1. - v), v * u].map(|w| w as f32);
        Sample {
            position: std::array::from_fn(|i| a[i] * weights[0] + b[i] * weights[1] + c[i] * weights[2]),
            normal: normalized(cross(sub(b, a), sub(c, b))),
            visibility: 1.,
        }
    });
    (samples.take(SAMPLES).collect(), area)
}
