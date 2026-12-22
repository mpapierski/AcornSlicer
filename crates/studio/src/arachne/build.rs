// SPDX-License-Identifier: AGPL-3.0-only
//! Voronoi diagram to skeleton graph: Bambu Studio v02.09.02.62, the initialisation in
//! Arachne/SkeletalTrapezoidation.cpp and Geometry/VoronoiUtils.cpp (Ultimaker, Prusa
//! Research, Bambu Lab and contributors).
use super::graph::{Graph, NONE, projection};
use super::{dot, norm};
use crate::voronoi::{Diagram, Source};
use clipper6::point::Vec2d;
use clipper6::{Line, Point, Polygon};
use std::collections::HashSet;
use std::f64::consts::PI;

/// How finely curved and narrowing edges are cut.
#[derive(Clone, Copy)]
pub(super) struct Steps {
    pub transitioning_angle: f64,
    pub length: i32,
}

/// `to_point()`.
fn rounded(v: Vec2d) -> [i64; 2] {
    [v.x.round() as i64, v.y.round() as i64]
}

fn point([x, y]: [i64; 2]) -> Point {
    Point { x: x as i32, y: y as i32 }
}

fn perp(p: Point) -> Point {
    Point { x: -p.y, y: p.x }
}

/// `v * by / divisor`, in 64 bits.
pub(super) fn scaled_by(v: Point, by: i64, divisor: i64) -> Point {
    let scale = |c: i32| (i64::from(c) * by / divisor) as i32;
    Point { x: scale(v.x), y: scale(v.y) }
}

/// `discretize_parabola()`: the edge between a point and a line, with extra points at its
/// apex and where it gets steeper than the transitioning angle allows.
fn parabola(focus: Point, line: &Line, start: Point, end: Point, steps: &Steps) -> Vec<Point> {
    let ab = line.b - line.a;
    let size = norm(ab);
    let along = |p: Point| (dot(p - line.a, ab) / size) as i32;
    let (sx, ex, px) = (along(start), along(end), along(focus));
    let foot = projection(line, focus);
    let down = foot - focus;
    let d = norm(down) as i32;
    if d == 0 {
        return vec![start, end];
    }
    let axis = perp(down).cast().normalized();
    let place = |x: i64, y: i64| point([x, y]).rotated(axis.x, axis.y) + foot;
    let distance = i64::from(d);
    let height = |x: i64| x * x / (2 * distance) + i64::from(d / 2);

    let bound = (f64::from(steps.transitioning_angle as f32) * 0.5).atan();
    let mut from = (-bound * f64::from(d)) as i64;
    let mut to = (bound * f64::from(d)) as i64;
    let mark_height = height(from);
    let mut from_point = place(from, mark_height);
    let mut to_point = place(to, mark_height);
    let direction = if sx > ex { -1 } else { 1 };
    if direction < 0 {
        std::mem::swap(&mut from, &mut to);
        std::mem::swap(&mut from_point, &mut to_point);
    }
    let first = i64::from(sx - px) * direction;
    let last = i64::from(ex - px) * direction;
    let between = |x: i64| x * direction > first && x * direction < last;
    let mut from_point = between(from).then_some(from_point);
    let mut to_point = between(to).then_some(to_point);
    let mut apex = (first < 0 && last > 0).then(|| place(0, i64::from(d / 2)));

    let count = (f64::from((ex - sx).abs()) / f64::from(steps.length)).round() as i64;
    let mut out = vec![start];
    for step in 1..count {
        let x = i64::from(sx) + i64::from(ex - sx) * step / count - i64::from(px);
        if from * direction < x * direction {
            out.extend(from_point.take());
        }
        if x * direction > 0 {
            out.extend(apex.take());
        }
        if to * direction < x * direction {
            out.extend(to_point.take());
        }
        out.push(place(x, height(x)));
    }
    out.extend(apex);
    out.extend(to_point);
    out.push(end);
    out
}

