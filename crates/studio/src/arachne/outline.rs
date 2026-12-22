// SPDX-License-Identifier: AGPL-3.0-only
//! Makes outlines safe for the skeleton: Bambu Studio v02.09.02.62, the first half of
//! Arachne/WallToolPaths.cpp (Ultimaker, Prusa Research, Bambu Lab and contributors).
use super::grid::Grid;
use super::{MAX_DEVIATION, MAX_RESOLUTION, dot, norm, squared_norm};
use crate::scale;
use clipper6::{Line, Point, Polygon, Polygons, clipper, offset, union_};
use std::f64::consts::PI;

/// What `simplify()` has cut off so far, as twice the area of a fan around the origin.
pub(super) fn shoelace(a: Point, b: Point) -> i64 {
    i64::from(a.x) * i64::from(b.y) - i64::from(a.y) * i64::from(b.x)
}

pub(super) fn sqr(v: i32) -> i64 {
    i64::from(v) * i64::from(v)
}

/// Where a short edge ends when its long neighbour is extended instead of cut off.
pub(super) fn corner(before: [Point; 2], current: Point, next: Point) -> Option<Point> {
    let long = Line::new(current, next);
    let p = Line::new(before[0], before[1]).intersection_infinite(&long)?;
    let off = Line::new(before[1], current).distance_to_infinite_squared(p);
    (off <= sqr(MAX_DEVIATION) as f64
        && squared_norm(p - before[1]) <= sqr(MAX_RESOLUTION)
        && squared_norm(p - next) <= sqr(MAX_RESOLUTION))
    .then_some(p)
}

/// Squared height of a triangle of twice this area.
pub(super) fn squared_height(area: i64, squared_base: i64) -> i64 {
    (area as f64 * area as f64 / squared_base as f64) as i64
}

/// `simplify()` of a polygon: removes vertices of edges below the resolution that move the
/// outline by less than the allowed deviation.
fn simplify(polygon: &mut Polygon) {
    let points = &polygon.points;
    let n = points.len();
    if n <= 3 {
        if n < 3 {
            polygon.points.clear();
        }
        return;
    }
    let mut out: Vec<Point> = Vec::new();
    let mut before = [points[n - 2], points[n - 1]];
    let mut removed = shoelace(before[1], points[0]);
    for i in 0..n {
        let mut current = points[i];
        let next = if i + 1 == n && out.len() > 1 { out[0] } else { points[(i + 1) % n] };
        let previous = before[1];
        let removed_next = shoelace(current, next);
        removed += removed_next;
        let length2 = squared_norm(current - previous);
        if length2 < scale(25.) as i64 {
            continue;
        }
        let base2 = squared_norm(next - previous);
        if base2 == 0 {
            continue;
        }
        let height2 = squared_height(removed + shoelace(next, previous), base2);
        let off = || Line::new(previous, next).distance_to_infinite_squared(current).sqrt();
        if height2 <= sqr(super::scaled(0.005)) && off() <= scale(0.005) {
            continue;
        }
        if length2 < sqr(MAX_RESOLUTION) && height2 <= sqr(MAX_DEVIATION) {
            if squared_norm(current - next) <= 4 * sqr(MAX_RESOLUTION) {
                continue;
            }
            if let Some(p) = corner(before, current, next) {
                current = p;
                if out.pop().is_some() {
                    before[1] = before[0];
                }
            }
        }
        removed = removed_next;
        before = [before[1], current];
        out.push(current);
    }
    polygon.points = out;
}

/// `fixSelfIntersections()`: moves points away from the lines that they almost touch.
fn separate(epsilon: i32, polygons: &mut Polygons) {
    let half = i64::from((epsilon + 1) / 2);
    let distance = i64::max(2, half - 2);
    let mut grid = Grid::new(super::scaled(2.));
    for (p, polygon) in polygons.iter().enumerate() {
        let points = &polygon.points;
        for (i, &a) in points.iter().enumerate() {
            grid.insert_line(a, points[(i + 1) % points.len()], (p, i));
        }
    }
    for p in 0..polygons.len() {
        let n = polygons[p].points.len();
        for i in 0..n {
            for &(q, j) in grid.near(polygons[p].points[i], epsilon) {
                let other = &polygons[q].points;
                let k = (j + 1) % other.len();
                if p == q && (i == j || i == k) {
                    continue;
                }
                let line = Line::new(other[j], other[k]);
                let point = polygons[p].points[i];
                if half * half < squared_norm(point - line.closest_point(point)) {
                    continue;
                }
                let next = polygons[p].points[(i + 1) % n];
                let left = shoelace(line.b - line.a, next - line.a) > 0;
                let along = if left { line.b - line.a } else { line.a - line.b };
                let length = norm(along);
                // Division by zero gives zero on arm64.
                let share = |by: i32| (i64::from(by) * distance).checked_div(length).unwrap_or(0);
                let moved = |v: i32, by: i32| (i64::from(v) + share(by)) as i32;
                polygons[p].points[i] =
                    Point { x: moved(point.x, -along.y), y: moved(point.y, along.x) };
            }
        }
    }
}

