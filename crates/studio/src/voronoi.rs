// SPDX-License-Identifier: AGPL-3.0-only
//! Voronoi diagram of segments: the interface of Boost.Polygon that Bambu Studio
//! v02.09.02.62 uses, src/libslic3r/Geometry/Voronoi*.{hpp,cpp} and `annotate_inside_outside()`
//! of VoronoiOffset.cpp (Prusa Research, Bambu Lab and contributors).
use clipper6::point::{Vec2d, cross2};
use clipper6::{Line, Point};
use std::cmp::Ordering;

mod big;
mod builder;
mod circle;
mod repair;
mod robust;
mod site;
mod tree;

/// `vertex_equality_predicate_type::ULPS`.
const ULPS: u64 = 128;

/// What a cell belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Segment,
    Start,
    End,
}

#[derive(Clone, Copy, Debug)]
pub struct Cell {
    /// Index of the segment.
    pub segment: usize,
    pub source: Source,
    pub incident_edge: Option<usize>,
}

/// Half-edge. That of the other direction is its neighbour in the list, `index ^ 1`.
#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub cell: usize,
    pub vertex0: Option<usize>,
    /// Around the cell, or `OPEN`.
    pub next: usize,
    pub prev: usize,
    pub primary: bool,
}

/// Boost leaves out links of cells between lines that cross. Studio finds such a diagram to be
/// defective without following them.
pub const OPEN: usize = usize::MAX;

#[derive(Clone, Debug, Default)]
pub struct Diagram {
    pub cells: Vec<Cell>,
    pub edges: Vec<Edge>,
    pub vertices: Vec<Vec2d>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    OnContour,
    Inside,
    Outside,
    Unknown,
}

impl Diagram {
    /// The diagram as Boost builds it.
    pub fn of_segments(lines: &[Line]) -> Self {
        builder::build(lines)
    }

    /// The diagram without the defects that Studio knows how to avoid.
    pub fn repaired(lines: &[Line]) -> Self {
        repair::build(lines)
    }

    pub fn vertex1(&self, edge: usize) -> Option<usize> {
        self.edges[edge ^ 1].vertex0
    }

    /// Both ends, if the edge is finite.
    pub fn ends(&self, edge: usize) -> Option<[Vec2d; 2]> {
        let (a, b) = (self.edges[edge].vertex0?, self.vertex1(edge)?);
        Some([self.vertices[a], self.vertices[b]])
    }

    /// First and last edge of the cell of a segment that lie on its left side, from the end
    /// of `line` back to its start.
    pub fn segment_range(&self, cell: usize, line: &Line) -> Option<[usize; 2]> {
        repair::segment_range(self, cell, line)
    }

    /// Next edge around the start of this one.
    pub fn rot_next(&self, edge: usize) -> usize {
        self.edges[edge].prev ^ 1
    }

    fn cell_of(&self, edge: usize) -> &Cell {
        &self.cells[self.edges[edge].cell]
    }
}

impl Cell {
    pub fn is_segment(&self) -> bool {
        self.source == Source::Segment
    }

    /// `contour_point()`.
    pub fn point(&self, lines: &[Line]) -> Point {
        let line = &lines[self.segment];
        if self.source == Source::Start { line.a } else { line.b }
    }
}

fn at_point(vertex: Vec2d, point: Point) -> bool {
    let point = point.cast();
    let same = |a, b| site::compare(a, b, ULPS) == Ordering::Equal;
    same(vertex.x, point.x) && same(vertex.y, point.y)
}

