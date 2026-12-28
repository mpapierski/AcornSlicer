// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62's slicing algorithms on its own types and units. Each function
//! returns what Studio returns for the same input, including order and start points. The DAG
//! stages in `slicer` call them. `examples/parity.rs` compares them with Studio's own state.
//!
//! clang contracts `a * b + c` within one expression to a fused multiply-add on arm64, but
//! not across Eigen's operators. `mul_add` appears exactly where the C++ is contracted.
#![forbid(unsafe_code)]

pub mod aabb_lines;
pub mod arachne;
pub mod arcs;
pub mod arrange;
pub mod bridge_direction;
pub mod brim;
pub mod clearance;
pub mod cooling;
mod clip2;
mod crossing;
mod edge_grid;
pub mod elephant_foot;
pub mod estimate;
pub mod expansion;
pub mod external;
pub mod extrusion;
pub mod fill;
pub mod flow;
pub mod horizontal_shells;
pub mod infill_bridges;
pub mod labels;
pub mod medial_axis;
pub mod motion;
pub mod order;
pub mod overhang;
mod random;
pub mod seam;
pub mod slices;
pub mod speed;
pub mod surfaces;
pub mod thick;
mod track;
pub mod voronoi;
pub mod walls;

pub use flow::Flow;

/// `scale_()`: millimetres to units, still a floating-point number.
pub fn scale(mm: f64) -> f64 {
    mm / clipper6::SCALING_FACTOR
}

/// `unscale<double>()`.
pub fn unscale(units: f64) -> f64 {
    units * clipper6::SCALING_FACTOR
}
