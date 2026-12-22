// SPDX-License-Identifier: AGPL-3.0-only
//! Closed contours: Bambu Studio v02.09.02.62, src/libslic3r/Polygon.{hpp,cpp}
//! (Prusa Research, Bambu Lab and contributors).
use crate::bounding_box::BoundingBox;
use crate::clipper::{self, PolyFillType, orientation, point_in_polygon};
use crate::clipper_utils::simplify_polygons;
use crate::line::{Line, Lines};
use crate::multi_point::{douglas_peucker_closed, has_duplicate_points as any_duplicate};
use crate::point::{EPSILON, Point, SCALED_EPSILON, Vec2d, cross2};
use crate::polyline::Polyline;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Polygon {
    pub points: Vec<Point>,
}

pub type Polygons = Vec<Polygon>;

impl From<Vec<Point>> for Polygon {
    fn from(points: Vec<Point>) -> Self {
        Self { points }
    }
}

impl Polygon {
    /// `Polygon::area`, not `ClipperLib::Area`: the two round differently.
    pub fn area(&self) -> f64 {
        let mut a = 0.0;
        if self.points.len() >= 3 {
            let mut p1 = self.points[self.points.len() - 1].cast();
            for p in &self.points {
                let p2 = p.cast();
                a += cross2(p1, p2);
                p1 = p2;
            }
        }
        0.5 * a
    }

    pub fn is_counter_clockwise(&self) -> bool {
        orientation(&self.points)
    }

    pub fn make_counter_clockwise(&mut self) -> bool {
        let reverse = !self.is_counter_clockwise();
        if reverse {
            self.points.reverse();
        }
        reverse
    }

    pub fn make_clockwise(&mut self) -> bool {
        let reverse = self.is_counter_clockwise();
        if reverse {
            self.points.reverse();
        }
        reverse
    }

    pub fn length(&self) -> f64 {
        let Some(&last) = self.points.last() else {
            return 0.0;
        };
        let mut l = (last - self.points[0]).cast().norm();
        for w in self.points.windows(2) {
            l += (w[1] - w[0]).cast().norm();
        }
        l
    }

    /// Edges starting with the one of the first point, none for less than 3 points.
    pub fn lines(&self) -> Lines {
        if self.points.len() <= 2 {
            return Lines::new();
        }
        let next = self.points.iter().cycle().skip(1);
        self.points
            .iter()
            .zip(next)
            .map(|(&a, &b)| Line::new(a, b))
            .collect()
    }

    pub fn bounding_box(&self) -> BoundingBox {
        BoundingBox::from_points(&self.points)
    }

    pub fn douglas_peucker(&mut self, tolerance: f64) {
        self.points = douglas_peucker_closed(&self.points, tolerance);
    }

    /// Clipper reorients clockwise contours.
    pub fn simplify(&self, tolerance: f64) -> Polygons {
        simplify_polygons(
            &[Self::from(douglas_peucker_closed(&self.points, tolerance))],
            false,
        )
    }

    pub fn centroid(&self) -> Point {
        let mut area_sum = 0.0;
        let mut c = Vec2d::default();
        if self.points.len() >= 3 {
            let mut p1 = self.points[self.points.len() - 1].cast();
            for p in &self.points {
                let p2 = p.cast();
                let a = cross2(p1, p2);
                area_sum += a;
                c = c + (p1 + p2) * a;
                p1 = p2;
            }
        }
        let d = 3.0 * area_sum;
        Point::lrint(c.x / d, c.y / d)
    }

    /// Opens the contour at a vertex, which is repeated at the end.
    pub fn split_at_index(&self, index: usize) -> Polyline {
        let mut points = Vec::with_capacity(self.points.len() + 1);
        points.extend_from_slice(&self.points[index..]);
        points.extend_from_slice(&self.points[..=index]);
        Polyline { points }
    }

    /// The closest point of the contour.
    pub fn point_projection(&self, point: Point) -> Point {
        let mut proj = point;
        let mut dmin = f64::MAX;
        let mut consider = |p: Point| {
            let d = (point - p).cast().norm();
            if d < dmin {
                dmin = d;
                proj = p;
            }
        };
        for (i, &pt0) in self.points.iter().enumerate() {
            let pt1 = self.points[if i + 1 == self.points.len() { 0 } else { i + 1 }];
            consider(pt0);
            consider(pt1);
            let v1 = (pt1 - pt0).cast();
            let div = v1.squared_norm();
            if div > 0.0 {
                let t = v1.dot((point - pt0).cast()) / div;
                if t > 0.0 && t < 1.0 {
                    let foot = |p: i32, v: f64| (t.mul_add(v, f64::from(p)) + 0.5).floor() as i32;
                    consider(Point {
                        x: foot(pt0.x, v1.x),
                        y: foot(pt0.y, v1.y),
                    });
                }
            }
        }
        proj
    }

    /// Free function `contains(polygon, p, border_result)`.
    pub fn contains(&self, p: Point, border_result: bool) -> bool {
        match point_in_polygon(&p, &self.points) {
            -1 => border_result,
            inside => inside % 2 == 1,
        }
    }
}

/// `contains(polygons, p, border_result)`: even-odd over all the contours.
pub fn contains(polygons: &[Polygon], p: Point, border_result: bool) -> bool {
    let mut count_inside = 0;
    for poly in polygons {
        match point_in_polygon(&p, &poly.points) {
            -1 => return border_result,
            inside => count_inside += inside,
        }
    }
    count_inside % 2 == 1
}

pub fn area(polygons: &[Polygon]) -> f64 {
    polygons.iter().fold(0.0, |s, p| s + p.area())
}

