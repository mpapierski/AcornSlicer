// SPDX-License-Identifier: AGPL-3.0-only
//! Circles that touch three sites: Boost.Polygon 1.84, `circle_formation_predicate` with its
//! lazy and exact functors in detail/voronoi_predicates.hpp (Andrii Sydorchuk, Boost Software
//! License 1.0).
use super::big::{Big, Wide};
use super::robust::{Balance, Robust, sqrt1, sqrt2, sqrt3, sqrt4, sum};
use super::site::{Site, ULPS, compare, cross, delta, turn};
use clipper6::Point;
use std::cmp::Ordering;

/// `circle_event`: a centre, and where the sweep line leaves the circle.
#[derive(Clone, Copy, Default)]
pub struct Circle {
    pub x: f64,
    pub y: f64,
    pub lower_x: f64,
}

/// Coordinates that lost too many digits.
#[derive(Clone, Copy)]
struct Recompute {
    x: bool,
    y: bool,
    lower_x: bool,
}

impl Recompute {
    fn any(self) -> bool {
        self.x || self.y || self.lower_x
    }
}

fn of([x, y, lower_x]: [Robust; 3]) -> (Circle, Recompute) {
    let lost = |v: Robust| v.error > ULPS as f64;
    let circle = Circle { x: x.value, y: y.value, lower_x: lower_x.value };
    (circle, Recompute { x: lost(x), y: lost(y), lower_x: lost(lower_x) })
}

fn float(p: Point) -> [f64; 2] {
    [p.x.into(), p.y.into()]
}

/// A cross product with the error of one rounding.
fn robust_cross(a: [i64; 2], b: [i64; 2]) -> Robust {
    Robust::new(cross(a, b), 1.)
}

fn swapped([a, b]: [i64; 2]) -> [i64; 2] {
    [b, a]
}

/// Circle through three points.
fn ppp(p1: Point, p2: Point, p3: Point) -> Circle {
    let [[x1, y1], [x2, y2], [x3, y3]] = [p1, p2, p3].map(float);
    let (dx1, dx2, dy1, dy2) = (x1 - x2, x2 - x3, y1 - y2, y2 - y3);
    let [d12, d23] = [delta(p2, p1), delta(p3, p2)];
    let orientation = cross([d12[0], d23[0]], [d12[1], d23[1]]);
    let inverse = 0.5 / orientation;
    let (sx1, sx2, sy1, sy2) = (x1 + x2, x2 + x3, y1 + y2, y2 + y3);
    let (dx3, dy3) = (x1 - x3, y1 - y3);
    let term = |value: f64| Robust::new(value, 2.);
    let (mut x, mut y) = (Balance::default(), Balance::default());
    x += term(dx1 * sx1 * dy2);
    x += term(dy1 * sy1 * dy2);
    x -= term(dx2 * sx2 * dy1);
    x -= term(dy2 * sy2 * dy1);
    y += term(dx2 * sx2 * dx1);
    y += term(dy2 * sy2 * dx1);
    y -= term(dx1 * sx1 * dx2);
    y -= term(dy1 * sy1 * dx2);
    let mut lower_x = x;
    let square = |dx: f64, dy: f64| dx.mul_add(dx, dy * dy);
    let radius = (square(dx1, dy1) * square(dx2, dy2) * square(dx3, dy3)).sqrt();
    lower_x -= Robust::new(radius, 5.);
    let (mut circle, again) = of([x, y, lower_x].map(Balance::total));
    circle.x *= inverse;
    circle.y *= inverse;
    circle.lower_x *= inverse;
    if again.any() {
        exact_ppp([p1, p2, p3], &mut circle, again);
    }
    circle
}

fn big([x, y]: [i64; 2]) -> [Big; 2] {
    [x.into(), y.into()]
}

