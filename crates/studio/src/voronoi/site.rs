// SPDX-License-Identifier: AGPL-3.0-only
//! Sites, the beach line's nodes and their order: Boost.Polygon 1.84,
//! detail/voronoi_structures.hpp and detail/voronoi_predicates.hpp (Andrii Sydorchuk, Boost
//! Software License 1.0).
use super::Source;
use clipper6::Point;
use std::cmp::Ordering;

/// `ULPS`.
pub const ULPS: u64 = 64;

/// `site_event`: a point or a segment, whose ends run in the order of the sweep unless it is
/// inverse.
#[derive(Clone, Copy)]
pub struct Site {
    pub ends: [Point; 2],
    /// Position in the sweep.
    pub order: usize,
    /// Index of the segment that it comes from.
    pub segment: usize,
    pub source: Source,
    pub is_inverse: bool,
}

impl Site {
    pub fn new(ends: [Point; 2], segment: usize, source: Source) -> Self {
        Self { ends, order: 0, segment, source, is_inverse: false }
    }

    pub fn start(&self) -> Point {
        self.ends[0]
    }

    pub fn end(&self) -> Point {
        self.ends[1]
    }

    pub fn is_segment(&self) -> bool {
        self.ends[0] != self.ends[1]
    }

    pub fn is_vertical(&self) -> bool {
        self.ends[0].x == self.ends[1].x
    }

    pub fn inverse(mut self) -> Self {
        self.ends.reverse();
        self.is_inverse = !self.is_inverse;
        self
    }
}

/// `ulp_comparison`: the order of `a` and `b`, equal within `ulps` steps.
pub fn compare(a: f64, b: f64, ulps: u64) -> Ordering {
    let ordered = |v: f64| {
        let bits = v.to_bits();
        if bits < 1 << 63 { (1 << 63) - bits } else { bits }
    };
    let (a, b) = (ordered(a), ordered(b));
    if a.abs_diff(b) <= ulps { Ordering::Equal } else { b.cmp(&a) }
}

/// `to - from`.
pub fn delta(from: Point, to: Point) -> [i64; 2] {
    [i64::from(to.x) - i64::from(from.x), i64::from(to.y) - i64::from(from.y)]
}

/// `robust_cross_product()`: `a1 * b2 - b1 * a2`, rounded once.
pub fn cross([a1, b1]: [i64; 2], [a2, b2]: [i64; 2]) -> f64 {
    let left = a1.unsigned_abs().wrapping_mul(b2.unsigned_abs());
    let right = b1.unsigned_abs().wrapping_mul(a2.unsigned_abs());
    let opposite = (a2 < 0) != (b1 < 0);
    if (a1 < 0) != (b2 < 0) {
        if !opposite {
            -(left.wrapping_add(right) as f64)
        } else if left > right {
            -((left - right) as f64)
        } else {
            (right - left) as f64
        }
    } else if opposite {
        left.wrapping_add(right) as f64
    } else if left < right {
        -((right - left) as f64)
    } else {
        (left - right) as f64
    }
}

/// `orientation_test`: positive for a left turn.
pub fn turn(a: Point, b: Point, c: Point) -> f64 {
    cross(delta(b, a), delta(c, b))
}

/// `point_comparison_predicate`.
pub fn point_before(a: Point, b: Point) -> bool {
    (a.x, a.y) < (b.x, b.y)
}

/// `event_comparison_predicate` for two sites.
pub fn site_before(a: &Site, b: &Site) -> bool {
    let (a0, b0) = (a.start(), b.start());
    if a0.x != b0.x {
        return a0.x < b0.x;
    }
    match (a.is_segment(), b.is_segment()) {
        (false, false) => a0.y < b0.y,
        (false, true) => !b.is_vertical() || a0.y <= b0.y,
        (true, _) => match (a.is_vertical(), b.is_vertical()) {
            (true, true) => a0.y < b0.y,
            (false, true) => false,
            (true, false) => true,
            (false, false) if a0.y != b0.y => a0.y < b0.y,
            (false, false) => turn(a.end(), a0, b.end()) > 0.,
        },
    }
}

/// `beach_line_node_key`: where the arcs of two sites meet.
#[derive(Clone, Copy)]
pub struct Bisector {
    pub left: Site,
    pub right: Site,
    /// Index of the circle event that would remove the arc.
    pub circle: Option<usize>,
    pub edge: Option<usize>,
}

/// `find_distance_to_point_arc()`.
fn to_point_arc(site: &Site, point: Point) -> f64 {
    let dx = f64::from(site.start().x) - f64::from(point.x);
    let dy = f64::from(site.start().y) - f64::from(point.y);
    dx.mul_add(dx, dy * dy) / (2. * dx)
}

