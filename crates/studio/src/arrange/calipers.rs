// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-22, of the angle at which Bambu Studio v02.09.02.62's arranger also tries
//! a part that is about as long as the bed (libnest2d, LGPL-3.0, changed by Prusa Research and
//! Bambu Lab): `rotcalipers`, `minAreaBoundingBox` and `RotatedBox::angleToX` in rotcalipers.hpp,
//! `min_area_boundingbox_rotation` in Arrange.cpp.
use clipper6::{EPSILON, Point, Polygon};
use std::cmp::Ordering;
use std::f64::consts::PI;

/// `RotatedBox`: the direction of one side, and how far the box reaches along it and across.
/// Both are times the length of `axis`.
struct Rectangle {
    axis: Point,
    along: i64,
    across: i64,
}

/// By how much to turn a convex outline for the smallest box around it to be upright. Of boxes
/// with the same area it is the last one.
pub fn to_upright(outline: &Polygon) -> f64 {
    let mut points = outline.points.clone();
    let &[first, second, .., last] = &points[..] else { return 0. };
    if dot(turned(second - first), last - first) < 0 {
        points.reverse();
    }
    let n = points.len();
    let sides: Vec<_> = (0..n).map(|i| points[(i + 1) % n] - points[i]).collect();
    if sides.contains(&Point::default()) {
        // Studio divides by zero when it gets there, and takes 0. Clipper leaves no such points.
        return 0.;
    }
    let around = |axis: Point, [bottom, right, top, left]: [usize; 4]| Rectangle {
        axis,
        along: dot(axis, points[right] - points[left]),
        across: dot(turned(axis), points[top] - points[bottom]),
    };
    let first = |key: fn(Point) -> (i32, i32)| {
        (0..n).min_by_key(|&i| key(points[i])).unwrap_or_default()
    };
    let (bottom, right) = (first(|p| (p.y, -p.x)), first(|p| (-p.x, -p.y)));
    let (top, left) = (first(|p| (-p.y, p.x)), first(|p| (p.x, p.y)));
    let mut touching = [bottom, right, top, left];
    let mut axis = Point { x: 1, y: 0 };
    let mut smallest = around(axis, touching);
    let mut seen = vec![false; n];
    while roll(&mut touching, axis, &sides) && !std::mem::replace(&mut seen[touching[0]], true) {
        axis = sides[(touching[0] + n - 1) % n];
        let next = around(axis, touching);
        if compare(next.area(), smallest.area()) != Ordering::Greater {
            smallest = next;
        }
    }
    smallest.angle()
}

impl Rectangle {
    /// `rectarea()`, as a fraction.
    fn area(&self) -> [i128; 2] {
        [i128::from(self.along) * i128::from(self.across), dot(self.axis, self.axis).into()]
    }

    fn angle(&self) -> f64 {
        let mut angle = f64::from(self.axis.y).atan2(self.axis.x.into());
        if angle.abs() < EPSILON && self.along.abs() < self.across.abs() {
            angle += PI / 2.;
        }
        if angle.is_sign_negative() {
            angle += 2. * PI;
        }
        -angle
    }
}

/// Turns the box around the outline until the next of the `sides` lies on it, which becomes the
/// bottom. `touching` are the points that start the sides next to the bottom, on the right, at the
/// top and on the left. False if there is no next one, as in a rectangle.
fn roll(touching: &mut [usize; 4], axis: Point, sides: &[Point]) -> bool {
    let opposite = |p: Point| Point::default() - p;
    let along = [axis, turned(axis), opposite(axis), opposite(turned(axis))];
    // The squared cosine of the angle between the box and that side, times the squared `axis`.
    let cosines: [[i128; 2]; 4] = std::array::from_fn(|i| {
        let side = sides[touching[i]];
        [i128::from(dot(along[i], side)).pow(2), dot(side, side).into()]
    });
    let most = i128::from(dot(axis, axis));
    let turning = [3, 0, 1, 2].into_iter().filter(|&i| {
        touching[i] != touching[(i + 1) % 4] && cosines[i][0] < most * cosines[i][1]
    });
    let turning: Vec<_> = turning.collect();
    let Some(&bottom) = turning.iter().max_by(|&&a, &&b| compare(cosines[a], cosines[b])) else {
        return false;
    };
    for i in turning {
        if compare(cosines[i], cosines[bottom]).is_eq() {
            touching[i] = (touching[i] + 1) % sides.len();
        }
    }
    touching.rotate_left(bottom);
    true
}

/// Counter-clockwise by a right angle.
fn turned(p: Point) -> Point {
    Point { x: -p.y, y: p.x }
}

fn dot(a: Point, b: Point) -> i64 {
    i64::from(a.x) * i64::from(b.x) + i64::from(a.y) * i64::from(b.y)
}

/// `boost::rational`: compares two fractions exactly. Multiplied out they would not fit.
fn compare(mut a: [i128; 2], mut b: [i128; 2]) -> Ordering {
    loop {
        let [(whole_a, rest_a), (whole_b, rest_b)] =
            [a, b].map(|[top, bottom]| (top.div_euclid(bottom), top.rem_euclid(bottom)));
        if whole_a != whole_b || rest_a == 0 || rest_b == 0 {
            return whole_a.cmp(&whole_b).then(rest_a.cmp(&rest_b));
        }
        // The larger rest is the smaller one upside down.
        (a, b) = ([b[1], rest_b], [a[1], rest_a]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline<const N: usize>(points: [[i32; 2]; N]) -> Polygon {
        Polygon { points: points.map(|[x, y]| Point { x, y }).to_vec() }
    }

    #[test]
    fn fractions_compare_exactly() {
        let large = 1 << 101;
        assert_eq!(compare([large, 3], [large + 1, 3]), Ordering::Less);
        assert_eq!(compare([large + 1, large], [large, large - 1]), Ordering::Less);
        assert_eq!(compare([2 * large, 6 << 50], [large, 3 << 50]), Ordering::Equal);
        assert_eq!(compare([7, 2], [3, 1]), Ordering::Greater);
        assert_eq!(compare([-7, 2], [-3, 1]), Ordering::Less);
        assert_eq!(compare([0, 5], [0, 3]), Ordering::Equal);
    }

    /// The angles come from Bambu Studio 02.09.02.62.
    #[test]
    fn turns_the_smallest_box_upright() {
        let eighth = PI / 4.;
        let turns = |outline: Polygon| -to_upright(&outline) / eighth;
        // Of the four ways to turn a square the last one, and the same if it is clockwise.
        assert_eq!(turns(outline([[0, 0], [9, -9], [18, 0], [9, 9]])), 7.);
        assert_eq!(turns(outline([[9, 9], [18, 0], [9, -9], [0, 0]])), 7.);
        // A tall rectangle is laid down.
        assert_eq!(turns(outline([[0, 0], [9, 0], [9, 4], [0, 4]])), 0.);
        assert_eq!(turns(outline([[0, 0], [4, 0], [4, 9], [0, 9]])), 2.);
        // Two sides reach the box at the same time.
        let slanted = outline([[0, 0], [30, 0], [40, 10], [20, 40], [0, 20]]);
        assert_eq!(to_upright(&slanted), -3.9269908169872414);
        // Equal neighbours.
        assert_eq!(turns(outline([[0, 0], [0, 0], [4, 0], [4, 9]])), 0.);
        assert_eq!(turns(Polygon::default()), 0.);
    }
}
