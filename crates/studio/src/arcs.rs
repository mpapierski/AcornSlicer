// SPDX-License-Identifier: AGPL-3.0-only
//! Arcs in printed paths: Bambu Studio v02.09.02.62, src/libslic3r/ArcFitter.{hpp,cpp} and
//! Circle.{hpp,cpp} (Bambu Lab and contributors, after Brad Hochgesang's ArcWelderLib).
use crate::extrusion::{Entity, Path, Role};
use crate::scale;
use clipper6::multi_point::{douglas_peucker, length};
use clipper6::point::Vec2d;
use clipper6::{EPSILON, Point, SCALED_EPSILON};
use std::f64::consts::PI;
use std::hash::{Hash, Hasher};

/// `SCALED_SPARSE_INFILL_RESOLUTION`, in millimetres.
const SPARSE_INFILL_RESOLUTION: f64 = 0.04;
/// `DEFAULT_SCALED_MAX_RADIUS`, in millimetres.
const MAX_RADIUS: f64 = 2000.;
/// `DEFAULT_ARC_LENGTH_PERCENT_TOLERANCE`.
const LENGTH_TOLERANCE: f64 = 0.05;

/// `ArcSegment`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arc {
    pub center: Point,
    pub radius: f64,
    pub length: f64,
    /// Swept angle, negative for a clockwise arc.
    pub angle: f64,
    pub polar_start: f64,
    pub polar_end: f64,
    pub start: Point,
    pub end: Point,
    pub ccw: bool,
}

impl Hash for Arc {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { center, radius, length, angle, polar_start, polar_end, start, end, ccw } = *self;
        (center, start, end, ccw).hash(h);
        [radius, length, angle, polar_start, polar_end].map(f64::to_bits).hash(h);
    }
}

/// `PathFittingData`: how to print the points of a path from `start` to `end`.
#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub struct Fit {
    pub start: usize,
    pub end: usize,
    /// None for straight moves.
    pub arc: Option<Arc>,
}

#[derive(Clone, Copy)]
struct Circle {
    center: Point,
    radius: f64,
}

fn polar_radians(center: Point, point: Point) -> f64 {
    let dy = f64::from(point.y.wrapping_sub(center.y));
    let dx = f64::from(point.x.wrapping_sub(center.x));
    let angle = dy.atan2(dx);
    if angle < 0. { 2. * PI + angle } else { angle }
}

/// `(p1 + p2) / 2` of integer vectors.
fn middle(a: Point, b: Point) -> Point {
    Point { x: a.x.wrapping_add(b.x) / 2, y: a.y.wrapping_add(b.y) / 2 }
}

impl Circle {
    fn through(p1: Point, p2: Point, p3: Point) -> Option<Self> {
        let [Vec2d { x: x1, y: y1 }, Vec2d { x: x2, y: y2 }, Vec2d { x: x3, y: y3 }] =
            [p1, p2, p3].map(Point::cast);
        let double_area = (y1 - y2).mul_add(x1 - x3, -((y1 - y3) * (x1 - x2)));
        if double_area.abs() <= scale(scale(0.0001)) {
            return None;
        }
        let a = x1.mul_add(y2 - y3, -(y1 * (x2 - x3)));
        let a = (-x3).mul_add(y2, x2.mul_add(y3, a));
        if a.abs() < SCALED_EPSILON {
            return None;
        }
        let squares =
            [x1.mul_add(x1, y1 * y1), x2.mul_add(x2, y2 * y2), x3.mul_add(x3, y3 * y3)];
        let sum = |k: [f64; 3]| {
            squares[2].mul_add(k[2], squares[0].mul_add(k[0], squares[1] * k[1]))
        };
        let b = sum([y3 - y2, y1 - y3, y2 - y1]);
        let c = sum([x2 - x3, x3 - x1, x1 - x2]);
        let (center_x, center_y) = (-b / (2. * a), -c / (2. * a));
        let (dx, dy) = (center_x - x1, center_y - y1);
        let radius = dx.mul_add(dx, dy * dy).sqrt();
        let center = || Point::lrint(center_x, center_y);
        (radius <= scale(MAX_RADIUS)).then(|| Self { center: center(), radius })
    }

    /// `try_create_circle()`: one through the ends and a point between them.
    fn fit(points: &[Point], tolerance: f64) -> Option<Self> {
        let count = points.len();
        let half = count / 2;
        let (first, last) = (points[0], points[count - 1]);
        let through = |point| Self::through(first, point, last);
        let near = |c: &Self| c.deviation(points, tolerance).is_some();
        if count == 3 {
            return through(points[half]).filter(near);
        }
        let before = points[half - 1];
        let after = if count.is_multiple_of(2) { points[half] } else { points[half + 1] };
        if let Some(circle) = through(middle(before, after)).filter(near) {
            return Some(circle);
        }
        let mut best: Option<(f64, Self)> = None;
        for (i, &point) in points.iter().enumerate().take(count - 1).skip(1) {
            if i != half
                && let Some(circle) = through(point)
                && let Some(deviation) = circle.deviation(points, tolerance)
                && best.is_none_or(|(least, _)| deviation < least)
            {
                best = Some((deviation, circle));
            }
        }
        best.map(|(_, circle)| circle)
    }

