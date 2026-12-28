// SPDX-License-Identifier: AGPL-3.0-only
//! Narrow solid areas over sparse infill: Bambu Studio v02.09.02.62,
//! src/libslic3r/Fill/FillFloatingConcentric.cpp (Prusa Research, Bambu Lab and
//! contributors). Lines like those of `concentric`, but parts without support are marked
//! and closed lines start on supported ground.
use super::{Area, concentric};
use crate::arachne::ExtrusionLine;
use crate::arachne::order::outside_in;
use crate::crossing::crosses_itself;
use crate::extrusion::{Collection, Path, Role};
use crate::flow::TooNarrow;
use crate::surfaces::{Kind, Surface};
use crate::thick::{Run, ThickLine, ThickPolyline, entities, path_of, runs, tolerance};
use crate::{Flow, scale};
use clipper6::{
    BoundingBox, ClipType, Clipper, ExPolygon, ExPolygons, Point, PolyFillType, PolyTree, PolyType,
    Polygons, Polyline, Polylines, SCALED_EPSILON, ZPoint, clip_clipper_polygons_with_subject_bbox,
    ex_polygon, intersection_pl, offset_polylines, shrink_ex, union_, union_ex, union_ex_both,
};
use std::collections::HashMap;

/// What the layer below offers to stand on.
#[derive(Clone, Debug, Default)]
pub struct Below {
    /// `lower_layer_unsupport_areas`: where it is not solid.
    pub sparse_areas: ExPolygons,
    /// `lower_sparse_polys`: its sparse infill lines.
    pub lines: Polygons,
    /// `detect_floating_vertical_shell`: whether parts of a line without support are marked, to
    /// print them as slowly as bridges. Without that they still move the starts of lines.
    pub mark: bool,
}

impl Below {
    /// `sparse_lines` are the lines of `infill_bridges::sparse_lines()`.
    pub fn new(surfaces: &[Surface], sparse_lines: &Polylines, sparse: &Flow, mark: bool) -> Self {
        let is_sparse = |s: &&Surface| matches!(s.kind, Kind::Internal | Kind::InternalVoid);
        let areas: Vec<_> =
            surfaces.iter().filter(is_sparse).map(|s| s.expolygon.clone()).collect();
        let areas = union_ex_both(&[], &union_ex(&areas));
        let width = sparse.scaled_width() as f32;
        Self {
            sparse_areas: shrink_ex(&areas, SCALED_EPSILON as f32),
            lines: union_(&offset_polylines(sparse_lines, width / 2.)),
            mark,
        }
    }
}

/// `FloatingThickPolyline`.
#[derive(Clone, Default)]
struct Line {
    thick: ThickPolyline,
    /// For each point.
    floating: Vec<bool>,
}

fn distance(a: Point, b: Point) -> f64 {
    (a - b).cast().norm()
}

/// `get_width_at()`: that of the segment before the point, except for the second one.
fn width_at(line: &ThickPolyline, i: usize) -> f64 {
    line.width[if i < 2 { i } else { 2 * i - 1 }]
}

/// The callback of `detect_floating_line()`: a crossing gets a negative number that
/// depends on the ends of both edges.
fn mark_crossing(a: &ZPoint, b: &ZPoint, c: &ZPoint, d: &ZPoint, p: &mut ZPoint) {
    if a.z == b.z && b.z == c.z && c.z == d.z {
        p.z = a.z;
        return;
    }
    let first = a.z.wrapping_mul(13).wrapping_add(b.z).wrapping_mul(1000);
    let second = c.z.wrapping_mul(17).wrapping_add(d.z);
    p.z = -(first.wrapping_add(second).wrapping_add(1) & 0x7fff_ffff);
}

/// A piece of a line, whose points carry the index of the point or crossing.
type Piece = (Vec<ZPoint>, bool);

fn clip(clip_type: ClipType, line: &[ZPoint], areas: &[Vec<ZPoint>]) -> Vec<Piece> {
    let mut clipper = Clipper::new();
    clipper.z_fill_function(mark_crossing);
    clipper.add_path(line, PolyType::Subject, false);
    clipper.add_paths(areas.iter().map(Vec::as_slice), PolyType::Clip, true);
    let mut tree = PolyTree::default();
    clipper.execute_tree(clip_type, &mut tree, PolyFillType::NonZero, PolyFillType::NonZero);
    let floating = clip_type == ClipType::Intersection;
    tree.to_paths().into_iter().map(|path| (path, floating)).collect()
}

