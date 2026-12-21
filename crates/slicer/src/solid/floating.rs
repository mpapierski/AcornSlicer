// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Studio v02.09.02.62, FillFloatingConcentric.cpp.
//! Split an ordered stroke at sparse-area crossings, then merge short
//! transitions. Sparse strands guide seam choice, not fill ownership.
use super::{
    SolidPath, SolidPaths,
    bands::{Candidates, Openings},
};
use crate::{
    ConnectedInfill, Point, Regions,
    geometry::{self, Insets},
};
use pipeline::{Artifact, LayerPort, Result, Stage, Window};

#[derive(Hash)]
struct Seams {
    nozzle_um: u32,
}
type Support = (Artifact<Regions>, Artifact<ConnectedInfill>);
type LoopStarts = std::collections::BTreeMap<usize, Artifact<Candidates>>;

pub(super) fn seams(
    paths: &LayerPort<SolidPaths>,
    originals: &LayerPort<Openings>,
    previous: &LayerPort<Window<Regions>>,
    below: &LayerPort<Window<ConnectedInfill>>,
    nozzle_um: u32,
    center_um: Point,
) -> LayerPort<SolidPaths> {
    paths
        .zip(originals)
        .zip(&previous.zip(below))
        .derive("Loop support", move |(source, below)| {
            let (paths, originals) = &**source;
            let support = if paths.paths.iter().any(|p| p.vertical && p.from_loop) {
                below.0.at(-1).cloned().zip(below.1.at(-1).cloned())
            } else {
                None
            };
            // Studio places the origin at the transformed mesh's centre
            // before per-instance translation (PrintObject.cpp 84–95).
            // Rows and open paths do not read this coordinate.
            let mut starts = LoopStarts::new();
            let mut origin = [0, 0];
            for (index, p) in paths.paths.iter().enumerate() {
                if p.from_loop && p.component.is_some() && !p.vertical && !p.widths_um.is_empty() {
                    origin = center_um;
                    if let Some(candidates) = originals.get(&p.points) {
                        starts.insert(index, candidates.clone());
                    }
                }
            }
            (paths.clone(), support, origin, starts)
        })
        .map(Seams { nozzle_um })
}

impl Stage for Seams {
    type Input = (Artifact<SolidPaths>, Option<Support>, Point, LoopStarts);
    type Output = SolidPaths;
    const NAME: &'static str = "Shell seams";
    const VERSION: u32 = 9;
    fn settings(&self) -> String {
        format!(
            "Prefer supported starts · {:.3} mm seam gap",
            self.nozzle_um as f64 * 0.00015
        )
    }
    fn run(&self, (base, support, origin, starts): &Self::Input) -> Result<SolidPaths> {
        let mut out = (**base).clone();
        let lower = match support {
            Some((area, _)) => Insets::new(area).at(1)?,
            None => vec![],
        };
        let floating_bounds = bounds(lower.iter().flatten());
        let mut last = [0, 0];
        let mut component = None;
        for (index, path) in out.paths.iter_mut().enumerate() {
            let first = path.component != component;
            component = path.component;
            // Each floating island starts a fresh traversal. Studio's
            // FillConcentricInternal instead chooses *each* closed opening
            // against the object origin, before it chains the polylines.
            if first {
                last = [0, 0];
            }
            let closed = path.from_loop;
            if closed {
                if component.is_some() {
                    // ExtrusionLine::is_contour: Arachne traverses outer
                    // contours clockwise, holes counterclockwise. Our
                    // canonical rings keep the material on the left.
                    // Reverse the closed ring before choosing the start
                    // of a supported interval, keeping its opening fixed.
                    path.points.reverse();
                    path.widths_um.reverse();
                    path.floating.reverse();
                }
                path.points.pop();
                let supported = |p: Point| {
                    !path.vertical
                        || lower.iter().filter(|r| geometry::contains(r, p)).count() % 2 == 0
                        || support.as_ref().is_some_and(|(_, lines)| {
                            lines
                                .segments()
                                .any(|s| geometry::closer_than([p, p], s, lines.width_um / 2))
                        })
                };
                let start = if path.vertical && component.is_some() {
                    supported_start(&path.points, supported, first, last, floating_bounds)
                } else if component.is_some() && !path.widths_um.is_empty() {
                    if let Some(vertices) = starts.get(&index) {
                        let center = origin.map(|x| x * geometry::FinePolygons::UNITS_PER_UM);
                        nearest(vertices.iter().copied(), center)
                    } else {
                        fitted_start(&path.points, *origin)
                    }
                } else {
                    path.points
                        .iter()
                        .enumerate()
                        .min_by(|a, b| dist(last, *a.1).total_cmp(&dist(last, *b.1)))
                        .unwrap()
                        .0
                };
                path.points.rotate_left(start);
                path.floating.rotate_left(start);
                if !path.widths_um.is_empty() {
                    path.widths_um.rotate_left(start);
                    path.width_um = path.widths_um[0];
                }
                path.points.push(path.points[0]);
            }
            let original_exit = *path.points.last().unwrap();
            // Both Studio concentric generators clip every thick polyline,
            // including open centre beads. Rows do not get a seam gap.
            if closed || !path.widths_um.is_empty() {
                trim(path, f64::from(self.nozzle_um) * 0.15);
            }
            // resplit_order_loops advances to each uncut exit, including
            // open centre beads, before Studio clips the whole group.
            last = if component.is_some() && path.vertical {
                original_exit
            } else {
                *path.points.last().unwrap()
            };
        }
        out.paths.retain(|p| p.points.len() > 1);
        Ok(out)
    }
    fn bytes(out: &SolidPaths) -> usize {
        out.bytes()
    }
}

