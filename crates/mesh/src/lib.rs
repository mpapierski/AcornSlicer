//! Mesh data, STL parsing and the build-plate scene.
//!
//! This crate is pure Rust with no dependencies so it can be reused from a
//! wasm build or a headless slicer core.

mod bounds;
mod plate;
mod slice;
mod stl;

pub use bounds::Aabb;
pub use plate::{ObjectId, Plate, PlateObject};
pub use slice::{
    CheckedSections, Contour, GridOrigin, GridSections, Layer, LayerSpan, MeshAudit, OmittedPoint,
    PlaneSide, Polyline, SliceSettings, SlicedPlate, slice_mesh, slice_mesh_checked,
    slice_mesh_in_frame, slice_mesh_on, slice_mesh_with_detail, slice_mesh_with_grid,
    slice_mesh_with_grid_at, slice_plate, slice_plate_with,
};
pub use stl::{StlError, parse_stl, write_binary_stl};

/// A point or direction in millimetres.
pub type Vec3 = [f32; 3];

/// A triangle soup: three vertices per triangle, plus one face normal each.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    /// `3 * triangle_count()` positions.
    pub positions: Vec<Vec3>,
    /// One unit-length normal per triangle (recomputed from the winding).
    pub normals: Vec<Vec3>,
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
        for p in &mut self.positions {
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
