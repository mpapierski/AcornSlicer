// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-22, of where Bambu Studio v02.09.02.62's arranger puts the only part on
//! a plate (Prusa Research, Bambu Lab and contributors, AGPL-3.0; libnest2d, LGPL-3.0):
//! `ModelVolume::calculate_convex_hull_2d`, `Geometry::convex_hull`, `process_arrangeable`,
//! `_arrange` and `objfunc` in Arrange.cpp, `_trypack` and `finalAlign` in nfpplacer.hpp.
//!
//! Studio first packs the part into the top right corner of the bed, by a numeric search along
//! the positions in which it touches the edge of the bed or an excluded area. Then it moves the
//! centre of the part to that of the bed. It halves both ends of the part as integers, so where
//! the search ends decides the last unit of the offset.
use clipper6::{
    BoundingBox, ExPolygon, JoinType, Point, Polygon, SCALING_FACTOR, multi_point, offset_ex_with,
};
use nfp::Outline;
use std::cmp::Ordering;

mod hull;
mod nfp;
mod subplex;

/// `MIN_SEPARATION`, which also is the inflation of a part without a brim of its own.
const INFLATION: i32 = 99_999;
/// That of an excluded area: `exclusion_gap` less twice `EPSILON`.
const EXCLUDED_INFLATION: i32 = INFLATION - 20;

/// A rectangular bed from 0 to `size`, in millimetres.
#[derive(Clone, Copy, Debug)]
pub struct Bed<'a> {
    pub size: [f64; 2],
    /// `bed_exclude_area`: the corners of rectangles, four each.
    pub excluded: &'a [[f64; 2]],
}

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

/// `ModelInstance::get_offset()` in millimetres, for a part of these `vertices` with the
/// `center` of their bounds, which is the offset of the volume. The print truncates the result
/// to units again, which can lose one of them. `None` if the part does not fit.
///
/// This is Studio's result if objects are printed layer by layer, without skirt and supports,
/// which shrink the bed. If the part is too long for the bed, or with a printer that moves the
/// bed in Y, Studio also tries it turned, but not here. Nor is there a `best_object_pos`.
pub fn center(vertices: &[[f32; 3]], center: [f64; 2], bed: Bed) -> Option<[f64; 2]> {
    let mut hull = outline(vertices, center);
    if hull.points.is_empty() {
        return None;
    }
    hull.points.reverse();
    let hull = ExPolygon::from(hull);
    let [x, y] = bed.size.map(ticks);
    let excluded: Vec<_> = bed.excluded.as_chunks::<4>().0.iter().map(excluded_area).collect();
    let bed = BoundingBox::new(Point::default(), Point { x, y });
    let room = inflation(&hull, bed.size())?;
    let part = inflated(&hull, room);
    // `useRawShape()`: a part as long as the bed still keeps its distance from excluded areas.
    let spaced = if room == 0 { inflated(&hull, INFLATION) } else { part.clone() };
    let packed = pack(&bed, &excluded, &part, &spaced)?;
    let offset = align(&bed, &excluded, &part, &spaced, packed);
    Some([offset.x, offset.y].map(|units| f64::from(units) * SCALING_FACTOR))
}

/// `ModelObject::convex_hull_2d()`, `ModelVolume::calculate_convex_hull_2d()`: the outline of
/// the convex hull, not of all vertices. Cut to units, a vertex in the middle of an edge of that
/// hull often comes to lie outside of the edge, and Studio does not see it.
fn outline(vertices: &[[f32; 3]], center: [f64; 2]) -> Polygon {
    let [x, y] = center.map(|mm| mm as f32);
    let corners = hull::corners(vertices).into_iter().map(|p| [p[0] - x, p[1] - y]);
    let points = corners.map(|p| p.map(|mm| ticks(mm.into()))).map(|[x, y]| Point { x, y });
    let mut outline = convex_hull(points.collect());
    let [x, y] = center.map(ticks);
    multi_point::translate(&mut outline.points, Point { x, y });
    outline
}

