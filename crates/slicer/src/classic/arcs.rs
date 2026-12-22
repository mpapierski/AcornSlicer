// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, LayerRegion::simplify_path, ArcFitter.cpp
//! and Circle.cpp (Bambu Lab and ArcWelder contributors). Keep the path
//! representation reversible. The object-space resolution controls the
//! fit independently of printer dialect and arc support.
use super::GapPath;
use super::axis::{length, xy};
use crate::{Point, Ring, geometry};
use std::f64::consts::TAU;

// Circle.hpp: DEFAULT_ARC_LENGTH_PERCENT_TOLERANCE.
const LENGTH_TOLERANCE: f64 = 0.05;
const SCALE: f64 = geometry::FinePolygons::UNITS_PER_UM as f64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Grid {
    Object,
    Section,
}

impl Grid {
    fn units_per_um(self) -> f64 {
        match self {
            Self::Object => 1.,
            Self::Section => SCALE,
        }
    }
}

#[derive(Clone, Copy)]
struct Circle {
    center: [f64; 2],
    radius: f64,
}

impl Circle {
    fn through(a: Point, b: [f64; 2], c: Point, grid: Grid) -> Option<Self> {
        let [x, y] = xy(a);
        let [u, v] = geometry::sub(b, [x, y]);
        let [r, s] = geometry::sub(xy(c), [x, y]);
        let determinant = u * s - v * r;
        // The parallelism threshold is twice the triangle area, in µm².
        let scale = grid.units_per_um();
        if determinant.abs() <= 100. * scale * scale {
            return None;
        }
        // Circle::try_create_circle evaluates the absolute determinants
        // in mesh-centred ticks. Replacing them by a relative calculation
        // can move a half-tick centre to the other side of a rounding tie.
        if grid == Grid::Section {
            let [bx, by] = b;
            let [cx, cy] = xy(c);
            let area = x * (by - cy) - y * (bx - cx) + bx * cy - cx * by;
            if area.abs() < 10. {
                return None;
            }
            let a2 = x * x + y * y;
            let b2 = bx * bx + by * by;
            let c2 = cx * cx + cy * cy;
            let px = -(a2 * (cy - by) + b2 * (y - cy) + c2 * (by - y)) / (2. * area);
            let py = -(a2 * (bx - cx) + b2 * (cx - x) + c2 * (x - bx)) / (2. * area);
            let dx = px - x;
            let dy = py - y;
            let radius = (dx * dx + dy * dy).sqrt();
            return (radius <= 2_000_000. * scale).then_some(Self {
                center: [px.round_ties_even(), py.round_ties_even()],
                radius,
            });
        }
        let l = u * u + v * v;
        let m = r * r + s * s;
        let dx = (s * l - v * m) / (2. * determinant);
        let dy = (u * m - r * l) / (2. * determinant);
        // Circle.cpp computes the radius before storing the centre as a
        // Point. Point(double, double) uses lrint on Studio's 10 nm grid.
        // Keep the relative calculation stable under object translation.
        let radius = dx.hypot(dy);
        let stored = |a: f64, d: f64| a + (d * SCALE).round_ties_even() / SCALE;
        (radius <= 2_000_000. * scale).then_some(Self {
            center: [stored(x, dx), stored(y, dy)],
            radius,
        })
    }

    fn error(self, points: &[Point], tolerance: f64, grid: Grid) -> Option<f64> {
        let mut sum = 0.;
        let mut check = |d: f64| {
            let e = d - self.radius;
            if e.abs() > tolerance {
                return None;
            }
            sum += e * e;
            Some(())
        };
        // Include interior projections. Vertices alone can conceal a chord
        // far from the circle when the tessellation is coarse.
        for (index, [a, b]) in points.array_windows().enumerate() {
            let [u, v] = geometry::sub(xy(*a), self.center);
            let [x, y] = geometry::sub(xy(*b), xy(*a));
            // Both fixed endpoints defined the circle before rounding.
            if index != 0 {
                check(u.hypot(v))?;
            }
            let t = -(u * x + v * y) / (x * x + y * y);
            match grid {
                Grid::Section => {
                    // Circle::get_closest_perpendicular_point excludes
                    // near-end hits and assigns each projected coordinate
                    // to coord_t (truncation in the mesh-centred frame).
                    const ZERO_TOLERANCE: f64 = 0.000005;
                    if t >= ZERO_TOLERANCE && 1. - t >= ZERO_TOLERANCE {
                        let dx = (a[0] as f64 + x * t).trunc() - self.center[0];
                        let dy = (a[1] as f64 + y * t).trunc() - self.center[1];
                        check(dx.hypot(dy))?;
                    }
                }
                Grid::Object if t > 0. && t < 1. => {
                    check((u + x * t).hypot(v + y * t))?;
                }
                Grid::Object => {}
            }
        }
        Some(sum)
    }

