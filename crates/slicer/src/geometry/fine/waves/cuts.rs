// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from the Clipper2 shipped with Bambu Studio v02.09.02.62,
//! clipper.core.h and clipper.engine.cpp (Angus Johnson and contributors).
use clipper2_rust::Point64;
use std::collections::BTreeMap;

// v02.09.02.62, clipper.core.h GetSegmentIntersectPt. Nonhorizontal
// edges enter from the bottom in left-to-right scan order. The tagged
// Clipper2 truncates both coordinates while clipper2-rust rounds them.
fn cut(mut left: [Point64; 2], mut right: [Point64; 2], p: Point64) -> Option<Point64> {
    let slope = |[a, b]: [Point64; 2]| (b.x - a.x) as f64 / (b.y - a.y) as f64;
    if left[0].y == left[1].y || right[0].y == right[1].y {
        // Horizontal sweeps use TopX, which already rounds to nearest.
        return None;
    }
    if slope(left) > slope(right) {
        std::mem::swap(&mut left, &mut right);
    }
    let [a, b] = left;
    let [c, d] = right;
    let dx = (b.x - a.x) as f64;
    let dy = (b.y - a.y) as f64;
    let ex = (d.x - c.x) as f64;
    let ey = (d.y - c.y) as f64;
    let det = dy * ex - ey * dx;
    if det <= 0. {
        return None;
    }
    let t = ((a.x - c.x) as f64 * ey - (a.y - c.y) as f64 * ex) / det;
    let s = ((a.x - c.x) as f64 * dy - (a.y - c.y) as f64 * dx) / det;
    if !(0. < t && t < 1. && 0. < s && s < 1.) {
        return None;
    }
    // An ordinary intersection must round back to this same end.
    // Use the fused arithmetic of the tagged arm64 build.
    let x = t.mul_add(dx, a.x as f64);
    let y = t.mul_add(dy, a.y as f64);
    if x.round_ties_even() as i64 != p.x || y.round_ties_even() as i64 != p.y {
        return None;
    }
    Some(Point64::new(x as i64, y as i64))
}

// Retain the kernel's topology and ownership. Only change the two open
// ends of a seed when each belongs to one source and one bank edge.
pub(super) fn restore(loops: &[Vec<Point64>], bank: &[Vec<Point64>], pieces: &mut [Vec<Point64>]) {
    let mut ends = BTreeMap::new();
    for path in pieces.iter().filter(|p| p.first() != p.last()) {
        for p in [path[0], path[path.len() - 1]] {
            ends.entry((p.x, p.y))
                .and_modify(|q| *q = None)
                .or_insert(Some([None, None]));
        }
    }
    if ends.is_empty() {
        return;
    }
    for (i, rings) in [loops, bank].into_iter().enumerate() {
        for ring in rings {
            for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                if a == b {
                    continue;
                }
                let (a, b) = if a.y >= b.y { (a, b) } else { (b, a) };
                for (&(x, y), cell) in
                    ends.range_mut((a.x.min(b.x), i64::MIN)..=(a.x.max(b.x), i64::MAX))
                {
                    let Some(pair) = cell else {
                        continue;
                    };
                    if y > a.y || y < b.y {
                        continue;
                    }
                    // Does this edge cross the rounding cell around (x,y)?
                    let dx = i128::from(b.x - a.x);
                    let dy = i128::from(b.y - a.y);
                    if 2 * (dx * i128::from(y - a.y) - dy * i128::from(x - a.x)).abs()
                        > dx.abs() + dy.abs()
                    {
                        continue;
                    }
                    let near = |q: Point64| q.x.abs_diff(x) <= 1 && q.y.abs_diff(y) <= 1;
                    if near(a) || near(b) || pair[i].is_some() {
                        *cell = None;
                    } else {
                        pair[i] = Some([a, b]);
                    }
                }
            }
        }
    }
    for path in pieces.iter_mut().filter(|p| p.first() != p.last()) {
        for i in [0, path.len() - 1] {
            let p = path[i];
            let Some([Some(a), Some(b)]) = ends[&(p.x, p.y)] else {
                continue;
            };
            let Some(q) = cut(a, b, p) else {
                continue;
            };
            if q == p {
                continue;
            }
            // A crossing can move by one unit on each axis. Keep the
            // original ends if two of them might become coincident.
            if ends
                .range((p.x - 2, i64::MIN)..=(p.x + 2, i64::MAX))
                .any(|(&(x, y), _)| (x, y) != (p.x, p.y) && p.y.abs_diff(y) <= 2)
            {
                continue;
            }
            path[i] = q;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipper2_rust::Paths64;

    #[test]
    fn only_a_proper_crossing_can_move() {
        let p = Point64::new;
        let edge = vec![p(0, 0), p(20, 19), p(20, 60), p(0, 60)];
        let bank = vec![p(8, -10), p(40, -10), p(40, 70), p(8, 70)];
        let seed = vec![p(8, 8), p(20, 19), p(20, 60), p(8, 60)];
        let clip = |subject: Paths64, bank: Paths64, mut seeds: Paths64| {
            restore(&subject, &bank, &mut seeds);
            seeds
        };
        // At x=8 the proper crossing is 7.6. A horizontal or
        // coincident edge retains the kernel's original point.
        let result = clip(vec![edge.clone()], vec![bank.clone()], vec![seed.clone()]);
        assert_eq!(result[0], [p(8, 7), p(20, 19), p(20, 60), p(8, 60)]);
        let duplicate = vec![edge.clone(), edge.clone()];
        assert_eq!(
            clip(duplicate, vec![bank.clone()], vec![seed.clone()]),
            std::slice::from_ref(&seed)
        );
        let near = vec![p(8, 9), p(0, 10)];
        assert_eq!(
            clip(
                vec![edge.clone()],
                vec![bank.clone()],
                vec![seed.clone(), near.clone()]
            ),
            [seed.clone(), near]
        );
        let vertex = vec![p(8, 7), p(40, -10), p(40, 70), p(8, 70)];
        assert_eq!(clip(vec![edge], vec![vertex], vec![seed.clone()]), [seed]);
    }
}
