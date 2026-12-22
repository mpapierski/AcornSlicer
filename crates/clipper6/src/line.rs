// SPDX-License-Identifier: AGPL-3.0-only
//! Line segments: Bambu Studio v02.09.02.62, src/libslic3r/Line.{hpp,cpp} and
//! Point::projection_onto of Point.cpp (Prusa Research, Bambu Lab and contributors).
use crate::point::{EPSILON, Point, cross2};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Line {
    pub a: Point,
    pub b: Point,
}

pub type Lines = Vec<Line>;

impl Line {
    pub fn new(a: Point, b: Point) -> Self {
        Self { a, b }
    }

    pub fn length(&self) -> f64 {
        (self.b - self.a).cast().norm()
    }

    /// Squared distance of a point to the segment.
    pub fn distance_to_squared(&self, point: Point) -> f64 {
        let v = (self.b - self.a).cast();
        let va = (point - self.a).cast();
        let l2 = v.squared_norm();
        if l2 == 0.0 {
            return va.squared_norm();
        }
        let t = va.dot(v) / l2;
        if t <= 0.0 {
            va.squared_norm()
        } else if t >= 1.0 {
            (point - self.b).cast().squared_norm()
        } else {
            (v * t - va).squared_norm()
        }
    }

    /// Closest point of the segment, as `distance_to_squared()` stores it.
    pub fn closest_point(&self, point: Point) -> Point {
        let v = (self.b - self.a).cast();
        let l2 = v.squared_norm();
        if l2 == 0.0 {
            return self.a;
        }
        let t = (point - self.a).cast().dot(v) / l2;
        if t <= 0.0 {
            self.a
        } else if t >= 1.0 {
            self.b
        } else {
            (self.a.cast() + v * t).trunc()
        }
    }

    pub fn distance_to(&self, point: Point) -> f64 {
        self.distance_to_squared(point).sqrt()
    }

    /// Squared distance of a point to the infinite line through the segment.
    pub fn distance_to_infinite_squared(&self, point: Point) -> f64 {
        let v = (self.b - self.a).cast();
        let va = (point - self.a).cast();
        let l2 = v.squared_norm();
        if l2 == 0.0 {
            return va.squared_norm();
        }
        let t = va.dot(v) / l2;
        (v * t - va).squared_norm()
    }

    /// Intersection point of two segments. Parallel segments never intersect.
    pub fn intersection(&self, other: &Line) -> Option<Point> {
        let v1 = (self.b - self.a).cast();
        let v2 = (other.b - other.a).cast();
        let denom = cross2(v1, v2);
        if denom.abs() < EPSILON {
            return None;
        }
        let v12 = (self.a - other.a).cast();
        let t1 = cross2(v2, v12) / denom;
        let t2 = cross2(v1, v12) / denom;
        let inside = (0.0..=1.0).contains(&t1) && (0.0..=1.0).contains(&t2);
        inside.then(|| (self.a.cast() + v1 * t1).trunc())
    }

    /// Intersection point of the infinite lines, unless they are parallel or it is out of range.
    pub fn intersection_infinite(&self, other: &Line) -> Option<Point> {
        let v1 = (self.b - self.a).cast();
        let v2 = (other.b - other.a).cast();
        let denom = cross2(v1, v2);
        if denom.abs() < EPSILON {
            return None;
        }
        let t1 = cross2((other.a - self.a).cast(), v2) / denom;
        let p = self.a.cast() + v1 * t1;
        let range = f64::from(i32::MIN)..=f64::from(i32::MAX);
        (range.contains(&p.x) && range.contains(&p.y)).then(|| p.trunc())
    }

    /// `point.projection_onto(line)`.
    pub fn projection(&self, point: Point) -> Point {
        let (a, b) = (self.a, self.b);
        if a == b {
            return a;
        }
        let l = (b - a).cast();
        let d = (b - point).cast();
        let theta = d.x.mul_add(l.x, d.y * l.y) / l.squared_norm();
        if (0.0..=1.0).contains(&theta) {
            (a.cast() * theta + b.cast() * (1.0 - theta)).trunc()
        } else if (a - point).cast().squared_norm() < (b - point).cast().squared_norm() {
            a
        } else {
            b
        }
    }
}
