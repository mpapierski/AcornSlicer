// SPDX-License-Identifier: AGPL-3.0-only
//! Operations shared by polygons and polylines: Bambu Studio v02.09.02.62,
//! src/libslic3r/MultiPoint.{hpp,cpp} (Prusa Research, Bambu Lab and contributors).
use crate::line::Line;
use crate::point::{Point, SCALED_EPSILON};

/// `MultiPoint::_douglas_peucker`. Keeps both end points; for a closed contour the caller
/// repeats the first point.
pub fn douglas_peucker(pts: &[Point], tolerance: f64) -> Vec<Point> {
    let mut result_pts = Vec::with_capacity(pts.len());
    let tolerance_sq = tolerance * tolerance;
    let Some(&first) = pts.first() else {
        return result_pts;
    };
    let mut anchor_idx = 0;
    let mut floater_idx = pts.len() - 1;
    result_pts.push(first);
    if anchor_idx == floater_idx {
        return result_pts;
    }
    let mut stack = vec![floater_idx];
    loop {
        let mut max_dist_sq = 0.0;
        let mut furthest_idx = anchor_idx;
        let line = Line::new(pts[anchor_idx], pts[floater_idx]);
        for (i, &p) in pts
            .iter()
            .enumerate()
            .take(floater_idx)
            .skip(anchor_idx + 1)
        {
            let dist_sq = line.distance_to_squared(p);
            if dist_sq > max_dist_sq {
                max_dist_sq = dist_sq;
                furthest_idx = i;
            }
        }
        if max_dist_sq <= tolerance_sq {
            result_pts.push(pts[floater_idx]);
            anchor_idx = floater_idx;
            stack.pop();
            let Some(&next) = stack.last() else {
                return result_pts;
            };
            floater_idx = next;
        } else {
            floater_idx = furthest_idx;
            stack.push(floater_idx);
        }
    }
}

/// `_douglas_peucker` on a closed contour, which starts and ends at its first point.
pub fn douglas_peucker_closed(pts: &[Point], tolerance: f64) -> Vec<Point> {
    let mut closed = pts.to_vec();
    closed.push(pts[0]);
    let mut out = douglas_peucker(&closed, tolerance);
    out.pop();
    out
}

/// Removes successive duplicates, not the pair of the last and the first point.
pub fn remove_duplicate_points(points: &mut Vec<Point>) -> bool {
    let len = points.len();
    points.dedup();
    points.len() < len
}

pub fn has_duplicate_successive_points(points: &[Point]) -> bool {
    points.windows(2).any(|w| w[0] == w[1])
}

/// True if any two of the points are equal.
pub fn has_duplicate_points(mut points: Vec<Point>) -> bool {
    points.sort_unstable_by_key(|p| (p.x, p.y));
    has_duplicate_successive_points(&points)
}

/// Compares a squared distance with an unsquared epsilon, as Studio does.
pub fn remove_colinear_points(points: &mut Vec<Point>) -> bool {
    if points.len() < 3 {
        return false;
    }
    let mut changed = false;
    let mut i = 1;
    while i < points.len() - 1 {
        let line = Line::new(points[i - 1], points[i + 1]);
        if line.distance_to_infinite_squared(points[i]) < SCALED_EPSILON {
            points.remove(i);
            changed = true;
        } else {
            i += 1;
        }
    }
    if points.len() < 3 {
        points.clear();
    }
    changed
}

/// Length of an open path.
pub fn length(points: &[Point]) -> f64 {
    points
        .windows(2)
        .fold(0.0, |total, w| total + (w[1] - w[0]).cast().norm())
}

/// `MultiPoint::rotate(angle)`.
pub fn rotate(points: &mut [Point], angle: f64) {
    let (cos_angle, sin_angle) = (angle.cos(), angle.sin());
    for p in points {
        *p = p.rotated(cos_angle, sin_angle);
    }
}

/// `MultiPoint::rotate(angle, center)`.
pub fn rotate_around(points: &mut [Point], angle: f64, center: Point) {
    let (s, c) = (angle.sin(), angle.cos());
    let origin = center.cast();
    for p in points {
        let v = (*p - center).cast();
        p.x = (-s).mul_add(v.y, c.mul_add(v.x, origin.x)).round() as i32;
        p.y = s.mul_add(v.x, c.mul_add(v.y, origin.y)).round() as i32;
    }
}

pub fn translate(points: &mut [Point], v: Point) {
    for p in points {
        *p = *p + v;
    }
}
