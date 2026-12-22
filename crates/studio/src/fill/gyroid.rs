// SPDX-License-Identifier: AGPL-3.0-only
//! Waves that build up to a gyroid: Bambu Studio v02.09.02.62,
//! src/libslic3r/Fill/FillGyroid.cpp (Prusa Research, Bambu Lab and contributors).
use super::connect::{Anchors, connect};
use super::rectilinear::align;
use crate::{scale, unscale};
use clipper6::multi_point::{rotate, translate};
use clipper6::point::{Vec2d, cross2};
use clipper6::{EPSILON, ExPolygon, Point, Polyline, Polylines, intersection_pl};
use std::f64::consts::{FRAC_PI_2, PI};

/// `CorrectionAngle`, degrees.
const CORRECTION: f32 = -45.;
/// `DensityAdjust`
const DENSITY: f64 = 2.44;
/// `PatternTolerance`, mm.
const TOLERANCE: f64 = 0.2;

#[derive(Clone, Copy, Debug)]
pub struct Waves {
    /// `infill_direction`, radians.
    pub angle: f32,
    /// Height of the top of the layer, mm.
    pub print_z: f64,
    /// Millimetres between lines at full density.
    pub spacing: f64,
    /// Of 1.
    pub density: f32,
    pub anchors: Anchors,
}

/// A layer's cut through the gyroid.
#[derive(Clone, Copy)]
struct Cut {
    sin: f64,
    cos: f64,
    /// The waves run along Y.
    vertical: bool,
    width: f64,
    height: f64,
    /// Units for a radian.
    scale: f64,
}

impl Cut {
    /// `f()`
    fn wave(&self, x: f64, flip: bool) -> f64 {
        let square = |v: f64| v * v;
        if self.vertical {
            let phase = if self.cos < 0. { PI } else { 0. } + PI;
            let a = (x + phase).sin();
            let b = -self.cos;
            let res = self.sin * (x + phase + if flip { PI } else { 0. }).cos();
            let r = (square(a) + square(b)).sqrt();
            (a / r).asin() + (res / r).asin() + PI
        } else {
            let phase = if self.sin < 0. { PI } else { 0. };
            let a = (x + phase).cos();
            let b = -self.sin;
            let res = self.cos * (x + phase + if flip { 0. } else { PI }).sin();
            let r = (square(a) + square(b)).sqrt();
            (a / r).asin() + (res / r).asin() + 0.5 * PI
        }
    }

    fn point(&self, x: f64, flip: bool) -> Vec2d {
        Vec2d::new(x, self.wave(x, flip))
    }

    /// `make_one_period()`
    fn period(&self, flip: bool, tolerance: f64) -> Vec<Vec2d> {
        let limit = (2. * PI).min(self.width);
        let mut points = Vec::new();
        let mut x = 0.;
        while x < limit - EPSILON {
            points.push(self.point(x, flip));
            x += FRAC_PI_2;
        }
        points.push(self.point(limit, flip));
        // Finer until it is smooth.
        loop {
            let size = points.len();
            for i in 1..size {
                let (left, right) = (points[i - 1], points[i]);
                let middle = self.point(left.x + (right.x - left.x) / 2., flip);
                if cross2(middle - left, middle - right).abs() > tolerance * tolerance {
                    points.push(middle);
                }
            }
            if points.len() == size {
                return points;
            }
            points.sort_by(|a, b| a.x.total_cmp(&b.x));
        }
    }

    /// `make_wave()`
    fn line(&self, period: &[Vec2d], offset: f64, flip: bool) -> Polyline {
        let mut points = period.to_vec();
        let length = period[period.len() - 1].x;
        if self.width != length {
            points.pop();
            let n = points.len();
            loop {
                let before = points[points.len() - n];
                points.push(Vec2d::new(before.x + length, before.y));
                if points[points.len() - 1].x >= self.width - EPSILON {
                    break;
                }
            }
            points.push(self.point(self.width, flip));
        }
        let place = |point: Vec2d| {
            let y = (point.y + offset).clamp(0., self.height);
            let point = if self.vertical { Vec2d::new(y, point.x) } else { Vec2d::new(point.x, y) };
            (point * self.scale).trunc()
        };
        Polyline { points: points.into_iter().map(place).collect() }
    }
}

/// `make_gyroid_waves()`
fn waves(z: f64, density: f64, spacing: f64, width: f64, height: f64) -> Polylines {
    let scale = scale(spacing) / density;
    let tolerance = (spacing / 2.).min(TOLERANCE) / unscale(scale);
    let z = z / scale;
    let (sin, cos) = (z.sin(), z.cos());
    let vertical = sin.abs() <= cos.abs();
    let (mut y, last) = if vertical { (-PI, width - FRAC_PI_2) } else { (0., height) };
    let (width, height) = if vertical { (height, width) } else { (width, height) };
    let cut = Cut { sin, cos, vertical, width, height, scale };
    let odd = cut.period(!vertical, tolerance);
    let even = cut.period(vertical, tolerance);
    let mut out = Polylines::new();
    while y < last + EPSILON {
        // Studio ends both of them like the even ones.
        out.push(cut.line(&odd, y, vertical));
        y += PI;
        if y < last + EPSILON {
            out.push(cut.line(&even, y, vertical));
        }
        y += PI;
    }
    out
}

/// `FillGyroid::_fill_surface_single()`, for an area without the overlap with its walls.
pub fn fill(area: &ExPolygon, lines: &Waves) -> Polylines {
    let Waves { angle, print_z, spacing, density, anchors } = *lines;
    let angle = (f64::from(angle) + f64::from(CORRECTION * 2.) * PI / 360.) as f32;
    let turns = f64::from(angle.abs()) >= EPSILON;
    let mut area = area.clone();
    if turns {
        rotate(&mut area.contour.points, f64::from(-angle));
        area.holes.iter_mut().for_each(|hole| rotate(&mut hole.points, f64::from(-angle)));
    }
    let mut bounds = area.contour.bounding_box();
    let density = (f64::from(density) * DENSITY).max(0.);
    let distance = (scale(spacing) / density) as i32;
    let grid = (2. * PI * f64::from(distance)).round_ties_even() as i32;
    let start = Point { x: align(bounds.min.x, grid, 0), y: align(bounds.min.y, grid, 0) };
    bounds.merge_point(start);
    let size = bounds.size();
    let count = |length: i32| f64::from(length / distance).ceil() + 1.;
    let mut out = waves(scale(print_z), density, spacing, count(size.x), count(size.y));
    out.iter_mut().for_each(|line| translate(&mut line.points, bounds.min));
    let mut out = intersection_pl(&out, &area);
    let shortest = scale(0.8 * spacing);
    out.retain(|line| line.length() >= shortest);
    if out.is_empty() {
        return out;
    }
    let contours: Vec<_> = area.contours().collect();
    let mut out = connect(out, &contours, &area.contour.bounding_box(), spacing, anchors);
    if turns {
        out.iter_mut().for_each(|line| rotate(&mut line.points, f64::from(angle)));
    }
    out
}
