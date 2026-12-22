// SPDX-License-Identifier: AGPL-3.0-only
//! Open paths: Bambu Studio v02.09.02.62, src/libslic3r/Polyline.{hpp,cpp} (Prusa
//! Research, Bambu Lab and contributors), without the arc fitting data.
use crate::bounding_box::BoundingBox;
use crate::line::{Line, Lines};
use crate::multi_point::{self, douglas_peucker};
use crate::point::Point;
use crate::polygon::Polygon;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Polyline {
    pub points: Vec<Point>,
}

pub type Polylines = Vec<Polyline>;

impl From<Vec<Point>> for Polyline {
    fn from(points: Vec<Point>) -> Self {
        Self { points }
    }
}

/// `to_polyline`: repeats the first point at the end.
impl From<&Polygon> for Polyline {
    fn from(polygon: &Polygon) -> Self {
        let mut points = Vec::with_capacity(polygon.points.len() + 1);
        points.extend_from_slice(&polygon.points);
        points.push(polygon.points[0]);
        Self { points }
    }
}

impl Polyline {
    /// `append(Point)`: skips a repeated point.
    pub fn push(&mut self, point: Point) {
        if self.points.last() != Some(&point) {
            self.points.push(point);
        }
    }

    /// `append(Polyline)`: ignores a polyline without a segment.
    pub fn append(&mut self, other: &Self) {
        if let [first, rest @ ..] = &other.points[..]
            && !rest.is_empty()
        {
            self.push(*first);
            self.points.extend_from_slice(rest);
        }
    }

    pub fn length(&self) -> f64 {
        multi_point::length(&self.points)
    }

    pub fn lines(&self) -> Lines {
        self.points
            .windows(2)
            .map(|w| Line::new(w[0], w[1]))
            .collect()
    }

    pub fn bounding_box(&self) -> BoundingBox {
        BoundingBox::from_points(&self.points)
    }

    pub fn simplify(&mut self, tolerance: f64) {
        self.points = douglas_peucker(&self.points, tolerance);
    }

    /// Removes the given distance from the end.
    pub fn clip_end(&mut self, mut distance: f64) {
        while distance > 0.0 {
            let Some(last_point) = self.points.pop() else {
                return;
            };
            let Some(&prev) = self.points.last() else {
                return;
            };
            let last_point = last_point.cast();
            let v = prev.cast() - last_point;
            let lsqr = v.squared_norm();
            if lsqr > distance * distance {
                self.points
                    .push((last_point + v * (distance / lsqr.sqrt())).trunc());
                return;
            }
            distance -= lsqr.sqrt();
        }
    }

    pub fn clip_start(&mut self, distance: f64) {
        self.points.reverse();
        self.clip_end(distance);
        if self.points.len() >= 2 {
            self.points.reverse();
        }
    }

    pub fn extend_end(&mut self, distance: f64) {
        let [.., prev, last] = self.points[..] else {
            return;
        };
        self.push(last + ((last - prev).cast().normalized() * distance).trunc());
    }

    pub fn extend_start(&mut self, distance: f64) {
        self.points.reverse();
        self.extend_end(distance);
        self.points.reverse();
    }
}
