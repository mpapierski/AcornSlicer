// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-21, of how Bambu Studio v02.09.02.62 places an STL
//! that is neither rotated nor scaled (Prusa Research, Bambu Lab and
//! contributors, AGPL-3.0): `ModelVolume::center_geometry_after_creation`
//! and `ModelObject::ensure_on_bed` (Model.cpp), the `PrintObject`
//! constructor (PrintObject.cpp), `trafo_centered` (Print.hpp) and
//! `transform_mesh_vertices_for_slicing` (TriangleMeshSlicer.cpp).
use super::IndexedMesh;
use crate::{Aabb, UNITS_PER_MM, Vec3};

/// `SCALING_FACTOR`. Its reciprocal is not exactly 100000.
const TICK: f64 = 0.00001;

/// The transform from the vertices of a part to the frame that Studio slices
/// in: XY in 1e-5 mm ticks around the part's centre, Z in mm above the bed.
#[derive(Clone, Copy, Debug)]
pub struct ObjectFrame {
    center: [f64; 3],
    to_layers: [f64; 3],
    translation: [f64; 3],
    center_offset: [i64; 2],
}

impl ObjectFrame {
    /// `bounds` are those of the imported mesh.
    pub fn new(bounds: Aabb) -> Self {
        let [min, max] = [bounds.min, bounds.max].map(|p| p.map(f64::from));
        let center: Vec3d = std::array::from_fn(|i| (min[i] + max[i]) / 2.);
        // The vertices move by a float vector, the volume back by a double.
        let restored = |p: Vec3| -> Vec3d {
            std::array::from_fn(|i| f64::from(p[i] - center[i] as f32) + center[i])
        };
        let (min, max) = (restored(bounds.min), restored(bounds.max));
        let center_offset = std::array::from_fn(|i| ((min[i] + max[i]) / 2. / TICK) as i64);
        let back = |i: usize| -(center_offset[i] as f64 * TICK);
        let to_layers = [back(0), back(1), -min[2]];
        Self {
            center,
            to_layers,
            translation: std::array::from_fn(|i| center[i] + to_layers[i]),
            center_offset,
        }
    }

    /// The offset of the volume.
    pub fn center(&self) -> [f64; 3] {
        self.center
    }

    /// The origin of this frame in ticks of the mesh's own XY.
    pub fn shift(&self) -> [i64; 2] {
        self.center_offset
    }

    /// `PrintObject::trafo_centered` after the volume's own offset.
    pub fn translation(&self) -> [f64; 3] {
        self.translation
    }

    /// The vertices after the transform of the part, before that of the object.
    pub fn placed(&self, mesh: &IndexedMesh) -> Vec<Vec3> {
        let center = self.center;
        let place = |v: f32, i: usize| (f64::from(v - center[i] as f32) + center[i]) as f32;
        mesh.vertices.iter().map(|p| std::array::from_fn(|i| place(p[i], i))).collect()
    }

    /// `PrintInstance::get_bounding_box()` in XY, for an instance at `offset`. `bounds` are those
    /// of the imported mesh. The offsets of volume and instance are added up before the vertices.
    pub fn instance_bounds(&self, bounds: Aabb, offset: [f64; 2]) -> [[f64; 2]; 2] {
        let place = |v: f32, i: usize| {
            f64::from(v - self.center[i] as f32) + (self.center[i] + offset[i])
        };
        [bounds.min, bounds.max].map(|p| std::array::from_fn(|i| place(p[i], i)))
    }

    /// `ModelObject::bounding_box().max.z()` of the part on the bed.
    pub fn height(&self, bounds: Aabb) -> f64 {
        let center = self.center[2];
        f64::from(bounds.max[2] - center as f32) + center + self.to_layers[2]
    }

    /// The size in Z of `transformed_bounding_box()`, whose ends move to the frame of the layers
    /// before one is taken from the other.
    pub fn depth(&self, bounds: Aabb) -> f64 {
        let place = |v: f32| f64::from(v - self.center[2] as f32) + self.translation[2];
        place(bounds.max[2]) - place(bounds.min[2])
    }

    /// What `PrintObject::max_z()` and `PrintObject::height()` have in units: where the part ends
    /// above the bed, and its size in Z before it is put there.
    pub fn top_and_size(&self, bounds: Aabb) -> [f64; 2] {
        let place = |v: f32, by: f64| f64::from(v - self.center[2] as f32) + by;
        let size = place(bounds.max[2], self.center[2]) - place(bounds.min[2], self.center[2]);
        [place(bounds.max[2], self.translation[2]), size]
    }

    /// `PrintObject::trafo_centered`: moves placed vertices to the frame of the layers.
    pub fn to_layers(&self) -> [f64; 3] {
        self.to_layers
    }

    /// The vertices handed to the facet slicer, `lift` mm above the bed.
    pub fn transform(&self, mesh: &IndexedMesh, lift: f64) -> Vec<Vec3> {
        let rise = (self.translation[2] + lift) as f32;
        self.transform_with(mesh, |center, z| (z - center) + rise)
    }

    /// The same XY, but `z` only moves up by `rise`. Studio has no such mode.
    pub(crate) fn transform_xy(&self, mesh: &IndexedMesh, rise: f32) -> Vec<Vec3> {
        self.transform_with(mesh, |_, z| z + rise)
    }

    fn transform_with(&self, mesh: &IndexedMesh, z: impl Fn(f32, f32) -> f32) -> Vec<Vec3> {
        let scale = 1. / TICK;
        let center = self.center.map(|v| v as f32);
        let move_by = [0, 1].map(|i| (self.translation[i] * scale) as f32);
        let xy = |p: Vec3, i: usize| (p[i] - center[i]) * scale as f32 + move_by[i];
        mesh.vertices
            .iter()
            .map(|&p| [xy(p, 0), xy(p, 1), z(center[2], p[2])])
            .collect()
    }
}

type Vec3d = [f64; 3];

const _: () = assert!(UNITS_PER_MM.get() == 100_000);