/// `removeDegenerateVerts()`: removes tips where an edge folds back onto the one before.
fn remove_folds(polygons: &mut Polygons) {
    let folds = |last: Point, now: Point, next: Point| {
        let (a, b) = (now - last, next - now);
        dot(a, b) == -norm(a) * norm(b)
    };
    polygons.retain_mut(|polygon| {
        let points = &polygon.points;
        let mut out: Vec<Point> = Vec::new();
        let mut changed = false;
        for (i, &now) in points.iter().enumerate() {
            let last_one = i + 1 == points.len();
            if last_one && out.is_empty() {
                break;
            }
            let last = *out.last().unwrap_or(&points[points.len() - 1]);
            let next = if last_one { out[0] } else { points[i + 1] };
            if folds(last, now, next) {
                changed = true;
                while out.len() > 1 && folds(out[out.len() - 2], out[out.len() - 1], next) {
                    out.pop();
                }
            } else {
                out.push(now);
            }
        }
        if changed && out.len() > 2 {
            polygon.points = out;
            return true;
        }
        !changed
    });
}

/// `getAngleLeft()` in `b`.
fn angle_left(a: Point, b: Point, c: Point) -> f32 {
    let (ba, bc) = (a - b, c - b);
    let det = shoelace(ba, bc);
    if det == 0 {
        let same = (ba.x != 0 && (ba.x > 0) == (bc.x > 0)) || (ba.x == 0 && (ba.y > 0) == (bc.y > 0));
        return if same { 0. } else { PI as f32 };
    }
    let angle = -(det as f64).atan2(dot(ba, bc) as f64) as f32;
    if angle >= 0. { angle } else { (PI * 2. + f64::from(angle)) as f32 }
}

/// `removeColinearEdges()`: removes points where the direction changes by less than
/// `max_angle`, in rounds that leave out the neighbours of removed points.
fn remove_colinear(polygon: &mut Polygon, max_angle: f64) {
    loop {
        let mut removed = 0;
        let mut process = vec![true; polygon.points.len()];
        let mut go = true;
        while go {
            go = false;
            let points = &polygon.points;
            let n = points.len();
            if n <= 3 {
                return;
            }
            let mut skip = vec![false; n];
            let mut out = Vec::new();
            let mut i = 0;
            while i < n {
                let point = points[i];
                if !process[i] {
                    out.push(point);
                } else if i == n - 1 && skip[0] {
                    skip[out.len()] = true;
                    go = true;
                    out.push(point);
                } else {
                    let next = points[(i + 1) % n];
                    let mut angle = angle_left(points[(i + n - 1) % n], point, next);
                    if angle >= PI as f32 {
                        angle -= PI as f32;
                    }
                    let angle = f64::from(angle);
                    if angle > max_angle && angle < PI - max_angle {
                        out.push(point);
                    } else if i != n - 1 {
                        skip[out.len()] = true;
                        go = true;
                        out.push(next);
                        i += 1;
                    }
                }
                i += 1;
            }
            removed += n - out.len();
            polygon.points = out;
            process = skip;
        }
        if removed == 0 {
            return;
        }
    }
}

/// `removeSmallAreas()` that keeps holes. For each small hole that lies in a removed
/// outline it drops the last polygon, whichever that is.
fn remove_small(polygons: &mut Polygons, min_area: f64) {
    let mut end = polygons.len();
    let mut holes = Vec::new();
    let mut i = 0;
    while i < end {
        let area = clipper::area(&polygons[i].points);
        if area.abs() < min_area {
            if area >= 0. {
                end -= 1;
                if i == end {
                    break;
                }
                polygons.swap(i, end);
                continue;
            }
            holes.push(polygons[i].points[0]);
        }
        i += 1;
    }
    let outlines = polygons.split_off(end);
    let inside = |hole: &&Point| outlines.iter().any(|outline| outline.contains(**hole, true));
    polygons.truncate(end.saturating_sub(holes.iter().filter(inside).count()));
}

/// The outline that `WallToolPaths::generate()` hands to the skeleton.
pub fn prepare(outline: &[Polygon], bead_width: i32) -> Polygons {
    let epsilon = MAX_DEVIATION / 2 - 1;
    let delta = epsilon as f32;
    let mut out = offset(&offset(&offset(outline, -delta), delta * 2.), -delta);
    out.iter_mut().for_each(simplify);
    out.retain(|polygon| polygon.points.len() >= 3);
    separate(epsilon, &mut out);
    remove_folds(&mut out);
    out.iter_mut().for_each(|polygon| remove_colinear(polygon, 0.005));
    out.retain(|polygon| polygon.points.len() >= 3);
    separate(epsilon, &mut out);
    remove_folds(&mut out);
    let length = f64::from(bead_width) / 2.;
    remove_small(&mut out, length * length);
    union_(&out)
}
