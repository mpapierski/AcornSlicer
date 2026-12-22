//! Mesh data, STL parsing and the build-plate scene.
//!
//! This crate is pure Rust with no dependencies so it can be reused from a
//! wasm build or a headless slicer core.

mod bounds;
mod plate;
mod slice;
mod stl;
pub mod studio;

pub use bounds::Aabb;
pub use plate::{ObjectId, Plate, PlateObject};
pub use slice::{
    CheckedSections, Contour, GridSections, Layer, LayerSpan, MeshAudit, MeshHeight, OmittedPoint,
    PlaneSide, Polyline, SliceSettings, SlicedPlate, slice_mesh, slice_mesh_checked,
    slice_mesh_in_frame, slice_mesh_on, slice_plate, slice_plate_with,
};
pub use stl::{StlError, parse_stl, write_binary_stl};
pub use studio::{IndexedMesh, ObjectFrame};

use std::sync::Arc;

/// Studio's `coord_t` grid. Section points are whole numbers of 10 nm ticks.
pub const UNITS_PER_MM: std::num::NonZeroU32 = std::num::NonZeroU32::new(100_000).unwrap();

/// A point or direction in millimetres.
pub type Vec3 = [f32; 3];

/// A triangle soup: three vertices per triangle, plus one face normal each.
#[derive(Clone, Debug, Default)]
pub struct Mesh {
    /// `3 * triangle_count()` positions.
    pub positions: Vec<Vec3>,
    /// One unit-length normal per triangle (recomputed from the winding).
    pub normals: Vec<Vec3>,
    /// The connectivity that the import of a file left behind. Positions
    /// alone do not determine it.
    imported: Option<Arc<IndexedMesh>>,
}

impl PartialEq for Mesh {
    fn eq(&self, other: &Self) -> bool {
        self.positions == other.positions && self.normals == other.normals
    }
}

impl Mesh {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a triangle. The normal is computed from the counter-clockwise winding.
    pub fn push_triangle(&mut self, a: Vec3, b: Vec3, c: Vec3) {
        self.positions.extend_from_slice(&[a, b, c]);
        self.normals.push(face_normal(a, b, c));
    }

    /// The triangles of a repaired import, with its connectivity.
    pub(crate) fn from_import(surface: IndexedMesh) -> Self {
        let mut mesh = Self::new();
        mesh.positions.reserve_exact(3 * surface.triangles.len());
        mesh.normals.reserve_exact(surface.triangles.len());
        for [a, b, c] in surface.positions() {
            mesh.push_triangle(a, b, c);
        }
        mesh.imported = Some(Arc::new(surface));
        mesh
    }

    /// The connected surface that an imported file came with, unless the
    /// positions have changed since.
    pub fn imported(&self) -> Option<&Arc<IndexedMesh>> {
        self.imported.as_ref().filter(|s| s.positions().flatten().eq(self.positions.iter().copied()))
    }

    /// The connected surface to slice. Meshes built in memory pass through
    /// the same import as files.
    pub fn surface(&self) -> Arc<IndexedMesh> {
        self.imported()
            .cloned()
            .unwrap_or_else(|| Arc::new(IndexedMesh::import(&self.positions)))
    }

    pub fn triangle_count(&self) -> usize {
        self.positions.len() / 3
    }

    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    /// Axis-aligned bounds of all vertices, or `None` for an empty mesh.
    pub fn bounds(&self) -> Option<Aabb> {
        Aabb::from_points(self.positions.iter().copied())
    }

    /// Moves every vertex by `offset`.
    pub fn translate(&mut self, offset: Vec3) {
        let shared = self.imported.as_mut().map(|s| &mut Arc::make_mut(s).vertices);
        for p in self.positions.iter_mut().chain(shared.into_iter().flatten()) {
            p[0] += offset[0];
            p[1] += offset[1];
            p[2] += offset[2];
        }
    }

    /// An axis-aligned box from `min` to `max`, 12 triangles, outward normals.
    pub fn cuboid(min: Vec3, max: Vec3) -> Self {
        let [x0, y0, z0] = min;
        let [x1, y1, z1] = max;
        let v = [
            [x0, y0, z0],
            [x1, y0, z0],
            [x1, y1, z0],
            [x0, y1, z0],
            [x0, y0, z1],
            [x1, y0, z1],
            [x1, y1, z1],
            [x0, y1, z1],
        ];
        // Quads wound counter-clockwise seen from outside.
        let quads = [
            [0, 3, 2, 1], // bottom (-z)
            [4, 5, 6, 7], // top (+z)
            [0, 1, 5, 4], // front (-y)
            [2, 3, 7, 6], // back (+y)
            [1, 2, 6, 5], // right (+x)
            [3, 0, 4, 7], // left (-x)
        ];
        let mut mesh = Mesh::new();
        for [a, b, c, d] in quads {
            mesh.push_triangle(v[a], v[b], v[c]);
            mesh.push_triangle(v[a], v[c], v[d]);
        }
        mesh
    }
}

pub(crate) fn face_normal(a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let n = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if len > f32::EPSILON {
        [n[0] / len, n[1] / len, n[2] / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuboid_has_outward_normals() {
        let m = Mesh::cuboid([0.0; 3], [1.0; 3]);
        assert_eq!(m.triangle_count(), 12);
        let centre = [0.5f32; 3];
        for (i, n) in m.normals.iter().enumerate() {
            let p = m.positions[i * 3];
            let to_face = [p[0] - centre[0], p[1] - centre[1], p[2] - centre[2]];
            let d = to_face[0] * n[0] + to_face[1] * n[1] + to_face[2] * n[2];
            assert!(d > 0.0, "triangle {i} faces inward");
        }
    }
}