    // Studio tries a central sample first, then the least squared error
    // among circles through another vertex and the two fixed endpoints.
    fn fit(points: &[Point], tolerance: f64, grid: Grid) -> Option<Self> {
        let n = points.len();
        let k = n / 2;
        let candidate = |q| {
            let circle = Self::through(points[0], q, points[n - 1], grid)?;
            Some((circle, circle.error(points, tolerance, grid)?))
        };
        if n == 3 {
            return candidate(xy(points[k])).map(|v| v.0);
        }
        let other = if n.is_multiple_of(2) { k } else { k + 1 };
        // The tagged Point division is integral on the section grid.
        // Half a micron is representable on that grid without rounding.
        let m = std::array::from_fn(|i| {
            let sum = points[k - 1][i] + points[other][i];
            match grid {
                Grid::Section => (sum / 2) as f64,
                Grid::Object => sum as f64 * 0.5,
            }
        });
        if let Some((circle, _)) = candidate(m) {
            return Some(circle);
        }
        (1..n - 1)
            .filter(|&i| i != k)
            .filter_map(|i| candidate(xy(points[i])))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|v| v.0)
    }

    fn angle(self, q: Point) -> f64 {
        let [x, y] = geometry::sub(xy(q), self.center);
        y.atan2(x)
    }
}

struct Arc {
    circle: Circle,
    start: f64,
    sweep: f64,
}
impl Arc {
    fn fit(points: &[Point], tolerance: f64, grid: Grid) -> Option<Self> {
        let circle = Circle::fit(points, tolerance, grid)?;
        let start = circle.angle(points[0]).rem_euclid(TAU);
        let end = circle.angle(*points.last()?).rem_euclid(TAU);
        let mid = circle.angle(points[points.len() / 2]).rem_euclid(TAU);
        // ArcSegment::try_create_arc uses a strict lower bound on
        // the wrapped CCW interval, inclusive for CW. A midpoint on
        // the positive X axis can therefore end the greedy fit early.
        if start > end && mid == 0. {
            return None;
        }
        let mut sweep = (end - start).rem_euclid(TAU);
        if (mid - start).rem_euclid(TAU) > sweep {
            sweep -= TAU;
        }
        if sweep.abs() < 1e-4 {
            return None;
        }
        let length = points
            .array_windows()
            .map(|[a, b]| length(*a, *b))
            .sum::<f64>();
        if (circle.radius * sweep.abs() - length).abs() >= LENGTH_TOLERANCE * length {
            return None;
        }
        // Enforce angular order for every sample. Folding backwards over
        // a short branch would otherwise pass the radial error check.
        let mut prev = 0.;
        for &p in &points[1..points.len() - 1] {
            let u = ((circle.angle(p) - start) * sweep.signum()).rem_euclid(TAU);
            if u <= prev || u >= sweep.abs() {
                return None;
            }
            prev = u;
        }
        Some(Self {
            circle,
            start,
            sweep,
        })
    }

    fn segments(&self, tol: f64) -> usize {
        // Bound chord error by the smaller of one grid unit and a
        // quarter of the requested normal deviation.
        self.chord_count((tol * 0.25).min(1.0))
    }

    fn chord_count(&self, error: f64) -> usize {
        let angle = 2. * (1. - error / self.circle.radius).clamp(-1., 1.).acos();
        (self.sweep.abs() / angle).ceil() as usize
    }

    fn sample(&self, points: &[Point], n: usize) -> Option<Ring> {
        if n == 0 {
            return None;
        }
        let mut out = Vec::with_capacity(n + 1);
        out.push(points[0]);
        for i in 1..n {
            let a = self.start + self.sweep * i as f64 / n as f64;
            let (s, c) = a.sin_cos();
            out.push(
                geometry::along(self.circle.center, [c, s], self.circle.radius)
                    .map(|x| x.round() as i64),
            );
        }
        out.push(*points.last()?);
        if out.array_windows().any(|[a, b]| a == b) {
            return None;
        }
        Some(out)
    }

