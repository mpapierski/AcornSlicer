// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, SeamPlacer.cpp
//! (compute_global_occlusion, raycast_visibility, calculate_point_visibility)
//! and src/libslic3r/TriangleSetSampling.cpp (sample_its_uniform_parallel).
//! Use the same collapsed occlusion mesh for sampling and ray casting.
//! The ray tree and area CDF are transient. Only the spatially partitioned
//! samples and search radius survive in the object cache.
mod collapse;
mod ray;
mod sampling;

use crate::stages::Source;
use glam::Vec3;
use pipeline::{Result, Stage};
use std::hash::{Hash, Hasher};

const COUNT: usize = 30_000;
const FACE_TARGET: usize = 16_000;

// Eigen reduces the three coefficients as x + (y + z). Close scores
// can change the retained endpoint, and with it all later collapses.
fn dot(a: Vec3, b: Vec3) -> f32 {
    a.x * b.x + (a.y * b.y + a.z * b.z)
}

fn length(v: Vec3) -> f32 {
    dot(v, v).sqrt()
}

fn unit(v: Vec3) -> Vec3 {
    let n = length(v);
    if n > 0. { v / n } else { Vec3::ZERO }
}

// Match the fused multiply-subtract in arm64 Clang's scalar cross
// product expressions even on targets without native FMA.
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(
        a.y.mul_add(b.z, -a.z * b.y),
        a.z.mul_add(b.x, -a.x * b.z),
        a.x.mul_add(b.y, -a.y * b.x),
    )
}

struct Sample {
    position: Vec3,
    normal: Vec3,
    visibility: f32,
}

/// Object-local visibility field. The median of each sub-slice is a k-d
/// tree node. Alternating split axes require no stored child pointers.
pub struct Visibility {
    samples: Vec<Sample>,
    pub radius_mm: f32,
}

impl Hash for Visibility {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.radius_mm.to_bits().hash(state);
        self.samples.len().hash(state);
        for s in &self.samples {
            s.position.to_array().map(super::bits).hash(state);
            s.normal.to_array().map(super::bits).hash(state);
            s.visibility.to_bits().hash(state);
        }
    }
}

impl Visibility {
    /// Source-space position (mm), outward normal and visible fraction.
    pub fn samples(&self) -> impl ExactSizeIterator<Item = ([f32; 3], [f32; 3], f32)> + '_ {
        self.samples
            .iter()
            .map(|s| (s.position.to_array(), s.normal.to_array(), s.visibility))
    }

    pub fn at(&self, position_mm: [f32; 3]) -> f32 {
        let mut sum = [0., 0.];
        collect(&self.samples, 0, position_mm.into(), self.radius_mm, &mut sum);
        if sum[1] > 0. {
            (sum[0] / sum[1]).clamp(0., 1.)
        } else {
            1.
        }
    }
}

fn partition(samples: &mut [Sample], axis: usize) {
    if samples.len() <= 1 {
        return;
    }
    let (left, _, right) = samples.select_nth_unstable_by(samples.len() / 2, |a, b| {
        a.position[axis].total_cmp(&b.position[axis])
    });
    let next = (axis + 1) % 3;
    partition(left, next);
    partition(right, next);
}

fn collect(samples: &[Sample], axis: usize, p: Vec3, radius: f32, sum: &mut [f32; 2]) {
    if samples.is_empty() {
        return;
    }
    let (left, rest) = samples.split_at(samples.len() / 2);
    let sample = &rest[0];
    let d = p - sample.position;
    if dot(d, d) < radius * radius {
        let weight = radius - dot(d, sample.normal).abs() + (radius - length(d));
        sum[0] += weight * sample.visibility;
        sum[1] += weight;
    }
    let next = (axis + 1) % 3;
    if d[axis] < radius {
        collect(left, next, p, radius, sum);
    }
    if d[axis] > -radius {
        collect(&rest[1..], next, p, radius, sum);
    }
}

#[derive(Hash)]
pub(super) struct SampleMesh;

impl Stage for SampleMesh {
    type Input = Source;
    type Output = Visibility;
    const NAME: &'static str = "Seam visibility";
    const VERSION: u32 = 3;

    fn settings(&self) -> String {
        format!("{COUNT} surface samples · {FACE_TARGET} face target · 5×5 hemisphere")
    }

    fn run(&self, source: &Source) -> Result<Visibility> {
        let reduced = collapse::proxy(&source.mesh, FACE_TARGET);
        let mesh = reduced.as_ref().unwrap_or(&source.mesh);
        let (mut samples, area) = sampling::surface(mesh)?;
        if samples.is_empty() {
            return Ok(Visibility {
                samples,
                radius_mm: 0.,
            });
        }
        ray::cast(mesh, &mut samples);
        partition(&mut samples, 0);
        let density = COUNT as f32 / area;
        let area_mm2 = 4. / (-0.9_f32.ln() * density);
        let radius_mm = (f64::from(area_mm2) / std::f64::consts::PI).sqrt() as f32;
        Ok(Visibility { samples, radius_mm })
    }

    fn bytes(out: &Visibility) -> usize {
        size_of::<Visibility>() + out.samples.capacity() * size_of::<Sample>()
    }
}