/// `find_distance_to_segment_arc()`.
fn to_segment_arc(site: &Site, point: Point) -> f64 {
    let [a, b] = site.ends;
    if site.is_vertical() {
        return (f64::from(a.x) - f64::from(point.x)) * 0.5;
    }
    let (dx, dy) = (f64::from(b.x) - f64::from(a.x), f64::from(b.y) - f64::from(a.y));
    let length = dx.mul_add(dx, dy * dy).sqrt();
    let k = if dy < 0. { (length - dy) / (dx * dx) } else { 1. / (dy + length) };
    k * cross(delta(a, b), delta(a, point))
}

/// `fast_ps()`: whether the point's arc is nearer, where it is easy to tell.
fn quick(point_site: &Site, segment: &Site, point: Point, reverse: bool) -> Option<bool> {
    let site = point_site.start();
    let [a, b] = segment.ends;
    if turn(a, b, point) >= 0. {
        return Some(!segment.is_inverse);
    }
    if segment.is_vertical() {
        if point.y < site.y && !reverse {
            return Some(false);
        }
        return (point.y > site.y && reverse).then_some(true);
    }
    if cross(delta(a, b), delta(site, point)) > 0. {
        return match (segment.is_inverse, reverse) {
            (false, true) => Some(true),
            (true, false) => Some(false),
            _ => None,
        };
    }
    let [dif_x, dif_y] = [
        f64::from(point.x) - f64::from(site.x),
        f64::from(point.y) - f64::from(site.y),
    ];
    let (dx, dy) = (f64::from(b.x) - f64::from(a.x), f64::from(b.y) - f64::from(a.y));
    let left = dx * (dif_y + dif_x) * (dif_y - dif_x);
    let right = 2. * dy * dif_x * dif_y;
    match compare(left, right, 4) {
        Ordering::Equal => None,
        order => ((order == Ordering::Greater) != reverse).then_some(reverse),
    }
}

/// `distance_predicate`: whether the arc of `left` is nearer to a new site at `point`.
fn is_nearer(left: &Site, right: &Site, point: Point) -> bool {
    let mixed = |point_site, segment, reverse: bool| {
        quick(point_site, segment, point, reverse).unwrap_or_else(|| {
            reverse != (to_point_arc(point_site, point) < to_segment_arc(segment, point))
        })
    };
    match (left.is_segment(), right.is_segment()) {
        (false, false) => {
            let (a, b) = (left.start(), right.start());
            if a.x > b.x {
                if point.y <= a.y {
                    return false;
                }
            } else if a.x < b.x {
                if point.y >= b.y {
                    return true;
                }
            } else {
                return i64::from(a.y) + i64::from(b.y) < 2 * i64::from(point.y);
            }
            to_point_arc(left, point) < to_point_arc(right, point)
        }
        (false, true) => mixed(left, right, false),
        (true, false) => mixed(right, left, true),
        (true, true) if left.order == right.order => turn(left.start(), left.end(), point) > 0.,
        (true, true) => to_segment_arc(left, point) < to_segment_arc(right, point),
    }
}

impl Bisector {
    pub fn new(left: Site, right: Site, edge: Option<usize>) -> Self {
        Self { left, right, circle: None, edge }
    }

    /// `get_comparison_site()`: the later of the two.
    fn newer(&self) -> &Site {
        if self.left.order > self.right.order { &self.left } else { &self.right }
    }

    /// `get_comparison_y()`.
    fn y(&self, is_new: bool) -> (i32, i32) {
        let (left, right) = (&self.left, &self.right);
        if left.order == right.order {
            (left.start().y, 0)
        } else if left.order < right.order {
            (right.start().y, -1)
        } else if !is_new && left.is_segment() && left.is_vertical() {
            (left.start().y, 1)
        } else {
            (left.end().y, 1)
        }
    }

    /// `node_comparison_predicate`.
    pub fn is_below(&self, other: &Self) -> bool {
        let (site1, site2) = (self.newer(), other.newer());
        let lowest = |site: &Site| {
            let [a, b] = site.ends;
            if point_before(a, b) { a } else { b }
        };
        let (point1, point2) = (lowest(site1), lowest(site2));
        match point1.x.cmp(&point2.x) {
            Ordering::Less => is_nearer(&self.left, &self.right, point2),
            Ordering::Greater => !is_nearer(&other.left, &other.right, point1),
            Ordering::Equal => match site1.order.cmp(&site2.order) {
                Ordering::Equal => self.y(true) < other.y(true),
                Ordering::Less => {
                    let (y1, y2) = (self.y(false), other.y(true));
                    if y1.0 != y2.0 { y1.0 < y2.0 } else { !site1.is_segment() && y1.1 < 0 }
                }
                Ordering::Greater => {
                    let (y1, y2) = (self.y(true), other.y(false));
                    if y1.0 != y2.0 { y1.0 < y2.0 } else { site2.is_segment() || y2.1 > 0 }
                }
            },
        }
    }
}