/// `scaled()`
fn ticks(mm: f64) -> i32 {
    (mm / SCALING_FACTOR) as i32
}

/// `preprocess_exclude_areas()`, `process_arrangeable()`
fn excluded_area(corners: &[[f64; 2]; 4]) -> Polygon {
    let side = |axis: usize, pick: fn(f64, f64) -> f64| {
        ticks(corners.iter().map(|p| p[axis]).reduce(pick).unwrap_or_default())
    };
    let (left, right) = (side(0, f64::min), side(0, f64::max));
    let (bottom, top) = (side(1, f64::min), side(1, f64::max));
    let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
    let points = corners.map(|(x, y)| Point { x, y }).to_vec();
    inflated(&Polygon { points }.into(), EXCLUDED_INFLATION)
}

/// `_Item::infaltedShape()`
fn inflated(shape: &ExPolygon, distance: i32) -> Polygon {
    let grown = offset_ex_with(shape, distance as f32, JoinType::Square, 3.);
    grown.into_iter().next().unwrap_or_else(|| shape.clone()).contour
}

/// `_arrange()`: less than `INFLATION` for a part that leaves less space on the bed.
fn inflation(part: &ExPolygon, bed: Point) -> Option<i32> {
    let room = |size: Point| (bed.x - size.x).min(bed.y - size.y);
    let half = room(part.contour.bounding_box().size()) / 2;
    let mut inflation = half.min(INFLATION);
    if inflation > 0 && inflation < INFLATION {
        let missing = -room(inflated(part, inflation).bounding_box().size());
        if missing > 1 {
            inflation -= missing;
        }
    }
    (inflation >= 0).then_some(inflation)
}

/// `_Box::center()`
fn middle(bounds: &BoundingBox) -> Point {
    let half = |min: i32, max: i32| min / 2 + max / 2;
    Point { x: half(bounds.min.x, bounds.max.x), y: half(bounds.min.y, bounds.max.y) }
}

/// `_trypack()` with `AutoArranger::objfunc()`: the translation that brings the centre of the
/// part closest to the top right corner of the bed.
fn pack(bed: &BoundingBox, excluded: &[Polygon], part: &Polygon, spaced: &Polygon) -> Option<Point> {
    let anchor = nfp::top_right(part);
    let bounds = part.bounding_box();
    let size = bed.size().cast();
    let norm = (2. * (size.x * size.y)).sqrt();
    // `overfit()`: with excluded areas Studio takes another function that leaves it out.
    let excess = (bounds.size() - bed.size()).cast();
    let miss = if excluded.is_empty() { excess.x.max(0.) + excess.y.max(0.) } else { 0. };
    let score = |position: Point| {
        let by = position - anchor;
        let center = middle(&BoundingBox::new(bounds.min + by, bounds.max + by));
        let away = (bed.max - center).cast();
        let distance = away.x.mul_add(away.x, away.y * away.y).sqrt();
        // One for the filament that the part adds to the plate.
        miss.mul_add(miss, 0.5 * (distance / norm) + 1.)
    };
    let mut best: Option<(f64, Point)> = None;
    for contour in nfp::positions(bed, excluded, part, spaced).iter().flat_map(ExPolygon::contours) {
        let outline = Outline::new(contour);
        for start in outline.corners() {
            let found = subplex::minimize(|x| score(outline.at(x)), start);
            if best.is_none_or(|(value, _)| found.value < value) {
                best = Some((found.value, outline.at(found.x)));
            }
        }
    }
    best.map(|(_, position)| position - anchor)
}

