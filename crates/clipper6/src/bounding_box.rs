// SPDX-License-Identifier: AGPL-3.0-only
//! Bounding boxes: Bambu Studio v02.09.02.62, src/libslic3r/BoundingBox.{hpp,cpp}
//! (Prusa Research, Bambu Lab and contributors).
use crate::point::Point;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoundingBox {
    pub min: Point,
    pub max: Point,
    /// A box built from points is defined only if its area is positive.
    pub defined: bool,
}

impl BoundingBox {
    /// `BoundingBox(pmin, pmax)`.
    pub fn new(min: Point, max: Point) -> Self {
        Self {
            min,
            max,
            defined: min.x < max.x && min.y < max.y,
        }
    }

    /// `BoundingBox(points)`: keeps min and max even if it ends up undefined.
    pub fn from_points(points: &[Point]) -> Self {
        let mut out = Self::default();
        if let Some((&first, rest)) = points.split_first() {
            (out.min, out.max) = (first, first);
            for &p in rest {
                out.extend(p);
            }
            out.defined = out.min.x < out.max.x && out.min.y < out.max.y;
        }
        out
    }

    fn extend(&mut self, p: Point) {
        self.min = Point {
            x: self.min.x.min(p.x),
            y: self.min.y.min(p.y),
        };
        self.max = Point {
            x: self.max.x.max(p.x),
            y: self.max.y.max(p.y),
        };
    }

    pub fn merge_point(&mut self, p: Point) {
        if self.defined {
            self.extend(p);
        } else {
            *self = Self {
                min: p,
                max: p,
                defined: true,
            };
        }
    }

    pub fn merge(&mut self, other: &Self) {
        if other.defined {
            if self.defined {
                self.extend(other.min);
                self.extend(other.max);
            } else {
                *self = *other;
            }
        }
    }

    /// Grows by `delta` rounded to the grid, whether the box is defined or not.
    pub fn inflated(&self, delta: f64) -> Self {
        let v = Point::lrint(delta, delta);
        Self {
            min: self.min - v,
            max: self.max + v,
            defined: self.defined,
        }
    }

    pub fn size(&self) -> Point {
        self.max - self.min
    }

    pub fn center(&self) -> Point {
        let sum = self.min + self.max;
        Point {
            x: sum.x / 2,
            y: sum.y / 2,
        }
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y
    }

    pub fn overlap(&self, other: &Self) -> bool {
        !(self.max.x < other.min.x
            || self.min.x > other.max.x
            || self.max.y < other.min.y
            || self.min.y > other.max.y)
    }
}
