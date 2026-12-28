// SPDX-License-Identifier: AGPL-3.0-only
//! Top surfaces: `FillMonotonicLineWGapFill` of Bambu Studio v02.09.02.62,
//! src/libslic3r/Fill/FillRectilinear.cpp (Prusa Research, Bambu Lab and contributors).
//! Monotonic lines that end at the walls, and what they leave open filled in passing. The
//! setting `monotonic_travel_into_wall` is left out: it is zero in every profile.
use super::rectilinear::align;
use super::scan::{self, Failed, Outlines};
use super::{Area, monotonic};
use crate::extrusion::{Collection, Entity, Loop, Path, Role, loop_role};
use crate::flow::TooNarrow;
use crate::medial_axis::medial_axis;
use crate::thick::{self, ThickPolyline};
use crate::{Flow, scale};
use clipper6::multi_point::{remove_duplicate_points, rotate};
use clipper6::shortest_path::chain_points;
use clipper6::sort::std_sort;
use clipper6::{
    ApplySafetyOffset, CLIPPER_SAFETY_OFFSET, ExPolygon, Line, Point, Polyline, Polylines,
    SCALED_EPSILON, SCALING_FACTOR, diff_ex, intersection_ex, offset2_ex, opening_ex, union_ex,
};

/// `INSET_OVERLAP_TOLERANCE`.
const TOLERANCE: f64 = 0.4;
/// `SCALED_RESOLUTION`.
const RESOLUTION: f64 = 0.0125 / SCALING_FACTOR;

/// `fill_surface_by_lines()` of this filler: lines at the spacing of the flow. They are added to
/// those of the islands before. Studio takes two lines for one if the first ends where the
/// second starts. It looks at the lines before too, although it has turned these back already,
/// and leaves what it adds to them unturned.
fn lines(area: &ExPolygon, angle: f32, origin: Point, flow: &Flow, out: &mut Polylines) -> Result<(), Failed> {
    let step = flow.scaled_spacing();
    let outlines = Outlines::new(
        area,
        -angle,
        scale(-(0.5 - f64::from(0.45_f32)) * f64::from(flow.spacing)) as f32,
        scale(f64::from(-0.5 * flow.spacing)) as f32,
    );
    if outlines.is_empty() {
        return Ok(());
    }
    let bounds = outlines.bounding_box();
    let back = f64::from(-angle);
    let x0 = align(bounds.min.x, step, origin.rotated(back.cos(), back.sin()).x).min(bounds.min.x);
    let count = ((bounds.max.x - x0 + step - 1) / step) as usize;
    let mut columns = scan::scan(&outlines, count, x0 + (step + SCALED_EPSILON as i32) / 2, step)?;
    scan::link(&outlines, &mut columns, false);
    let first = out.len();
    monotonic::sweep(&outlines, &mut columns, out);
    for line in &mut out[first..] {
        rotate(&mut line.points, f64::from(angle));
        remove_duplicate_points(&mut line.points);
    }
    Ok(())
}

/// `extrusion_entities_append_paths_with_wipe()`: lines that end close to the next one are
/// one entity, joined by a move that does not extrude.
fn join(out: &mut Vec<Entity>, lines: &[Polyline], like: &Path) {
    let reach = 3 * (like.width / SCALING_FACTOR as f32) as i32;
    let mut paths: Vec<Path> = Vec::new();
    for line in lines.iter().filter(|line| line.points.len() >= 2) {
        if let Some(last) = paths.last() {
            let (end, start) = (last.last_point(), line.points[0]);
            if (start - end).cast().norm() <= f64::from(reach) {
                let wipe = vec![end, start].into();
                paths.push(Path { polyline: wipe, no_extrusion: true, ..like.clone() });
            } else {
                out.push(Entity::Multi(std::mem::take(&mut paths)));
            }
        }
        paths.push(Path { polyline: line.clone(), ..like.clone() });
    }
    if !paths.is_empty() {
        out.push(Entity::Multi(paths));
    }
}

