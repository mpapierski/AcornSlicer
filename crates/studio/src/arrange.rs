// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-22, of where Bambu Studio v02.09.02.62's arranger puts the only part on
//! a plate (Prusa Research, Bambu Lab and contributors, AGPL-3.0; libnest2d, LGPL-3.0):
//! `ModelVolume::calculate_convex_hull_2d`, `Geometry::convex_hull`, `process_arrangeable` in
//! Arrange.cpp, and `finalAlign` in nfpplacer.hpp.
use clipper6::{ExPolygon, JoinType, Point, Polygon, SCALING_FACTOR, offset_ex_with};
use std::cmp::Ordering;

/// `MIN_SEPARATION`, which also is the inflation of a part without a brim of its own.
const INFLATION: f32 = 100_000.;

/// `Geometry::convex_hull()`: counter-clockwise from the leftmost point, without collinear points.
pub fn convex_hull(mut points: Vec<Point>) -> Polygon {
    points.sort_unstable_by_key(|p| (p.x, p.y));
    points.dedup();
    if points.len() < 3 {
        return Polygon::default();
    }
    let mut hull: Vec<Point> = Vec::with_capacity(points.len());
    let mut chain = |points: &mut dyn Iterator<Item = Point>, start: usize| {
        for p in points {
            while let [.., a, b] = hull[start..]
                && turn(p, a, b) != Ordering::Greater
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.len() - 1
    };
    let turning = chain(&mut points.iter().copied(), 0);
    chain(&mut points.iter().rev().skip(1).copied(), turning);
    hull.pop();
    Polygon { points: hull }
}

fn turn(a: Point, b: Point, c: Point) -> Ordering {
    let cross = |a: Point, b: Point| i64::from(a.x) * i64::from(b.y) - i64::from(a.y) * i64::from(b.x);
    (cross(b, c) - cross(a, c) + cross(a, b)).cmp(&0)
}

/// The offset of the instance as the print uses it, for a part whose `vertices` are around the `center` of its own
/// coordinates, on a rectangular bed that starts at 0.
///
/// Studio first packs the part into the top right corner of the bed, by a numeric search along
/// the no-fit polygon, and then moves its centre to that of the bed. The search is not ported:
/// it ends in the corner or one unit before it, which only matters because the two ends of the
/// part are halved as integers. A centred part that touches an excluded area is also moved
/// away from it by Studio, but not here.
pub fn center(
    vertices: impl Iterator<Item = [f32; 2]>,
    center: [f64; 2],
    bed: [f64; 2],
) -> Option<Point> {
    let ticks = |mm: f64| (mm / SCALING_FACTOR) as i32;
    let points = vertices.map(|v| v.map(|mm| ticks(mm.into()))).map(|[x, y]| Point { x, y });
    let mut hull = convex_hull(points.collect());
    let offset = center.map(ticks);
    for p in &mut hull.points {
        *p = Point { x: p.x + offset[0], y: p.y + offset[1] };
    }
    hull.points.reverse();
    let shape = ExPolygon { contour: hull, holes: Vec::new() };
    let inflated = offset_ex_with(&shape, INFLATION, JoinType::Square, 3.);
    let points = &inflated.first().unwrap_or(&shape).contour.points;
    let along = |axis: fn(&Point) -> i32, bed: f64, short: i32| {
        let (min, max) = (points.iter().map(axis).min()?, points.iter().map(axis).max()?);
        let packed = ticks(bed) - short - max;
        let offset = packed + ticks(bed) / 2 - ((min + packed) / 2 + (max + packed) / 2);
        // The instance keeps it in mm, and `PrintInstance::shift` truncates it back.
        Some(ticks(f64::from(offset) * SCALING_FACTOR))
    };
    Some(Point { x: along(|p| p.x, bed[0], 1)?, y: along(|p| p.y, bed[1], 0)? })
}
