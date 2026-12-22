// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-22, of where Bambu Studio v02.09.02.62's arranger may put a part
//! (libnest2d, LGPL-3.0, changed by Prusa Research and Bambu Lab): `nfpInnerRectBed` and
//! `nfpConvexOnly` in geometry_traits_nfp.hpp, `calcnfp`, `correctNfpPosition` and `EdgeCache`
//! in nfpplacer.hpp, `projection_onto` in ExPolygon.cpp.
use clipper6::sort::std_sort;
use clipper6::{
    ApplySafetyOffset, BoundingBox, ExPolygon, ExPolygons, Point, Polygon, Polyline, diff_ex,
    diff_pl, multi_point, offset_polylines,
};
use std::f64::consts::PI;

/// `_vsort`
fn height(p: &&Point) -> (i32, i32) {
    (p.y, p.x)
}

/// `rightmostUpVertex()`: stands for the position of a part.
pub fn top_right(polygon: &Polygon) -> Point {
    polygon.points.iter().max_by_key(height).copied().unwrap_or_default()
}

fn bottom_left(polygon: &Polygon) -> Point {
    polygon.points.iter().min_by_key(height).copied().unwrap_or_default()
}

/// `calcnfp()`: where the `top_right()` vertex of a convex part may be. The part itself has to
/// stay on the bed, and its `spaced` outline off the excluded areas.
pub fn positions(bed: &BoundingBox, excluded: &[Polygon], part: &Polygon, spaced: &Polygon) -> ExPolygons {
    let Some(inner) = within(bed, part) else { return ExPolygons::new() };
    let anchor = top_right(part) - top_right(spaced);
    let barred = excluded.iter().map(|fixed| {
        let mut nfp = around(fixed, spaced);
        let shift = bottom_left(fixed) - bottom_left(&nfp) + anchor;
        multi_point::translate(&mut nfp.points, shift);
        ExPolygon::from(nfp)
    });
    let barred: ExPolygons = barred.collect();
    if inner.area() != 0. {
        return diff_ex(&inner, &barred, ApplySafetyOffset::No);
    }
    // The part is as long as the bed.
    let BoundingBox { min, max, .. } = inner.bounding_box();
    if min == max {
        let free = !barred.iter().any(|area| area.contains(min, false));
        return free.then(|| inner.into()).into_iter().collect();
    }
    let lines = diff_pl(&Polyline { points: vec![min, max] }, &barred);
    let lines = lines.iter().filter(|line| line.points.first() != line.points.last());
    let bands = lines.flat_map(|line| offset_polylines(line, 1.));
    bands.filter(|band| band.points.len() > 2).map(ExPolygon::from).collect()
}

/// `nfpInnerRectBed()`: the positions on the bed. One unit too long still fits.
fn within(bed: &BoundingBox, part: &Polygon) -> Option<Polygon> {
    let bounds = part.bounding_box();
    let anchor = top_right(part);
    let (left, right) = (bed.min.x + (anchor.x - bounds.min.x), bed.max.x + (anchor.x - bounds.max.x));
    let (bottom, top) = (bed.min.y + bounds.size().y, bed.max.y);
    if left > right + 1 || bottom > top + 1 {
        return None;
    }
    let corners = [(left, top), (right, top), (right, bottom), (left, bottom), (left, top)];
    Some(Polygon { points: corners.map(|(x, y)| Point { x, y }).to_vec() })
}

/// `nfpConvexOnly()`: the positions at which two convex outlines touch, somewhere in the plane.
fn around(fixed: &Polygon, moving: &Polygon) -> Polygon {
    let sides = |p: &Polygon, sign: i32| -> Vec<Point> {
        let next = p.points.iter().cycle().skip(1);
        let sides = p.points.iter().zip(next).map(|(&a, &b)| if sign > 0 { b - a } else { a - b });
        sides.filter(|&side| side != Point::default()).collect()
    };
    let mut sides = [sides(fixed, 1), sides(moving, -1)].concat();
    std_sort(&mut sides, turns_less);
    let ends = sides.iter().scan(Point::default(), |end, &side| {
        *end = *end + side;
        Some(*end)
    });
    Polygon { points: std::iter::once(Point::default()).chain(ends).collect() }
}

/// Orders by the angle to the X axis. Studio compares squared cosines as exact fractions
/// inside of a quadrant.
fn turns_less(a: &Point, b: &Point) -> bool {
    let quadrant = |p: &Point| match (p.x.signum(), p.y.signum()) {
        (1, 0 | 1) => 0,
        (0 | -1, 1) => 1,
        (-1, 0 | -1) => 2,
        _ => 3,
    };
    let cross = i64::from(a.x) * i64::from(b.y) - i64::from(a.y) * i64::from(b.x);
    let (qa, qb) = (quadrant(a), quadrant(b));
    if qa == qb { cross > 0 } else { qa < qb }
}

/// `projection_onto()`: the closest point of all outlines, cut to units on each line.
pub fn projection(areas: &[ExPolygon], from: Point) -> Point {
    let mut closest = (f64::MAX, Point::default());
    for contour in areas.iter().flat_map(ExPolygon::contours) {
        let distance = |p: Point| (p - from).cast().norm();
        let mut nearest = (distance(contour.points[0]), contour.points[0]);
        for line in contour.lines() {
            let p = line.projection(from);
            if distance(p) < nearest.0 {
                nearest = (distance(p), p);
            }
        }
        let squared = (from - nearest.1).cast().squared_norm();
        if squared < closest.0 {
            closest = (squared, nearest.1);
        }
    }
    closest.1
}

struct Side {
    from: Point,
    cos: f64,
    sin: f64,
    /// The length of the outline up to the end of this side.
    end: f64,
}

/// `EdgeCache`: an outline whose points have positions from 0 to 1.
pub struct Outline {
    sides: Vec<Side>,
    length: f64,
}

impl Outline {
    pub fn new(contour: &Polygon) -> Self {
        let points = &contour.points;
        let mut length = 0.;
        let sides = points.iter().zip(points.iter().cycle().skip(1)).enumerate();
        let sides = sides.filter(|&(i, (a, b))| i + 1 < points.len() || a != b);
        let sides = sides.map(|(_, (&from, &to))| {
            let d = (to - from).cast();
            length += d.x.mul_add(d.x, d.y * d.y).sqrt();
            let mut angle = d.y.atan2(d.x);
            if angle.is_sign_negative() {
                angle += 2. * PI;
            }
            Side { from, cos: angle.cos(), sin: angle.sin(), end: length }
        });
        Self { sides: sides.collect(), length }
    }

    /// Where the searches start: with an accuracy of 1 at each corner but the last one.
    pub fn corners(&self) -> impl Iterator<Item = f64> {
        let ends = self.sides.iter().take(self.sides.len().saturating_sub(1));
        std::iter::once(0.).chain(ends.map(|side| side.end / self.length))
    }

    /// `coords()`
    pub fn at(&self, position: f64) -> Point {
        if self.length <= 0. {
            return self.sides.first().map(|side| side.from).unwrap_or_default();
        }
        let along = position * self.length;
        let i = self.sides.partition_point(|side| side.end < along);
        let side = &self.sides[i];
        let rest = along - if i > 0 { self.sides[i - 1].end } else { 0. };
        let step = |ratio: f64| (rest * ratio).round() as i32;
        side.from + Point { x: step(side.cos), y: step(side.sin) }
    }
}