    fn gap_chords(&self, points: &[Point], tol: f64) -> Option<Ring> {
        // Preserve the limit on the number of moves in a width run.
        let n = self.segments(tol);
        if n >= points.len() {
            return None;
        }
        let out = self.sample(points, n)?;
        let within = |p: &Point, track: &[Point]| {
            track
                .array_windows()
                .any(|[a, b]| geometry::distance2(xy(*p), xy(*a), xy(*b)) <= tol * tol)
        };
        (out.iter().all(|p| within(p, points)) && points.iter().all(|p| within(p, &out)))
            .then_some(out)
    }
}

fn longest_arc(points: &[Point], i: usize, tol: f64, grid: Grid) -> Option<(usize, Arc)> {
    let mut best = None;
    for j in i + 2..points.len() {
        let Some(arc) = Arc::fit(&points[i..=j], tol, grid) else {
            break;
        };
        best = Some((j, arc));
    }
    best
}

pub(crate) struct WallArc {
    pub start: usize,
    pub end: usize,
    arc: Arc,
}

impl WallArc {
    /// Restore the object frame after fitting on the mesh-centred
    /// section grid. The public curve and chord checks use µm.
    pub(crate) fn translate_ticks(&mut self, offset: Point) {
        for (c, x) in self.arc.circle.center.iter_mut().zip(offset) {
            *c += x as f64 / SCALE;
        }
    }

    pub fn center_nm(&self) -> [i64; 2] {
        self.arc.circle.center.map(|c| (c * 1000.).round() as i64)
    }

    pub fn sweep_urad(&self) -> i64 {
        (self.arc.sweep * 1_000_000.).round() as i64
    }

    fn sample(&self, span: &[Point], count: usize) -> Option<Ring> {
        let path = self.arc.sample(span, count)?;
        path.array_windows()
            .all(|[a, b]| length(*a, *b) >= crate::resolution::MIN_SPLIT)
            .then_some(path)
    }

    fn length_limit(&self) -> usize {
        (self.arc.sweep.abs() * self.arc.circle.radius / crate::resolution::MIN_SPLIT) as usize
    }

    fn checked(&self, span: &[Point], chords: Ring, tolerance: f64) -> Option<Ring> {
        self.arc.circle.error(&chords, tolerance, Grid::Object)?;
        follows(span, &chords, tolerance).then_some(chords)
    }

    pub fn chords(&self, closed: &[Point], tolerance: f64) -> Option<Ring> {
        let span = &closed[self.start..=self.end];
        // A tight turn can need many tiny G1s to match a circle within
        // one grid step. Use the same minimum added segment as the wall
        // band splitter. Keep the original edges if this would put any
        // part of the projected path outside the configured tolerance.
        let n = self.arc.segments(tolerance).min(self.length_limit());
        // Quantization and curvature can make a chord slightly shorter
        // than its share of arc length. Reduce the count before falling
        // back, then audit the actual rounded chords.
        let chords = (2..=n).rev().find_map(|count| self.sample(span, count))?;
        self.checked(span, chords, tolerance)
    }

    /// Studio stores the circular move. Our straight wall moves must
    /// also follow the source after rounding to the micrometre grid.
    /// Keep the exact fit and endpoints when refining the projection.
    pub fn wall_chords(&self, closed: &[Point], tolerance: f64) -> Option<Ring> {
        if let Some(path) = self.chords(closed, tolerance) {
            return Some(path);
        }
        let span = &closed[self.start..=self.end];
        let n = self.arc.segments(tolerance);
        // Reserve half a grid diagonal for rounding interior vertices
        // in the one-micrometre chord budget. Stop there or at the
        // minimum segment length. Increasing the count is not monotone
        // after rounding, so test each proposed path in both directions.
        let limit = self
            .arc
            .chord_count(1. - std::f64::consts::FRAC_1_SQRT_2)
            .min(self.length_limit());
        let mut count = n;
        let mut extra = 1;
        while count < limit {
            count = (n + extra).min(limit);
            if let Some(path) = self.sample(span, count)
                && let Some(path) = self.checked(span, path, tolerance)
            {
                return Some(path);
            }
            extra *= 2;
        }
        None
    }

