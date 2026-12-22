// SPDX-License-Identifier: AGPL-3.0-only
//! Which way a bridge runs: Bambu Studio v02.09.02.62, `detect_bridging_direction()` of
//! src/libslic3r/BridgeDetector.hpp and PrincipalComponents2D.cpp (Prusa Research, Bambu Lab
//! and contributors). Several directions often cost the same; then the order of libc++'s
//! `std::unordered_map` decides.
use clipper6::point::Vec2d;
use clipper6::{EPSILON, Line, Point, Polygon, SCALING_FACTOR};

/// Keys of a libc++ `std::unordered_map<double, V>`, to iterate in its order.
struct HashedKeys {
    /// Hash and following node. The first one is the head of the list and has no key.
    nodes: Vec<(u64, Option<usize>)>,
    /// The node before the first one of each bucket.
    buckets: Vec<Option<usize>>,
}

impl HashedKeys {
    fn new() -> Self {
        Self { nodes: vec![(0, None)], buckets: Vec::new() }
    }

    /// `std::hash<double>`.
    fn hash(key: f64) -> u64 {
        if key == 0. { 0 } else { key.to_bits() }
    }

    /// `__constrain_hash()`.
    fn bucket(&self, hash: u64) -> usize {
        let count = self.buckets.len() as u64;
        (if count.is_power_of_two() { hash & (count - 1) } else { hash % count }) as usize
    }

    /// Whether the key is new.
    fn insert(&mut self, key: f64) -> bool {
        let hash = Self::hash(key);
        if self.order().any(|i| self.nodes[i + 1].0 == hash) {
            return false;
        }
        let (size, count) = (self.nodes.len(), self.buckets.len());
        if size > count {
            let power = count > 2 && count.is_power_of_two();
            self.rehash((2 * count + usize::from(!power)).max(size));
        }
        let new = size;
        let bucket = self.bucket(hash);
        let before = self.buckets[bucket].unwrap_or(0);
        let next = self.nodes[before].1.replace(new);
        self.nodes.push((hash, next));
        if self.buckets[bucket].is_none() {
            self.buckets[bucket] = Some(before);
            if let Some(next) = next {
                let bucket = self.bucket(self.nodes[next].0);
                self.buckets[bucket] = Some(new);
            }
        }
        true
    }

    /// `__rehash()` to more buckets.
    fn rehash(&mut self, count: usize) {
        let is_prime = |n: usize| (2..).take_while(|d| d * d <= n).all(|d| !n.is_multiple_of(d));
        let count = match count {
            1 => 2,
            n if n.is_power_of_two() => n,
            n => (n..).find(|&n| is_prime(n)).expect("there is always a larger prime"),
        };
        self.buckets = vec![None; count];
        let Some(mut last) = self.nodes[0].1 else { return };
        let mut last_bucket = self.bucket(self.nodes[last].0);
        self.buckets[last_bucket] = Some(0);
        while let Some(node) = self.nodes[last].1 {
            let bucket = self.bucket(self.nodes[node].0);
            if bucket == last_bucket {
                last = node;
            } else if let Some(before) = self.buckets[bucket] {
                self.nodes[last].1 = self.nodes[node].1;
                self.nodes[node].1 = self.nodes[before].1.replace(node);
            } else {
                self.buckets[bucket] = Some(last);
                (last, last_bucket) = (node, bucket);
            }
        }
    }

    /// Indices of the new keys in the order of iteration.
    fn order(&self) -> impl Iterator<Item = usize> {
        std::iter::successors(self.nodes[0].1, |&i| self.nodes[i].1).map(|i| i - 1)
    }
}

/// `Vec2f`, whose operators are not contracted.
type V = [f32; 2];

fn zip(a: V, b: V, f: impl Fn(f32, f32) -> f32) -> V {
    [f(a[0], b[0]), f(a[1], b[1])]
}

fn add(a: V, b: V) -> V {
    zip(a, b, |a, b| a + b)
}

fn times(a: V, b: V) -> V {
    zip(a, b, |a, b| a * b)
}

/// Integrals over an area.
struct Moments {
    area: f32,
    first: V,
    second: V,
    covariance: f32,
}

/// `compute_moments_of_area_of_triangle()`.
fn triangle_moments(a: V, b: V, c: V) -> Moments {
    let [ax, ay] = a;
    let [bx, by] = b;
    let [cx, cy] = c;
    let jacobian = (bx - ax).mul_add(cy - ay, -((cx - ax) * (by - ay))).abs();
    let squares = add(add(times(a, a), times(b, b)), times(b, c));
    let sum = add(add(squares, times(c, c)), times(a, add(b, c)));
    let mixed = ay.mul_add(bx + cx, ax * (2_f32.mul_add(ay, by) + cy));
    let mixed = bx.mul_add(cy, by.mul_add(cx, mixed));
    let mixed = (2. * cx).mul_add(cy, (2. * bx).mul_add(by, mixed));
    Moments {
        area: jacobian * 0.5,
        first: add(add(a, b), c).map(|v| jacobian * v / 6.),
        second: sum.map(|v| jacobian * v / 12.),
        covariance: jacobian * (1. / 24.) * mixed,
    }
}

