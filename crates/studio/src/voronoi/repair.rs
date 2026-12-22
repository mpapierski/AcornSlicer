// SPDX-License-Identifier: AGPL-3.0-only
//! Defects of a diagram and the way around them: Bambu Studio v02.09.02.62,
//! src/libslic3r/Geometry/{Voronoi,VoronoiUtils}.cpp (Prusa Research, Bambu Lab and
//! contributors). A defective diagram is built again from turned lines and turned back.
use super::{Diagram, builder};
use clipper6::Line;
use clipper6::point::{Vec2d, cross2};
use std::f64::consts::PI;

fn rounded(v: Vec2d) -> [i64; 2] {
    [v.x, v.y].map(|c| c.round() as i64)
}

/// `compute_segment_cell_range()`: the first and the last edge of the cell of `line` along
/// its side, from the end of the line back to its start.
pub(super) fn segment_range(diagram: &Diagram, cell: usize, line: &Line) -> Option<[usize; 2]> {
    let first = diagram.cells[cell].incident_edge?;
    let [from, to] = [line.a, line.b].map(|p| [p.x, p.y].map(i64::from));
    let (mut begin, mut end) = (None, None);
    let (mut started, mut after_start, mut end_before_start) = (false, false, false);
    let mut edge = first;
    loop {
        if let Some([v0, v1]) = diagram.ends(edge) {
            if rounded(v0) == to && !after_start {
                begin = Some(edge);
                started = true;
            } else if started {
                after_start = true;
            }
            if rounded(v1) == from && (end.is_none() || end_before_start) {
                end_before_start = !after_start;
                end = Some(edge);
            }
        }
        edge = diagram.edges[edge].next;
        if edge == first {
            break;
        }
    }
    let (begin, end) = (begin?, end?);
    (begin != end).then_some([begin, end])
}

/// `detect_known_issues()`.
fn is_defective(diagram: &Diagram, lines: &[Line]) -> bool {
    let infinite = |edge: usize| {
        let finite = |v: Vec2d| v.x.is_finite() && v.y.is_finite();
        diagram.ends(edge).is_some_and(|ends| !ends.into_iter().all(finite))
    };
    if (0..diagram.edges.len()).any(infinite) {
        return true;
    }
    diagram.cells.iter().enumerate().any(|(i, cell)| {
        if cell.incident_edge.is_none() || !cell.is_segment() {
            return false;
        }
        let line = &lines[cell.segment];
        let Some([begin, end]) = segment_range(diagram, i, line) else { return true };
        let direction = (line.b - line.a).cast();
        let mut edge = begin;
        while edge != end {
            // Every vertex has to be on the left of the line.
            let Some([_, v]) = diagram.ends(edge) else { return true };
            if cross2(direction, v - line.a.cast()) < 0. {
                return true;
            }
            edge = diagram.edges[edge].next;
        }
        false
    })
}

/// The diagram of `turned`, which is `lines` turned by `angle`, turned back.
fn rebuild(lines: &[Line], turned: &[Line], angle: f64, mut diagram: Diagram) -> Diagram {
    // Vertices at the ends of the lines return to exactly where they were.
    let mut at_end = vec![None; diagram.vertices.len()];
    for (i, cell) in diagram.cells.iter().enumerate() {
        let line = &lines[cell.segment];
        if cell.is_segment()
            && let Some([begin, end]) = segment_range(&diagram, i, &turned[cell.segment])
        {
            let pairs = [(diagram.vertex1(end), line.a), (diagram.edges[begin].vertex0, line.b)];
            for (vertex, point) in pairs {
                let vertex = vertex.expect("the edges of a range are finite");
                at_end[vertex] = at_end[vertex].or(Some(point));
            }
        }
    }
    let (cos, sin) = ((-angle).cos(), (-angle).sin());
    for (v, end) in diagram.vertices.iter_mut().zip(at_end) {
        let back = |v: Vec2d| {
            Vec2d::new(cos.mul_add(v.x, -(sin * v.y)), cos.mul_add(v.y, sin * v.x))
        };
        *v = end.map_or_else(|| back(*v), |point| point.cast());
    }
    diagram
}

/// `construct_voronoi()` with `try_to_repair_degenerated_voronoi_diagram_by_rotation()`. The
/// last attempt stays even if it is defective. Studio examines the first attempt before it
/// has replaced the defective diagram, so there it examines that one, against the turned
/// lines, and as a rule goes on to the second angle.
pub fn build(lines: &[Line]) -> Diagram {
    let original = builder::build(lines);
    if !is_defective(&original, lines) {
        return original;
    }
    let mut examined = Some(original);
    let mut attempts = [6., 5., 7., 11.].map(|part| PI / part).into_iter();
    loop {
        let angle = attempts.next().expect("the last attempt is returned");
        let (cos, sin) = (angle.cos(), angle.sin());
        let turn = |l: &Line| Line::new(l.a.rotated(cos, sin), l.b.rotated(cos, sin));
        let turned: Vec<_> = lines.iter().map(turn).collect();
        let diagram = builder::build(&turned);
        let defective = is_defective(examined.take().as_ref().unwrap_or(&diagram), &turned);
        if !defective || attempts.len() == 0 {
            return rebuild(lines, &turned, angle, diagram);
        }
    }
}
