// SPDX-License-Identifier: AGPL-3.0-only
//! The parts of Clipper 2.1.5.2 (Angus Johnson, Boost Software License 1.0) that Bambu Studio
//! v02.09.02.62 slices with: clipper.engine.cpp, the square joins of clipper.offset.cpp and
//! clipper.core.h, with the wrappers of src/libslic3r/Clipper2Utils.cpp and
//! Clipper2ZUtils.hpp (Bambu Lab and contributors).
mod engine;

pub use engine::{Clipper, Fill, Operation};

use clipper6::{Point, Polygon, Polyline, Polylines};

/// `Point64`. Points with another `z` are equal, as in Clipper.
#[derive(Clone, Copy, Debug, Default)]
pub struct P {
    pub x: i64,
    pub y: i64,
    pub z: i64,
}

impl PartialEq for P {
    fn eq(&self, other: &Self) -> bool {
        self.x == other.x && self.y == other.y
    }
}

impl P {
    pub fn new(p: Point, z: i64) -> Self {
        Self { x: p.x.into(), y: p.y.into(), z }
    }

    pub fn point(self) -> Point {
        Point { x: self.x as i32, y: self.y as i32 }
    }
}

fn cross(a: P, b: P, c: P) -> f64 {
    let minus = -((b.y - a.y) as f64 * (c.x - b.x) as f64);
    ((b.x - a.x) as f64).mul_add((c.y - b.y) as f64, minus)
}

fn dot(a: P, b: P, c: P) -> f64 {
    let plus = (b.y - a.y) as f64 * (c.y - b.y) as f64;
    ((b.x - a.x) as f64).mul_add((c.x - b.x) as f64, plus)
}

fn is_collinear(a: P, shared: P, b: P) -> bool {
    let product = |m: i64, n: i64| i128::from(m) * i128::from(n);
    product(shared.x - a.x, b.y - shared.y) == product(shared.y - a.y, b.x - shared.x)
}

/// `PerpendicDistFromLineSqrd()`.
fn line_distance_squared(p: P, from: P, to: P) -> f64 {
    let (a, b) = ((p.x - from.x) as f64, (p.y - from.y) as f64);
    let (c, d) = ((to.x - from.x) as f64, (to.y - from.y) as f64);
    if c == 0. && d == 0. {
        return 0.;
    }
    let distance = a.mul_add(d, -(c * b));
    distance * distance / c.mul_add(c, d * d)
}

/// Where the lines through `a`, `b` and `c`, `d` cross: the position on the first line.
fn crossing(a: [f64; 2], [dx1, dy1]: [f64; 2], c: [f64; 2], [dx2, dy2]: [f64; 2]) -> Option<f64> {
    let det = dy1.mul_add(dx2, -(dy2 * dx1));
    (det != 0.).then(|| (a[0] - c[0]).mul_add(dy2, -((a[1] - c[1]) * dx2)) / det)
}

/// `GetSegmentIntersectPt()`: truncates. `None` for parallel lines.
fn intersection(a: P, b: P, c: P, d: P) -> Option<P> {
    let [dx1, dy1] = [(b.x - a.x) as f64, (b.y - a.y) as f64];
    let second = [(d.x - c.x) as f64, (d.y - c.y) as f64];
    let from = [(a.x - c.x) as f64, (a.y - c.y) as f64];
    let t = crossing(from, [dx1, dy1], [0., 0.], second)?;
    Some(if t <= 0. {
        a
    } else if t >= 1. {
        b
    } else {
        P { x: t.mul_add(dx1, a.x as f64) as i64, y: t.mul_add(dy1, a.y as f64) as i64, z: 0 }
    })
}

/// `GetClosestPointOnSegment()`.
fn closest(p: P, a: P, b: P) -> P {
    if a == b {
        return a;
    }
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let along = ((p.x - a.x) as f64).mul_add(dx, (p.y - a.y) as f64 * dy);
    let q = (along / (dx * dx + dy * dy)).clamp(0., 1.);
    let step = |d: f64| (q * d).round_ties_even() as i64;
    P { x: a.x + step(dx), y: a.y + step(dy), z: 0 }
}

/// `Area()` of a path.
fn area(path: &[P]) -> f64 {
    let Some(&last) = path.last() else { return 0. };
    if path.len() < 3 {
        return 0.;
    }
    let mut a = 0_f64;
    let mut before = last;
    for &p in path {
        a = ((before.y + p.y) as f64).mul_add((before.x - p.x) as f64, a);
        before = p;
    }
    a * 0.5
}

/// `ClipperOffset::Execute()` for one ring with square joins.
pub fn offset_square(ring: &[P], delta: f64) -> Vec<Vec<P>> {
    let mut path = ring.to_vec();
    path.dedup();
    while path.len() > 1 && path.last() == path.first() {
        path.pop();
    }
    if path.len() < 3 {
        return Vec::new();
    }
    let reversed = area(&path) < 0.;
    let raw = if delta.abs() < 0.5 {
        path
    } else {
        raw_offset(&path, if reversed { -delta } else { delta })
    };
    let fill = if reversed { Fill::Negative } else { Fill::Positive };
    let mut clipper = Clipper::new(Operation::Union, fill);
    clipper.preserve_collinear = false;
    clipper.reverse_solution = reversed;
    clipper.add_subject(raw);
    clipper.execute().closed
}

/// `Hypot()`.
fn length([x, y]: [f64; 2]) -> f64 {
    x.mul_add(x, y * y).sqrt()
}

