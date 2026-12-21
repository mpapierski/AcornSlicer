// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, SeamPlacer.cpp
//! (compute_global_occlusion, raycast_visibility, calculate_point_visibility)
//! and src/libslic3r/TriangleSetSampling.cpp (sample_its_uniform_parallel).
//! Use the same collapsed occlusion mesh for sampling and ray casting.
//! The ray tree and area CDF are transient. Only the spatially partitioned
//! samples, search radius and query origin survive in the object cache.
mod collapse;
mod ray;
mod sampling;

use crate::stages::Source;
use glam::{DVec3, Vec3};
use mesh::{Aabb, Mesh};
use pipeline::{Result, Stage};
use std::hash::{Hash, Hasher};

const COUNT: usize = 30_000;
const FACE_TARGET: usize = 16_000;

// ModelVolume::center_geometry_after_creation subtracts a float vector
// from the mesh. its_transform adds the double translation back and only
// then stores the vertex as a float. This precedes short-edge collapse.
fn volume_shift(bounds: Aabb) -> DVec3 {
    let wide = |p| Vec3::from_array(p).as_dvec3();
    (wide(bounds.min) + wide(bounds.max)) * 0.5
}

fn restore(p: Vec3, shift: DVec3) -> Vec3 {
    ((p - shift.as_vec3()).as_dvec3() + shift).as_vec3()
}

// PrintObject::trafo_centered translates the *reduced* mesh in XY.
// The raw bounding box comes from the full transformed volume. Z stays
// in the source frame so a Z edit only changes the layer queries.
fn query_origin(bounds: Aabb) -> DVec3 {
    let shift = volume_shift(bounds);
    let local = |p| (Vec3::from_array(p) - shift.as_vec3()).as_dvec3();
    let center = (local(bounds.min) + local(bounds.max)) * 0.5 + shift;
    // Point::new_scale truncates on Studio's 10 nm grid.
    let grid = |v: f64| (v / 1e-5) as i64 as f64 * 1e-5;
    DVec3::new(grid(center.x), grid(center.y), 0.)
}

fn occlusion_mesh(source: &Source) -> (Mesh, DVec3) {
    let Some(bounds) = source.bounds else {
        return (Mesh::new(), DVec3::ZERO);
    };
    let origin = query_origin(bounds);
    let mut mesh = collapse::proxy(&source.mesh, FACE_TARGET).unwrap_or_else(|| {
        let shift = volume_shift(bounds);
        let mut mesh = (*source.mesh).clone();
        for p in &mut mesh.positions {
            *p = restore((*p).into(), shift).to_array();
        }
        mesh
    });
    for p in &mut mesh.positions {
        *p = (Vec3::from_array(*p).as_dvec3() - origin)
            .as_vec3()
            .to_array();
    }
    (mesh, origin)
}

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
    origin: DVec3,
    pub radius_mm: f32,
}

impl Hash for Visibility {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.origin.to_array().map(f64::to_bits).hash(state);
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
        self.samples.iter().map(|s| {
            let position = (s.position.as_dvec3() + self.origin).as_vec3();
            (position.to_array(), s.normal.to_array(), s.visibility)
        })
    }

    pub fn at(&self, position_mm: [f32; 3]) -> f32 {
        self.at_source(position_mm.map(f64::from))
    }

    pub(super) fn at_source(&self, position_mm: [f64; 3]) -> f32 {
        let mut sum = [0., 0.];
        let point = (DVec3::from_array(position_mm) - self.origin).as_vec3();
        collect(&self.samples, 0, point, self.radius_mm, &mut sum);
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
    const VERSION: u32 = 5;

    fn settings(&self) -> String {
        format!("{COUNT} surface samples · {FACE_TARGET} face target · 5×5 hemisphere")
    }

    fn run(&self, source: &Source) -> Result<Visibility> {
        let (mesh, origin) = occlusion_mesh(source);
        let (mut samples, area) = sampling::surface(&mesh)?;
        if samples.is_empty() {
            return Ok(Visibility {
                samples,
                origin,
                radius_mm: 0.,
            });
        }
        ray::cast(&mesh, &mut samples);
        partition(&mut samples, 0);
        let density = COUNT as f32 / area;
        let area_mm2 = 4. / (-0.9_f32.ln() * density);
        let radius_mm = (f64::from(area_mm2) / std::f64::consts::PI).sqrt() as f32;
        Ok(Visibility {
            samples,
            origin,
            radius_mm,
        })
    }

    fn bytes(out: &Visibility) -> usize {
        size_of::<Visibility>() + out.samples.capacity() * size_of::<Sample>()
    }
}

#[test]
fn volume_and_object_transforms_round_at_distinct_steps() {
    let mesh = Mesh::cuboid([0.1, -12., 50.], [2.1, -8., 54.]);
    let bounds = mesh.bounds().unwrap();
    let min = Vec3::from_array(bounds.min);
    // The volume transform restores 0.1000000685 mm. Adding the rounded
    // shift instead gives 0.1000000238 and a different centred vertex.
    assert_eq!(restore(min, volume_shift(bounds)).x.to_bits(), 0x3dcc_ccd6);
    let source = Source::new(mesh.into());
    let (temporary, origin) = occlusion_mesh(&source);
    assert_eq!(origin, DVec3::new(1.1, -9.99999, 0.));
    assert_eq!(temporary.positions[0][0].to_bits(), 0xbf7f_ffff);
    assert_eq!(temporary.positions[0][2], 50.);
    assert_eq!(source.mesh.positions[0], bounds.min);
}

#[test]
fn visibility_queries_and_diagnostics_use_the_same_source_coordinates() {
    let field = Visibility {
        samples: vec![Sample {
            position: Vec3::new(0.5, 0.25, 4.),
            normal: Vec3::Z,
            visibility: 0.25,
        }],
        origin: DVec3::new(-8., 20., 0.),
        radius_mm: 0.5,
    };
    let (point, _, seen) = field.samples().next().unwrap();
    assert_eq!(point, [-7.5, 20.25, 4.]);
    assert_eq!(field.at(point), seen);
    assert_eq!(field.at([0.5, 0.25, 4.]), 1.);
}
