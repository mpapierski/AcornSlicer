// SPDX-License-Identifier: AGPL-3.0-only
//! Arachne::WallToolPaths::generate, simplify and removeColinearEdges
//! from Bambu Studio v02.09.02.62 (Ultimaker, Bambu Lab and contributors).
//! The segment sites of a narrow solid are prepared on Studio's 10 nm
//! grid. Opening the contour at a different vertex changes the first fan.

use super::{FinePolygons, Point, Ring, paths};
use crate::geometry::cross;
use pipeline::Result;

// scaled<coord_t>(mm) truncates after division by 1e-5. In particular
// 0.5 mm becomes 49,999 units and 0.005 mm becomes 499.
const MM_PER_UNIT: f64 = 0.001 / super::SCALE as f64;
const fn scaled(mm: f64) -> i64 {
    (mm / MM_PER_UNIT) as i64
}
const RESOLUTION: i64 = scaled(0.5);
const DEVIATION: i64 = scaled(0.025);
const FLAT: i64 = scaled(0.005);

fn open_for_sites(mut area: FinePolygons) -> Result<FinePolygons> {
    let delta = (DEVIATION / 2 - 1) as f64;
    for distance in [-delta, 2. * delta, -delta] {
        area.0 = super::offset::site_miter(&area.0, distance)?;
    }
    Ok(area)
}

impl FinePolygons {
    pub(crate) fn narrow_outline(self) -> Result<Self> {
        let opened = open_for_sites(self)?;
        let original: Vec<Ring> = opened
            .0
            .iter()
            .map(|r| r.iter().map(|p| [p.x, p.y]).collect())
            .collect();
        let reduced: Vec<_> = original
            .iter()
            .map(|ring| {
                let mut r = simplify(ring);
                remove_collinear(&mut r);
                r
            })
            .collect();

        // Protect holes and winding before normalization. If a shortcut
        // changes topology, use the offset contour as the source of sites.
        // Generated paths are also checked against the *original* material.
        if crate::resolution::preserves_contours(&original, &reduced) {
            Ok(Self(paths(&reduced)))
        } else {
            Ok(opened)
        }
    }
}

fn length2(a: Point, b: Point) -> i128 {
    i128::from(a[0] - b[0]).pow(2) + i128::from(a[1] - b[1]).pow(2)
}

fn line_distance2(p: Point, a: Point, b: Point) -> f64 {
    let v = [(b[0] - a[0]) as f64, (b[1] - a[1]) as f64];
    let w = [(p[0] - a[0]) as f64, (p[1] - a[1]) as f64];
    let t = (w[0] * v[0] + w[1] * v[1]) / (v[0] * v[0] + v[1] * v[1]);
    (t * v[0] - w[0]).powi(2) + (t * v[1] - w[1]).powi(2)
}

// A short chamfer before a long edge may be replaced by the intersection
// of the two incident lines. Both reach checks are inclusive in Studio.
fn corner(a: Point, b: Point, c: Point, d: Point) -> Option<Point> {
    let den = cross(a, b, d) - cross(a, b, c);
    if den == 0 {
        return None;
    }
    let t = cross(a, c, d) as f64 / den as f64;
    let q = std::array::from_fn(|i| (a[i] as f64 + (b[i] - a[i]) as f64 * t) as i64);
    let reach = i128::from(RESOLUTION).pow(2);
    (q.iter().all(|&x| i32::try_from(x).is_ok())
        && length2(q, b) <= reach
        && length2(q, d) <= reach
        && line_distance2(q, b, c) <= (DEVIATION * DEVIATION) as f64)
        .then_some(q)
}

fn simplify(ring: &[Point]) -> Ring {
    let n = ring.len();
    if n <= 3 {
        return ring.to_vec();
    }
    let mut kept = Ring::with_capacity(n);
    let mut before = ring[n - 2];
    let mut prev = ring[n - 1];
    let mut fan = cross([0, 0], prev, ring[0]);
    let resolution2 = i128::from(RESOLUTION).pow(2);
    for (i, &p) in ring.iter().enumerate() {
        let next = if i + 1 < n {
            ring[i + 1]
        } else if kept.len() > 1 {
            kept[0]
        } else {
            ring[0]
        };
        let edge = cross([0, 0], p, next);
        fan += edge;
        let incoming = length2(prev, p);
        let base = length2(prev, next);
        // The upstream comparison scales 25 once, even though its
        // left side is a squared length.
        if incoming < i128::from(scaled(25.)) || base == 0 {
            continue;
        }
        let area = fan + cross([0, 0], next, prev);
        let height2 = ((area as f64).powi(2) / base as f64) as i64;
        if height2 <= FLAT * FLAT && line_distance2(p, prev, next).sqrt() <= 0.005 / MM_PER_UNIT {
            continue;
        }
        let mut current = p;
        if incoming < resolution2 && height2 <= DEVIATION * DEVIATION {
            if length2(p, next) <= 4 * resolution2 {
                continue;
            }
            if let Some(q) = corner(before, prev, p, next) {
                current = q;
                if kept.pop().is_some() {
                    prev = before;
                }
            }
        }
        fan = edge;
        before = prev;
        prev = current;
        kept.push(current);
    }
    kept
}

