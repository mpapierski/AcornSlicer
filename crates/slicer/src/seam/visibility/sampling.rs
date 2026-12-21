// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62,
//! src/libslic3r/TriangleSetSampling.cpp. Sample triangles proportional
//! to area, then use square-root barycentric sampling within a triangle.
use super::{COUNT, Sample};
use glam::Vec3;
use mesh::Mesh;
use pipeline::Result;

pub(super) fn surface(mesh: &Mesh) -> Result<(Vec<Sample>, f32)> {
    let (triangles, extra) = mesh.positions.as_chunks::<3>();
    if !extra.is_empty() {
        return Err("Incomplete triangle in seam visibility mesh".into());
    }
    let mut total = 0_f32;
    let mut cdf = Vec::with_capacity(triangles.len());
    for &tri in triangles {
        let [a, b, c] = tri.map(Vec3::from);
        // Studio accumulates in float before looking up a double-precision sample.
        total += 0.5 * (b - a).cross(c - a).length();
        cdf.push(total);
    }
    if !total.is_finite() {
        return Err("Non-finite mesh area in seam visibility".into());
    }
    if total == 0. {
        return Ok((vec![], 0.));
    }
    let mut random = studio_random();
    let mut samples = Vec::with_capacity(COUNT);
    for _ in 0..COUNT {
        let target = random() * f64::from(total);
        let index = cdf.partition_point(|&area| f64::from(area) <= target);
        let [a, b, c] = triangles[index].map(Vec3::from);
        let u = random().sqrt();
        let v = random();
        samples.push(Sample {
            position: a * (1. - u) as f32 + b * (u * (1. - v)) as f32 + c * (v * u) as f32,
            normal: (b - a)
                .cross(c - b)
                .try_normalize()
                .unwrap_or_else(|| (b - a).cross(c - a).normalize()),
            visibility: 1.,
        });
    }
    Ok((samples, total))
}

// std::mt19937_64 with the seed in sample_its_uniform_parallel. Keep the
// random stream independent of the thread count and Rust library versions.
fn studio_random() -> impl FnMut() -> f64 {
    let mut word = words();
    move || (word() >> 11) as f64 / (1_u64 << 53) as f64
}

pub(super) fn words() -> impl FnMut() -> u64 {
    const N: usize = 312;
    let mut state = [0_u64; N];
    state[0] = 27_644_437;
    for i in 1..N {
        let p = state[i - 1];
        state[i] = (p ^ (p >> 62))
            .wrapping_mul(6364136223846793005)
            .wrapping_add(i as u64);
    }
    let mut i = 0;
    move || {
        const LOW: u64 = (1 << 31) - 1;
        let x = (state[i] & !LOW) | (state[(i + 1) % N] & LOW);
        let mut y = state[(i + N / 2) % N] ^ (x >> 1);
        if x & 1 != 0 {
            y ^= 0xb5026f5aa96619e9;
        }
        state[i] = y;
        i = (i + 1) % N;
        y ^= (y >> 29) & 0x5555555555555555;
        y ^= (y << 17) & 0x71d67fffeda60000;
        y ^= (y << 37) & 0xfff7eee000000000;
        y ^= y >> 43;
        y
    }
}

#[test]
fn seeded_stream_matches_cpp_sampling_across_twists() {
    // std::mt19937_64{27644437}, std::uniform_real_distribution<double>
    for (i, value) in std::iter::repeat_with(studio_random()).take(90_000).enumerate() {
        let expected = match i {
            0 => 0.9362776051600223,
            312 => 0.6671283776682541,
            89_999 => 0.5124575310983679,
            _ => continue,
        };
        assert!((value - expected).abs() <= f64::EPSILON);
    }
}
