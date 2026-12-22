// SPDX-License-Identifier: AGPL-3.0-only
//! Lines of varying width between outlines: Arachne, by Kuipers et al., as Bambu Studio
//! v02.09.02.62 has it in src/libslic3r/Arachne (Ultimaker, Prusa Research, Bambu Lab and
//! contributors). Only narrow solid infill uses it here; walls are classic.
mod beading;
mod build;
mod graph;
mod grid;
mod lines;
pub mod order;
mod outline;
mod segments;
mod transitions;

use crate::flow::rounded_width;
use crate::thick::ThickPolyline;
use clipper6::{Point, Polygon, Polyline, SCALING_FACTOR};
use std::f32::consts::PI;

/// `scaled<coord_t>()`.
const fn scaled(mm: f64) -> i32 {
    (mm / SCALING_FACTOR) as i32
}

/// `meshfix_maximum_resolution`, `_deviation` and `_extrusion_area_deviation`.
const MAX_RESOLUTION: i32 = scaled(0.5);
const MAX_DEVIATION: i32 = scaled(0.025);
const MAX_AREA_DEVIATION: i64 = scaled(2.) as i64;

fn dot(a: Point, b: Point) -> i64 {
    i64::from(a.x) * i64::from(b.x) + i64::from(a.y) * i64::from(b.y)
}

fn squared_norm(p: Point) -> i64 {
    dot(p, p)
}

/// `cast<int64_t>().norm()`, which truncates.
fn norm(p: Point) -> i64 {
    (squared_norm(p) as f64).sqrt() as i64
}

/// `shorter_then()`: not longer than `length`.
fn is_shorter(p: Point, length: i32) -> bool {
    p.x.abs() <= length
        && p.y.abs() <= length
        && squared_norm(p) <= i64::from(length) * i64::from(length)
}

/// `normal()`: `p` with the length changed to `length`.
fn normal(p: Point, length: i32) -> Point {
    match norm(p) {
        ..1 => Point { x: length, y: 0 },
        size => build::scaled_by(p, length.into(), size),
    }
}

/// `ExtrusionJunction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Junction {
    pub p: Point,
    pub w: i32,
    pub inset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtrusionLine {
    /// Counted from the outline.
    pub inset: usize,
    /// Whether it is the middle bead between two outlines.
    pub is_odd: bool,
    pub is_closed: bool,
    pub junctions: Vec<Junction>,
}

impl ExtrusionLine {
    /// `to_thick_polyline()`.
    pub fn to_thick_polyline(&self) -> ThickPolyline {
        let points: Vec<_> = self.junctions.iter().map(|junction| junction.p).collect();
        let widths = self.junctions.windows(2).flat_map(|w| [w[0].w, w[1].w]);
        ThickPolyline {
            line: Polyline::from(points),
            width: widths.map(f64::from).collect(),
            endpoints: [false; 2],
        }
    }
}

/// `WallToolPathsParams`: shares of the nozzle diameter, in millimetres and degrees.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    min_bead: f32,
    min_feature: f32,
    transition_length: f32,
    transitioning_angle: f32,
    filter_deviation: f32,
}

impl Params {
    /// What the concentric fillers use for a nozzle.
    pub fn of_nozzle(diameter: f32) -> Self {
        let share = |share: f64| (share * f64::from(diameter)) as f32;
        Self {
            min_bead: share(0.85),
            min_feature: share(0.25),
            transition_length: share(1.),
            transitioning_angle: 10.,
            filter_deviation: share(0.25),
        }
    }
}

/// `scaled<coord_t>()` of a single-precision number.
fn scaled_single(mm: f32) -> i32 {
    (mm / SCALING_FACTOR as f32) as i32
}

/// `WallToolPaths::generate()`: lines of each inset, from the outline inwards. `bead_width`
/// is the spacing of full beads and `height` that of the layer in millimetres.
pub fn tool_paths(
    outline: &[Polygon],
    bead_width: i32,
    insets: i32,
    height: f32,
    params: &Params,
) -> Vec<Vec<ExtrusionLine>> {
    let outline = outline::prepare(outline, bead_width);
    if clipper6::polygon::area(&outline) <= 0. {
        return Vec::new();
    }
    let width = rounded_width(bead_width as f32 * SCALING_FACTOR as f32, height);
    let angle = PI * params.transitioning_angle / 180.;
    let transition_length = scaled_single(params.transition_length);
    let strategy = beading::Strategy::new(&beading::Setup {
        width: bead_width,
        extrusion_width: width.into(),
        transition_length,
        transitioning_angle: angle.into(),
        min_feature: scaled_single(params.min_feature),
        min_bead: scaled_single(params.min_bead),
        max_count: 2 * insets,
    });
    let steps = build::Steps { transitioning_angle: angle.into(), length: scaled(0.8) };
    let Some(mut graph) = build::build(&outline, &steps) else { return Vec::new() };
    transitions::place(&mut graph, &strategy, scaled_single(params.filter_deviation));
    let insets = segments::generate(&mut graph, &strategy, transition_length);
    lines::finish(insets, bead_width)
}
