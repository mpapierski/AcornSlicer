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
//!
//! If the part is about as long as the bed, Studio also packs it turned, and keeps what comes
//! closer to the corner. That happens to parts that would fit as they are.
use clipper6::{
    BoundingBox, ExPolygon, JoinType, Point, Polygon, SCALING_FACTOR, multi_point, offset_ex_with,
};
use nfp::Outline;
use std::cmp::Ordering;

mod calipers;
mod hull;
mod nfp;
mod subplex;

/// `MIN_SEPARATION`, which also is the inflation of a part without a brim of its own.
const INFLATION: i32 = 99_999;
/// That of an excluded area: `exclusion_gap` less twice `EPSILON`.
const EXCLUDED_INFLATION: i32 = INFLATION - 20;

/// A rectangular bed from 0 to `size`, in millimetres. Studio also knows beds that start
/// elsewhere, and has other code for round and polygonal ones.
#[derive(Clone, Copy, Debug)]
pub struct Bed<'a> {
    pub size: [f64; 2],
    /// `bed_exclude_area`: the corners of rectangles, four each.
    pub excluded: &'a [[f64; 2]],
}

/// `ModelInstance::apply_arrange_result()`: turns a part around the origin of its mesh, seen from
/// above and in radians, and then moves it by millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub angle: f64,
    pub offset: [f64; 2],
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

/// Where Studio puts a part of these `vertices` with the `center` of their bounds, which is the
/// offset of the volume. The print truncates the offset to units again, which can lose one of
/// them. `None` if the part does not fit, or is flat.
///
/// This is Studio's result if objects are printed layer by layer, without skirt and supports,
/// which shrink the bed. With a printer that moves the bed in Y, Studio also turns parts that
/// are far from square, but not here. Nor is there a `best_object_pos`.
pub fn place(vertices: &[[f32; 3]], center: [f64; 2], bed: Bed) -> Option<Placement> {
    find(vertices, center, bed, true)
}

/// The offset if Studio did not try the part turned, for a plate that cannot turn it.
pub fn center(vertices: &[[f32; 3]], center: [f64; 2], bed: Bed) -> Option<[f64; 2]> {
    find(vertices, center, bed, false).map(|placement| placement.offset)
}

