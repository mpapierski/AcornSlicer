// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from TriangleMeshSlicer::remove_short_backtracks and Clipper
//! 6.2.9 ClipperOffset::OffsetPoint, DoMiter, DoSquare and DoRound in Bambu Studio
//! v02.09.02.62 (Bambu Lab, Angus Johnson and contributors).
//!
//! Closing a cut and regularizing a shell both compare the distance
//! between two offset contours. Retain the previous edge normal through
//! near-collinear vertices, even when the offset is a shrink. Clipper2
//! uses a different join there. Boolean cleanup stays in the same kernel.

use super::{ClipType, Paths64, Point64, SCALE, clip_paths, remove_short_edges};
use clipper2_rust::is_positive;
use pipeline::Result;
use std::f64::consts::{PI, TAU};

fn length(a: Point64, b: Point64) -> f64 {
    ((a.x - b.x) as f64).hypot((a.y - b.y) as f64)
}

/// Remove short out-and-back excursions before either offset. Never
/// discard a whole polygon or shortcut a longer, narrow feature.
fn remove_backtracks(ring: &mut Vec<Point64>, radius: i64) {
    let limit = (radius / 20).min(2 * SCALE);
    if limit <= 0 {
        return;
    }
    let tolerance = (limit / 20).clamp(1, SCALE / 10);
    'scan: while ring.len() >= 5 {
        let n = ring.len();
        for start in 0..n {
            let mut distance = 0.;
            for edges in 1..=8.min(n - 3) {
                let end = (start + edges) % n;
                distance += length(ring[(start + edges - 1) % n], ring[end]);
                if distance > limit as f64 {
                    break;
                }
                if edges >= 2 && length(ring[start], ring[end]) <= tolerance as f64 {
                    if start < end {
                        ring.drain(start + 1..=end);
                    } else {
                        ring.truncate(start + 1);
                        ring.drain(..=end);
                    }
                    continue 'scan;
                }
            }
        }
        break;
    }
}

#[derive(Clone, Copy)]
enum Join {
    Miter,
    Square,
    Wave(WaveOffset),
}

fn normal(a: Point64, b: Point64) -> [f64; 2] {
    let x = (b.x - a.x) as f64;
    let y = (b.y - a.y) as f64;
    let scale = (x * x + y * y).sqrt().recip();
    [y * scale, -x * scale]
}

fn offset(paths: Paths64, delta: f64, join: Join) -> Result<Paths64> {
    offset_with_sites(paths, delta, join, false)
}

// Clipper 6 drops collinear vertices on input to the union and again
// on output. Narrow bands consume the vertices as consecutive segment
// sites. Other offsets preserve their existing subdivision boundaries.
pub(super) fn site_miter(paths: &Paths64, delta: f64) -> Result<Paths64> {
    let boundaries = clip_paths(paths, &vec![], ClipType::Union)?;
    offset_with_sites(boundaries, delta, Join::Miter, true)
}

fn offset_with_sites(
    paths: Paths64,
    delta: f64,
    join: Join,
    trim_collinear: bool,
) -> Result<Paths64> {
    if delta == 0. {
        return Ok(paths);
    }
    let mut outlines = Vec::with_capacity(paths.len());
    for mut ring in paths {
        let hole = !is_positive(&ring);
        remove_short_edges(&mut ring, delta);
        let n = ring.len();
        if n < 3 {
            continue;
        }
        // ClipperUtils::offset_expolygon_inner offsets each hole on its
        // own. A collapsed hole cannot lend winding to a neighbouring one.
        let delta = if hole {
            ring.reverse();
            -delta
        } else {
            delta
        };
        let mut outline = outline(&ring, delta, join, None);
        if trim_collinear {
            outline = clipper2_rust::trim_collinear_64(&outline, false);
        }
        let mut parts = clip_paths(&vec![outline], &vec![], ClipType::Union)?;
        if hole {
            for part in &mut parts {
                part.reverse();
            }
        }
        outlines.extend(parts);
    }
    // RegionExpansion.cpp wavefront_step clips the separate results
    // directly against the receiving island, resolving overlap there.
    let mut result = if matches!(join, Join::Wave(_)) {
        outlines
    } else {
        clip_paths(&outlines, &vec![], ClipType::Union)?
    };
    if trim_collinear {
        for ring in &mut result {
            *ring = clipper2_rust::trim_collinear_64(ring, false);
        }
        result.retain(|r| r.len() >= 3);
    }
    Ok(result)
}