/// The first line that `merge_lines()` puts together from pieces that share their ends.
fn joined(mut pieces: Vec<Piece>) -> Vec<(ZPoint, bool)> {
    /// Pieces that start and that end at a point. Studio takes the last one from a set.
    #[derive(Default)]
    struct Ends([HashMap<i32, Vec<usize>>; 2]);
    impl Ends {
        fn of(&self, side: usize, z: i32) -> Option<usize> {
            self.0[side].get(&z).and_then(|found| found.last().copied())
        }
    }
    pieces.retain(|(points, _)| !points.is_empty());
    let mut ends = Ends::default();
    let ends_of = |points: &[ZPoint]| [points[0].z, points[points.len() - 1].z];
    for (i, (points, _)) in pieces.iter().enumerate().skip(1) {
        for (side, z) in ends_of(points).into_iter().enumerate() {
            ends.0[side].entry(z).or_default().push(i);
        }
    }
    let marked = |(points, floating): &Piece, reverse: bool| {
        let mut out: Vec<_> = points.iter().map(|&p| (p, *floating)).collect();
        if reverse {
            out.reverse();
        }
        out
    };
    let Some(first) = pieces.first() else { return Vec::new() };
    let mut out = marked(first, false);
    loop {
        let (start, end) = (out[0].0.z, out[out.len() - 1].0.z);
        // After the end first, then before the start; in its own direction if possible.
        let after = ends.of(0, end).map(|i| (i, false)).or(ends.of(1, end).map(|i| (i, true)));
        let before = || ends.of(1, start).map(|i| (i, false)).or(ends.of(0, start).map(|i| (i, true)));
        let Some((i, reverse)) = after.or_else(before) else { return out };
        for (side, z) in ends_of(&pieces[i].0).into_iter().enumerate() {
            ends.0[side].entry(z).or_default().retain(|&j| j != i);
        }
        let piece = marked(&pieces[i], reverse);
        if after.is_some() {
            out.extend(piece);
        } else {
            out.splice(0..0, piece);
        }
    }
}

/// `detect_floating_line()`: splits the line where it crosses the border of `areas`.
fn mark_floating(line: ThickPolyline, areas: &[ExPolygon], full_width: f64) -> Line {
    let extents = ex_polygon::get_extents(areas);
    let points = &line.line.points;
    if !extents.overlap(&line.line.bounding_box()) || intersection_pl(&line.line, areas).is_empty() {
        return Line { floating: vec![false; points.len()], thick: line };
    }
    let mut z = -1;
    let mut numbered = |points: &[Point]| -> Vec<_> {
        let number = |p: &Point| {
            z += 1;
            ZPoint { x: p.x, y: p.y, z }
        };
        points.iter().map(number).collect()
    };
    let subject = numbered(points);
    let borders: Vec<_> =
        ex_polygon::to_polygons(areas).iter().map(|border| numbered(&border.points)).collect();
    let mut pieces = clip(ClipType::Difference, &subject, &borders);
    pieces.extend(clip(ClipType::Intersection, &subject, &borders));
    let joined = joined(pieces);

    let of_line = |p: &ZPoint| usize::try_from(p.z).ok().filter(|&i| i < subject.len());
    let point = |p: &ZPoint| Point { x: p.x, y: p.y };
    let width_of = |i: usize| -> [f64; 2] {
        let here = &joined[i].0;
        if let Some(own) = of_line(here) {
            let before = own.checked_sub(1).unwrap_or(subject.len() - 1);
            return [width_at(&line, before), width_at(&line, own)];
        }
        // Between the closest points of the line on either side.
        let known = |(p, _): &(ZPoint, bool)| of_line(p).map(|j| (point(p), width_at(&line, j)));
        let nothing = (point(here), full_width);
        let (before, width_before) = joined[..i].iter().rev().find_map(known).unwrap_or(nothing);
        let (after, width_after) = joined[i..].iter().find_map(known).unwrap_or(nothing);
        let whole = distance(after, before);
        let part = distance(point(here), before);
        let share = if whole > 0. { part / whole } else { 0. };
        [(1. - share).mul_add(width_before, share * width_after); 2]
    };
    let widths: Vec<_> = (0..joined.len()).flat_map(width_of).collect();
    let points: Vec<_> = joined.iter().map(|(p, _)| point(p)).collect();
    let width = widths[1..widths.len() - 1].to_vec();
    Line {
        thick: ThickPolyline { line: points.into(), width, endpoints: [false; 2] },
        floating: joined.iter().map(|(_, floating)| *floating).collect(),
    }
}