// FillConcentricInternal calls Point::nearest_point_index, which
// replaces the incumbent on equal distance and stops at an exact hit.
fn fitted_start(points: &[Point], last: Point) -> usize {
    nearest(points.iter().copied().enumerate(), last)
}

fn nearest(points: impl Iterator<Item = (usize, Point)>, last: Point) -> usize {
    let mut best = 0;
    let mut distance = u128::MAX;
    for (i, p) in points {
        let d =
            u128::from(last[0].abs_diff(p[0])).pow(2) + u128::from(last[1].abs_diff(p[1])).pow(2);
        if d <= distance {
            best = i;
            distance = d;
            if d == 0 {
                break;
            }
        }
    }
    best
}

fn bounds<'a>(mut points: impl Iterator<Item = &'a Point>) -> Option<[Point; 2]> {
    let mut lo = *points.next()?;
    let mut hi = lo;
    for p in points {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    Some([lo, hi])
}

// FillFloatingConcentric::get_best_loop_start / get_loop_start_candidates.
// A supported run may straddle vertex zero. Walk once from the first free
// vertex so the two ends of that run are compared as a single interval.
fn supported_start(
    points: &[Point],
    supported: impl Fn(Point) -> bool,
    first: bool,
    last: Point,
    floating_bounds: Option<[Point; 2]>,
) -> usize {
    // resplit_order_loops leaves the original opening when the lower
    // layer contains no floating area. Outside its bounds, only the
    // first loop keeps that opening. The rest can use any vertex.
    let Some([lo, hi]) = floating_bounds else {
        return 0;
    };
    let [a, b] = bounds(points.iter()).unwrap();
    if (0..2).any(|k| a[k] > hi[k] || b[k] < lo[k]) {
        return if first {
            0
        } else {
            (0..points.len())
                .min_by(|&i, &j| dist(last, points[i]).total_cmp(&dist(last, points[j])))
                .unwrap()
        };
    }
    let flags: Vec<_> = points.iter().copied().map(supported).collect();
    let n = points.len();
    let Some(free) = flags.iter().position(|&s| !s) else {
        // With the closing vertex repeated, Studio's prefix wraps
        // through a fully supported ring. Every candidate traces to zero.
        return 0;
    };
    let mut best = None;
    let mut length = 0.;
    let mut start = free;
    for step in 1..=n {
        let i = (free + step) % n;
        let prev = (i + n - 1) % n;
        if flags[i] {
            if flags[prev] {
                length += dist(points[prev], points[i]);
            } else {
                start = i;
            }
        } else if length > 0. {
            let score = if first {
                -length
            } else {
                dist(last, points[start])
            };
            // FillFloatingConcentric.cpp 540–602 processes the repeated
            // closing vertex first when extending a supported prefix.
            // A run through vertex zero therefore wins an exact tie,
            // even if its actual start is near the end of the ring.
            let prefix = if prev < start { 0 } else { start };
            let candidate = (score, prefix, start);
            if best.is_none_or(|incumbent| candidate < incumbent) {
                best = Some(candidate);
            }
            length = 0.;
        }
    }
    best.map_or_else(|| flags.iter().position(|&s| s).unwrap_or(0), |(_, _, i)| i)
}

// A repeated closing point triggers Studio's edge-intersection guard.
// Preserve the vertical shell rate for these loops. Open paths may split
// into separate speed runs without changing their endpoints or order.
pub(super) fn mark(
    paths: &LayerPort<SolidPaths>,
    previous: &LayerPort<Window<Regions>>,
) -> LayerPort<SolidPaths> {
    paths
        .zip(previous)
        .derive("Floating candidates", |(paths, previous)| {
            let lower = if paths.paths.iter().any(|p| p.vertical && !p.from_loop) {
                previous.at(-1).cloned()
            } else {
                None
            };
            (paths.clone(), lower)
        })
        .map(Mark)
}

#[derive(Hash)]
struct Mark;
impl Stage for Mark {
    type Input = (Artifact<SolidPaths>, Option<Artifact<Regions>>);
    type Output = SolidPaths;
    const NAME: &'static str = "Floating shells";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Split over sparse fill · 2 mm minimum run and gap".into()
    }
    fn run(&self, (base, support): &Self::Input) -> Result<SolidPaths> {
        let mut out = (**base).clone();
        if let Some(area) = support {
            let lower = Insets::new(area).at(1)?;
            for path in &mut out.paths {
                if path.vertical && !path.from_loop && !lower.is_empty() {
                    split(path, &lower)?;
                }
            }
        }
        Ok(out)
    }
    fn bytes(out: &SolidPaths) -> usize {
        out.bytes()
    }
}