    fn polar_radians(&self, point: Point) -> f64 {
        polar_radians(self.center, point)
    }

    /// Distance of a point to the circle.
    fn distance(&self, point: Point) -> f64 {
        let Vec2d { x, y } = (point - self.center).cast();
        (x.mul_add(x, y * y).sqrt() - self.radius).abs()
    }

    /// `get_deviation_sum_squared()`, none if a point or a segment is too far. That also
    /// answers `is_over_deviation()`, which makes the same tests in another order.
    fn deviation(&self, points: &[Point], tolerance: f64) -> Option<f64> {
        let mut total = 0.;
        let mut add = |point| {
            let deviation = self.distance(point);
            total = deviation.mul_add(deviation, total);
            deviation <= tolerance
        };
        let inner = &points[1..points.len() - 1];
        let near = inner.iter().all(|&point| add(point))
            && points
                .windows(2)
                .filter_map(|ends| closest_perpendicular(ends[0], ends[1], self.center))
                .all(&mut add);
        near.then_some(total)
    }
}

/// `get_closest_perpendicular_point()`: the foot of `c` on the segment, unless at an end.
fn closest_perpendicular(p1: Point, p2: Point, c: Point) -> Option<Point> {
    const ZERO: f64 = 0.000_005;
    let [a, b, c] = [p1, p2, c].map(Point::cast);
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let along = (c.x - a.x).mul_add(dx, (c.y - a.y) * dy);
    let t = along / dx.mul_add(dx, dy * dy);
    if t < 0. || t.abs() < ZERO || t > 1. || (t - 1.).abs() < ZERO {
        return None;
    }
    Some(Point { x: t.mul_add(dx, a.x) as i32, y: t.mul_add(dy, a.y) as i32 })
}

/// `ray_intersects_segment()`.
fn ray_hits(origin: Point, direction: Vec2d, a: Point, b: Point) -> bool {
    let (v1, v2) = ((origin - a).cast(), (b - a).cast());
    let v3 = Vec2d::new(-direction.y, direction.x);
    let dot = v2.x.mul_add(v3.x, v2.y * v3.y);
    if dot.abs() < SCALED_EPSILON {
        return false;
    }
    let t1 = v2.x.mul_add(v1.y, -(v2.y * v1.x)) / dot;
    let t2 = v1.x.mul_add(v3.x, v1.y * v3.y) / dot;
    t1 >= 0. && (0. ..=1.).contains(&t2)
}

impl Arc {
    /// `get_polar_radians()`: the angle of a point around the centre, from 0 to a turn.
    pub(crate) fn polar(&self, point: Point) -> f64 {
        polar_radians(self.center, point)
    }

    /// `try_create_arc()` over a list of points.
    fn fit(points: &[Point], tolerance: f64) -> Option<Self> {
        let circle = Circle::fit(points, tolerance)?;
        let (start, end) = (points[0], points[points.len() - 1]);
        let mid = points[(points.len() - 2) / 2 + 1];
        let arc = Self::new(circle, start, mid, end, length(points))?;
        arc.holds(points).then_some(arc)
    }

    fn new(circle: Circle, start: Point, mid: Point, end: Point, path: f64) -> Option<Self> {
        const TURN: f64 = 2. * PI;
        let [polar_start, polar_mid, polar_end] =
            [start, mid, end].map(|p| circle.polar_radians(p));
        let (mut ccw, mut angle) = if polar_end > polar_start {
            if polar_start < polar_mid && polar_mid < polar_end {
                (true, polar_end - polar_start)
            } else if (0. <= polar_mid && polar_mid < polar_start)
                || (polar_end < polar_mid && polar_mid < TURN)
            {
                (false, polar_start + (TURN - polar_end))
            } else {
                return None;
            }
        } else if polar_start > polar_end {
            if (polar_start < polar_mid && polar_mid < TURN)
                || (0. < polar_mid && polar_mid < polar_end)
            {
                (true, polar_end + (TURN - polar_start))
            } else if polar_end < polar_mid && polar_mid < polar_start {
                (false, polar_start - polar_end)
            } else {
                return None;
            }
        } else {
            return None;
        };
        if angle.abs() < EPSILON {
            return None;
        }
        let differs = |length: f64| ((length - path) / path).abs() >= LENGTH_TOLERANCE;
        let mut length = circle.radius * angle;
        if differs(length) {
            // The other way around may have the right length. The angle keeps its value.
            length = circle.radius * (angle - TURN).abs();
            if differs(length) {
                return None;
            }
            ccw = !ccw;
        }
        if !ccw {
            angle = -angle;
        }
        let Circle { center, radius } = circle;
        Some(Self { center, radius, length, angle, polar_start, polar_end, start, end, ccw })
    }

