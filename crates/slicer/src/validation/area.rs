//! Closed printable boundaries and keep-outs in plate coordinates (µm).
use crate::{Point, Position, Ring};

/// Empty printable/reach rings mean no restriction beyond the build box.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PrintArea {
    pub printable: Ring,
    pub excluded: Vec<Ring>,
    pub reach: Ring,
    pub reach_height_um: Option<u32>,
}

impl PrintArea {
    /// Fast conservative feedback before slicing. Only the exact path
    /// check in Validation can distinguish an empty corner of a mesh box.
    pub fn footprint_fits(&self, low: Position, high: Position) -> bool {
        if self.reach_height_um.is_some_and(|h| high[2] > i64::from(h)) {
            return false;
        }
        let corners = [low, [high[0], low[1], 0], high, [low[0], high[1], 0]];
        if self
            .excluded
            .iter()
            .flatten()
            .any(|p| (low[0]..=high[0]).contains(&p[0]) && (low[1]..=high[1]).contains(&p[1]))
        {
            return false;
        }
        corners
            .iter()
            .zip(corners.iter().cycle().skip(1))
            .all(|(&a, &b)| {
                !violates(&self.printable, a, b, 0, false)
                    && !violates(&self.reach, a, b, 0, false)
                    && self.excluded.iter().all(|zone| !violates(zone, a, b, 0, true))
            })
    }
}

type XY = [f64; 2];
fn sub([x, y]: XY, [u, v]: XY) -> XY {
    [x - u, y - v]
}
fn dot(a: XY, b: XY) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross(a: XY, b: XY) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn along(p: XY, d: XY, t: f64) -> XY {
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
fn edges(ring: &[Point]) -> impl Iterator<Item = (XY, XY)> {
    ring.iter()
        .zip(ring.iter().cycle().skip(1))
        .map(|(a, b)| (a.map(|n| n as f64), b.map(|n| n as f64)))
}
pub(super) fn contains(ring: &[Point], [x, y]: XY) -> bool {
    let mut inside = false;
    for (a, b) in edges(ring) {
        if distance2([x, y], a, b) < 1e-10 {
            return true;
        }
        if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
}

// Endpoints alone miss crossings of concave beds and narrow keep-outs.
// Split a zero-width travel at boundary hits (including vertex hits), and
// check the open intervals. Beads also need clearance along the entire edge.
pub(super) fn violates(ring: &[Point], from: Position, to: Position, width: i64, excluded: bool) -> bool {
    if ring.is_empty() {
        return false;
    }
    let a = [from[0] as f64, from[1] as f64];
    let b = [to[0] as f64, to[1] as f64];
    if contains(ring, a) == excluded || contains(ring, b) == excluded {
        return true;
    }
    let dir = sub(b, a);
    let radius2 = (width as f64 / 2.).powi(2);
    let mut hits = vec![];
    for (c, d) in edges(ring) {
        let edge = sub(d, c);
        let denom = cross(dir, edge);
        if denom != 0. {
            let t = cross(sub(c, a), edge) / denom;
            let u = cross(sub(c, a), dir) / denom;
            if (0.0..=1.).contains(&t) && (0.0..=1.).contains(&u) {
                if excluded || width > 0 {
                    return true;
                }
                hits.push(t);
            }
        }
        if width > 0 || excluded {
            let dist = distance2(c, a, b)
                .min(distance2(d, a, b))
                .min(distance2(a, c, d))
                .min(distance2(b, c, d));
            if dist < radius2 || (excluded && dist <= radius2) {
                return true;
            }
        }
    }
    if hits.is_empty() {
        return false;
    }
    hits.extend([0., 1.]);
    hits.sort_unstable_by(f64::total_cmp);
    hits.windows(2)
        .any(|p| !contains(ring, along(a, dir, (p[0] + p[1]) / 2.)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_concavities_and_swept_beads() {
        let bed = [
            [0, 0],
            [100, 0],
            [100, 100],
            [60, 100],
            [50, 50],
            [40, 100],
            [0, 100],
        ];
        assert!(violates(&bed, [10, 80, 0], [90, 80, 0], 0, false));
        assert!(!violates(&bed, [10, 50, 0], [90, 50, 0], 0, false));
        assert!(violates(&bed, [10, 48, 0], [90, 48, 0], 6, false));
        assert!(!violates(&bed, [10, 48, 0], [90, 48, 0], 4, false));
        let zone = [[20, 20], [30, 20], [30, 30], [20, 30]];
        assert!(violates(&zone, [10, 25, 0], [40, 25, 0], 0, true));
        assert!(violates(&zone, [10, 18, 0], [40, 18, 0], 5, true));
        assert!(!violates(&zone, [10, 18, 0], [40, 18, 0], 3, true));
    }
}
