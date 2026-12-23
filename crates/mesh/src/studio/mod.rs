// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio's path from an STL file to the closed loops of a slice.
//!
//! Every step keeps Studio's order of operations, precision and output order.
//! `crates/mesh/oracle` compiles the original sources and compares each step.
//! Where a compiler contracted a product and a sum of one C++ expression,
//! the port says `mul_add`. Eigen's reductions cross function boundaries and
//! are not contracted.
mod admesh;
mod frame;
mod its;
mod layers;
mod sections;
mod sort;

pub use admesh::{Facet, ImportStats, Neighbors, StlFile};
pub use frame::ObjectFrame;
pub use its::{IndexedMesh, SurfaceStats};
pub use layers::LayerHeights;
pub use sections::{Line, Ring, Section, cut_lines, make_loops};
pub use sort::sort_by;

use crate::Vec3;

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

/// Eigen reduces three coefficients as `x + (y + z)`.
fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + (a[1] * b[1] + a[2] * b[2])
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    let minor = |i: usize, j: usize| a[i].mul_add(b[j], -(a[j] * b[i]));
    [minor(1, 2), minor(2, 0), minor(0, 1)]
}

/// `stl_calculate_normal`
fn facet_normal(v: &[Vec3; 3]) -> Vec3 {
    cross(sub(v[1], v[0]), sub(v[2], v[0]))
}
