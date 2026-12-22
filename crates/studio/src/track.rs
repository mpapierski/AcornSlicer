// SPDX-License-Identifier: AGPL-3.0-only
//! Cutting and joining lines that carry fitted arcs: Bambu Studio v02.09.02.62,
//! src/libslic3r/Polyline.{hpp,cpp}, Circle.cpp and ArcFitter.hpp (Prusa Research, Bambu Lab
//! and contributors).
use crate::arcs::{Arc, Fit};
use crate::extrusion::Path;
use clipper6::{Line, Point, Polyline};

/// `Polyline` with its `fitting_result`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Track {
    pub points: Vec<Point>,
    pub fitting: Vec<Fit>,
}

impl Path {
    pub(crate) fn track(&self) -> Track {
        Track { points: self.polyline.points.clone(), fitting: self.fitting.clone() }
    }

    pub(crate) fn with_track(self, track: Track) -> Self {
        Self { polyline: Polyline { points: track.points }, fitting: track.fitting, ..self }
    }

    pub(crate) fn edit(&mut self, change: impl FnOnce(&mut Track)) {
        let points = std::mem::take(&mut self.polyline.points);
        let mut track = Track { points, fitting: std::mem::take(&mut self.fitting) };
        change(&mut track);
        self.polyline.points = track.points;
        self.fitting = track.fitting;
    }
}

/// `find_point()`: the closest one within the distance.
pub(crate) fn find_near(points: &[Point], point: Point, distance: f64) -> Option<usize> {
    let mut nearest = (f64::MAX, None);
    for (i, &p) in points.iter().enumerate() {
        let squared = (p - point).cast().squared_norm();
        if squared < nearest.0 {
            nearest = (squared, Some(i));
        }
    }
    nearest.1.filter(|_| nearest.0 < distance * distance)
}

impl Track {
    /// `is_valid()`
    pub fn has_segment(&self) -> bool {
        self.points.len() >= 2
    }

    fn dot(point: Point) -> Self {
        Self { points: vec![point], fitting: Vec::new() }
    }

    pub fn reverse(&mut self) {
        self.points.reverse();
        let last = self.points.len().wrapping_sub(1);
        for fit in &mut self.fitting {
            (fit.start, fit.end) = (last.wrapping_sub(fit.end), last.wrapping_sub(fit.start));
            if let Some(arc) = &mut fit.arc {
                arc.reverse();
            }
        }
        self.fitting.reverse();
    }

    /// `append_fitting_result_after_append_points()`
    fn extend_fitting(&mut self) {
        let end = self.points.len() - 1;
        match self.fitting.last_mut() {
            Some(fit) if fit.arc.is_none() => fit.end = end,
            Some(&mut Fit { end: start, .. }) if start != end => {
                self.fitting.push(Fit { start, end, arc: None });
            }
            _ => {}
        }
    }

    /// `append(Point)`
    pub fn push(&mut self, point: Point) {
        if self.points.last() != Some(&point) {
            self.points.push(point);
            self.extend_fitting();
        }
    }

    /// `append_before()`
    fn push_front(&mut self, point: Point) {
        if self.points.first() == Some(&point) {
            return;
        }
        if self.points.len() == 1 {
            self.fitting.clear();
            self.points.insert(0, point);
        } else {
            self.reverse();
            self.push(point);
            self.reverse();
        }
    }

    /// `append(Polyline)`
    pub fn append(&mut self, other: Self) {
        if !other.has_segment() {
            return;
        }
        if self.points.is_empty() {
            *self = other;
            return;
        }
        self.push(other.points[0]);
        if self.fitting.is_empty() && !other.fitting.is_empty() {
            self.fitting.push(Fit { start: 0, end: self.points.len() - 1, arc: None });
        }
        self.points.extend_from_slice(&other.points[1..]);
        let Some(&Fit { end: offset, .. }) = self.fitting.last() else { return };
        if other.fitting.is_empty() {
            let end = self.points.len() - 1;
            if offset != end {
                self.fitting.push(Fit { start: offset, end, arc: None });
            }
        } else {
            let moved = |f: &Fit| Fit { start: f.start + offset, end: f.end + offset, ..*f };
            self.fitting.extend(other.fitting.iter().map(moved));
        }
    }

    /// `clip_end()`: removes a length from the end. An arc ends on its circle.
    pub fn clip_end(&mut self, mut distance: f64) {
        let mut kept = self.points.len();
        while distance > 0. {
            let Some(last) = self.points.pop() else { break };
            kept -= 1;
            let Some(&before) = self.points.last() else {
                self.fitting.clear();
                return;
            };
            let last = last.cast();
            let v = before.cast() - last;
            let squared = v.squared_norm();
            if squared > distance * distance {
                self.points.push((last + v * (distance / squared.sqrt())).trunc());
                break;
            }
            distance -= squared.sqrt();
        }
        while self.fitting.last().is_some_and(|fit| fit.start >= kept) {
            self.fitting.pop();
        }
        if let (Some(fit), Some(last)) = (self.fitting.last_mut(), self.points.last_mut()) {
            if let Some(arc) = &mut fit.arc {
                if arc.clip_end(*last) {
                    *last = arc.end;
                } else {
                    fit.arc = None;
                }
            }
            fit.end = self.points.len() - 1;
        }
    }