fn outline(ring: &[Point64], delta: f64, join: Join, cap: Option<usize>) -> Vec<Point64> {
    let n = ring.len();
    let mut outline = Vec::with_capacity(n);
    let mut previous = normal(ring[n - 1], ring[0]);
    for (i, &p) in ring.iter().enumerate() {
        let [x, y] = normal(p, ring[(i + 1) % n]);
        // Open seeds are walked forward and back. The two end caps
        // use the actual last normal, even after a shallow bend.
        let [a, b] = if cap.is_some_and(|end| i == 0 || i == end) {
            [-x, -y]
        } else {
            previous
        };
        let cross = (a * y - b * x).clamp(-1., 1.);
        let dot = a * x + b * y;
        let at = |dx: f64, dy: f64| {
            Point64::new(
                (p.x as f64 + dx).round() as i64,
                (p.y as f64 + dy).round() as i64,
            )
        };
        // A displacement below a single working unit (10 nm)
        // inherits the incoming normal at the next vertex too.
        if (delta * cross).abs() < 1. && dot > 0. {
            outline.push(at(a * delta, b * delta));
            continue;
        }
        if delta * cross < 0. {
            outline.extend([at(a * delta, b * delta), p, at(x * delta, y * delta)]);
        } else if let Join::Wave(arc) = join {
            let (mut u, mut v) = (a, b);
            let sin = arc.sin.copysign(delta);
            let count = (arc.steps_per_radian * cross.atan2(dot).abs())
                .round()
                .max(1.) as usize;
            for _ in 0..count {
                outline.push(at(u * delta, v * delta));
                (u, v) = (u * arc.cos - v * sin, u * sin + v * arc.cos);
            }
            outline.push(at(x * delta, y * delta));
        } else if matches!(join, Join::Miter) && 1. + dot >= 2. / 3_f64.powi(2) {
            let scale = delta / (1. + dot);
            outline.push(at((a + x) * scale, (b + y) * scale));
        } else {
            let t = (cross.atan2(dot) * 0.25).tan();
            outline.push(at((a - b * t) * delta, (b + a * t) * delta));
            outline.push(at((x + y * t) * delta, (y - x * t) * delta));
        }
        previous = [x, y];
    }

    outline
}

// RegionExpansion.cpp, wavefront_initial / wavefront_step. The tagged
// Clipper 6 DoRound rounds the number of angular steps to the nearest
// integer, including for round caps. Clipper2 rounds it up.
#[derive(Clone, Copy)]
pub(super) struct WaveOffset {
    delta: f64,
    steps_per_radian: f64,
    cos: f64,
    sin: f64,
}

impl WaveOffset {
    pub(super) fn new(distance_um: f64) -> Self {
        let delta = f64::from((distance_um * SCALE as f64) as f32);
        let tolerance = (100. * SCALE as f64).min(0.25 * delta);
        let steps = (PI / (1. - tolerance / delta).acos()).min(delta * PI);
        let (sin, cos) = (TAU / steps).sin_cos();
        Self {
            delta,
            steps_per_radian: steps / TAU,
            cos,
            sin,
        }
    }

    fn disk(self, p: Point64) -> Vec<Point64> {
        let delta = self.delta;
        let (mut x, mut y) = (1., 0.);
        (0..(self.steps_per_radian * TAU) as usize)
            .map(|_| {
                let q = Point64::new(
                    (p.x as f64 + x * delta).round() as i64,
                    (p.y as f64 + y * delta).round() as i64,
                );
                (x, y) = (x * self.cos - y * self.sin, x * self.sin + y * self.cos);
                q
            })
            .collect()
    }