/// Fills one area; `islands` are its parts within the walls. Returns nothing for an area
/// that the lines cannot be laid out in.
pub fn fill(islands: &[ExPolygon], area: &Area) -> Result<Option<Collection>, TooNarrow> {
    let Area { flow, role, angle, origin, .. } = *area;
    let mut rows = Polylines::new();
    // Where the lines of each island end in `rows`.
    let mut ends = Vec::with_capacity(islands.len());
    for island in islands {
        if lines(island, angle, origin, &flow, &mut rows).is_err() {
            return Ok(None);
        }
        rows.retain(|line| line.points.len() >= 2);
        ends.push(rows.len());
    }
    let new_flow = if rows.is_empty() { flow } else { flow.with_spacing(area.spacing as f32)? };
    let like =
        Path::new(role, Polyline::default(), new_flow.mm3_per_mm(), new_flow.width, flow.height);
    let mut entities = Vec::new();
    join(&mut entities, &rows, &like);
    let open = if rows.is_empty() {
        islands.to_vec()
    } else {
        let mut covered = Vec::new();
        entities.iter().for_each(|e| e.covered_by_spacing(&mut covered, 10.));
        diff_ex(islands, &union_ex(&covered), ApplySafetyOffset::No)
    };
    let mut open = union_ex(&open);
    if !islands.is_empty() {
        open = intersection_ex(&open, islands, ApplySafetyOffset::No);
    }
    let mut gaps = Vec::new();
    if !open.is_empty() && area.density >= 1. && !role.is_bridge() {
        let min = 0.2 * f64::from(new_flow.scaled_spacing()) * (1. - TOLERANCE);
        let max = 2. * f64::from(new_flow.scaled_spacing());
        let wide = f64::from(CLIPPER_SAFETY_OFFSET) + max / 2.;
        let mut narrow = diff_ex(
            &opening_ex(&open, (min / 2.) as f32),
            &offset2_ex(&open, -((max / 2.) as f32), wide as f32),
            ApplySafetyOffset::No,
        );
        let starts: Vec<_> = narrow.iter().map(|e| e.contour.points[0]).collect();
        for i in chain_points(&starts, None) {
            narrow[i].douglas_peucker(RESOLUTION * 0.1);
            medial_axis(&narrow[i], min, max, &mut gaps);
        }
        gaps.retain(|gap| gap.line.length() > SCALED_EPSILON);
    }
    if !gaps.is_empty() {
        entities.clear();
        let reach = 3. * f64::from((new_flow.width / SCALING_FACTOR as f32) as i32);
        let route = plan(&rows, &mut gaps, reach, angle, &ends);
        assemble(&mut entities, &route, &rows, &gaps, &like, &flow);
    }
    Ok((!entities.is_empty()).then_some(Collection { entities, no_sort: true }))
}

/// `MonotonicRoute`: gaps before each line, and after the last one.
struct Route {
    gaps_at: Vec<Vec<usize>>,
    /// Gaps of an area without lines.
    leftover: Vec<usize>,
}

/// `append_monotonic_route()`.
fn assemble(out: &mut Vec<Entity>, route: &Route, rows: &[Polyline], gaps: &[ThickPolyline], like: &Path, flow: &Flow) {
    let tolerance = scale(0.05) as f32;
    let mut pending = 0..0;
    let mut add = |gap: usize, pending: &mut std::ops::Range<usize>| {
        let paths = thick::paths(&gaps[gap], Role::GapFill, flow, tolerance);
        let [first, ..] = &paths[..] else { return };
        join(out, &rows[pending.clone()], like);
        *pending = pending.end..pending.end;
        if first.first_point() == paths[paths.len() - 1].last_point() {
            out.push(Entity::Loop(Loop { paths, role: loop_role::DEFAULT }));
        } else {
            out.extend(paths.into_iter().map(Entity::Path));
        }
    };
    for (i, gaps) in route.gaps_at.iter().enumerate() {
        gaps.iter().for_each(|&gap| add(gap, &mut pending));
        pending.end = rows.len().min(i + 1);
    }
    route.leftover.iter().for_each(|&gap| add(gap, &mut pending));
    join(out, &rows[pending], like);
}

/// An end of a line, turned back to where the lines are vertical.
#[derive(Clone, Copy)]
struct End {
    at: Point,
    line: usize,
    island: usize,
    is_start: bool,
}

/// The end closest to a point, searched from its column outwards.
fn nearest_end(ends: &[End], point: Point) -> Option<(usize, f64)> {
    let mut high = ends.partition_point(|end| end.at.x < point.x);
    let mut low = high;
    let mut best = None;
    while low > 0 || high < ends.len() {
        let gap = |i: usize| f64::from(ends[i].at.x) - f64::from(point.x);
        let left = if low > 0 { -gap(low - 1) } else { f64::INFINITY };
        let right = if high < ends.len() { gap(high) } else { f64::INFINITY };
        let dx = if right < left { right } else { left };
        if best.is_some_and(|(_, d)| dx * dx >= d) {
            break;
        }
        let i = if left <= right {
            low -= 1;
            low
        } else {
            high += 1;
            high - 1
        };
        let distance = (ends[i].at - point).cast().squared_norm();
        if best.is_none_or(|(_, d)| distance < d) {
            best = Some((i, distance));
        }
    }
    best
}

