//! Points, lines and outlines of an object in whole micrometres.
use clipper2_rust::{ClipType, Clipper64, FillRule, Paths64, Point64};
use pipeline::Result;

pub type Point = [i64; 2];
pub type Ring = Vec<Point>;
pub type Segment = [Point; 2];

/// Studio's coordinates count steps of 10 nm.
pub(crate) const UNITS_PER_UM: i64 = 100;

pub(crate) fn cross(a: Point, b: Point, p: Point) -> i128 {
    i128::from(b[0] - a[0]) * i128::from(p[1] - a[1]) - i128::from(b[1] - a[1]) * i128::from(p[0] - a[0])
}

pub(crate) fn twice_area(ring: &[Point]) -> i128 {
    ring.windows(2).map(|p| cross(ring[0], p[0], p[1])).sum()
}

/// Of outlines whose holes go the other way around.
pub fn area_mm2(regions: &[Ring]) -> f64 {
    regions.iter().map(|r| twice_area(r)).sum::<i128>() as f64 / 2e6
}

/// What the rings enclose, without overlaps. Each starts at its lowest point, and they come in a
/// fixed order, so that a digest does not depend on how Clipper walks. A clockwise ring is a hole.
/// Without a ring around it, it is nothing.
fn normalize(rings: &[Ring]) -> Result<Vec<Ring>> {
    if rings.is_empty() {
        return Ok(vec![]);
    }
    let paths: Paths64 = rings
        .iter()
        .map(|ring| ring.iter().map(|&[x, y]| Point64::new(x, y)).collect())
        .collect();
    let mut clip = Clipper64::new();
    clip.add_subject(&paths);
    let mut result = vec![];
    if !clip.execute(ClipType::Union, FillRule::Positive, &mut result, None) {
        return Err("Polygon union failed".into());
    }
    let mut rings: Vec<_> = result
        .into_iter()
        .filter(|ring| ring.len() >= 3)
        .map(|ring| {
            let mut ring: Ring = ring.into_iter().map(|p| [p.x, p.y]).collect();
            let start = ring.iter().enumerate().min_by_key(|(_, p)| **p).unwrap().0;
            ring.rotate_left(start);
            ring
        })
        .collect();
    rings.sort_unstable();
    Ok(rings)
}

/// Memory of outlines.
pub(crate) fn ring_bytes(rings: &[Ring]) -> usize {
    rings.iter().map(|ring| size_of::<Ring>() + ring.capacity() * size_of::<Point>()).sum()
}

/// Outlines in Studio's units.
#[derive(Clone, Default, Hash)]
pub struct FineRegions(Vec<Ring>);

impl FineRegions {
    pub(crate) fn material(rings: &[Ring]) -> Result<Self> {
        normalize(rings).map(Self)
    }

    /// Each point goes to the nearest whole micrometre, so outlines can meet there or vanish.
    pub(crate) fn in_micrometres(&self) -> Result<Vec<Ring>> {
        let round = |v: i64| (v as f64 / UNITS_PER_UM as f64).round() as i64;
        let rings: Vec<Ring> =
            self.0.iter().map(|ring| ring.iter().map(|p| p.map(round)).collect()).collect();
        normalize(&rings)
    }

    pub(crate) fn bytes(&self) -> usize {
        ring_bytes(&self.0)
    }
}

type XY = [f64; 2];
pub(crate) fn sub([x, y]: XY, [u, v]: XY) -> XY {
    [x - u, y - v]
}
pub(crate) fn dot(a: XY, b: XY) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
pub(crate) fn along(p: XY, d: XY, t: f64) -> XY {
    [p[0] + d[0] * t, p[1] + d[1] * t]
}
pub(crate) fn distance2(p: XY, a: XY, b: XY) -> f64 {
    let v = sub(b, a);
    let len = dot(v, v);
    let t = if len == 0. {
        0.
    } else {
        (dot(sub(p, a), v) / len).clamp(0., 1.)
    };
    let delta = sub(p, along(a, v, t));
    dot(delta, delta)
}

/// Strict overlap of a disk and a finite track. Pass the sum of their
/// diameters, or just the track diameter for a point. Preserve odd widths
/// and reject tangency identically in either traversal direction.
pub(crate) fn point_in_capsule(p: Point, [a, b]: Segment, diameter: i64) -> bool {
    if diameter <= 0 {
        return false;
    }
    let reach = (diameter as u64).div_ceil(2);
    if (0..2).any(|i| p[i].abs_diff(p[i].clamp(a[i].min(b[i]), a[i].max(b[i]))) >= reach) {
        return false;
    }
    let delta = |q: Point| {
        [
            i128::from(q[0]) - i128::from(a[0]),
            i128::from(q[1]) - i128::from(a[1]),
        ]
    };
    let [x, y] = delta(p);
    let [u, v] = delta(b);
    let projection = x * u + y * v;
    let length2 = u * u + v * v;
    let diameter2 = i128::from(diameter).pow(2);
    if projection <= 0 {
        return 4 * (x * x + y * y) < diameter2;
    }
    if projection >= length2 {
        return 4 * ((x - u).pow(2) + (y - v).pow(2)) < diameter2;
    }
    // At the cut limit (10^11 µm), a cross product fits in i128 but
    // squaring it can exceed 128 bits. Compare high words first.
    let product = |a: u128, b: u128| {
        let (low, high) = a.carrying_mul(b, 0);
        (high, low)
    };
    let twice_cross = 2 * (x * v - y * u).unsigned_abs();
    product(twice_cross, twice_cross) < product(diameter2 as u128, length2 as u128)
}

pub(crate) fn crosses([a, b]: Segment, [c, d]: Segment) -> bool {
    let opposite = |p, q, x, y| cross(p, q, x).signum() * cross(p, q, y).signum() < 0;
    opposite(a, b, c, d) && opposite(c, d, a, b)
}
/// Squared minimum separation, including crossings inside both segments.
pub(crate) fn segment_distance2([a, b]: Segment, [c, d]: Segment) -> f64 {
    if crosses([a, b], [c, d]) {
        return 0.;
    }
    let [a, b, c, d] = [a, b, c, d].map(|p| p.map(|x| x as f64));
    distance2(a, c, d)
        .min(distance2(b, c, d))
        .min(distance2(c, a, b))
        .min(distance2(d, a, b))
}
