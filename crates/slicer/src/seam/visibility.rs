// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, SeamPlacer.cpp
//! (compute_global_occlusion, raycast_visibility, calculate_point_visibility)
//! and src/libslic3r/TriangleSetSampling.cpp (sample_its_uniform_parallel).
//! Keep the full positive triangle soup instead of collapsing short edges.
//! The ray tree and area CDF are transient. Only the spatially partitioned
//! samples and search radius survive in the object cache.
mod ray;
mod sampling;

use crate::stages::Source;
use glam::Vec3;
use pipeline::{Result, Stage};
use std::hash::{Hash, Hasher};

const COUNT: usize = 30_000;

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
    if d.length_squared() < radius * radius {
        let weight = radius - d.dot(sample.normal).abs() + (radius - d.length());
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

    fn settings(&self) -> String {
        format!("{COUNT} surface samples · 5×5 hemisphere")
    }

    fn run(&self, source: &Source) -> Result<Visibility> {
        let (mut samples, area) = sampling::surface(&source.mesh)?;
        if samples.is_empty() {
            return Ok(Visibility {
                samples,
                radius_mm: 0.,
            });
        }
        ray::cast(&source.mesh, &mut samples);
        partition(&mut samples, 0);
        let density = COUNT as f32 / area;
        let radius_mm = (4. / (-0.9_f32.ln() * density * std::f32::consts::PI)).sqrt();
        Ok(Visibility { samples, radius_mm })
    }

    fn bytes(out: &Visibility) -> usize {
        size_of::<Visibility>() + out.samples.capacity() * size_of::<Sample>()
    }
}