/// The straight edge between two points, which narrows towards its middle.
fn bisector(left: Point, right: Point, start: Point, end: Point, steps: &Steps) -> Vec<Point> {
    let d = norm(right - left);
    let middle = Point { x: (left.x + right.x) / 2, y: (left.y + right.y) / 2 };
    let axis = perp(right - left);
    let size = norm(axis);
    let along = |p: Point| i64::from((dot(p - middle, axis) / size) as i32);
    let (start_x, end_x) = (along(start), along(end));

    let bound = (0.5 / ((PI - steps.transitioning_angle) * 0.5).tan()) as f32;
    let marks = [(-d) as f32 * bound, d as f32 * bound].map(|x| x as i64);
    let mut marks = marks.map(|x| (x, middle + scaled_by(axis, x, size)));
    let direction = if start_x > end_x { -1 } else { 1 };
    if direction < 0 {
        marks.reverse();
    }
    let [mut from, mut to] =
        marks.map(|mark| (mark.0 * direction > start_x * direction).then_some(mark));

    let ab = end - start;
    let mut count = (norm(ab) as i32 + steps.length / 2) / steps.length;
    count += count % 2;
    let mut out = vec![start];
    for step in 1..count {
        let here = start + scaled_by(ab, step.into(), count.into());
        let x = along(here);
        for mark in [&mut from, &mut to] {
            if mark.is_some_and(|mark| mark.0 * direction < x * direction) {
                out.extend(mark.take().map(|mark| mark.1));
            }
        }
        out.push(here);
    }
    out.extend(to.filter(|mark| mark.0 * direction < end_x * direction).map(|mark| mark.1));
    out.push(end);
    out
}

/// `isInsideCorner()`: whether `p` lies left of the corner `a`, `b`, `c`.
fn is_inside_corner(a: Point, b: Point, c: Point, p: [i64; 2]) -> bool {
    let side = |p: Point| {
        const LENGTH: i32 = 10000;
        super::normal(p, LENGTH).cast()
    };
    let (ba, bc) = (side(a - b), side(c - b));
    let bp = Vec2d::new(p[0] as f64, p[1] as f64) - b.cast();
    let across = Vec2d::new(-bp.y, bp.x);
    let (a_across, c_across) = (ba.dot(across), bc.dot(across));
    if (a_across > 0.) != (c_across > 0.) {
        a_across > 0.
    } else {
        (bc.dot(bp) < ba.dot(bp)) == (a_across > 0.)
    }
}

struct Builder<'a> {
    diagram: &'a Diagram,
    lines: &'a [Line],
    steps: &'a Steps,
    graph: Graph,
    /// Last of the edges that a Voronoi edge became, and the node of a vertex.
    edge_of: Vec<usize>,
    node_of: Vec<usize>,
}