/// `_arrange()`, `_trypack()`
fn find(vertices: &[[f32; 3]], center: [f64; 2], bed: Bed, turns: bool) -> Option<Placement> {
    let mut hull = outline(vertices, center);
    if hull.points.is_empty() {
        return None;
    }
    hull.points.reverse();
    let hull = ExPolygon::from(hull);
    let [x, y] = bed.size.map(ticks);
    let excluded: Vec<_> = bed.excluded.as_chunks::<4>().0.iter().map(excluded_area).collect();
    let bed = BoundingBox::new(Point::default(), Point { x, y });
    let turned = turns.then(|| rescue_angle(&hull, bed.size())).flatten();
    let mut best: Option<(Packed, Part)> = None;
    for angle in std::iter::once(0.).chain(turned) {
        let Some(part) = Part::new(&hull, angle, bed.size()) else { continue };
        let Some(packed) = pack(&bed, &excluded, &part) else { continue };
        if best.as_ref().is_none_or(|(best, _)| packed.score < best.score) {
            best = Some((packed, part));
        }
    }
    let (packed, part) = best?;
    let offset = align(&bed, &excluded, &part, packed.by);
    let offset = [offset.x, offset.y].map(|units| f64::from(units) * SCALING_FACTOR);
    Some(Placement { angle: part.angle, offset })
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

/// `_arrange()`: another angle to try for a part that looks longer than the bed. Studio takes the
/// inflation off the box around the inflated part, but a sharp corner stands out by more than
/// that. So the part can be some tenths of a millimetre shorter than the bed.
fn rescue_angle(part: &ExPolygon, bed: Point) -> Option<f64> {
    let inflated = inflated(part, INFLATION);
    let size = inflated.bounding_box().size();
    let long = size.x - 2 * INFLATION > bed.x || size.y - 2 * INFLATION > bed.y;
    long.then(|| calipers::to_upright(&inflated))
}

/// `_Item`: the outline of a part with the distance it keeps, turned but not moved.
struct Part {
    angle: f64,
    /// Has to be on the bed.
    outline: Polygon,
    /// `useRawShape()`: has to be off the excluded areas. A part as long as the bed still keeps
    /// its distance from these.
    spaced: Polygon,
}

impl Part {
    /// `None` if the part does not fit at this angle.
    fn new(hull: &ExPolygon, angle: f64, bed: Point) -> Option<Self> {
        let turned = |mut polygon: Polygon| {
            multi_point::rotate(&mut polygon.points, angle);
            polygon
        };
        let room = inflation(&turned(hull.contour.clone()).into(), bed)?;
        let outline = turned(inflated(hull, room));
        let spaced = if room == 0 { turned(inflated(hull, INFLATION)) } else { outline.clone() };
        Some(Self { angle, outline, spaced })
    }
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

struct Packed {
    score: f64,
    by: Point,
}

/// `_trypack()` with `AutoArranger::objfunc()`: the translation that brings the centre of the
/// part closest to the top right corner of the bed.
fn pack(bed: &BoundingBox, excluded: &[Polygon], part: &Part) -> Option<Packed> {
    let anchor = nfp::top_right(&part.outline);
    let bounds = part.outline.bounding_box();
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
    let positions = nfp::positions(bed, excluded, &part.outline, &part.spaced);
    for contour in positions.iter().flat_map(ExPolygon::contours) {
        let outline = Outline::new(contour);
        for start in outline.corners() {
            let found = subplex::minimize(|x| score(outline.at(x)), start);
            if best.is_none_or(|(value, _)| found.value < value) {
                best = Some((found.value, outline.at(found.x)));
            }
        }
    }
    best.map(|(score, position)| Packed { score, by: position - anchor })
}

/// `finalAlign()`: centres the part, or as close to it as the excluded areas allow.
fn align(bed: &BoundingBox, excluded: &[Polygon], part: &Part, packed: Point) -> Point {
    let at = |polygon: &Polygon| {
        let mut points = polygon.points.clone();
        multi_point::translate(&mut points, packed);
        points
    };
    let to_center = middle(bed) - middle(&BoundingBox::from_points(&at(&part.outline)));
    let (part, spaced) = (convex_hull(at(&part.outline)), convex_hull(at(&part.spaced)));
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

    /// Where a prism goes on a bed of 256 mm. The offset is in units.
    fn turned<const N: usize>(outline: [[f32; 2]; N], excluded: &[[f64; 2]]) -> Option<(f64, [i32; 2])> {
        let vertices = [0., 3.].map(|z| outline.map(|[x, y]| [x, y, z]));
        let middle = [0, 1].map(|axis| {
            let ends = [f32::min, f32::max].map(|end| outline.iter().map(|p| p[axis]).reduce(end));
            ends.into_iter().flatten().map(f64::from).sum::<f64>() / 2.
        });
        let placed = place(vertices.as_flattened(), middle, Bed { size: [256.; 2], excluded })?;
        Some((placed.angle, placed.offset.map(|mm| (mm / SCALING_FACTOR).round() as i32)))
    }

    fn placed<const N: usize>(outline: [[f32; 2]; N], excluded: &[[f64; 2]]) -> Option<[i32; 2]> {
        let (angle, offset) = turned(outline, excluded)?;
        assert_eq!(angle, 0.);
        Some(offset)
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
    #[test]
    fn a_part_as_long_as_the_bed_may_be_turned() {
        let corner = rectangle([0., 0., 18., 28.]);
        // It fits as it is, but comes closer to the corner if its longest side is upright.
        let sharp = [[0., 0.], [255.8, 50.], [85., 150.]];
        assert_eq!(turned(sharp, &corner), Some((-4.196839884319453, [21_411_947, 2_896_174])));
        let low = [[0., 0.], [255.9, 3.], [128., 40.]];
        assert_eq!(turned(low, &corner), Some((-0.011722805366058197, [4_120, 10_875_163])));
        // This one is too long for the bed in the other direction.
        let slanted = [[0., 0.], [255.9, 10.], [10., 30.]];
        assert_eq!(turned(slanted, &corner), Some((0., [5_206, 11_299_990])));
        // These fit only turned, and not at all.
        let square = [[0., 0.], [128., -128.2], [256.2, 0.], [128., 128.2]];
        assert_eq!(turned(square, &corner), Some((-2.3561945290164603, [21_850_951, 21_850_950])));
        let bar = [[0., 0.], [280., 60.], [277., 72.], [-3., 12.]];
        assert_eq!(turned(bar, &corner), None);
    }
}