    pub fn allows_chord(&self, a: Point, b: Point, tolerance: f64) -> bool {
        // Both vertices already passed Circle::fit. On a replacement chord
        // only its interior can approach the centre too closely (Circle.cpp).
        let lower = (self.arc.circle.radius - tolerance).max(0.);
        geometry::distance2(self.arc.circle.center, xy(a), xy(b)) >= lower * lower
    }
}

// Studio's LayerRegion::simplify_loop and ArcFitter::do_arc_fitting_and_simplify
// keep arc endpoints, then apply Douglas–Peucker within each piece of the
// stored polyline. Preserve those cuts for wall contacts and wipe planning.
pub(crate) fn wall_arcs(points: &[Point], tolerance: f64) -> Vec<WallArc> {
    fit_arcs(points, tolerance, Grid::Object)
}

/// Preserve indices on the 10 nm section lattice until the complete
/// greedy fit has been chosen. Return circles in the printable units.
pub(crate) fn fine_wall_arcs(points: &[Point], tolerance_um: f64) -> Vec<WallArc> {
    fit_arcs(points, tolerance_um * SCALE, Grid::Section)
}

fn fit_arcs(points: &[Point], tolerance: f64, grid: Grid) -> Vec<WallArc> {
    let mut arcs = Vec::new();
    let mut i = 0;
    while i + 2 < points.len() {
        if let Some((end, mut arc)) = longest_arc(points, i, tolerance, grid) {
            if grid == Grid::Section {
                arc.circle.center = arc.circle.center.map(|c| c / SCALE);
                arc.circle.radius /= SCALE;
            }
            arcs.push(WallArc { start: i, end, arc });
            i = end;
        } else {
            i += 1;
        }
    }
    arcs
}

fn straight(points: &[Point], tol: f64, out: &mut Ring) {
    if points.len() > 1 {
        out.extend(
            geometry::douglas_peucker(points, tol, false)
                .into_iter()
                .skip(1),
        );
    }
}

// ArcFitter::do_arc_fitting_and_simplify. Save the longest valid arc,
// restart at its last point and simplify only the intervening straight
// sections. Width transitions are endpoints of separate fits.
fn smooth(points: &[Point], tol: f64, out: &mut Ring) {
    let mut i = 0;
    let mut linear = 0;
    while i + 1 < points.len() {
        if let Some((j, arc)) = longest_arc(points, i, tol, Grid::Object) {
            straight(&points[linear..=i], tol, out);
            let original = &points[i..=j];
            if let Some(p) = arc.gap_chords(original, tol) {
                out.extend_from_slice(&p[1..]);
            } else {
                out.extend_from_slice(&original[1..]);
            }
            i = j;
            linear = j;
        } else {
            i += 1;
        }
    }
    straight(&points[linear..], tol, out);
}

/// Match points at the same fraction of each width run's length. Between
/// consecutive vertices of either path both positions vary linearly, so
/// the separation cannot exceed the larger endpoint distance. Comparing
/// only the nearest vertex or segment can miss offsets across a fold.
pub(crate) fn follows(source: &[Point], fitted: &[Point], tolerance: f64) -> bool {
    let span = |line: &[Point]| {
        line.array_windows()
            .map(|[a, b]| length(*a, *b))
            .sum::<f64>()
    };
    let original = span(source);
    let revised = span(fitted);
    if original <= 0. || (original - revised).abs() >= LENGTH_TOLERANCE * original {
        return false;
    }
    let within = |p: &[Point], q: &[Point], ratio: f64| {
        let mut edge = 0;
        let mut start = 0.;
        let mut walked = 0.;
        for [a, b] in p.array_windows() {
            let size = length(*a, *b);
            if size == 0. {
                return false;
            }
            walked += size;
            let position = walked * ratio;
            let mut size = length(q[edge], q[edge + 1]);
            while edge + 2 < q.len() && start + size < position {
                start += size;
                edge += 1;
                size = length(q[edge], q[edge + 1]);
            }
            if size == 0. {
                return false;
            }
            let origin = xy(q[edge]);
            let delta = geometry::sub(xy(q[edge + 1]), origin);
            let projected =
                geometry::along(origin, delta, ((position - start) / size).clamp(0., 1.));
            let [x, y] = geometry::sub(xy(*b), projected);
            if x * x + y * y > tolerance * tolerance {
                return false;
            }
        }
        true
    };
    within(source, fitted, revised / original) && within(fitted, source, original / revised)
}