impl Builder<'_> {
    fn vertex(&self, vertex: Option<usize>) -> [i64; 2] {
        rounded(self.diagram.vertices[vertex.expect("edges inside the outline are finite")])
    }

    fn start(&self, edge: usize) -> [i64; 2] {
        self.vertex(self.diagram.edges[edge].vertex0)
    }

    fn end(&self, edge: usize) -> [i64; 2] {
        self.vertex(self.diagram.vertex1(edge))
    }

    /// `discretize()`.
    fn discretize(&self, edge: usize) -> Vec<Point> {
        let [start, end] = [self.start(edge), self.end(edge)].map(point);
        let [left, right] = [edge, edge ^ 1].map(|e| {
            let cell = &self.diagram.cells[self.diagram.edges[e].cell];
            (cell, &self.lines[cell.segment])
        });
        let of_point = |(cell, _): (&crate::voronoi::Cell, _)| cell.point(self.lines);
        match (left.0.is_segment(), right.0.is_segment()) {
            _ if !self.diagram.edges[edge].primary => vec![start, end],
            (true, true) => vec![start, end],
            (false, true) => parabola(of_point(left), right.1, start, end, self.steps),
            (true, false) => parabola(of_point(right), left.1, start, end, self.steps),
            (false, false) => bisector(of_point(left), of_point(right), start, end, self.steps),
        }
    }

    /// `makeNode()`.
    fn node(&mut self, vertex: Option<usize>, p: Point) -> usize {
        let vertex = vertex.expect("edges inside the outline are finite");
        if self.node_of[vertex] == NONE {
            self.node_of[vertex] = self.graph.add_node(p);
        }
        self.node_of[vertex]
    }

    /// Adds an edge after `prev`.
    fn append(&mut self, prev: Option<usize>, from: usize, to: usize) -> usize {
        let edge = self.graph.add_edge(from, to);
        self.graph.nodes[from].edge = edge;
        self.graph.edges[edge].prev = prev;
        if let Some(prev) = prev {
            self.graph.edges[prev].next = Some(edge);
        }
        edge
    }

    /// `transferEdge()`: the edge with the ribs between its parts. Returns the last part.
    fn transfer(&mut self, edge: usize, ends: [Point; 2], prev: Option<usize>, outline: &Line) -> usize {
        let mut prev = prev;
        if self.edge_of[edge ^ 1] != NONE {
            let mut twin = self.edge_of[edge ^ 1];
            let last = self.diagram.vertex1(edge).map_or(NONE, |v| self.node_of[v]);
            loop {
                let (from, to) = (self.graph.edges[twin].to, self.graph.edges[twin].from);
                let new = self.append(prev, from, to);
                self.graph.edges[new].twin = twin;
                self.graph.edges[twin].twin = new;
                // Back along the rib and on to the part before.
                let rib = self.graph.edges[twin].prev;
                let before = rib.and_then(|rib| self.graph.edges[self.graph.edges[rib].twin].prev);
                match before.filter(|_| to != last) {
                    Some(before) => twin = before,
                    None => return new,
                }
                prev = Some(self.graph.make_rib(new, outline));
            }
        }
        let points = self.discretize(edge);
        let mut from = match prev {
            Some(prev) => self.graph.edges[prev].to,
            None => self.node(self.diagram.edges[edge].vertex0, ends[0]),
        };
        let mut new = NONE;
        for (i, &p) in points.iter().enumerate().skip(1) {
            let last = i + 1 == points.len();
            let to = if last {
                self.node(self.diagram.vertex1(edge), ends[1])
            } else {
                self.graph.add_node(p)
            };
            new = self.append(prev, from, to);
            from = to;
            if !last {
                prev = Some(self.graph.make_rib(new, outline));
            }
        }
        self.edge_of[edge] = new;
        new
    }

    /// `computePointCellRange()`: the edges around a corner of the outline that lie inside.
    fn point_range(&self, cell: usize, neighbours: &[[usize; 2]]) -> Option<([usize; 2], Point)> {
        let cell = &self.diagram.cells[cell];
        let first = cell.incident_edge?;
        let [v0, _] = self.diagram.ends(first)?;
        const LIMIT: f64 = i64::MAX as f64;
        if v0.x.abs() >= LIMIT || v0.y.abs() >= LIMIT {
            return None;
        }
        let corner = cell.point(self.lines);
        let source = [i64::from(corner.x), i64::from(corner.y)];
        let mut some = self.start(first);
        if some == source {
            some = self.end(first);
        }
        let [before, after] = match cell.source {
            Source::Start => [neighbours[cell.segment][0], cell.segment],
            _ => [cell.segment, neighbours[cell.segment][1]],
        };
        if !is_inside_corner(self.lines[before].a, corner, self.lines[after].b, some) {
            return None;
        }
        let mut range = None;
        let mut edge = first;
        loop {
            let next = self.diagram.edges[edge].next;
            if rounded(self.diagram.ends(edge)?[1]) == source {
                range = Some([next, edge]);
            }
            edge = next;
            if edge == first {
                return range.map(|range| (range, corner));
            }
        }
    }

    /// Copies the part of a cell that lies inside.
    fn add_cell(&mut self, cell: usize, neighbours: &[[usize; 2]]) {
        let c = &self.diagram.cells[cell];
        if c.incident_edge.is_none() {
            return;
        }
        let line = self.lines[c.segment];
        // The cell runs along the outline from the end of the line to its start.
        let range = if c.is_segment() {
            self.diagram.segment_range(cell, &line).map(|r| (r, Line::new(line.b, line.a)))
        } else {
            self.point_range(cell, neighbours).map(|(r, p)| (r, Line::new(p, p)))
        };
        let Some(([first, last], outline)) = range else { return };
        let mut inside = std::iter::successors(Some(first), |&edge| {
            (edge != last).then(|| self.diagram.edges[edge].next)
        });
        if !inside.all(|edge| self.diagram.ends(edge).is_some()) {
            return;
        }

        let mut prev = self.transfer(first, [outline.a, point(self.end(first))], None, &outline);
        let vertex = self.diagram.edges[first].vertex0.expect("the range is finite");
        let start = self.node_of[vertex];
        self.graph.nodes[start].distance = 0;
        prev = self.graph.make_rib(prev, &outline);
        let mut edge = self.diagram.edges[first].next;
        while edge != last {
            let ends = [self.start(edge), self.end(edge)].map(point);
            prev = self.transfer(edge, ends, Some(prev), &outline);
            prev = self.graph.make_rib(prev, &outline);
            edge = self.diagram.edges[edge].next;
        }
        let ends = [point(self.start(last)), outline.b];
        prev = self.transfer(last, ends, Some(prev), &outline);
        self.graph.to_mut(prev).distance = 0;
    }
}