fn exact_ppp([p1, p2, p3]: [Point; 3], circle: &mut Circle, again: Recompute) {
    let [dx, dy] = [0, 1].map(|axis| {
        [delta(p2, p1), delta(p3, p2), delta(p3, p1)].map(|d| Big::from(d[axis]))
    });
    let total = |a: Point, b: Point| {
        big([i64::from(a.x) + i64::from(b.x), i64::from(a.y) + i64::from(b.y)])
    };
    let ([sx1, sy1], [sx2, sy2]) = (total(p1, p2), total(p2, p3));
    let inverse = 0.5 / (dx[0] * dy[1] - dx[1] * dy[0]).to_f64();
    let numerator1 = dx[0] * sx1 + dy[0] * sy1;
    let numerator2 = dx[1] * sx2 + dy[1] * sy2;
    if again.x || again.lower_x {
        let x = numerator1 * dy[1] - numerator2 * dy[0];
        circle.x = x.to_f64() * inverse;
        if again.lower_x {
            let square = |i: usize| dx[i] * dx[i] + dy[i] * dy[i];
            let radius2 = square(0) * square(1) * square(2);
            let radius = radius2.to_f64().sqrt();
            circle.lower_x = if circle.x < 0. {
                (x * x - radius2).to_f64() * inverse / (x.to_f64() + radius)
            } else {
                radius.mul_add(inverse.abs(), circle.x)
            };
        }
    }
    if again.y {
        circle.y = (numerator2 * dx[0] - numerator1 * dx[1]).to_f64() * inverse;
    }
}

/// Circle through two points that touches a segment, which is the `index`th of the three.
fn pps(p1: Point, p2: Point, segment: &Site, index: usize) -> Circle {
    let [a, b] = segment.ends;
    let ([ax, ay], [bx, by]) = (float(a), float(b));
    let ([x1, y1], [x2, y2]) = (float(p1), float(p2));
    let (line_a, line_b) = (by - ay, ax - bx);
    let (vec_x, vec_y) = (y2 - y1, x1 - x2);
    let [dx, dy] = delta(a, b);
    let teta = robust_cross([dy, -dx], delta(p1, p2));
    let to_line = |p| robust_cross([-dy, -dx], swapped(delta(p, b)));
    let (to1, to2) = (to_line(p1), to_line(p2));
    let denominator = robust_cross(swapped(delta(p2, p1)), [dy, dx]);
    let inverse_length = Robust::new(1. / line_a.mul_add(line_a, line_b * line_b).sqrt(), 3.);
    let mut t = Balance::default();
    if denominator.value == 0. {
        t += teta / (Robust::exact(8.) * to1);
        t -= to1 / (Robust::exact(2.) * teta);
    } else {
        let squares = teta * teta + denominator * denominator;
        let det = (squares * to1 * to2).sqrt();
        if index == 2 {
            t -= det / (denominator * denominator);
        } else {
            t += det / (denominator * denominator);
        }
        t += teta * (to1 + to2) / (Robust::exact(2.) * denominator * denominator);
    }
    let (mut x, mut y) = (Balance::default(), Balance::default());
    x += Robust::exact(0.5 * (x1 + x2));
    x += t * Robust::exact(vec_x);
    y += Robust::exact(0.5 * (y1 + y2));
    y += t * Robust::exact(vec_y);
    let mut radius = Balance::default();
    radius -= Robust::exact(line_a) * Robust::exact(ax);
    radius -= Robust::exact(line_b) * Robust::exact(ay);
    radius += x * Robust::exact(line_a);
    radius += y * Robust::exact(line_b);
    if radius.positive.value < radius.negative.value {
        radius = -radius;
    }
    let mut lower_x = x;
    lower_x += radius * inverse_length;
    let (mut circle, again) = of([x, y, lower_x].map(Balance::total));
    if again.any() {
        exact_pps(p1, p2, segment, index, &mut circle, again);
    }
    circle
}