/// `ClipperOffset::OffsetPolygon()` with `DoMiter()` and `DoSquare()`.
fn raw_offset(path: &[P], delta: f64) -> Vec<P> {
    let count = path.len();
    let normal = |i: usize| {
        let (a, b) = (path[i], path[(i + 1) % count]);
        let [dx, dy] = [(b.x - a.x) as f64, (b.y - a.y) as f64];
        let inverse = 1. / length([dx, dy]);
        [dy * inverse, -(dx * inverse)]
    };
    let normals: Vec<_> = (0..count).map(normal).collect();
    let mut out = Vec::new();
    let mut k = count - 1;
    for j in 0..count {
        let ([jx, jy], [kx, ky]) = (normals[j], normals[k]);
        let at = |i: usize| [path[i].x as f64, path[i].y as f64];
        let mut push = |[x, y]: [f64; 2]| {
            out.push(P { x: x.round() as i64, y: y.round() as i64, z: path[j].z });
        };
        // `GetPerpendic()`.
        let beside = |[x, y]: [f64; 2], [nx, ny]: [f64; 2]| {
            [nx.mul_add(delta, x), ny.mul_add(delta, y)]
        };
        let sin = jy.mul_add(kx, -(ky * jx)).clamp(-1., 1.);
        let cos = jx.mul_add(kx, jy * ky);
        let p = at(j);
        if cos > -0.999 && sin * delta < 0. {
            push(beside(p, [kx, ky]));
            push(p);
            push(beside(p, [jx, jy]));
        } else if cos > 0.999 {
            let q = delta / (cos + 1.);
            push([(kx + jx).mul_add(q, p[0]), (ky + jy).mul_add(q, p[1])]);
        } else {
            let sum = [-ky + jy, kx + -jx];
            let size = length(sum);
            let [vx, vy] = if size.abs() < 0.001 {
                [0., 0.]
            } else {
                let inverse = 1. / size;
                sum.map(|v| v * inverse)
            };
            let tip = [p[0] + delta.abs() * vx, p[1] + delta.abs() * vy];
            let a = [tip[0] + delta * vy, tip[1] + delta * -vx];
            let b = [tip[0] + delta * -vy, tip[1] + delta * vx];
            let c = beside(at(k), [kx, ky]);
            let d = beside(p, [kx, ky]);
            let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
            let corner = match crossing(a, [dx, dy], c, [d[0] - c[0], d[1] - c[1]]) {
                None => tip,
                Some(t) if t <= 0. => a,
                Some(t) if t >= 1. => b,
                Some(t) => [t.mul_add(dx, a[0]), t.mul_add(dy, a[1])],
            };
            push(corner);
            push([tip[0] + (tip[0] - corner[0]), tip[1] + (tip[1] - corner[1])]);
        }
        k = j;
    }
    out
}

fn clip_lines(operation: Operation, subject: &[Polyline], polygons: &[Polygon]) -> Polylines {
    let mut clipper = Clipper::new(operation, Fill::NonZero);
    let flat = |points: &[Point]| points.iter().map(|&p| P::new(p, 0)).collect::<Vec<_>>();
    subject.iter().for_each(|line| clipper.add_open_subject(flat(&line.points)));
    polygons.iter().for_each(|polygon| clipper.add_clip(flat(&polygon.points)));
    let line = |path: Vec<P>| path.into_iter().map(P::point).collect::<Vec<_>>().into();
    clipper.execute().open.into_iter().map(line).collect()
}

/// `intersection_pl_2()`: the parts of the lines inside the polygons.
pub fn intersection_pl(subject: &[Polyline], polygons: &[Polygon]) -> Polylines {
    clip_lines(Operation::Intersection, subject, polygons)
}

/// `diff_pl_2()`: the parts of the lines outside the polygons.
pub fn diff_pl(subject: &[Polyline], polygons: &[Polygon]) -> Polylines {
    clip_lines(Operation::Difference, subject, polygons)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[(i32, i32)]) -> Polyline {
        points.iter().map(|&(x, y)| Point { x, y }).collect::<Vec<_>>().into()
    }

    fn ring(points: &[(i64, i64)]) -> Vec<P> {
        points.iter().map(|&(x, y)| P { x, y, z: 0 }).collect()
    }

    #[test]
    fn a_square_cuts_a_line_in_three() {
        let square: Polygon = line(&[(0, 0), (100, 0), (100, 100), (0, 100)]).points.into();
        let subject = [line(&[(-50, 50), (50, 40), (150, 50)])];
        let inside = intersection_pl(&subject, std::slice::from_ref(&square));
        // The last point is (100, 45) less a rounding error, truncated.
        assert_eq!(inside, [line(&[(0, 45), (50, 40), (100, 44)])]);
        let outside = diff_pl(&subject, &[square]);
        assert_eq!(outside.iter().map(|l| l.points.len()).collect::<Vec<_>>(), [2, 2]);
    }

    #[test]
    fn a_square_grows_with_square_corners() {
        let square = ring(&[(0, 0), (1000, 0), (1000, 1000), (0, 1000)]);
        let [grown] = &offset_square(&square, 100.)[..] else { panic!("one ring") };
        assert_eq!((grown.len(), area(grown) > 1200. * 1200. * 0.98), (8, true));
        let hole: Vec<_> = square.iter().rev().copied().collect();
        let [shrunk] = &offset_square(&hole, -100.)[..] else { panic!("one ring") };
        assert_eq!(area(shrunk), -800. * 800.);
    }

    #[test]
    fn overlapping_rings_become_one() {
        let mut clipper = Clipper::new(Operation::Union, Fill::NonZero);
        clipper.add_subject(ring(&[(0, 0), (100, 0), (100, 100), (0, 100)]));
        clipper.add_subject(ring(&[(50, 50), (150, 50), (150, 150), (50, 150)]));
        let [union] = &clipper.execute().closed[..] else { panic!("one ring") };
        assert_eq!((union.len(), area(union)), (8, 17500.));
    }
}