/// `smooth_floating_line()`: first fills short gaps between floating parts, then removes
/// short floating parts.
fn smooth(line: &mut Line) {
    let limit = f64::from(scale(2.) as i32);
    let mut along = vec![0.];
    for pair in line.thick.line.points.windows(2) {
        along.push(along[along.len() - 1] + distance(pair[1], pair[0]));
    }
    let parts = |floating: &[bool]| {
        let mut start = 0;
        let part = |part: &[bool]| {
            start += part.len();
            (start - part.len(), start - 1, part[0])
        };
        floating.chunk_by(|a, b| a == b).map(part).collect::<Vec<_>>()
    };
    let all = parts(&line.floating);
    for neighbours in all.windows(3) {
        let (start, end, floating) = neighbours[1];
        if !floating && along[neighbours[2].0] - along[neighbours[0].1] < limit {
            line.floating[start..=end].fill(true);
        }
    }
    for (start, end, floating) in parts(&line.floating) {
        if floating && along[end] - along[start] < limit {
            line.floating[start..=end].fill(false);
        }
    }
}

/// `get_none_floating_prefix()`: length and number of the supported points up to each one,
/// all the way around.
fn supported_before(points: &[Point], below: &Below, lines: &Polygons) -> Vec<(f64, usize)> {
    let within = |bounds: BoundingBox, p| bounds.contains(p);
    let lines: Vec<_> = lines.iter().map(|line| (line.bounding_box(), line)).collect();
    let areas: Vec<_> = below.sparse_areas.iter().map(|a| (a.contour.bounding_box(), a)).collect();
    let floats = |p: Point| {
        !lines.iter().any(|(bounds, line)| within(*bounds, p) && line.contains(p, true))
            && areas.iter().any(|(bounds, area)| within(*bounds, p) && area.contains(p, true))
    };
    let n = points.len();
    let mut out = vec![(0., 0); n];
    for i in 0..n {
        if floats(points[i]) {
            continue;
        }
        let (length, count) = if i == 0 { (0., 0) } else { out[i - 1] };
        let step = if count > 0 { distance(points[i - 1], points[i]) } else { 0. };
        out[i] = (length + step, count + 1);
    }
    if out[n - 1].1 > 0 {
        for i in 0..n {
            if out[i].1 == 0 {
                break;
            }
            let before = (i + n - 1) % n;
            let (length, count) = out[before];
            out[i] = (length + distance(points[before], points[i]), count + 1);
        }
    }
    out
}

/// Where a closed line may start: at the first point of each supported stretch.
struct Starts {
    /// Of the longest stretch.
    best: usize,
    all: Vec<usize>,
}

/// `get_best_loop_start()` and `get_loop_start_candidates()`.
fn starts(points: &[Point], below: &Below) -> Starts {
    let bounds = BoundingBox::from_points(points);
    if !bounds.overlap(&ex_polygon::get_extents(&below.sparse_areas)) {
        return Starts { best: 0, all: (0..points.len()).collect() };
    }
    let lines = clip_clipper_polygons_with_subject_bbox(&below.lines, &bounds, false);
    let supported = supported_before(points, below, &lines);
    let start = |i: usize| (i + 1 + 2 * points.len() - supported[i].1) % points.len();
    let mut best = 0;
    for (i, (length, _)) in supported.iter().enumerate() {
        if *length > supported[best].0 {
            best = i;
        }
    }
    let all = (0..points.len()).filter(|&i| supported[i].0 > 0.).map(start).collect();
    Starts { best: start(best), all }
}

/// `rebase_at()`: a closed line from another of its points.
fn rebased(line: &Line, start: usize) -> Line {
    let (points, width) = (&line.thick.line.points, &line.thick.width);
    let n = points.len();
    let around = || (0..n - 1).map(|j| (start + j) % (n - 1));
    let mut new_points: Vec<_> = around().map(|i| points[i]).collect();
    new_points.push(new_points[0]);
    let mut floating: Vec<_> = around().map(|i| line.floating[i]).collect();
    floating.push(line.floating[n - 1]);
    // Widths before and after each point; before the first one Studio takes that after it.
    let sides = around().flat_map(|i| [width[(2 * i).saturating_sub(1)], width[2 * i]]);
    let mut new_width: Vec<_> = sides.skip(1).collect();
    new_width.push(new_width[0]);
    let thick =
        ThickPolyline { line: Polyline::from(new_points), width: new_width, endpoints: [false; 2] };
    Line { thick, floating }
}