    pub(super) fn seeds(self, paths: Paths64) -> Result<Paths64> {
        let mut result = Vec::new();
        for mut path in paths {
            let open = path.first() != path.last();
            if open {
                path.dedup_by(|a, b| super::short_edge(a, b, self.delta));
            } else {
                remove_short_edges(&mut path, self.delta);
            }
            let mut raw = match path.len() {
                0 => continue,
                // ClipperOffset emits a disk when the shortest-edge filter
                // leaves a polyline with a single vertex.
                1 => vec![self.disk(path[0])],
                n if open => {
                    // etOpenRound traverses both sides and caps the ends.
                    path.extend_from_within(1..n - 1);
                    path[n..].reverse();
                    vec![outline(&path, self.delta, Join::Wave(self), Some(n - 1))]
                }
                _ => {
                    // etClosedLine offsets the two sides independently.
                    if !is_positive(&path) {
                        path.reverse();
                    }
                    let outside = outline(&path, self.delta, Join::Wave(self), None);
                    path.reverse();
                    vec![outside, outline(&path, self.delta, Join::Wave(self), None)]
                }
            };
            for ring in &mut raw {
                *ring = clipper2_rust::trim_collinear_64(ring, false);
            }
            for ring in clip_paths(&raw, &vec![], ClipType::Union)? {
                let ring = clipper2_rust::trim_collinear_64(&ring, false);
                if ring.len() >= 3 {
                    result.push(ring);
                }
            }
        }
        Ok(result)
    }

    pub(super) fn step(self, paths: Paths64) -> Result<Paths64> {
        offset_with_sites(paths, self.delta, Join::Wave(self), true)
    }
}

// Raw outline before the union, only used for inward wave seed cuts.
pub(super) fn hole_outline(ring: &[Point64], tiny: f64) -> Vec<Point64> {
    outline(
        ring,
        f64::from((tiny * SCALE as f64) as f32),
        Join::Square,
        None,
    )
}

pub(super) fn miter(paths: &Paths64, delta: f64) -> Result<Paths64> {
    // Restore sweep order before removing short edges. Studio passes
    // the scaled delta through a float on entry to ClipperUtils.
    let boundaries = clip_paths(paths, &vec![], ClipType::Union)?;
    offset(boundaries, f64::from(delta as f32), Join::Miter)
}

// PrintObject.cpp 2907, 2932 and ClipperUtils.cpp 591–596. Expand
// before uniting. Reordering the input changes the inherited normal
// at a shallow corner. Clipper 6 drops collinear vertices on each pass.
pub(super) fn group_margin(paths: Paths64) -> Result<Paths64> {
    offset_with_sites(paths, super::SAFETY, Join::Miter, true)
}

pub(super) fn miter_close(paths: Paths64) -> Result<Paths64> {
    let grown = group_margin(paths)?;
    offset_with_sites(grown, -super::SAFETY, Join::Miter, true)
}

pub(super) fn close(mut paths: Paths64, radius_um: u32) -> Result<Paths64> {
    let radius = i64::from(radius_um) * SCALE;
    for ring in &mut paths {
        remove_backtracks(ring, radius);
    }
    let grown = offset(paths, radius as f64, Join::Miter)?;
    offset(grown, -(radius as f64), Join::Miter)
}