/// Points of a gap that may lie next to the end of a line.
fn probes(gap: &ThickPolyline) -> Vec<Point> {
    if gap.first_point() == gap.last_point() {
        gap.line.points[..gap.line.points.len() - 1].to_vec()
    } else {
        vec![gap.first_point(), gap.last_point()]
    }
}

/// `plan_monotonic_route()`: keeps the order of the lines, draws each gap next to the closest
/// end of a line and turns it so that the nozzle does not go back over what it has drawn.
fn plan(rows: &[Polyline], gaps: &mut [ThickPolyline], reach: f64, angle: f32, islands: &[usize]) -> Route {
    let count = rows.len();
    let mut route = Route { gaps_at: vec![Vec::new(); count + 1], leftover: Vec::new() };
    let start = |line: usize| rows[line].points[0];
    let stop = |line: usize| rows[line].points[rows[line].points.len() - 1];
    let back = -f64::from(angle);
    let (cos, sin) = (back.cos(), back.sin());
    let mut spans = vec![(i32::MAX, i32::MIN); islands.len().max(1)];
    let mut ends = Vec::with_capacity(2 * count);
    let mut island = 0;
    for line in 0..count {
        while island + 1 < islands.len() && line >= islands[island] {
            island += 1;
        }
        for (at, is_start) in [(start(line), true), (stop(line), false)] {
            let at = at.rotated(cos, sin);
            ends.push(End { at, line, island, is_start });
            let (min, max) = spans[island];
            spans[island] = (min.min(at.x), max.max(at.x));
        }
    }
    std_sort(&mut ends, |a, b| a.at.x < b.at.x);

    // Which end of the line a gap is drawn at, and how far from it.
    let mut attached = vec![(false, 0.); gaps.len()];
    for (g, gap) in gaps.iter().enumerate() {
        if gap.line.points.len() < 2 {
            continue;
        }
        if count == 0 {
            route.leftover.push(g);
            continue;
        }
        let probes = probes(gap);
        let (mut min, mut max) = (i32::MAX, i32::MIN);
        let mut nearest: Option<(usize, f64)> = None;
        for &probe in &probes {
            let probe = probe.rotated(cos, sin);
            (min, max) = (min.min(probe.x), max.max(probe.x));
            if let Some(found) = nearest_end(&ends, probe)
                && nearest.is_none_or(|(_, distance)| found.1 < distance)
            {
                nearest = Some(found);
            }
        }
        let (end, mut distance) = nearest.expect("there are lines");
        let End { at, line, island, is_start: mut at_start } = ends[end];
        let middle = ((i64::from(min) + i64::from(max)) / 2) as i32;
        let outside =
            if middle > at.x { spans[island].1 <= max } else { spans[island].0 >= min };
        if outside {
            // A gap beyond the last column goes to the other side of the line, where it does
            // not separate two lines that join.
            let joins = |i: usize| {
                i > 0 && i < count && (start(i) - stop(i - 1)).cast().norm() <= reach
            };
            let [here, there] = if at_start { [line, line + 1] } else { [line + 1, line] };
            if joins(here) && !joins(there) {
                at_start = !at_start;
                let end = if at_start { start(line) } else { stop(line) };
                let distances = probes.iter().map(|&p| (p - end).cast().squared_norm());
                distance = distances.fold(f64::MAX, |a, b| if b < a { b } else { a });
            }
        }
        attached[g] = (at_start, distance);
        route.gaps_at[if at_start { line } else { line + 1 }].push(g);
    }
    for gaps in &mut route.gaps_at {
        // After the end of a line from near to far, then before the next one from far to near.
        gaps.sort_by(|&a, &b| {
            let ((side_a, a), (side_b, b)) = (attached[a], attached[b]);
            let (near, far) = if side_a { (b, a) } else { (a, b) };
            side_a.cmp(&side_b).then(near.total_cmp(&far))
        });
    }
    chain_leftover(&mut route.leftover, gaps);
    orient(&route, rows, gaps, reach);
    route
}

/// Gaps of an area without lines: always on to the closest end.
fn chain_leftover(leftover: &mut Vec<usize>, gaps: &mut [ThickPolyline]) {
    let mut remaining = std::mem::take(leftover);
    let mut position: Option<Point> = None;
    while !remaining.is_empty() {
        let mut best = (f64::MAX, 0, false);
        for (i, &gap) in remaining.iter().enumerate() {
            for reverse in [false, true] {
                let entry =
                    if reverse { gaps[gap].last_point() } else { gaps[gap].first_point() };
                let distance = position.map_or(0., |p| (entry - p).cast().norm());
                if distance < best.0 {
                    best = (distance, i, reverse);
                }
            }
        }
        let gap = remaining.remove(best.1);
        if best.2 && gaps[gap].first_point() != gaps[gap].last_point() {
            gaps[gap].reverse();
        }
        position = Some(gaps[gap].last_point());
        leftover.push(gap);
    }
}