/// `annotate_inside_outside()`, reduced to the vertices. Where an edge joins two point
/// sites, what is known of the cells beside it decides.
pub fn sides(diagram: &Diagram, lines: &[Line]) -> Vec<Side> {
    /// `CellCategory`, with `OnContour` for `Boundary`.
    fn mark(cells: &mut [Side], cell: usize, new: Side) {
        cells[cell] = match (cells[cell], new) {
            (Side::OnContour, _)
            | (Side::Outside, Side::Inside)
            | (Side::Inside, Side::Outside) => Side::OnContour,
            _ => new,
        };
    }
    let mut vertices = vec![Side::Unknown; diagram.vertices.len()];
    let mut edges = vec![Side::Unknown; diagram.edges.len()];
    let mut cells = vec![Side::Unknown; diagram.cells.len()];
    for (i, edge) in diagram.edges.iter().enumerate() {
        let Some(v) = edge.vertex0 else { continue };
        let cell = diagram.cell_of(i);
        let line = &lines[cell.segment];
        let on_contour = |p| at_point(diagram.vertices[v], p);
        let on_site = if cell.is_segment() {
            on_contour(line.a) || on_contour(line.b)
        } else {
            on_contour(cell.point(lines))
        };
        if on_site {
            vertices[v] = Side::OnContour;
        }
    }
    for (i, edge) in diagram.edges.iter().enumerate() {
        let Some(v0) = edge.vertex0.filter(|_| !edge.primary) else { continue };
        let cell = diagram.cell_of(i);
        let point_cell = if cell.is_segment() { diagram.cell_of(i ^ 1) } else { cell };
        let v = match diagram.vertex1(i) {
            Some(v1) if !at_point(diagram.vertices[v0], point_cell.point(lines)) => v1,
            _ => v0,
        };
        vertices[v] = Side::OnContour;
    }
    for (i, edge) in diagram.edges.iter().enumerate() {
        let cell = edge.cell;
        let twin = diagram.edges[i ^ 1].cell;
        let Some(v1) = diagram.vertex1(i) else {
            // An infinite edge is outside. Its start touches the contour if it is secondary.
            edges[i] = Side::Outside;
            edges[i ^ 1] = if edge.primary { Side::Outside } else { Side::OnContour };
            if let Some(v0) = edge.vertex0 {
                vertices[v0] = edges[i ^ 1];
            }
            let point_first = !diagram.cells[cell].is_segment();
            let (cell, twin) = if point_first { (cell, twin) } else { (twin, cell) };
            mark(&mut cells, cell, Side::Outside);
            let boundary = diagram.cells[twin].is_segment();
            mark(&mut cells, twin, if boundary { Side::OnContour } else { Side::Outside });
            continue;
        };
        let Some(v0) = edge.vertex0 else { continue };
        let (cell, other) = if diagram.cells[cell].is_segment() { (cell, twin) } else { (twin, cell) };
        if !diagram.cells[cell].is_segment() {
            continue;
        }
        if vertices[v1] == Side::OnContour {
            edges[i] = Side::OnContour;
            continue;
        }
        let on_contour = vertices[v0] == Side::OnContour;
        let line = &lines[diagram.cells[cell].segment];
        let from_line = diagram.vertices[v1] - line.a.cast();
        let side = if cross2(from_line, (line.b - line.a).cast()) > 0. { Side::Outside } else { Side::Inside };
        vertices[v1] = side;
        edges[i] = side;
        let start = if on_contour { Side::OnContour } else { side };
        vertices[v0] = start;
        edges[i ^ 1] = start;
        mark(&mut cells, cell, start);
        let boundary = on_contour && diagram.cells[other].is_segment();
        mark(&mut cells, other, if boundary { Side::OnContour } else { side });
    }
    // One round over the remaining edges, then a fill over the cells changes no vertex.
    for (i, edge) in diagram.edges.iter().enumerate() {
        if edges[i] != Side::Unknown {
            continue;
        }
        let pair = [edge.cell, diagram.edges[i ^ 1].cell];
        let (Some(v0), Some(v1)) = (edge.vertex0, diagram.vertex1(i)) else { continue };
        let known = pair.map(|c| cells[c]).into_iter().find(|&c| c != Side::Unknown);
        let new = known.unwrap_or(match vertices[v0] {
            Side::OnContour => Side::Inside,
            side => side,
        });
        if new == Side::Unknown {
            continue;
        }
        let side = if new == Side::Outside { Side::Outside } else { Side::Inside };
        for v in [v0, v1] {
            vertices[v] = side;
        }
        for e in [i, i ^ 1] {
            edges[e] = side;
        }
        for cell in pair {
            if cells[cell] != new {
                mark(&mut cells, cell, new);
            }
        }
    }
    vertices
}