fn exact_pps(
    p1: Point,
    p2: Point,
    segment: &Site,
    index: usize,
    circle: &mut Circle,
    again: Recompute,
) {
    let [start, end] = segment.ends;
    let [minus_b, line_a] = big(delta(start, end));
    let line_b = -minus_b;
    let length2 = line_a * line_a + line_b * line_b;
    let [minus_y, vec_x] = big(delta(p1, p2));
    let vec_y = -minus_y;
    let sum_x = Big::from(i64::from(p1.x) + i64::from(p2.x));
    let sum_y = Big::from(i64::from(p1.y) + i64::from(p2.y));
    let teta = line_a * vec_x + line_b * vec_y;
    let mut denominator = vec_x * line_b - vec_y * line_a;
    let to_line = |p| {
        let [dx, dy] = big(delta(end, p));
        line_a * dx + line_b * dy
    };
    let (to1, to2) = (to_line(p1), to_line(p2));
    let both = to1 + to2;
    let one = Big::from(1);
    if denominator.is_zero() {
        let numerator = teta * teta - both * both;
        denominator = teta * both;
        let along = |sum: Big, vec: Big| denominator * sum * 2 + numerator * vec;
        let x = along(sum_x, vec_x);
        let inverse = 1. / denominator.to_f64();
        if again.x {
            circle.x = 0.25 * x.to_f64() * inverse;
        }
        if again.y {
            circle.y = 0.25 * along(sum_y, vec_y).to_f64() * inverse;
        }
        if again.lower_x {
            let root = sqrt2([x, along(both, teta)], [length2, one]).to_f64();
            circle.lower_x = 0.25 * root * inverse / length2.to_f64().sqrt();
        }
        return;
    }
    let det = (teta * teta + denominator * denominator) * to1 * to2 * 4;
    let inverse = 1. / denominator.to_f64();
    let inverse2 = inverse * inverse;
    let signed = |v: Big| if index == 2 { -v } else { v };
    let along = |sum: Big, vec: Big| {
        [sum * denominator * denominator + teta * both * vec, signed(vec)]
    };
    let (x, y) = (along(sum_x, vec_x), along(sum_y, vec_y));
    if again.x {
        circle.x = 0.5 * sqrt2(x, [one, det]).to_f64() * inverse2;
    }
    if again.y {
        circle.y = 0.5 * sqrt2(y, [one, det]).to_f64() * inverse2;
    }
    if again.lower_x {
        let radius = both * (denominator * denominator + teta * teta);
        let a = [x[0], x[1], radius, signed(teta)];
        let b = [length2, det * length2, one, det];
        circle.lower_x = 0.5 * sqrt4(a, b).to_f64() * inverse2 / length2.to_f64().sqrt();
    }
}

/// Circle through a point, the `index`th of the three sites, that touches two segments.
fn pss(point: Point, first: &Site, second: &Site, index: usize) -> Circle {
    let [end1, start1] = first.ends;
    let [start2, end2] = second.ends;
    let along = |from: Point, to: Point| {
        let ([ax, ay], [bx, by]) = (float(from), float(to));
        [bx - ax, by - ay]
    };
    let ([a1, b1], [a2, b2]) = (along(start1, end1), along(start2, end2));
    let (line1, line2) = (delta(start1, end1), delta(start2, end2));
    let orientation = robust_cross(swapped(line1), swapped(line2));
    let exact = Robust::exact;
    let [px, py] = float(point);
    let coordinates = if orientation.value == 0. {
        let ([sx1, sy1], [sx2, sy2]) = (float(start1), float(start2));
        let a = Robust::new(a1.mul_add(a1, b1 * b1), 2.);
        let c = robust_cross(swapped(line1), swapped(delta(start1, start2)));
        let det = cross(line1, delta(start1, point))
            * cross(swapped(line1), swapped(delta(start2, point)));
        let det = Robust::new(det, 3.);
        let mut t = Balance::default();
        t -= exact(a1) * exact((sx1 + sx2).mul_add(0.5, -px));
        t -= exact(b1) * exact((sy1 + sy2).mul_add(0.5, -py));
        if index == 2 {
            t += det.sqrt();
        } else {
            t -= det.sqrt();
        }
        t /= a;
        let (mut x, mut y) = (Balance::default(), Balance::default());
        x += exact(0.5 * (sx1 + sx2));
        x += t * exact(a1);
        y += exact(0.5 * (sy1 + sy2));
        y += t * exact(b1);
        let mut lower_x = x;
        if c.is_negative() {
            lower_x -= exact(0.5) * c / a.sqrt();
        } else {
            lower_x += exact(0.5) * c / a.sqrt();
        }
        [x, y, lower_x]
    } else {
        let length1 = Robust::new(a1.mul_add(a1, b1 * b1).sqrt(), 2.);
        let length2 = Robust::new(a2.mul_add(a2, b2 * b2).sqrt(), 2.);
        let mut a = robust_cross(line1, [-line2[1], line2[0]]);
        a = if a.is_negative() {
            orientation * orientation / (length1 * length2 - a)
        } else {
            a + length1 * length2
        };
        let or1 = robust_cross(swapped(line1), swapped(delta(point, end1)));
        let or2 = robust_cross(line2, delta(point, end2));
        let det = exact(2.) * a * or1 * or2;
        let origin = Point::default();
        let c1 = robust_cross(swapped(line1), swapped(delta(origin, end1)));
        let c2 = robust_cross(line2, delta(origin, end2));
        let inverse = exact(1.) / orientation;
        let (mut ix, mut iy) = (Balance::default(), Balance::default());
        ix += exact(a2) * c1 * inverse;
        ix += exact(a1) * c2 * inverse;
        iy += exact(b1) * c2 * inverse;
        iy += exact(b2) * c1 * inverse;
        let mut b = Balance::default();
        b += ix * (exact(a1) * length2);
        b += ix * (exact(a2) * length1);
        b += iy * (exact(b1) * length2);
        b += iy * (exact(b2) * length1);
        let normal = [-i64::from(point.y), i64::from(point.x)];
        b -= length1 * robust_cross(line2, normal);
        b -= length2 * robust_cross(line1, normal);
        let mut t = Balance::default();
        t -= b;
        if index == 2 {
            t += det.sqrt();
        } else {
            t -= det.sqrt();
        }
        t /= a * a;
        let (mut x, mut y) = (ix, iy);
        x += t * (exact(a1) * length2);
        x += t * (exact(a2) * length1);
        y += t * (exact(b1) * length2);
        y += t * (exact(b2) * length1);
        if t.positive.value < t.negative.value {
            t = -t;
        }
        let mut lower_x = x;
        if orientation.is_negative() {
            lower_x -= t * orientation;
        } else {
            lower_x += t * orientation;
        }
        [x, y, lower_x]
    };
    let (mut circle, again) = of(coordinates.map(Balance::total));
    if again.any() {
        exact_pss(point, first, second, index, &mut circle, again);
    }
    circle
}