    /// `split_at_index()`: either part may be a single point.
    pub fn split_at_index(&self, index: usize) -> (Self, Self) {
        if index == 0 {
            return (Self::dot(self.points[0]), self.clone());
        }
        if index == self.points.len() - 1 {
            return (self.clone(), Self::dot(self.points[index]));
        }
        (self.before(index), self.after(index))
    }

    /// With `split_fitting_result_before_index()`.
    fn before(&self, index: usize) -> Self {
        let mut points = self.points[..=index].to_vec();
        let mut fitting: Vec<_> =
            self.fitting.iter().take_while(|fit| fit.start < index).copied().collect();
        if let Some(fit) = fitting.last_mut() {
            if fit.end > index
                && let Some(arc) = &mut fit.arc
            {
                if arc.clip_end(points[index]) {
                    points[index] = arc.end;
                } else {
                    fit.arc = None;
                }
            }
            fit.end = index;
        }
        Self { points, fitting }
    }

    /// With `split_fitting_result_after_index()`.
    fn after(&self, index: usize) -> Self {
        let mut points = self.points[index..].to_vec();
        let mut fitting: Vec<_> =
            self.fitting.iter().filter(|fit| fit.end > index).copied().collect();
        for (i, fit) in fitting.iter_mut().enumerate() {
            fit.end -= index;
            if i != 0 {
                fit.start -= index;
                continue;
            }
            if fit.start < index
                && let Some(arc) = &mut fit.arc
            {
                if arc.clip_start(points[0]) {
                    points[0] = arc.start;
                } else {
                    fit.arc = None;
                }
            }
            fit.start = 0;
        }
        Self { points, fitting }
    }

    /// `split_at()`: at the closest place to a point, which joins both parts. The point moves
    /// if a corner is there already.
    pub fn split_at(&self, point: &mut Point) -> (Self, Self) {
        let find = |p| self.points.iter().position(|&q| q == p);
        if let Some(index) = find(*point) {
            let (a, b) = self.split_at_index(index);
            *point = if a.has_segment() { a.points[a.points.len() - 1] } else { b.points[0] };
            return (a, b);
        }
        let distance = |p: Point| (p - *point).cast().norm();
        let mut closest = self.points[0];
        let mut least = distance(closest);
        let mut line = 0;
        for (i, ends) in self.points.windows(2).enumerate() {
            let p = Line::new(ends[0], ends[1]).projection(*point);
            if distance(p) < least {
                (closest, least, line) = (p, distance(p), i);
            }
        }
        let (mut a, mut b) = if let Some(index) = find(closest) {
            self.split_at_index(index)
        } else {
            (self.split_at_index(line).0, self.split_at_index(line + 1).1)
        };
        a.push(*point);
        b.push_front(*point);
        (a, b)
    }
}

impl Arc {
    fn reverse(&mut self) {
        std::mem::swap(&mut self.start, &mut self.end);
        std::mem::swap(&mut self.polar_start, &mut self.polar_end);
        self.ccw = !self.ccw;
        self.angle *= -1.;
    }

    /// Moves the start to the point of the circle next to one that the arc passes.
    fn clip_start(&mut self, point: Point) -> bool {
        let inside = point != self.center && self.passes(point);
        if inside {
            self.start = self.closest(point);
            self.measure();
        }
        inside
    }

    fn clip_end(&mut self, point: Point) -> bool {
        let inside = point != self.center && self.passes(point);
        if inside {
            self.end = self.closest(point);
            self.measure();
        }
        inside
    }

    /// `is_point_inside()`: only the direction counts.
    fn passes(&self, point: Point) -> bool {
        let turned = self.turn(self.polar(point) - self.polar_start);
        if self.ccw { turned > 0. && turned < self.angle } else { turned < 0. && turned > self.angle }
    }

    /// The same angle in the direction of the arc.
    fn turn(&self, angle: f64) -> f64 {
        const TURN: f64 = 2. * std::f64::consts::PI;
        match self.ccw {
            true if angle < 0. => angle + TURN,
            false if angle > 0. => angle - TURN,
            _ => angle,
        }
    }

    /// `get_closest_point()`
    fn closest(&self, point: Point) -> Point {
        self.center + ((point - self.center).cast().normalized() * self.radius).trunc()
    }

    /// `update_angle_and_length()`
    fn measure(&mut self) {
        self.polar_start = self.polar(self.start);
        self.polar_end = self.polar(self.end);
        self.angle = self.turn(self.polar_end - self.polar_start);
        self.length = self.angle.abs() * self.radius;
    }
}