/// `finalAlign()`: centres the part, or as close to it as the excluded areas allow.
fn align(bed: &BoundingBox, excluded: &[Polygon], part: &Polygon, spaced: &Polygon, packed: Point) -> Point {
    let at = |polygon: &Polygon| {
        let mut points = polygon.points.clone();
        multi_point::translate(&mut points, packed);
        points
    };
    let to_center = middle(bed) - middle(&BoundingBox::from_points(&at(part)));
    let (part, spaced) = (convex_hull(at(part)), convex_hull(at(spaced)));
    let free = nfp::positions(bed, excluded, &part, &spaced);
    if free.is_empty() {
        return packed;
    }
    let wanted = middle(bed) + (nfp::top_right(&part) - middle(&part.bounding_box()));
    let shift = if free.iter().any(|area| area.contains(wanted, false)) {
        to_center
    } else {
        to_center + (nfp::projection(&free, wanted) - wanted)
    };
    packed + shift
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The offset in units of a prism on a bed of 256 mm.
    fn placed<const N: usize>(outline: [[f32; 2]; N], excluded: &[[f64; 2]]) -> Option<[i32; 2]> {
        let vertices = [0., 3.].map(|z| outline.map(|[x, y]| [x, y, z]));
        let middle = [0, 1].map(|axis| {
            let ends = [f32::min, f32::max].map(|end| outline.iter().map(|p| p[axis]).reduce(end));
            ends.into_iter().flatten().map(f64::from).sum::<f64>() / 2.
        });
        let offset = center(vertices.as_flattened(), middle, Bed { size: [256.; 2], excluded })?;
        Some(offset.map(|mm| (mm / SCALING_FACTOR).round() as i32))
    }

    fn rectangle([left, bottom, right, top]: [f64; 4]) -> [[f64; 2]; 4] {
        [[left, bottom], [right, bottom], [right, top], [left, top]]
    }

    /// The numbers in these tests come from Bambu Studio 02.09.02.62.
    #[test]
    fn centres_a_lone_part_like_studio() {
        let corner = rectangle([0., 0., 18., 28.]);
        let cube = [[0., 0.], [10., 0.], [10., 10.], [0., 10.]];
        assert_eq!(placed(cube, &corner), Some([12_300_000, 12_300_001]));
        let triangle = [[0., 0.], [60., 0.], [30., 50.]];
        assert_eq!(placed(triangle, &corner), Some([9_800_000, 10_300_000]));
        // What Studio centres is the outline one millimetre around the part, and that has no
        // sharp corners.
        let blade = [[7.9, 20.7], [29.1, 8.7], [29.4, 10.2]];
        assert_eq!(placed(blade, &corner), Some([10_949_469, 11_319_876]));
        // One unit less in X if the points within the sides counted.
        let kite = [[9.52, 8.86], [11.2, 5.5], [14.59, 5.41], [22.5, 5.2], [18.39, 6.73], [8.8, 10.3]];
        assert_eq!(placed(kite, &corner), Some([11_237_795, 12_017_374]));
    }

    #[test]
    fn moves_a_centred_part_away_from_excluded_areas() {
        let middle = rectangle([100., 100., 150., 160.]);
        let top = rectangle([0., 120., 256., 256.]);
        let triangle = [[0., 0.], [60., 0.], [30., 50.]];
        assert_eq!(placed(triangle, &middle), Some([13_933_414, 7_819_951]));
        assert_eq!(placed(triangle, &top), Some([9_800_000, 6_800_021]));
        let rhomb = [[0., 20.], [35., 0.], [70., 20.], [35., 40.]];
        assert_eq!(placed(rhomb, &middle), Some([9_300_000, 5_800_024]));
    }

    #[test]
    fn a_part_as_long_as_the_bed_keeps_less_distance() {
        let corner = rectangle([0., 0., 18., 28.]);
        let tall = [[0., 0.], [20., 0.], [20., 255.99], [0., 255.99]];
        assert_eq!(placed(tall, &corner), Some([11_800_000, 500]));
        assert_eq!(placed(tall, &[]), Some([11_799_999, 500]));
        let full = [[0., 0.], [256., 0.], [256., 256.], [0., 256.]];
        assert_eq!(placed(full, &[]), Some([0, 1]));
        assert_eq!(placed(full, &corner), None);
        assert_eq!(placed([[0., 0.], [257., 0.], [257., 9.], [0., 9.]], &[]), None);
    }
}