/// `separatePointyQuadEndNodes()`: a node for each quad that starts at a corner.
fn separate_corners(graph: &mut Graph) {
    let mut visited = HashSet::new();
    for edge in graph.edge_order.clone() {
        if graph.edges[edge].prev.is_some() {
            continue;
        }
        let from = graph.edges[edge].from;
        if !visited.insert(from) {
            let mut node = graph.nodes[from].clone();
            node.edge = edge;
            graph.nodes.push(node);
            let new = graph.nodes.len() - 1;
            graph.node_order.push(new);
            let twin = graph.edges[edge].twin;
            graph.edges[edge].from = new;
            graph.edges[twin].to = new;
        }
    }
}

/// `constructFromPolygons()`. None if the diagram leaves an edge without its other half.
pub(super) fn build(polygons: &[Polygon], steps: &Steps) -> Option<Graph> {
    let mut lines = Vec::new();
    let mut neighbours = Vec::new();
    for polygon in polygons {
        let (first, n) = (lines.len(), polygon.points.len());
        lines.extend(polygon.lines());
        neighbours.extend((0..n).map(|i| [(i + n - 1) % n, (i + 1) % n].map(|j| first + j)));
    }
    let diagram = Diagram::repaired(&lines);
    let mut builder = Builder {
        diagram: &diagram,
        lines: &lines,
        steps,
        graph: Graph::default(),
        edge_of: vec![NONE; diagram.edges.len()],
        node_of: vec![NONE; diagram.vertices.len()],
    };
    for cell in 0..diagram.cells.len() {
        builder.add_cell(cell, &neighbours);
    }
    let mut graph = builder.graph;
    if graph.edges.iter().any(|edge| edge.twin == NONE) {
        return None;
    }
    graph.edge_order = (0..graph.edges.len()).rev().collect();
    graph.node_order = (0..graph.nodes.len()).rev().collect();
    separate_corners(&mut graph);
    graph.collapse_small_edges(5);
    for &edge in &graph.edge_order {
        if graph.edges[edge].prev.is_none() {
            graph.nodes[graph.edges[edge].from].edge = edge;
        }
    }
    Some(graph)
}