pub fn get_extents(polygons: &[Polygon]) -> BoundingBox {
    let Some((first, rest)) = polygons.split_first() else {
        return BoundingBox::default();
    };
    let mut bb = first.bounding_box();
    for p in rest {
        bb.merge(&p.bounding_box());
    }
    bb
}

/// True if any two points of all the contours are equal.
pub fn has_duplicate_points(polygons: &[Polygon]) -> bool {
    any_duplicate(
        polygons
            .iter()
            .flat_map(|p| p.points.iter().copied())
            .collect(),
    )
}

/// `remove_same_neighbor`, the last and first points being neighbours too.
pub fn remove_same_neighbor(polygon: &mut Polygon) -> bool {
    let points = &mut polygon.points;
    let len = points.len();
    if len == 0 {
        return false;
    }
    points.dedup();
    if points[points.len() - 1] == points[0] {
        points.pop();
    }
    points.len() < len
}

/// Also drops contours left with less than 3 points.
pub fn remove_same_neighbor_all(polygons: &mut Polygons) -> bool {
    let mut exist = false;
    for polygon in polygons.iter_mut() {
        exist |= remove_same_neighbor(polygon);
    }
    polygons.retain(|p| p.points.len() > 2);
    exist
}

fn is_stick(p1: Point, p2: Point, p3: Point) -> bool {
    let (v1, v2) = (p2 - p1, p3 - p2);
    let dir = i64::from(v1.x) * i64::from(v2.x) + i64::from(v1.y) * i64::from(v2.y);
    if dir > 0 {
        return false;
    }
    let (v1, v2) = (v1.cast(), v2.cast());
    let l2_1 = v1.x.mul_add(v1.x, v1.y * v1.y);
    let l2_2 = v2.x.mul_add(v2.x, v2.y * v2.y);
    if dir == 0 {
        // A perpendicular corner, or a zero edge length.
        return l2_1 == 0.0 || l2_2 == 0.0;
    }
    let cross = v1.x.mul_add(v2.y, -(v2.x * v1.y));
    let dist2 = cross * cross / if l2_1 < l2_2 { l2_2 } else { l2_1 };
    dist2 < EPSILON * EPSILON
}

/// Removes tentacles of zero area.
pub fn remove_sticks(poly: &mut Polygon) -> bool {
    let points = &mut poly.points;
    let mut modified = false;
    let mut j = 1;
    for i in 1..points.len().saturating_sub(1) {
        if !is_stick(points[j - 1], points[i], points[i + 1]) {
            points[j] = points[i];
            j += 1;
        }
    }
    j += 1;
    if j < points.len() {
        points[j - 1] = points[points.len() - 1];
        points.truncate(j);
        modified = true;
    }
    while let [first, .., prev, last] = points[..]
        && is_stick(prev, last, first)
    {
        points.pop();
        modified = true;
    }
    // Studio does not report this one as a modification.
    while let [first, second, .., last] = points[..]
        && is_stick(last, first, second)
    {
        points.remove(0);
    }
    modified
}

pub fn remove_sticks_all(polys: &mut Polygons) -> bool {
    let mut modified = false;
    for poly in polys.iter_mut() {
        modified |= remove_sticks(poly);
    }
    polys.retain(|p| p.points.len() >= 3);
    modified
}

pub fn remove_degenerate(polys: &mut Polygons) -> bool {
    let len = polys.len();
    polys.retain(|p| p.points.len() >= 3);
    polys.len() < len
}

pub fn remove_small(polys: &mut Polygons, min_area: f64) -> bool {
    let len = polys.len();
    polys.retain(|p| p.area().abs() >= min_area);
    polys.len() < len
}

/// Drops the points closer than `SCALED_EPSILON` to the segment that skips them.
pub fn remove_collinear(poly: &mut Polygon) {
    let len = poly.points.len();
    if len <= 2 {
        return;
    }
    let mut pp = Vec::with_capacity(len + 2);
    pp.push(poly.points[len - 1]);
    pp.append(&mut poly.points);
    pp.push(pp[1]);
    let mut i = 0;
    while i < pp.len() - 2 {
        let mut k = i + 1;
        while k < pp.len() - 1 {
            if Line::new(pp[i], pp[k + 1]).distance_to(pp[k]) < SCALED_EPSILON {
                k += 1;
            } else {
                // The first point is the last one repeated.
                if i > 0 {
                    poly.points.push(pp[i]);
                }
                i = k;
                break;
            }
        }
        if k > pp.len() - 2 {
            break;
        }
    }
    poly.points.push(pp[i]);
}

/// Simplifies one by one, keeping the orientation of each source contour.
pub fn polygons_simplify(source_polygons: &[Polygon], tolerance: f64) -> Polygons {
    let mut out = Vec::with_capacity(source_polygons.len());
    for source in source_polygons {
        let simplified = douglas_peucker_closed(&source.points, tolerance);
        let ccw = clipper::area(&simplified) > 0.0;
        for mut path in clipper::simplify_polygon(&simplified, PolyFillType::NonZero) {
            if !ccw {
                path.reverse();
            }
            out.push(Polygon::from(path));
        }
    }
    out
}

/// Same contours up to the choice of the first point.
pub fn polygons_match(l: &Polygon, r: &Polygon) -> bool {
    if l.points.len() != r.points.len() || l.points.is_empty() {
        return false;
    }
    let Some(start) = l.points.iter().position(|&p| p == r.points[0]) else {
        return false;
    };
    let (head, tail) = l.points.split_at(start);
    r.points.starts_with(tail) && r.points.ends_with(head)
}

pub fn to_polylines(polygons: &[Polygon]) -> Vec<Polyline> {
    polygons.iter().map(Polyline::from).collect()
}