fn exact_pss(
    point: Point,
    first: &Site,
    second: &Site,
    index: usize,
    circle: &mut Circle,
    again: Recompute,
) {
    let [end1, start1] = first.ends;
    let [start2, end2] = second.ends;
    let ([a0, b0], [a1, b1]) = (big(delta(start1, end1)), big(delta(start2, end2)));
    let orientation = a1 * b0 - a0 * b1;
    let one = Big::from(1);
    if orientation.is_zero() {
        let length2 = a0 * a0 + b0 * b0;
        let denominator = 2. * length2.to_f64();
        let from_line = |from: Point, to: Point| {
            let [dx, dy] = big(delta(from, to));
            b0 * dx - a0 * dy
        };
        let c = from_line(start1, start2);
        let roots = [-from_line(start1, point) * from_line(start2, point), one];
        let factor = if index == 2 { 2 } else { -2 };
        let sum = |a: i32, b: i32| i64::from(a) + i64::from(b);
        let (sum_x, sum_y) = (sum(start1.x, start2.x), sum(start1.y, start2.y));
        let (x, y) = (i64::from(point.x), i64::from(point.y));
        if again.y {
            let middle = a0 * a0 * sum_y - a0 * b0 * (sum_x - x * 2) + b0 * b0 * (y * 2);
            circle.y = sqrt2([b0 * factor, middle], roots).to_f64() / denominator;
        }
        let middle = b0 * b0 * sum_x - a0 * b0 * (sum_y - y * 2) + a0 * a0 * (x * 2);
        let terms = [a0 * factor, middle];
        if again.x {
            circle.x = sqrt2(terms, roots).to_f64() / denominator;
        }
        if again.lower_x {
            let c = if c.is_negative() { -c } else { c };
            let root = sqrt3([terms[0], middle, c], [roots[0], one, length2]);
            circle.lower_x = root.to_f64() / denominator;
        }
        return;
    }
    let c0 = b0 * i64::from(end1.x) - a0 * i64::from(end1.y);
    let c1 = a1 * i64::from(end2.y) - b1 * i64::from(end2.x);
    let ix = a0 * c1 + a1 * c0;
    let iy = b0 * c1 + b1 * c0;
    let dx = ix - orientation * i64::from(point.x);
    let dy = iy - orientation * i64::from(point.y);
    if dx.is_zero() && dy.is_zero() {
        let denominator = orientation.to_f64();
        let x = ix.to_f64() / denominator;
        *circle = Circle { x, y: iy.to_f64() / denominator, lower_x: x };
        return;
    }
    let sign = if (index == 2) == orientation.is_negative() { 1 } else { -1 };
    let zero = Big::from(0);
    let b = [
        a0 * a0 + b0 * b0,
        a1 * a1 + b1 * b1,
        a0 * a1 + b0 * b1,
        (a0 * dy - b0 * dx) * (a1 * dy - b1 * dx) * -2,
    ];
    let a = [a1 * -dx + b1 * -dy, a0 * -dx + b0 * -dy, sign.into(), zero];
    let scale = pss4(a, b).to_f64();
    let denominator = scale * orientation.to_f64();
    let square = dx * dx + dy * dy;
    let terms = |i: Big, n1: Big, n0: Big| {
        let term = |n: Big, a: Big, b: Big| n * square - i * (dx * a + dy * b);
        [term(n1, a1, b1), term(n0, a0, b0), i * sign]
    };
    if again.y {
        let [a, c, d] = terms(iy, b1, b0);
        circle.y = pss4([a, c, d, zero], b).to_f64() / denominator;
    }
    if again.x || again.lower_x {
        let [a, c, d] = terms(ix, a1, a0);
        if again.x {
            circle.x = pss4([a, c, d, zero], b).to_f64() / denominator;
        }
        if again.lower_x {
            let radius = orientation * square * if scale < 0. { -1 } else { 1 };
            circle.lower_x = pss4([a, c, d, radius], b).to_f64() / denominator;
        }
    }
}