fn dist(a: Point, b: Point) -> f64 {
    ((a[0] - b[0]) as f64).hypot((a[1] - b[1]) as f64)
}

fn split(path: &mut SolidPath, lower: &Regions) -> Result<()> {
    let source = std::mem::take(&mut path.points);
    path.floating.clear();
    path.points.push(source[0]);
    let mut vertices = Vec::with_capacity(source.len() - 1);
    let mut push = |p, flag| {
        if path.points.last() != Some(&p) {
            path.points.push(p);
            path.floating.push(flag);
        }
        path.points.len() - 1
    };
    for &[a, b] in source.array_windows() {
        let mut spans = geometry::inside(lower, [a, b])?;
        // Clipper returns unoriented fragments. Walk them in chain order.
        for span in &mut spans {
            if dist(a, span[0]) > dist(a, span[1]) {
                span.swap(0, 1);
            }
        }
        spans.sort_by(|s, t| dist(a, s[0]).total_cmp(&dist(a, t[0])));
        for [start, end] in spans {
            push(start, false);
            push(end, true);
        }
        vertices.push(push(b, false));
    }
    // Merge supported gaps shorter than 2 mm, then remove floating
    // runs shorter than 2 mm, in that order.
    for value in [false, true] {
        let mut i = 0;
        while i < path.floating.len() {
            let start = i;
            let flag = path.floating[i];
            let mut length = 0.;
            while i < path.floating.len() && path.floating[i] == flag {
                length += dist(path.points[i], path.points[i + 1]);
                i += 1;
            }
            if flag == value && length < 2000. && (value || (start != 0 && i < path.floating.len()))
            {
                path.floating[start..i].fill(!value);
            }
        }
    }
    // Discard temporary intersections after smoothing, keeping every
    // original vertex even when consecutive edges run at the same rate.
    let mut vertices = vertices.into_iter().peekable();
    let widths = std::mem::take(&mut path.widths_um);
    let mut edge = 0;
    let mut kept = 0;
    for end in 1..path.points.len() {
        let original = vertices.next_if_eq(&end).is_some();
        if original || path.floating.get(end) != Some(&path.floating[end - 1]) {
            path.points[kept + 1] = path.points[end];
            path.floating[kept] = path.floating[end - 1];
            if !widths.is_empty() {
                path.widths_um.push(widths[edge]);
            }
            kept += 1;
        }
        edge += usize::from(original);
    }
    path.points.truncate(kept + 1);
    path.floating.truncate(kept);
    Ok(())
}