/// `resplit_order_loops()`.
fn split_and_start(lines: &[ExtrusionLine], below: &Below, full_width: i32) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut position = Point::default();
    for (i, extrusion) in lines.iter().enumerate() {
        let thick = extrusion.to_thick_polyline();
        let points = &thick.line.points;
        let mut line = if !below.mark || crosses_itself(points, extrusion.is_closed, scale(10.) as i32) {
            Line { floating: vec![false; points.len()], thick }
        } else {
            mark_floating(thick, &below.sparse_areas, full_width.into())
        };
        smooth(&mut line);
        let points = &line.thick.line.points;
        if !below.sparse_areas.is_empty()
            && extrusion.is_closed
            && points.first() == points.last()
        {
            let Starts { best, all } = starts(points, below);
            let mut start = 0;
            if i == 0 {
                start = best;
            } else {
                let mut closest = f64::MAX;
                for candidate in all {
                    let distance = distance(position, points[candidate]);
                    if closest > distance {
                        (closest, start) = (distance, candidate);
                    }
                }
            }
            line = rebased(&line, start);
        }
        position = line.thick.last_point();
        out.push(line);
    }
    out
}

/// `floating_thick_polyline_to_extrusion_paths()`: like `thick::paths()`, but also splits
/// where the line starts or stops to float.
fn paths(line: &Line, role: Role, flow: &Flow) -> Vec<Path> {
    let mut lines = line.thick.lines();
    for (line, floats) in lines.iter_mut().zip(line.floating.windows(2)) {
        line.floating = floats == [true, true];
    }
    let mut out = Vec::new();
    // Studio marks the end of a run by the line that follows it.
    for Run { lines: run, floating: end } in runs(&mut lines, tolerance()) {
        let mut path = Polyline::default();
        let (mut length, mut area) = (0., 0.);
        let mut hangs = false;
        for &ThickLine { line, width: [a, b], floating } in &lines[run] {
            if floating != hangs && length != 0. {
                let part = std::mem::take(&mut path);
                out.push(Path { floating: hangs, ..path_of(part, role, flow, area / length) });
                (length, area) = (0., 0.);
            }
            hangs = floating;
            let own = line.length();
            length += own;
            area = (own * (a + b)).mul_add(0.5, area);
            path.push(line.a);
            path.push(line.b);
        }
        if length > SCALED_EPSILON {
            out.push(Path { floating: end, ..path_of(path, role, flow, area / length) });
        }
    }
    out
}

pub(super) fn fill(
    islands: &[ExPolygon],
    area: &Area,
    below: &Below,
) -> Result<Option<Collection>, TooNarrow> {
    let mut out = Vec::new();
    for island in islands {
        let lines = concentric::lines(island, area);
        let ordered: Vec<_> = outside_in(&lines).into_iter().map(|i| lines[i].clone()).collect();
        for mut line in split_and_start(&ordered, below, area.flow.scaled_spacing()) {
            line.thick.line.clip_end(concentric::clipping(area));
            if line.thick.line.points.len() >= 2 {
                out.push(line);
            }
        }
    }
    if out.is_empty() {
        return Ok(None);
    }
    let flow = area.flow.with_spacing(area.spacing as f32)?;
    let entities = out.iter().flat_map(|line| entities(paths(line, area.role, &flow))).collect();
    Ok(Some(Collection { entities, no_sort: true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arachne::Junction;

    /// Over sparse infill at one side.
    #[test]
    fn a_loop_starts_on_solid_ground_even_if_no_part_is_marked() {
        let point = |[x, y]: [f64; 2]| Point { x: scale(x) as i32, y: scale(y) as i32 };
        let ring = |points: &[[f64; 2]]| points.iter().map(|&p| point(p)).collect::<Vec<_>>();
        let corners = ring(&[[0., 0.], [30., 0.], [30., 30.], [0., 30.], [0., 0.]]);
        let junction = |&p| Junction { p, w: scale(0.42) as i32, inset: 0 };
        let line = ExtrusionLine {
            inset: 0,
            is_odd: false,
            is_closed: true,
            junctions: corners.iter().map(junction).collect(),
        };
        let border = ring(&[[-5., -5.], [10., -5.], [10., 35.], [-5., 35.]]);
        let sparse = ExPolygon { contour: border.into(), holes: Vec::new() };
        let split = |mark| {
            let below = Below { sparse_areas: vec![sparse.clone()], lines: Vec::new(), mark };
            split_and_start(std::slice::from_ref(&line), &below, scale(0.42) as i32).remove(0)
        };
        let marked = split(true);
        assert!(marked.floating.contains(&true) && marked.thick.line.points.len() > corners.len());
        let plain = split(false);
        assert_eq!((plain.floating.contains(&true), plain.thick.line.points.len()), (false, corners.len()));
        // Without a point at the border, the first one after it.
        assert_eq!(plain.thick.line.points[0], corners[1]);
    }
}