/// `sqrt_expr_evaluator_pss4`: `a0 √b0 + a1 √b1 + a2 √b3 √(√(b0 b1) + b2) + a3`.
fn pss4(a: [Big; 4], b: [Big; 4]) -> Wide {
    let one = Big::from(1);
    let nested = sqrt1(a[2], b[3]) * sqrt2([one, b[2]], [b[0] * b[1], one]).sqrt();
    if a[3].is_zero() {
        return sum(sqrt2([a[0], a[1]], [b[0], b[1]]), nested, || {
            let square = a[0] * a[0] * b[0] + a[1] * a[1] * b[1] - a[2] * a[2] * b[3] * b[2];
            sqrt2([square, a[0] * a[1] * 2 - a[2] * a[2] * b[3]], [one, b[0] * b[1]])
        });
    }
    sum(sqrt3([a[0], a[1], a[3]], [b[0], b[1], one]), nested, || {
        let square = a[0] * a[0] * b[0] + a[1] * a[1] * b[1] + a[3] * a[3]
            - a[2] * a[2] * b[2] * b[3];
        let root = a[0] * a[1] * 2 - a[2] * a[2] * b[3];
        let a = [a[3] * a[0] * 2, a[3] * a[1] * 2, square, root];
        pss3(a, [b[0], b[1], one, b[0] * b[1]])
    })
}

/// `sqrt_expr_evaluator_pss3`: `a0 √b0 + a1 √b1 + a2 + a3 √(b0 b1)`.
fn pss3(a: [Big; 4], b: [Big; 4]) -> Wide {
    sum(sqrt2([a[0], a[1]], [b[0], b[1]]), sqrt2([a[2], a[3]], [b[2], b[3]]), || {
        let square = a[0] * a[0] * b[0] + a[1] * a[1] * b[1]
            - a[2] * a[2]
            - a[3] * a[3] * b[0] * b[1];
        sqrt2([square, (a[0] * a[1] - a[2] * a[3]) * 2], [1.into(), b[3]])
    })
}

/// Circle that touches three segments.
fn sss(sites: [&Site; 3]) -> Circle {
    let lines = sites.map(|s| delta(s.start(), s.end()));
    let span = |axis: usize| {
        sites.map(|s| Robust::exact(float(s.end())[axis] - float(s.start())[axis]))
    };
    let ([a1, a2, a3], [b1, b2, b3]) = (span(0), span(1));
    let origin = Point::default();
    let [c1, c2, c3] =
        sites.map(|s| robust_cross(delta(origin, s.start()), delta(origin, s.end())));
    let length = |a: Robust, b: Robust| (a * a + b * b).sqrt();
    let (len1, len2, len3) = (length(a1, b1), length(a2, b2), length(a3, b3));
    let cross12 = robust_cross(lines[0], lines[1]);
    let cross23 = robust_cross(lines[1], lines[2]);
    let cross31 = robust_cross(lines[2], lines[0]);
    let mut denominator = Balance::default();
    denominator += cross12 * len3;
    denominator += cross23 * len1;
    denominator += cross31 * len2;
    let mut radius = Balance::default();
    radius -= cross12 * c3;
    radius -= cross23 * c1;
    radius -= cross31 * c2;
    let center = |n1: Robust, n2: Robust, n3: Robust| {
        let mut out = Balance::default();
        out += n1 * c2 * len3;
        out -= n2 * c1 * len3;
        out += n2 * c3 * len1;
        out -= n3 * c2 * len1;
        out += n3 * c1 * len2;
        out -= n1 * c3 * len2;
        out
    };
    let (x, y) = (center(a1, a2, a3), center(b1, b2, b3));
    let mut lower_x = x;
    lower_x += radius;
    let denominator = denominator.total();
    let (mut circle, again) = of([x, y, lower_x].map(|v| v.total() / denominator));
    if again.any() {
        exact_sss(sites, &mut circle, again);
    }
    circle
}