fn trim(path: &mut SolidPath, amount: f64) {
    super::trim_end(&mut path.points, amount);
    path.floating.truncate(path.points.len().saturating_sub(1));
    path.widths_um.truncate(path.floating.len());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translated_source_keeps_fitted_openings_relative_to_the_mesh_center() {
        let open = |dx, dy| {
            let shift = |[x, y]: Point| [x + dx, y + dy];
            let contour = SolidPath {
                points: [[0, 0], [1200, 0], [1200, 800], [0, 800], [0, 0]]
                    .map(shift)
                    .to_vec(),
                widths_um: vec![421, 422, 423, 424],
                width_um: 421,
                component: Some(0),
                pass: 0,
                vertical: false,
                monotonic: false,
                from_loop: true,
                floating: vec![false; 4],
            };
            let base = SolidPaths {
                paths: vec![contour],
                ..Default::default()
            };
            let mut out = Seams { nozzle_um: 400 }
                .run(&(
                    Artifact::new(base),
                    None,
                    shift([1100, 700]),
                    LoopStarts::new(),
                ))
                .unwrap();
            for point in &mut out.paths[0].points {
                point[0] -= dx;
                point[1] -= dy;
            }
            out
        };
        let original = open(0, 0);
        assert_eq!(original.paths[0].points[0], [1200, 800]);
        assert_eq!(original, open(-17_000, 12_345));
        assert_eq!(original, open(23_000, -7719));
    }

    #[test]
    fn fitted_contours_and_holes_keep_edge_metadata_through_opening_and_clipping() {
        let contour = SolidPath {
            points: vec![[1000, 0], [1000, 1000], [0, 1000], [0, 0], [1000, 0]],
            widths_um: vec![410, 420, 430, 440],
            width_um: 410,
            component: Some(0),
            pass: 0,
            vertical: false,
            monotonic: false,
            from_loop: true,
            floating: vec![true, false, false, false],
        };
        let mut hole = contour.clone();
        hole.points.reverse();
        hole.widths_um.reverse();
        hole.floating.reverse();
        let base = SolidPaths {
            paths: vec![contour, hole],
            ..Default::default()
        };
        let result = Seams { nozzle_um: 400 }
            .run(&(Artifact::new(base), None, [0, 0], LoopStarts::new()))
            .unwrap();
        let outer = &result.paths[0];
        let inner = &result.paths[1];
        assert_eq!(
            outer.points,
            [[0, 0], [0, 1000], [1000, 1000], [1000, 0], [60, 0]]
        );
        assert_eq!(outer.widths_um, [430, 420, 410, 440]);
        assert_eq!(outer.width_um, 430);
        assert_eq!(outer.floating, [false, false, true, false]);
        assert_eq!(
            inner.points,
            [[0, 0], [1000, 0], [1000, 1000], [0, 1000], [0, 60]]
        );
        assert_eq!(inner.widths_um, [440, 410, 420, 430]);
        assert_eq!(inner.width_um, 440);
        assert_eq!(inner.floating, [false, true, false, false]);
    }

    #[test]
    fn a_floating_group_uses_the_open_bead_exit_before_seam_clipping() {
        let open = SolidPath {
            points: vec![[0, 0], [1000, 0]],
            widths_um: vec![420],
            width_um: 420,
            component: Some(0),
            pass: 0,
            vertical: true,
            monotonic: false,
            from_loop: false,
            floating: vec![false],
        };
        let ring = SolidPath {
            points: vec![
                [740, 400],
                [1200, 400],
                [1200, 1100],
                [740, 1100],
                [740, 400],
            ],
            widths_um: vec![420; 4],
            pass: 1,
            from_loop: true,
            floating: vec![false; 4],
            ..open.clone()
        };
        let base = SolidPaths {
            paths: vec![open, ring],
            ..Default::default()
        };
        let area = vec![vec![[2000, 0], [3000, 0], [3000, 1000], [2000, 1000]]];
        let lines = ConnectedInfill {
            width_um: 420,
            chains: vec![],
            turns: 0,
        };
        let lower = Some((Artifact::new(area), Artifact::new(lines)));
        let result = Seams { nozzle_um: 400 }
            .run(&(Artifact::new(base), lower, [0, 0], LoopStarts::new()))
            .unwrap();
        // The clipped endpoint would choose the corner at x = 740.
        assert_eq!(result.paths[0].points.last(), Some(&[940, 0]));
        assert_eq!(result.paths[1].points[0], [1200, 400]);
    }

    #[test]
    fn supported_prefix_breaks_equal_length_and_distance_ties_at_vertex_zero() {
        let ring = [
            [0, 0],
            [0, 2000],
            [0, 4000],
            [0, 6000],
            [2000, 6000],
            [2000, 4000],
            [2000, 2000],
            [2000, 0],
        ];
        let bounds = bounds(ring.iter());
        for first in [true, false] {
            let choose = |ids: [usize; 4]| {
                supported_start(
                    &ring,
                    |p| ids.iter().any(|&i| ring[i] == p),
                    first,
                    [1000, 2000],
                    bounds,
                )
            };
            assert_eq!(choose([7, 0, 2, 3]), 7);
            // The tail alone does not wrap across the unsupported origin.
            assert_eq!(choose([6, 7, 1, 2]), 1);
        }
    }

    #[test]
    fn longest_supported_run_wraps_around_the_seam_and_only_its_start_is_eligible() {
        let ring = [
            [0, 0],
            [400, 0],
            [900, 0],
            [900, 250],
            [900, 500],
            [500, 500],
            [0, 500],
        ];
        // Run 6 → 0 → 1 spans 900 µm. Run 3 → 4 spans 250 µm.
        let supported = |p| p != ring[2] && p != ring[5];
        let overlap = bounds(ring.iter());
        assert_eq!(supported_start(&ring, supported, true, ring[4], overlap), 6);
        assert_eq!(
            supported_start(&ring, supported, false, ring[4], overlap),
            3
        );
        assert_eq!(
            supported_start(&ring, supported, false, ring[0], overlap),
            6
        );
        assert_eq!(supported_start(&ring, |_| false, true, ring[3], overlap), 0);
        assert_eq!(
            supported_start(&ring, |p| p == ring[5], true, ring[0], overlap),
            5
        );
    }

    #[test]
    fn ordinary_fitted_rings_use_the_last_equidistant_junction_except_on_an_exact_hit() {
        let ring = [[900, 600], [900, -600], [1200, -600], [1200, 600]];
        assert_eq!(fitted_start(&ring, [0, 0]), 1);
        assert_eq!(fitted_start(&ring, [0, 1]), 0);
        assert_eq!(fitted_start(&[ring[0], ring[1], ring[0]], ring[0]), 0);
    }

    #[test]
    fn supported_rings_offer_all_starts_only_after_the_first_and_outside_floating_bounds() {
        let ring = [[0, 0], [400, 0], [400, 400], [0, 400]];
        let start = |first, area| supported_start(&ring, |_| true, first, ring[2], area);
        let away = Some([[500, 100], [900, 300]]);
        assert_eq!(start(false, None), 0);
        assert_eq!(start(true, away), 0);
        assert_eq!(start(false, away), 2);
        assert_eq!(start(true, bounds(ring.iter())), 0);
        assert_eq!(start(false, bounds(ring.iter())), 0);
    }

    #[test]
    fn splitting_a_taper_preserves_each_edge_width_and_original_vertex() {
        let mut path = SolidPath {
            component: None,
            points: vec![[0, 0], [4000, 0], [10000, 0]],
            widths_um: vec![383, 557],
            width_um: 383,
            vertical: true,
            pass: 0,
            monotonic: false,
            from_loop: false,
            floating: vec![false, false],
        };
        let band = vec![vec![[500, -500], [8500, -500], [8500, 500], [500, 500]]];
        split(&mut path, &band).unwrap();
        assert_eq!(
            path.points,
            [[0, 0], [500, 0], [4000, 0], [8500, 0], [10000, 0]]
        );
        assert_eq!(path.floating, [false, true, true, false]);
        assert_eq!(path.widths_um, [383, 383, 557, 557]);
        trim(&mut path, 1700.);
        assert_eq!(path.widths_um, [383, 383, 557]);
        assert_eq!(path.points.last(), Some(&[8300, 0]));
    }

    #[test]
    fn short_gaps_merge_before_short_free_runs_are_removed_in_both_directions() {
        let band = |x, y| vec![[x, -500], [y, -500], [y, 500], [x, 500]];
        let lower = vec![band(1000, 2500), band(3200, 4600), band(7000, 8100)];
        for reverse in [false, true] {
            let mut points = vec![[0, 0], [9000, 0]];
            if reverse {
                points.reverse();
            }
            let mut p = SolidPath {
                component: None,
                widths_um: Vec::new(),
                points,
                width_um: 420,
                pass: 0,
                vertical: true,
                monotonic: false,
                from_loop: false,
                floating: vec![false],
            };
            split(&mut p, &lower).unwrap();
            if reverse {
                p.points.reverse();
                p.floating.reverse();
            }
            assert_eq!(
                p.points.iter().map(|p| p[0]).collect::<Vec<_>>(),
                [0, 1000, 4600, 9000]
            );
            assert_eq!(p.floating, [false, true, false]);
        }
    }
}
