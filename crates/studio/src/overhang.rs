// SPDX-License-Identifier: AGPL-3.0-only
//! Splits classic walls by how far they stand over the layer below: Bambu Studio
//! v02.09.02.62, src/libslic3r/OverhangDetector.{hpp,cpp} (Bambu Lab and contributors).
use crate::aabb_lines::LineTree;
use crate::extrusion::{Path, append_paths};
use clipper6::point::Vec2d;
use clipper6::{EPSILON, Point, Polyline};

/// `overhang_sampling_number`.
pub const SAMPLES: u8 = 6;
const MAX_DEGREE: f64 = (SAMPLES - 1) as f64;
const DEGREE_STEP: f64 = 0.1;
/// Percent of the line width over the edge at the degrees 0 to 5.
const DEGREES: [f64; 6] = [0., 10., 25., 50., 75., 100.];
/// `cut_length`, 0.6 mm.
const CUT: f64 = 0.6 / clipper6::SCALING_FACTOR;

/// `OverhangDistancer`: rounds the point and the result to single precision.
fn distance(lower: &LineTree, point: Point) -> f32 {
    let Vec2d { x, y } = point.cast();
    let point = Vec2d::new(f64::from(x as f32), f64::from(y as f32));
    lower.closest(point).map_or(f32::MAX, |hit| hit.squared_distance.sqrt() as f32)
}

fn mapped_degree(distance: f64, (lower, upper): (f64, f64)) -> f64 {
    let degree = (distance - lower) / (upper - lower) * 100.;
    if degree >= 100. {
        MAX_DEGREE
    } else if degree > EPSILON * 100. {
        let high = DEGREES.partition_point(|&d| d <= degree);
        let low = high - 1;
        let t = (degree - DEGREES[low]) / (DEGREES[high] - DEGREES[low]);
        (1. - t).mul_add(low as f64, t * high as f64)
    } else {
        0.
    }
}

struct Piece {
    line: Polyline,
    degree: f64,
}

/// `Point::operator*` on a variable rounds, unlike the free function.
fn along(from: Point, to: Point, t: f64) -> Point {
    let direction = (to - from).cast();
    from + Point::lrint(direction.x * t, direction.y * t)
}

/// `SplitLines` with its degrees from `check_degree()`: the first and last 0.6 mm of a
/// line are measured, what lies between is graded from one to the other.
fn grade(
    [front, back]: [Point; 2],
    single: bool,
    measure: impl Fn(Point) -> f64,
    out: &mut Vec<Piece>,
) {
    let piece = |a: Point, b: Point| {
        // `Point / 2` truncates.
        let mid = Point { x: a.x.wrapping_add(b.x) / 2, y: a.y.wrapping_add(b.y) / 2 };
        Piece { line: vec![a, b].into(), degree: measure(mid) }
    };
    let length = (back - front).cast().norm();
    if length < 2. * CUT {
        out.push(piece(front, back));
        return;
    }
    let cuts = ((length / CUT) as i32).min(if single { 3 } else { 2 });
    let trim = (length / f64::from(cuts)).min(CUT);
    let start = along(front, back, trim / length);
    let end = along(front, back, (length - trim) / length);
    let (first, last) = (piece(front, start), piece(end, back));
    let (d1, d2) = (first.degree, last.degree);
    out.push(first);
    let length = (end - start).cast().norm();
    let middle = |degree| Piece { line: vec![start, end].into(), degree };
    if length < 2. * CUT || (d2 - d1).abs() < DEGREE_STEP {
        out.push(middle((d2 + d1) / 2.));
    } else {
        let count = ((length / CUT) as i32).min(((d2 - d1).abs() / DEGREE_STEP / 0.6) as i32);
        let gap = length / f64::from(count);
        let step = (d2 - d1) / f64::from(count);
        let mut from = start;
        for i in 1..=count {
            let i_f = f64::from(i);
            let to = if i == count { end } else { along(start, end, i_f * gap / length) };
            out.push(Piece { line: vec![from, to].into(), degree: i_f.mul_add(step, d1) });
            from = to;
        }
    }
    out.push(last);
}

/// `merged_with_degree()`: rounds degrees down to tenths and joins equal neighbours.
fn merge(pieces: Vec<Piece>) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for Piece { line, degree } in pieces {
        let degree = (f64::from((degree / DEGREE_STEP) as i32) * DEGREE_STEP).min(MAX_DEGREE);
        match out.last_mut() {
            Some(last) if last.degree == degree => last.line.append(&line),
            _ => out.push(Piece { line, degree }),
        }
    }
    out
}

/// `detect_overhang_degree()` for walls partly over the layer below. `bounds` are the
/// distances to the lower outline that count as fully supported and as free.
pub fn split_by_degree(
    lower: &LineTree,
    walls: Vec<Polyline>,
    bounds: (f64, f64),
    like: &Path,
    out: &mut Vec<Path>,
) {
    let measure = |mid| mapped_degree(f64::from(distance(lower, mid)), bounds);
    for wall in walls {
        let mut pieces = Vec::new();
        for ends in wall.points.windows(2) {
            grade([ends[0], ends[1]], wall.points.len() == 2, measure, &mut pieces);
        }
        for Piece { line, degree } in merge(pieces) {
            append_paths(out, vec![line], &Path { overhang_degree: degree, ..like.clone() });
        }
    }
}