/// `foot_pt()`: the closest point of a polyline.
fn foot(points: &[Point], point: Point) -> Point {
    let mut best = (f64::MAX, Point::default());
    for w in points.windows(2) {
        let foot = Line::new(w[0], w[1]).projection(point);
        let distance = (foot - point).cast().squared_norm();
        if distance < best.0 {
            best = (distance, foot);
        }
    }
    best.1
}

/// Turns the gaps in the order in which they are drawn: first by the number of reversals on
/// close neighbours, then by the length of the ways to them.
fn orient(route: &Route, rows: &[Polyline], gaps: &mut [ThickPolyline], reach: f64) {
    #[derive(Clone, Copy)]
    enum Item {
        Line(usize),
        Gap(usize),
    }
    let mut items = Vec::with_capacity(rows.len() + gaps.len());
    for (i, gaps) in route.gaps_at.iter().enumerate() {
        items.extend(gaps.iter().map(|&gap| Item::Gap(gap)));
        items.extend((i < rows.len()).then_some(Item::Line(i)));
    }
    items.extend(route.leftover.iter().map(|&gap| Item::Gap(gap)));
    let is_closed = |gap: &ThickPolyline| gap.first_point() == gap.last_point();
    // The point where the last item ends, and whether that one can be joined.
    let mut previous: Option<(Point, bool)> = None;
    for (i, &item) in items.iter().enumerate() {
        let g = match item {
            Item::Line(line) => {
                let points = &rows[line].points;
                previous = Some((points[points.len() - 1], true));
                continue;
            }
            Item::Gap(gap) => gap,
        };
        let ends = [gaps[g].first_point(), gaps[g].last_point()];
        let next = items.get(i + 1).map(|&next| match next {
            Item::Line(line) => (rows[line].points[0], true),
            Item::Gap(next) => {
                // It has no direction yet: the end closer to this gap.
                let next = &gaps[next];
                let distance = |p: Point| {
                    let [a, b] = ends.map(|end| (p - end).cast().squared_norm());
                    if b < a { b } else { a }
                };
                let (first, last) = (next.first_point(), next.last_point());
                let entry = if distance(first) <= distance(last) { first } else { last };
                (entry, !is_closed(next))
            }
        });
        if is_closed(&gaps[g]) {
            let seam = previous.or(next).map(|(point, _)| foot(&gaps[g].line.points, point));
            previous = Some((seam.unwrap_or(ends[1]), false));
            continue;
        }
        let score = |points: &mut dyn Iterator<Item = &Point>| {
            let points: Vec<_> = points.copied().collect();
            // From a neighbour through the end of the gap that lies next to it.
            let side = |neighbor: Option<(Point, bool)>, end: Point, inner: Point| {
                let Some((from, joinable)) = neighbor else { return (0, 0.) };
                let way = (end - from).cast();
                let folds = way.dot((inner - end).cast()) < 0.;
                (i32::from(joinable && way.norm() <= reach && folds), way.norm())
            };
            let n = points.len();
            let entry = side(previous, points[0], points[1]);
            let exit = side(next, points[n - 1], points[n - 2]);
            (entry.0 + exit.0, entry.1 + exit.1)
        };
        let points = &gaps[g].line.points;
        if score(&mut points.iter().rev()) < score(&mut points.iter()) {
            gaps[g].reverse();
        }
        previous = Some((gaps[g].last_point(), true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two islands of a layer that Studio turns by half a turn. The last line of the first one is
    /// where the first line of the second one would be without the turn.
    #[test]
    fn a_line_goes_on_in_the_next_island() {
        let island = |[left, right]: [i32; 2]| {
            let corners = [(right, 288651), (left, 288651), (left, -288651), (right, -288651)];
            let points: Vec<_> = corners.map(|(x, y)| Point { x, y }).into();
            ExPolygon { contour: points.into(), holes: Vec::new() }
        };
        let flow = Flow::new(0.22, 0.14, 0.2);
        let mut rows = Polylines::new();
        let mut ends = Vec::new();
        for sides in [[-199738, -3626], [3626, 199738]] {
            let angle = std::f32::consts::PI;
            assert!(lines(&island(sides), angle, Point::default(), &flow, &mut rows).is_ok());
            ends.push(rows.len());
        }
        assert_eq!(ends, [9, 17]);
        let points = [(-180457, -287702), (-180452, 287702), (-180448, -287702)];
        assert_eq!(rows[8].points, points.map(|(x, y)| Point { x, y }));
        assert_eq!(rows[9].points[0], Point { x: 161453, y: 287702 });
    }
}