pub(super) fn fit(path: &GapPath, tolerance: u32) -> GapPath {
    if tolerance == 0
        || path.fill == crate::Fill::ThinWall
        || path.from_loop
        || path.points.len() < 3
        || path
            .widths_um
            .iter()
            .any(|&w| w <= 2 * i64::from(tolerance))
    {
        return path.clone();
    }
    // Fit in the seed direction used to define these width runs. Preserve
    // both endpoints, all width changes and the public traversal order.
    let mut original = path.points.clone();
    original.reverse();
    let mut points = vec![original[0]];
    let mut widths_um = vec![];
    let mut equal_width_breaks = Vec::with_capacity(path.equal_width_breaks.len());
    let mut start = 0;
    for run in path.width_runs().rev() {
        if widths_um.last() == run.first() {
            equal_width_breaks.push(widths_um.len());
        }
        let end = start + run.len();
        let source = &original[start..=end];
        let first = points.len() - 1;
        smooth(source, tolerance as f64, &mut points);
        let fitted = &points[first..];
        if source != fitted && !follows(source, fitted, f64::from(tolerance)) {
            points.truncate(first + 1);
            points.extend_from_slice(&source[1..]);
        }
        widths_um.resize(points.len() - 1, run[0]);
        start = end;
    }
    if points.len() < 2 || points.array_windows().any(|[a, b]| a == b) {
        return path.clone();
    }
    let length = points
        .array_windows()
        .map(|[a, b]| length(*a, *b))
        .sum::<f64>();
    let source_length = path.length_um();
    if (source_length - length).abs() >= source_length * LENGTH_TOLERANCE {
        return path.clone();
    }
    let mut fitted = GapPath {
        equal_width_breaks,
        points,
        widths_um,
        fill: path.fill,
        from_loop: path.from_loop,
    };
    fitted.reverse();
    fitted
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_single_section_tick_changes_the_arc_before_projection() {
        // v02.09.02.62 Circle.cpp and ArcFitter.cpp, 12 µm resolution.
        // Both profiles project to the same three points in µm.
        let profile = |h| [[-52000, 0], [0, h], [52000, 1]];
        let before = profile(4788);
        let after = profile(4789);
        let rounded = |path: [Point; 3]| path.map(|p| p.map(|x| (x as f64 / SCALE).round() as i64));
        assert_eq!(rounded(before), rounded(after));
        let fits = fine_wall_arcs(&before, 12.);
        assert_eq!(fits.len(), 1);
        assert_eq!((fits[0].start, fits[0].end), (0, 2));
        assert_eq!(fits[0].center_nm(), [30, -2800080]);
        assert_eq!(fits[0].sweep_urad(), -367234);
        assert!(fine_wall_arcs(&after, 12.).is_empty());
        assert!(wall_arcs(&rounded(before), 12.).is_empty());
    }

    #[test]
    fn mesh_frame_determinant_precedes_the_half_tick_centre_tie() {
        // The tagged non-contracted expression yields 365000.5000000002.
        // Computing the relative centre first gives exactly 365000.5.
        let path = [[1000000, 200000], [1009603, 365000], [1000000, 530001]];
        let mut fits = fine_wall_arcs(&path, 40.);
        assert_eq!(fits.len(), 1);
        assert_eq!(fits[0].center_nm(), [-4127330, 3650010]);
        assert_eq!(fits[0].sweep_urad(), 232537);
        fits[0].translate_ticks([-1_000_000, -200_000]);
        assert_eq!(fits[0].center_nm(), [-14127330, 1650010]);
        assert_eq!(fits[0].sweep_urad(), 232537);
    }

    #[test]
    fn fitting_a_half_grid_midpoint_is_invariant_under_translation() {
        let samples = [[-500, 0], [-250, 16], [280, 17], [500, 0]];
        let shifted = samples.map(|[x, y]| [x, y - 100]);
        let a = Circle::fit(&samples, 12., Grid::Object).unwrap();
        let b = Circle::fit(&shifted, 12., Grid::Object).unwrap();
        // The middle samples average to +16.5 and -83.5 respectively.
        // Truncating toward zero before fitting changes the radius.
        assert!((a.radius - b.radius).abs() < 1e-8);
        assert!((a.center[1] - b.center[1] - 100.).abs() < 1e-8);
    }

    #[test]
    fn stored_circle_center_controls_the_deviation_test_before_chord_generation() {
        // Circle.cpp, v02.09.02.62. Unrounded, the central estimate
        // exceeds 40 µm by 0.000411 µm. Storing the centre first lowers
        // the maximum error to 39.996186 µm. The radius stays unrounded.
        let points = [
            [0, 1176],
            [-304, 1136],
            [-588, 1018],
            [-832, 832],
            [-1018, 588],
            [-1136, 304],
            [-1176, 1],
            [-1136, -304],
            [-1018, -588],
            [-832, -832],
            [-588, -1018],
            [-304, -1136],
            [0, -1176],
        ];
        for sign in [-1, 1] {
            let mut curve = points.map(|p| p.map(|x| sign * x));
            for _ in 0..2 {
                for (tol, center, radius) in [
                    (39.9961, 0.77, 1176.000253466),
                    (39.9962, 40.70, 1176.704225352),
                    (40., 40.70, 1176.704225352),
                ] {
                    let circle = Arc::fit(&curve, tol, Grid::Object).unwrap().circle;
                    assert!((circle.center[0] - sign as f64 * center).abs() < 1e-8);
                    assert_eq!(circle.center[1], 0.);
                    assert!((circle.radius - radius).abs() < 1e-8);
                }
                // The Studio arc is valid, but the rounded G1 sequence
                // exceeds our two-way path tolerance by about 0.039 µm.
                // Keep the original edges when the printable fit fails.
                let arcs = wall_arcs(&curve, 40.);
                assert_eq!(arcs.len(), 1);
                assert_eq!((arcs[0].start, arcs[0].end), (0, 12));
                assert!(arcs[0].chords(&curve, 40.).is_none());
                curve.reverse();
            }
        }
    }

    fn regular_arc(radius_um: i64, last: usize, direction: f64) -> (Ring, Ring) {
        let section: Ring = (0..=last)
            .map(|i| {
                let (s, c) = (direction * TAU * i as f64 / 96.).sin_cos();
                [c, s].map(|v| (v * SCALE * radius_um as f64).round() as i64)
            })
            .collect();
        let printed = section
            .iter()
            .map(|p| p.map(|x| (x as f64 / SCALE).round() as i64))
            .collect();
        (section, printed)
    }

    #[test]
    fn wall_projection_refines_a_rejected_chord_sequence_on_the_same_circle() {
        for direction in [-1., 1.] {
            let (section, printed) = regular_arc(5000, 8, direction);
            let arcs = fine_wall_arcs(&section, 12.);
            let [fit] = &arcs[..] else { panic!() };
            assert_eq!((fit.start, fit.end), (0, 8));
            assert_eq!(fit.center_nm(), [-323510, -86680 * direction as i64]);
            assert_eq!(fit.sweep_urad(), 491035 * direction as i64);
            let nominal = fit.arc.sample(&printed, 13).unwrap();
            assert!(!follows(&printed, &nominal, 12.));
            assert!(fit.chords(&printed, 12.).is_none());
            let result = fit.wall_chords(&printed, 12.).unwrap();
            assert_eq!(result, fit.arc.sample(&printed, 14).unwrap());
            assert!(follows(&printed, &result, 12.));
            assert!(fit.arc.circle.error(&result, 12., Grid::Object).is_some());
            assert!(result.array_windows().all(|[a, b]| length(*a, *b) >= 100.));
        }
    }

    #[test]
    fn a_valid_circle_can_still_require_the_original_facets() {
        for direction in [-1., 1.] {
            let (section, printed) = regular_arc(22000, 96, direction);
            let fit = fine_wall_arcs(&section, 12.).remove(0);
            assert_eq!((fit.start, fit.end), (0, 95));
            assert!(fit.wall_chords(&printed, 12.).is_none());
        }
    }

    #[test]
    fn greedy_arc_prefix_observes_the_zero_midpoint_rule_in_both_directions() {
        // A right semicircle with straight leads. Even counts put
        // the central vertex exactly on the positive X axis.
        for n in 9..=14 {
            for sign in [-1, 1] {
                let mut path = vec![[0, -4000 * sign]];
                path.extend((0..=n).map(|i| {
                    let angle = std::f64::consts::PI * (i as f64 / n as f64 - 0.5);
                    [angle.cos(), angle.sin()].map(|v| sign * (1000. * v).round() as i64)
                }));
                path.push([0, 4000 * sign]);
                for reverse in [false, true] {
                    if reverse {
                        path.reverse();
                    }
                    let arcs = wall_arcs(&path, 40.);
                    let [arc] = arcs.as_slice() else {
                        panic!("expected one arc for {path:?}");
                    };
                    let truncated = sign > 0 && !reverse && n % 2 == 0;
                    assert_eq!((arc.start, arc.end), (1, 1 + n - usize::from(truncated)));
                    if n == 12 && truncated {
                        assert_eq!(arc.center_nm(), [-9820, 1350]);
                    }
                }
            }
        }
    }

    #[test]
    fn circular_fit_keeps_the_ends_and_respects_the_grid() {
        let points: Ring = (0..=30)
            .map(|i| {
                let (s, c) = (TAU * i as f64 / 120.).sin_cos();
                [c, s].map(|v| (1000. * v).round() as i64)
            })
            .collect();
        let arc = Arc::fit(&points, 12., Grid::Object).unwrap();
        let fitted = arc.gap_chords(&points, 12.).unwrap();
        assert_eq!(fitted.first(), points.first());
        assert_eq!(fitted.last(), points.last());
        assert!(fitted.len() < points.len());
        assert!(
            fitted
                .iter()
                .all(|p| (length(*p, [0, 0]) - 1000.).abs() <= 12.)
        );
        assert!(arc.sweep > 0.);
        let mut reversed = points;
        reversed.reverse();
        assert!(Arc::fit(&reversed, 12., Grid::Object).unwrap().sweep < 0.);
    }

    #[test]
    fn width_breaks_and_seam_geometry_are_fixed() {
        let mut path = GapPath {
            points: vec![[0, 0], [500, 0], [1000, 0], [1500, 0], [2000, 0]],
            widths_um: vec![300, 300, 450, 450],
            fill: crate::Fill::Gap,
            from_loop: false,
            equal_width_breaks: vec![],
        };
        let fitted = fit(&path, 12);
        assert_eq!(fitted.points, [[0, 0], [1000, 0], [2000, 0]]);
        assert_eq!(fitted.widths_um, [300, 450]);
        assert_eq!(fit(&path, 0), path);
        assert_eq!(fit(&path, 150), path);
        path.widths_um.fill(300);
        path.equal_width_breaks.push(2);
        let same = fit(&path, 12);
        assert_eq!(same.points, fitted.points);
        assert_eq!(same.widths_um, [300, 300]);
        assert_eq!(same.equal_width_breaks, [1]);
        path.fill = crate::Fill::ThinWall;
        assert_eq!(fit(&path, 12), path);
        path.fill = crate::Fill::Gap;
        path.from_loop = true;
        assert_eq!(fit(&path, 12), path);
    }

    #[test]
    fn short_turn_has_its_own_length_limit() {
        // A long straight neighbouring width can hide the loss of a tiny V.
        let path = GapPath {
            points: vec![[0, 0], [1000, 0], [1003, 3], [1006, 0]],
            widths_um: vec![300, 450, 450],
            fill: crate::Fill::Gap,
            from_loop: false,
            equal_width_breaks: vec![],
        };
        assert_eq!(fit(&path, 12), path);
        // Uneven vertex spacing alone is allowed.
        assert!(follows(
            &[[0, 0], [75, 0], [100, 0]],
            &[[0, 0], [25, 0], [100, 0]],
            1.
        ));
    }

    #[test]
    fn a_fold_is_not_a_short_straight_section() {
        let points = [[0, 0], [1000, 0], [0, 1]];
        assert!(Arc::fit(&points, 12., Grid::Object).is_none());
        let mut fitted = vec![points[0]];
        smooth(&points, 12., &mut fitted);
        assert_eq!(fitted, points);
    }
}