/// `compute_principal_components()`: the smaller one of the two. None for no area.
fn minor_component(polygons: &[Polygon]) -> Option<V> {
    let mut total = Moments { area: 0., first: [0.; 2], second: [0.; 2], covariance: 0. };
    let unscaled =
        |p: Point| [(f64::from(p.x) * SCALING_FACTOR) as f32, (f64::from(p.y) * SCALING_FACTOR) as f32];
    for polygon in polygons {
        let p0 = unscaled(polygon.points[0]);
        for pair in polygon.points[1..].windows(2) {
            let [p1, p2] = [unscaled(pair[0]), unscaled(pair[1])];
            let (u, v) = (zip(p1, p0, |a, b| a - b), zip(p2, p1, |a, b| a - b));
            let sign = if u[0].mul_add(v[1], -(u[1] * v[0])) > 0. { 1_f32 } else { -1. };
            let part = triangle_moments(p0, p1, p2);
            total.area = sign.mul_add(part.area, total.area);
            total.first = add(total.first, part.first.map(|v| sign * v));
            total.second = add(total.second, part.second.map(|v| sign * v));
            total.covariance = sign.mul_add(part.covariance, total.covariance);
        }
    }
    if total.area <= 0. {
        return None;
    }
    let [cx, cy] = total.first.map(|v| v / total.area);
    let [vx, vy] = zip(total.second.map(|v| v / total.area), [cx * cx, cy * cy], |a, b| a - b);
    let covariance = f64::from((-cx).mul_add(cy, total.covariance / total.area));
    if covariance.abs() < EPSILON {
        return Some(if vy > vx { [vx, 0.] } else { [0., vy] });
    }
    let spread = f64::from((vx - vy) * (vx - vy));
    let root = (4. * covariance).mul_add(covariance, spread).sqrt();
    let sum = f64::from(vx + vy);
    let [large, small] = [sum + root, sum - root].map(|v| (0.5 * v) as f32);
    let vector = |value: f32| [(f64::from(value - vy) / covariance) as f32, 1.];
    Some(vector(if large > small { small } else { large }))
}

/// The direction of bridges over `area` with the fewest turns in the air, and what the ends
/// in the air cost. `floating` are the edges of the area without support.
pub fn detect(floating: &[Line], area: &[Polygon]) -> (Vec2d, f64) {
    if floating.is_empty() {
        let direction = match minor_component(area) {
            None | Some([0., 0.]) => Vec2d::new(1., 0.),
            Some([x, y]) => {
                let norm = (x * x + y * y).sqrt();
                Vec2d::new(f64::from(x / norm), f64::from(y / norm))
            }
        };
        return (direction, 0.);
    }
    let mut keys = HashedKeys::new();
    let mut normals = Vec::new();
    for line in floating {
        let d = line.b - line.a;
        let normal = Point { x: d.y, y: -d.x }.cast().normalized();
        if keys.insert((normal.y.atan2(normal.x) * 1000.).ceil()) {
            normals.push(normal);
        }
    }
    let mut best = (Vec2d::new(1., 1.), f64::MAX);
    for normal in keys.order().map(|i| normals[i]) {
        let cost = floating.iter().map(|line| (line.b - line.a).cast().dot(normal).abs());
        let cost = cost.fold(0., |sum, cost| sum + cost);
        if cost < best.1 {
            best = (Vec2d::new(normal.y, -normal.x), cost);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compared with a program that prints the map, built by clang 21 on macOS.
    #[test]
    fn keys_come_in_the_order_of_libcxx() {
        let mut keys = HashedKeys::new();
        for i in 0..12 {
            assert!(keys.insert(f64::from(i) * 100.));
            assert!(!keys.insert(f64::from(i) * 100.));
        }
        assert!(!keys.insert(-0.));
        let order: Vec<_> = keys.order().collect();
        assert_eq!(order, [11, 10, 9, 8, 6, 5, 7, 0, 2, 1, 4, 3]);

        let mut keys = HashedKeys::new();
        let (mut state, mut sources) = (1_u64, Vec::new());
        for i in 0..300 {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            if keys.insert(((state >> 40) % 6284) as f64 - 3142.) {
                sources.push(i);
            }
        }
        let digest = |h: u64, i: usize| h.wrapping_mul(31).wrapping_add(sources[i]);
        assert_eq!(keys.order().fold(0, digest), 8_092_216_504_780_417_759);
    }
}
