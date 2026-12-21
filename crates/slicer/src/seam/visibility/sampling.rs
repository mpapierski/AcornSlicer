// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62,
//! src/libslic3r/TriangleSetSampling.cpp. Sample triangles proportional
//! to area, then use square-root barycentric sampling within a triangle.
use super::{COUNT, Sample, cross, length, unit};
use glam::Vec3;
use mesh::Mesh;
use pipeline::Result;

pub(super) fn surface(mesh: &Mesh) -> Result<(Vec<Sample>, f32)> {
    let (triangles, extra) = mesh.positions.as_chunks::<3>();
    if !extra.is_empty() {
        return Err("Incomplete triangle in seam visibility mesh".into());
    }
    let mut total = 0_f32;
    let mut cdf: Vec<(f32, usize)> = Vec::with_capacity(triangles.len());
    for (i, &tri) in triangles.iter().enumerate() {
        let [a, b, c] = tri.map(Vec3::from);
        // Studio accumulates in float before looking up a double-precision sample.
        total += 0.5 * length(cross(b - a, c - a));
        // TriangleSetSampling.cpp assigns into a map keyed by the rounded
        // running area. A repeated key belongs to the last face at that key.
        if let Some((area, index)) = cdf.last_mut()
            && *area == total
        {
            *index = i;
        } else {
            cdf.push((total, i));
        }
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
        let entry = cdf.partition_point(|&(area, _)| f64::from(area) <= target);
        let index = cdf[entry].1;
        let [a, b, c] = triangles[index].map(Vec3::from);
        let u = random().sqrt();
        let v = random();
        samples.push(Sample {
            position: a * (1. - u) as f32 + b * (u * (1. - v)) as f32 + c * (v * u) as f32,
            normal: unit(cross(b - a, c - b)),
            visibility: 1.,
        });
    }
    Ok((samples, total))
}

#[test]
fn repeated_cumulative_area_uses_the_last_face_and_keeps_finite_normals() {
    for (height, normal) in [(1e-8, Vec3::Z), (0., Vec3::ZERO)] {
        let mut mesh = Mesh::new();
        mesh.push_triangle([0.; 3], [2., 0., 0.], [0., 1., 0.]);
        mesh.push_triangle([10., 0., 0.], [11., 0., 0.], [12., height, 0.]);
        let (mut samples, area) = surface(&mesh).unwrap();
        assert_eq!(area, 1.);
        assert_eq!(samples.len(), COUNT);
        assert!(
            samples
                .iter()
                .all(|s| s.position.x > 9.99 && s.normal == normal)
        );
        if height == 0. {
            super::ray::cast(&mesh, &mut samples);
            assert!(samples.iter().all(|s| s.visibility == 1.));
        }
    }
}

// std::mt19937_64 with the seed in sample_its_uniform_parallel. Keep the
// random stream independent of the thread count and Rust library versions.
fn studio_random() -> impl FnMut() -> f64 {
    let mut word = words();
    move || (word() >> 11) as f64 / (1_u64 << 53) as f64
}

pub(super) fn words() -> impl FnMut() -> u64 {
    crate::mt19937::words(27_644_437)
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