fn collinear(a: Point, b: Point, c: Point) -> bool {
    let det = cross(b, a, c);
    let dot = i128::from(a[0] - b[0]) * i128::from(c[0] - b[0])
        + i128::from(a[1] - b[1]) * i128::from(c[1] - b[1]);
    let mut angle = -(det as f64).atan2(dot as f64) as f32;
    if angle < 0. {
        angle = (std::f64::consts::TAU + f64::from(angle)) as f32;
    }
    if angle >= std::f32::consts::PI {
        angle -= std::f32::consts::PI;
    }
    f64::from(angle) <= 0.005 || f64::from(angle) >= std::f64::consts::PI - 0.005
}

// Removing adjacent sites in the same pass can flatten a bend. Recheck
// skipped neighbours first, then repeat a full pass until stable.
fn remove_collinear(r: &mut Ring) {
    let mut active = vec![true; r.len()];
    let mut all = true;
    while r.len() > 3 {
        let n = r.len();
        let mut next = Ring::with_capacity(n);
        let mut check = vec![false; n];
        let mut i = 0;
        while i < n {
            if active[i]
                && !(i + 1 == n && check[0])
                && collinear(r[(i + n - 1) % n], r[i], r[(i + 1) % n])
            {
                i += 1;
                if i == n {
                    break;
                }
                check[next.len()] = true;
            } else if i + 1 == n && check[0] {
                check[next.len()] = true;
            }
            next.push(r[i]);
            i += 1;
        }
        if n == next.len() {
            if all {
                return;
            }
            active.fill(true);
            all = true;
        } else {
            *r = next;
            active = check;
            all = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolution::preserves_contours;

    #[test]
    fn short_edges_flat_edges_and_height_use_distinct_cutoffs() {
        // Paired inputs on each side of the upstream squared comparisons,
        // in 10 nm units. A long shallow edge only gets the flat tolerance.
        for (x, y, keep) in [
            (49_994, 648, false),
            (49_995, 648, true),
            (20_000, 2500, false),
            (20_000, 2501, true),
            (60_000, 499, false),
            (60_000, 500, true),
        ] {
            let ring = [[0, 0], [x, y], [2 * x, 0], [2 * x, 100_000], [0, 100_000]];
            assert_eq!(simplify(&ring).contains(&[x, y]), keep, "{x}, {y}");
        }
    }

    #[test]
    fn removed_area_accumulates_until_a_point_is_kept() {
        // A 20 µm shelf has a representative triangle height of 26.67 µm.
        // Its second endpoint must survive even though both heights viewed
        // separately lie below the 25 µm limit.
        let shelf = |y| {
            simplify(&[
                [0, 0],
                [20_000, y],
                [40_000, y],
                [60_000, 0],
                [60_000, 50_000],
                [0, 50_000],
            ])
        };
        assert_eq!(
            shelf(2000),
            [
                [0, 0],
                [40_000, 2000],
                [60_000, 0],
                [60_000, 50_000],
                [0, 50_000]
            ]
        );
        assert_eq!(
            shelf(1700),
            [[0, 0], [60_000, 0], [60_000, 50_000], [0, 50_000]]
        );
    }

    #[test]
    fn offset_cleanup_does_not_move_a_corner_to_the_next_collinear_site() {
        let side = vec![
            [0, 0],
            [1000, 0],
            [1032, 297],
            [1032, 308],
            [1032, 2200],
            [0, 2200],
        ];
        let outline = FinePolygons::new(&[side]).narrow_outline().unwrap();
        assert_eq!(
            outline.into_regions().unwrap()[0],
            [[0, 0], [1000, 0], [1032, 297], [1032, 2200], [0, 2200]]
        );
        let bevel = vec![
            [0, 0],
            [300, 0],
            [368, 106],
            [373, 116],
            [403, 176],
            [407, 184],
            [407, 920],
            [0, 920],
        ];
        let raw = open_for_sites(FinePolygons::new(&[bevel]))
            .unwrap()
            .into_working_rings();
        assert_eq!(
            raw[0],
            [
                [0, 0],
                [30_001, 0],
                [36_795, 10_592],
                [40_700, 18_400],
                [40_700, 92_000],
                [0, 92_000]
            ]
        );
    }

    #[test]
    fn reject_a_shortcut_across_or_beyond_a_hole() {
        let outer = vec![
            [0, 0],
            [10_000, -2000],
            [20_000, 0],
            [20_000, 10_000],
            [0, 10_000],
        ];
        let mut shortcut = outer.clone();
        shortcut.remove(1);
        for y in [-1000, -50] {
            let hole = vec![[9900, y], [9900, y + 100], [10_100, y + 100], [10_100, y]];
            assert!(!preserves_contours(
                &[outer.clone(), hole.clone()],
                &[shortcut.clone(), hole]
            ));
        }
    }
}