fn exact_sss(sites: [&Site; 3], circle: &mut Circle, again: Recompute) {
    let lines = sites.map(|s| big(delta(s.start(), s.end())));
    let (a, b) = (lines.map(|l| l[0]), lines.map(|l| l[1]));
    let c = sites.map(|s| {
        let ([x0, y0], [x1, y1]) = ([s.start().x, s.start().y], [s.end().x, s.end().y]);
        Big::from(i64::from(x0) * i64::from(y1) - i64::from(y0) * i64::from(x1))
    });
    let [r0, r1, r2] = [0, 1, 2].map(|i| a[i] * a[i] + b[i] * b[i]);
    let minors = |m: &[Big; 3], n: &[Big; 3]| {
        [0, 1, 2].map(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            m[j] * n[k] - m[k] * n[j]
        })
    };
    let roots = [r0, r1, r2];
    let denominator = sqrt3(minors(&a, &b), roots).to_f64();
    if again.y {
        circle.y = sqrt3(minors(&b, &c), roots).to_f64() / denominator;
    }
    let x = minors(&a, &c);
    if again.x {
        circle.x = sqrt3(x, roots).to_f64() / denominator;
    }
    if again.lower_x {
        let radius = x[0] * b[0] + x[1] * b[1] + x[2] * b[2];
        let root = sqrt4([x[0], x[1], x[2], radius], [r0, r1, r2, 1.into()]);
        circle.lower_x = root.to_f64() / denominator;
    }
}

/// `circle_existence_predicate::pps()`.
fn exists_pps(p1: Point, p2: Point, segment: &Site, index: usize) -> bool {
    let [a, b] = segment.ends;
    if index == 2 {
        return a != p1 || b != p2;
    }
    let right = |p: Point| turn(p1, p2, p) < 0.;
    if index == 1 && p1.x >= p2.x {
        right(a)
    } else if index == 3 && p2.x >= p1.x {
        right(b)
    } else {
        right(a) || right(b)
    }
}

/// `circle_existence_predicate::pss()`.
fn exists_pss(point: Point, first: &Site, second: &Site, index: usize) -> bool {
    if first.order == second.order {
        return false;
    }
    index != 2
        || match (first.is_inverse, second.is_inverse) {
            (false, true) => false,
            (true, false) => true,
            _ => turn(first.start(), point, second.end()) < 0.,
        }
}

/// `circle_formation_predicate`: the circle where the arc of `site2` vanishes.
pub fn circle(site1: &Site, site2: &Site, site3: &Site) -> Option<Circle> {
    let (p1, p2, p3) = (site1.start(), site2.start(), site3.start());
    let circle = match [site1, site2, site3].map(Site::is_segment) {
        [false, false, false] => (turn(p1, p2, p3) < 0.).then(|| ppp(p1, p2, p3)),
        [false, false, true] => exists_pps(p1, p2, site3, 3).then(|| pps(p1, p2, site3, 3)),
        [false, true, false] => exists_pps(p1, p3, site2, 2).then(|| pps(p1, p3, site2, 2)),
        [true, false, false] => exists_pps(p2, p3, site1, 1).then(|| pps(p2, p3, site1, 1)),
        [false, true, true] => exists_pss(p1, site2, site3, 1).then(|| pss(p1, site2, site3, 1)),
        [true, false, true] => exists_pss(p2, site1, site3, 2).then(|| pss(p2, site1, site3, 2)),
        [true, true, false] => exists_pss(p3, site1, site2, 3).then(|| pss(p3, site1, site2, 3)),
        [true, true, true] => (site1.order != site2.order && site2.order != site3.order)
            .then(|| sss([site1, site2, site3])),
    }?;
    // `lies_outside_vertical_segment()`.
    let outside = |site: &Site| {
        if !site.is_segment() || !site.is_vertical() {
            return false;
        }
        let ends = if site.is_inverse { [site.end(), site.start()] } else { site.ends };
        let [low, high] = ends.map(|p| f64::from(p.y));
        compare(circle.y, low, ULPS) == Ordering::Less
            || compare(circle.y, high, ULPS) == Ordering::Greater
    };
    (![site1, site2, site3].into_iter().any(outside)).then_some(circle)
}