    /// `are_points_within_slice()`, which tests the last two segments only.
    fn holds(&self, points: &[Point]) -> bool {
        let circle = Circle { center: self.center, radius: self.radius };
        let count = points.len();
        let norm = |p: Point| {
            let (p, c) = (p.cast(), self.center.cast());
            Vec2d::new((p.x - c.x) / self.radius, (p.y - c.y) / self.radius)
        };
        let (start_norm, end_norm) = (norm(self.start), norm(self.end));
        // As for a counterclockwise arc: what comes first is the smaller angle.
        let before = |a: f64, b: f64| if self.ccw { a < b } else { a > b };
        let will_cross_zero = before(self.polar_end, self.polar_start);
        let mut crossed_zero = false;
        let mut previous = self.polar_start;
        for i in count - 2..count {
            let last = i == count - 1;
            let polar = if last { self.polar_end } else { circle.polar_radians(points[i]) };
            if !last {
                let after_start = before(self.polar_start, polar);
                let before_end = before(polar, self.polar_end);
                let inside = if will_cross_zero {
                    after_start || before_end
                } else {
                    after_start && before_end
                };
                if !inside {
                    return false;
                }
            }
            if before(polar, previous) {
                if !will_cross_zero || crossed_zero {
                    return false;
                }
                crossed_zero = true;
            }
            let hit = |norm| ray_hits(self.center, norm, points[i - 1], points[i]);
            if (i != 1 && hit(start_norm)) || (!last && hit(end_norm)) {
                return false;
            }
            previous = polar;
        }
        will_cross_zero == crossed_zero
    }
}

/// `do_arc_fitting()`: the longest arcs from the start on, and lines between them.
fn fit(points: &[Point], tolerance: f64) -> Vec<Fit> {
    /// Extends the line before, if there is one.
    fn add_line(out: &mut Vec<Fit>, start: usize, end: usize) {
        match out.last_mut() {
            Some(fit) if fit.arc.is_none() => fit.end = end,
            _ => out.push(Fit { start, end, arc: None }),
        }
    }
    let last = points.len() - 1;
    if points.len() < 3 {
        return vec![Fit { start: 0, end: last, arc: None }];
    }
    let mut out = Vec::new();
    let mut front = 0;
    let mut kept = None;
    for back in 2..points.len() {
        if back - front < 2 {
            continue;
        }
        if let Some(arc) = Arc::fit(&points[front..=back], tolerance) {
            kept = Some(arc);
            if back == last {
                out.push(Fit { start: front, end: back, arc: kept });
                front = back;
            }
            continue;
        }
        if back - front > 2 {
            out.push(Fit { start: front, end: back - 1, arc: kept });
        } else {
            add_line(&mut out, front, front + 1);
        }
        front = back - 1;
    }
    if front != last {
        add_line(&mut out, front, last);
    }
    out
}

/// `do_arc_fitting_and_simplify()`: straight parts and the points along arcs lose detail
/// within the tolerance.
pub fn simplify(points: &mut Vec<Point>, tolerance: f64) -> Vec<Fit> {
    let mut fits = if tolerance.abs() > SCALED_EPSILON {
        fit(points, tolerance)
    } else {
        vec![Fit { start: 0, end: points.len() - 1, arc: None }]
    };
    let mut simplified = vec![points[0]];
    for fit in &mut fits {
        let part = douglas_peucker(&points[fit.start..=fit.end], tolerance);
        fit.start = simplified.len() - 1;
        simplified.extend_from_slice(&part[1..]);
        fit.end = simplified.len() - 1;
    }
    *points = simplified;
    fits
}

/// `LayerRegion::simplify_path()`; the resolution is in millimetres. `arcs` is `enable_arc_fitting`.
pub fn simplify_path(path: &mut Path, resolution: f64, arcs: bool) {
    if !arcs {
        path.polyline.points = douglas_peucker(&path.polyline.points, scale(resolution));
        path.fitting.clear();
        return;
    }
    let sparse = path.role == Role::InternalInfill;
    let resolution = if sparse { SPARSE_INFILL_RESOLUTION } else { resolution };
    path.fitting = simplify(&mut path.polyline.points, scale(resolution));
}

/// `simplify_entity_collection()`.
pub fn simplify_entities(entities: &mut [Entity], resolution: f64, arcs: bool) {
    let simplify = |path: &mut Path| simplify_path(path, resolution, arcs);
    for entity in entities {
        match entity {
            Entity::Path(path) => simplify(path),
            Entity::Multi(paths) => paths.iter_mut().for_each(simplify),
            Entity::Loop(l) => l.paths.iter_mut().for_each(simplify),
            Entity::Collection(c) => simplify_entities(&mut c.entities, resolution, arcs),
        }
    }
}