pub(super) fn shell(paths: &Paths64, spacing_um: f64) -> Result<Paths64> {
    let spacing = (spacing_um * SCALE as f64) as f32;
    let opening = 0.325 * spacing;
    let closing = 0.6 * spacing;
    let shrink = closing - 0.2 * spacing;
    let mut result = clip_paths(paths, &vec![], ClipType::Union)?;
    for distance in [-opening, opening + closing, -shrink] {
        result = offset(result, f64::from(distance), Join::Square)?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{canonical, positive_union, twice_area};

    #[test]
    fn a_cleanup_tie_can_survive_all_the_way_to_the_sparse_outline() {
        // v02.09.02.62, process_classic then ExPolygonWithOffset. Track
        // the lower left corner after each operation in 10 nm units.
        let trace = |width, rise| {
            let ring = vec![[0, 0], [width, rise], [width, width], [0, width]];
            let mut work = super::super::FinePolygons(positive_union(&[ring]).unwrap());
            let mut corners = vec![];
            for delta in [-21000, -51418, 12211, -25785, 11312] {
                work = work.miter(f64::from(delta) / SCALE as f64).unwrap();
                corners.push(canonical(work.0.clone())[0][0][1]);
            }
            for delta in [-2035, -18318] {
                work = work.grow(f64::from(delta) / SCALE as f64).unwrap();
                corners.push(canonical(work.0.clone())[0][0][1]);
            }
            corners
        };
        // At x=21000 the join crosses y=24994.5. Studio rounds up.
        // Clipper2 rounds to even. Only this known one-unit translation
        // of the sequence is accounted for, never a per-offset tolerance.
        let studio = [24995, 86192, 71658, 102347, 88883, 91306, 113108];
        let corners = trace(1_000_000, 175_000);
        assert!(
            corners == studio || corners == studio.map(|y| y - 1),
            "{corners:?}"
        );
        // The reciprocal slope puts this control just below a tie in
        // Studio. Globally rounding ties away would move the free end.
        assert_eq!(
            trace(2_300_000, 310_000),
            [24020, 82833, 68866, 98360, 85421, 87749, 108702]
        );
    }

    #[test]
    fn shallow_hole_cleanup_controls_the_next_sparse_inset() {
        // A 90° sweep of a hole with two consecutive shallow corners.
        // On this edge the first scaled cross is -0.839, so Clipper 6
        // inherits the normal. The next is -7.685 and generates a spike.
        let panel = vec![
            [-100000, -200000],
            [350000, -200000],
            [350000, 400000],
            [-100000, 400000],
        ];
        let mut hole = vec![
            [-31600, -54600],
            [-5700, -9800],
            [0, 0],
            [92400, 160100],
            [132300, 229300],
            [190000, -90000],
        ];
        let trace = |hole: &crate::Ring| {
            let rotate = |ring: &crate::Ring| ring.iter().map(|&[x, y]| [y, -x]).collect();
            let input = crate::geometry::paths(&[rotate(&panel), rotate(hole)]);
            let outer = miter(&input, -2035.).unwrap();
            let inner = miter(&outer, -18318.).unwrap();
            let corner = |paths: Paths64, x: i64, y: i64| {
                assert_eq!(paths.len(), 2);
                let mut points = paths
                    .into_iter()
                    .flatten()
                    .map(|p| [-p.y, p.x])
                    .filter(|[a, b]| (a - x).abs() < 100 && (b - y).abs() < 100)
                    .collect::<Vec<_>>();
                points.sort_unstable();
                points
            };
            (corner(outer, -1763, 1016), corner(inner, -17597, 10226))
        };
        // The two Boolean cleanups keep opposite ends of this spike.
        // Record both complete sequences, including the 14 nm edge in
        // Clipper2, so a change cannot hide behind a per-point tolerance.
        let studio = (vec![[-1763, 1016]], vec![[-17597, 10226]]);
        let clipper2 = (vec![[-1759, 1023]], vec![[-17594, 10233], [-17593, 10232]]);
        let observed = trace(&hole);
        assert!(observed == studio || observed == clipper2, "{observed:?}");
        // Removing the near-straight vertex makes both stages agree.
        hole.remove(3);
        assert_eq!(trace(&hole), (vec![[-1763, 1017]], vec![[-17598, 10226]]));
    }

    #[test]
    fn classic_miter_keeps_the_hole_and_a_shallow_corner_normal() {
        let panel = vec![
            [0, 0],
            [10000, 5000],
            [20000, 10100],
            [20000, 50000],
            [0, 50000],
        ];
        let opening = vec![[5000, 20000], [5000, 35000], [15000, 35000], [15000, 20000]];
        let region = positive_union(&[panel, opening]).unwrap();
        let result = canonical(miter(&region, -100.).unwrap());
        let outer = result.iter().find(|r| twice_area(r) > 0).unwrap();
        let hole = result.iter().find(|r| twice_area(r) < 0).unwrap();
        assert!(outer.contains(&[9955, 5089]));
        assert_eq!(twice_area(hole), -2 * 10200 * 15200);
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn bridge_closing_uses_the_supplied_start_and_hole_winding() {
        // Tagged Clipper 6.2.9 closing at ±10 working units. The first
        // vertex determines which shallow corner inherits the normal.
        let close =
            |rings: &[crate::Ring]| canonical(miter_close(crate::geometry::paths(rings)).unwrap());
        let edge = |x, y| {
            vec![
                [0, 0],
                [100_000, 0],
                [x, 8000],
                [300_000, y],
                [300_000, 210_000],
                [0, 210_000],
            ]
        };
        let frame = vec![
            [-100_000, -100_000],
            [400_000, -100_000],
            [400_000, 300_000],
            [-100_000, 300_000],
        ];
        for (start, x, y, hole_x) in [(0, 199_999, 8500, 200_000), (3, 200_000, 8501, 199_999)] {
            let mut contour = edge(200_000, 8500);
            contour.insert(1, [50_000, 0]);
            contour.rotate_left(start);
            assert_eq!(close(std::slice::from_ref(&contour)), [edge(x, y)]);

            contour.reverse();
            let mut expected_hole = edge(hole_x, 8500);
            expected_hole[1..].reverse();
            let mut rings = [frame.clone(), contour];
            let expected = [frame.clone(), expected_hole];
            assert_eq!(close(&rings), expected);
            rings.swap(0, 1);
            assert_eq!(close(&rings), expected);
        }
    }

    #[test]
    fn closing_a_shallow_corner_uses_the_incoming_normal_on_shrink() {
        // Clipper 6.2.9 with 49 µm offsets, a 0.46° change of slope.
        let contour = vec![
            [0, 0],
            [10000, 5000],
            [20000, 10100],
            [20000, 50000],
            [0, 50000],
        ];
        let raw = positive_union(&[contour]).unwrap();
        let closed = canonical(close(raw, 49).unwrap());
        assert_eq!(closed.len(), 1);
        assert!(closed[0].contains(&[10018, 5009]), "{closed:?}");
    }

    #[test]
    fn backtrack_filter_includes_the_wrap_and_bounds_the_whole_excursion() {
        let p = Point64::new;
        let base = vec![p(0, 0), p(2000, 0), p(2000, 2000), p(0, 2000)];
        let mut cut = base.clone();
        cut.splice(1..1, [p(50, 50), p(8, 0)]);
        for _ in 0..cut.len() {
            let mut r = cut.clone();
            remove_backtracks(&mut r, 4900);
            assert_eq!(r.len(), base.len());
            assert!(base.iter().all(|q| r.contains(q)));
            cut.rotate_left(1);
        }
        let mut long = base;
        long.splice(1..1, [p(100, 50), p(8, 0)]);
        let original = long.clone();
        remove_backtracks(&mut long, 4900);
        assert_eq!(long, original);
        remove_backtracks(&mut long, 0);
        assert_eq!(long, original);
    }

    #[test]
    fn closing_fills_a_collapsed_hole_but_leaves_the_wider_one_open() {
        let rect = |x, w| vec![[x, 20000], [x, 80000], [x + w, 80000], [x + w, 20000]];
        let outer = vec![[0, 0], [100000, 0], [100000, 100000], [0, 100000]];
        let rings = positive_union(&[outer, rect(10000, 9000), rect(50000, 25000)]).unwrap();
        let closed = canonical(close(rings, 49).unwrap());
        assert_eq!(closed.len(), 2);
        let hole = closed.iter().find(|r| twice_area(r) < 0).unwrap();
        assert_eq!(twice_area(hole), -2 * 25000 * 60000);
    }
}
