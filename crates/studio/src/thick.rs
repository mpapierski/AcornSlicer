// SPDX-License-Identifier: AGPL-3.0-only
//! Lines of varying width: Bambu Studio v02.09.02.62, `ThickPolyline` of
//! src/libslic3r/Polyline.hpp and VariableWidth.cpp (Prusa Research, Bambu Lab and
//! contributors).
use crate::crossing::CLEARED_WHEN_FREED;
use crate::extrusion::{Entity, Loop, Path, Role, loop_role};
use crate::{Flow, scale};
use clipper6::{Line, Point, Polyline, SCALED_EPSILON, SCALING_FACTOR};
use std::f64::consts::PI;
use std::hash::{Hash, Hasher};
use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThickPolyline {
    pub line: Polyline,
    /// Widths at both ends of every segment.
    pub width: Vec<f64>,
    /// Whether the first and the last point end the skeleton there.
    pub endpoints: [bool; 2],
}

impl Hash for ThickPolyline {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { line, width, endpoints } = self;
        (line, endpoints).hash(h);
        width.iter().for_each(|width| width.to_bits().hash(h));
    }
}

impl ThickPolyline {
    pub fn reverse(&mut self) {
        self.line.points.reverse();
        self.width.reverse();
        self.endpoints.reverse();
    }

    pub fn first_point(&self) -> Point {
        self.line.points[0]
    }

    pub fn last_point(&self) -> Point {
        self.line.points[self.line.points.len() - 1]
    }

    pub(crate) fn lines(&self) -> Vec<ThickLine> {
        let widths = self.width.as_chunks::<2>().0.iter().copied();
        let line = |(line, width)| ThickLine { line, width, floating: false };
        self.line.lines().into_iter().zip(widths).map(line).collect()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ThickLine {
    pub line: Line,
    pub width: [f64; 2],
    /// Whether both ends hang over sparse infill.
    pub floating: bool,
}

/// Lines of about the same width.
pub(crate) struct Run {
    pub lines: Range<usize>,
    /// The flag of the line that follows, as it was before it was cut, or of the last one.
    pub floating: bool,
}

/// Bytes of a `FloatingThickline`.
const STUDIO_LINE_SIZE: usize = 40;

/// Path of the given spacing: `flow.with_width(unscale(w) + height * (1 - PI / 4))`.
pub(crate) fn path_of(polyline: Polyline, role: Role, flow: &Flow, spacing: f64) -> Path {
    let spacing = spacing as f32 * SCALING_FACTOR as f32;
    let width = flow.height.mul_add((1. - 0.25 * PI) as f32, spacing);
    let flow = Flow { nozzle: flow.nozzle, bridge: flow.bridge, ..Flow::new(width, flow.height, 0.) };
    Path::new(role, polyline, flow.mm3_per_mm(), flow.width, flow.height)
}

/// Cuts the lines that taper by more than `tolerance`, and splits them all into runs whose
/// width stays within it from the extremes so far.
pub(crate) fn runs(lines: &mut Vec<ThickLine>, tolerance: f32) -> Vec<Run> {
    let tolerance = f64::from(tolerance);
    let mut capacity = lines.len();
    let mut out = Vec::new();
    let mut start = 0;
    let (mut max_width, mut min_width) = (0., 0.);
    let mut i = 0;
    while i < lines.len() {
        let ThickLine { line, width: [a, b], .. } = lines[i];
        if i == 0 {
            (max_width, min_width) = (a, a);
        }
        let length = line.length();
        if length < SCALED_EPSILON {
            i += 1;
            continue;
        }
        if f64::max((max_width - b).abs(), (min_width - b).abs()) > tolerance {
            if start != i {
                out.push(Run { lines: start..i, floating: lines[i].floating });
            }
            start = i;
            (max_width, min_width) = (a, a);
            let taper = (a - b).abs();
            if taper > tolerance {
                let segments = (taper / tolerance).ceil() as u32;
                let step = length / f64::from(segments);
                let direction = (line.b - line.a).cast().normalized();
                let mut from = (line.a, a);
                // Studio looks at the flag through a reference into its vector, after it took
                // the line out: that is the next line, unless this one was the last. Once the
                // vector has grown, it is freed memory, which macOS clears up to 1024 bytes.
                let mut floating = lines.get(i + 1).unwrap_or(&lines[i]).floating;
                let mut count = lines.len() - 1;
                let mut cut = |j: u32| {
                    let at = f64::from(j) * step;
                    let to = if j == segments {
                        (line.b, b)
                    } else {
                        ((line.a.cast() + direction * at).trunc(), a + at * (b - a) / length)
                    };
                    let line = Line::new(from.0, to.0);
                    let width = [from.1, to.1];
                    from = to;
                    let piece = ThickLine { line, width, floating };
                    if count == capacity {
                        floating &= capacity * STUDIO_LINE_SIZE > CLEARED_WHEN_FREED;
                        capacity *= 2;
                    }
                    count += 1;
                    piece
                };
                let pieces: Vec<_> = (1..=segments).map(&mut cut).collect();
                lines.splice(i..=i, pieces);
                continue;
            }
        } else {
            max_width = max_width.max(a.max(b));
            min_width = min_width.min(a.min(b));
        }
        i += 1;
    }
    if let Some(last) = lines.last() {
        out.push(Run { lines: start..lines.len(), floating: last.floating });
    }
    out
}

/// `thick_polyline_to_extrusion_paths_2()`.
pub(crate) fn paths(polyline: &ThickPolyline, role: Role, flow: &Flow, tolerance: f32) -> Vec<Path> {
    let mut lines = polyline.lines();
    let runs = runs(&mut lines, tolerance);
    let mut out = Vec::new();
    for Run { lines: run, .. } in runs {
        let mut path = Polyline::default();
        let (mut length, mut area) = (0., 0.);
        let is_last = run.end == lines.len();
        for ThickLine { line, width: [a, b], .. } in &lines[run] {
            let own = line.length();
            length += own;
            // The same area, but Studio writes that of the last run differently.
            area = if is_last {
                (own * (a + b)).mul_add(0.5, area)
            } else {
                (own * 0.5).mul_add(a + b, area)
            };
            path.push(line.a);
            path.push(line.b);
        }
        if length > SCALED_EPSILON {
            out.push(path_of(path, role, flow, area / length));
        }
    }
    out
}

/// How much the width may vary along a path.
pub(crate) fn tolerance() -> f32 {
    scale(0.05) as f32
}

/// The paths of one line, as a loop if they are closed.
pub(crate) fn entities(paths: Vec<Path>) -> Vec<Entity> {
    let ends = paths.first().zip(paths.last());
    if ends.is_some_and(|(first, last)| first.first_point() == last.last_point()) {
        vec![Entity::Loop(Loop { paths, role: loop_role::DEFAULT })]
    } else {
        paths.into_iter().map(Entity::Path).collect()
    }
}

/// `variable_width()`: paths of one width each.
pub fn variable_width<'a>(
    polylines: impl IntoIterator<Item = &'a ThickPolyline>,
    role: Role,
    flow: &Flow,
) -> Vec<Entity> {
    let paths = |polyline| paths(polyline, role, flow, tolerance());
    polylines.into_iter().flat_map(|polyline| entities(paths(polyline))).collect()
}
