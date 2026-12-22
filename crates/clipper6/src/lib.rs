// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio's polygon kernel: Clipper 6 as libslic3r compiles it, `ClipperUtils` and
//! the geometry types they work on. Results equal those of the C++ to the last unit,
//! including the order of rings, the first point of each and the nesting of a `PolyTree`.
//! `oracle/` holds the harness that compares both.
//!
//! clang contracts `a * b + c` within one expression into a fused multiply-add on arm64.
//! `mul_add` appears exactly where the C++ does so; writing one of these expressions
//! differently changes results.
#![forbid(unsafe_code)]

pub mod bounding_box;
pub mod clipper;
pub mod clipper_utils;
pub mod clipper_z_utils;
pub mod ex_polygon;
mod kd_tree;
pub mod line;
pub mod multi_point;
pub mod offset;
pub mod point;
pub mod polygon;
pub mod polyline;
pub mod polytree;
pub mod shortest_path;
pub mod sort;

pub use bounding_box::BoundingBox;
pub use clipper::{ClipType, Clipper, Path, Paths, PolyFillType, PolyType};
pub use clipper_utils::*;
pub use ex_polygon::{ExPolygon, ExPolygons, expolygons_simplify};
pub use line::{Line, Lines};
pub use offset::{ClipperOffset, EndType, JoinType};
pub use point::{EPSILON, IntPoint, Point, SCALED_EPSILON, SCALING_FACTOR, ZPoint};
pub use polygon::{Polygon, Polygons, polygons_simplify};
pub use polyline::{Polyline, Polylines};
pub use polytree::{PolyNode, PolyTree};
