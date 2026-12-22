// SPDX-License-Identifier: AGPL-3.0-only
//! Centre lines of narrow areas: Bambu Studio v02.09.02.62, src/libslic3r/Geometry/
//! MedialAxis.cpp and `ExPolygon::medial_axis()` (Prusa Research, Bambu Lab and contributors).
use crate::thick::ThickPolyline;
use crate::voronoi::{self, Cell, Diagram, Side};
use clipper6::{ExPolygon, Line, Lines, Point, Polygon, SCALED_EPSILON};
use std::f64::consts::PI;

/// `Line::orientation()`.
fn orientation(line: &Line) -> f64 {
    let v = (line.b - line.a).cast();
    let angle = v.y.atan2(v.x);
    if angle < 0. { 2. * PI + angle } else { angle }
}

struct Skeleton<'a> {
    lines: &'a [Line],
    diagram: Diagram,
    min_width: f64,
    max_width: f64,
}

impl Skeleton<'_> {
    /// `validate_edge()`: widths at the start and the end of an edge that belongs to a
    /// narrow area.
    fn widths(&self, edge: usize) -> Option<[f64; 2]> {
        let [a, b] = self.diagram.ends(edge)?.map(|v| Point::lrint(v.x, v.y));
        let cell = |edge: usize| &self.diagram.cells[self.diagram.edges[edge].cell];
        let (left, right) = (cell(edge), cell(edge ^ 1));
        let distance = |cell: &Cell, point: Point| {
            if cell.is_segment() {
                self.lines[cell.segment].distance_to(point)
            } else {
                (cell.point(self.lines) - point).cast().norm()
            }
        };
        let widths = [distance(right, a) * 2., distance(left, b) * 2.];
        let [w0, w1] = widths;
        let vanishes = w0 < SCALED_EPSILON || w1 < SCALED_EPSILON;
        if left.is_segment() && right.is_segment() {
            let turn = [right, left].map(|cell| orientation(&self.lines[cell.segment]));
            let mut angle = (turn[0] - turn[1]).abs();
            if angle > PI {
                angle = 2. * PI - angle;
            }
            // Only segments that face each other enclose a narrow area.
            if PI - angle > PI / 8. && (vanishes || Line::new(a, b).length() >= self.min_width) {
                return None;
            }
        } else if vanishes {
            return None;
        }
        let narrow = (w0 >= self.min_width || w1 >= self.min_width)
            && (w0 <= self.max_width || w1 <= self.max_width);
        narrow.then_some(widths)
    }

    /// `process_edge_neighbors()`: goes on while exactly one unused edge follows. Returns
    /// whether the skeleton ends there.
    fn grow(&self, active: &mut [Option<[f64; 2]>], mut edge: usize, out: &mut ThickPolyline) -> bool {
        loop {
            let twin = edge ^ 1;
            let mut neighbor = self.diagram.rot_next(twin);
            let mut found = None;
            let mut count = 0;
            while neighbor != twin {
                if active[neighbor / 2].is_some() {
                    count += 1;
                    found = found.or(Some(neighbor));
                }
                neighbor = self.diagram.rot_next(neighbor);
            }
            let Some(next) = found.filter(|_| count == 1) else {
                return count == 0;
            };
            let mut widths = active[next / 2].take().expect("the edge is unused");
            if next & 1 != 0 {
                widths.reverse();
            }
            let end = self.diagram.ends(next).expect("the edge is finite")[1];
            out.line.points.push(Point::lrint(end.x, end.y));
            out.width.extend(widths);
            edge = next;
        }
    }

    fn polylines(&self) -> Vec<ThickPolyline> {
        let sides = voronoi::sides(&self.diagram, self.lines);
        let inside = |v: Option<usize>| v.is_some_and(|v| sides[v] == Side::Inside);
        let edges = (0..self.diagram.edges.len()).step_by(2);
        let mut active: Vec<_> = edges
            .map(|edge| {
                let e = &self.diagram.edges[edge];
                let within = inside(e.vertex0) || inside(self.diagram.vertex1(edge));
                (e.primary && within).then(|| self.widths(edge)).flatten()
            })
            .collect();
        let mut out = Vec::new();
        // Studio reuses one polyline for the way back and never resets its flag: after the
        // first free start, every start counts as one.
        let mut free_start = false;
        for i in 0..active.len() {
            let Some(width) = active[i].take() else { continue };
            let ends = self.diagram.ends(2 * i).expect("the edge is finite");
            let mut polyline = ThickPolyline {
                line: ends.map(|v| Point::lrint(v.x, v.y)).to_vec().into(),
                width: width.to_vec(),
                endpoints: [false; 2],
            };
            polyline.endpoints[1] = self.grow(&mut active, 2 * i, &mut polyline);
            let mut back = ThickPolyline::default();
            free_start |= self.grow(&mut active, 2 * i + 1, &mut back);
            polyline.endpoints[0] = free_start;
            let points = &mut polyline.line.points;
            points.splice(0..0, back.line.points.into_iter().rev());
            polyline.width.splice(0..0, back.width.into_iter().rev());
            if polyline.first_point() == polyline.last_point() {
                polyline.endpoints = [false; 2];
            }
            out.push(polyline);
        }
        out
    }
}

/// `Polygon::intersection()`: the first edge that crosses the line, from the closing one on.
fn crossing(polygon: &Polygon, line: &Line) -> Option<Point> {
    let points = &polygon.points;
    if points.len() < 2 {
        return None;
    }
    let closing = Line::new(points[0], points[points.len() - 1]);
    let edges = points.windows(2).map(|w| Line::new(w[0], w[1]));
    std::iter::once(closing).chain(edges).find_map(|edge| edge.intersection(line))
}

/// `Polygon::on_boundary()`.
fn on_boundary(area: &ExPolygon, point: Point) -> bool {
    let distance = |p: &Polygon| (p.point_projection(point) - point).cast().squared_norm();
    area.contours().any(|p| distance(p) < SCALED_EPSILON * SCALED_EPSILON)
}

/// Where an end of the skeleton goes on straight to the outline. `intersection()` rounds
/// differently for a line and its reverse, so it runs like the polyline does.
fn extended(area: &ExPolygon, [inner, end]: [Point; 2], front: bool, single: bool, by: f64) -> Point {
    if on_boundary(area, end) {
        return end;
    }
    let (tip, mut from) = (end.cast(), inner.cast());
    if single {
        from = (tip + from) * 0.5;
    }
    let to = (tip + (tip - from).normalized() * by).trunc();
    let from = from.trunc();
    let line = if front { Line::new(to, from) } else { Line::new(from, to) };
    crossing(&area.contour, &line).unwrap_or(end)
}

/// `ExPolygon::medial_axis()`.
pub fn medial_axis(area: &ExPolygon, min_width: f64, max_width: f64, out: &mut Vec<ThickPolyline>) {
    let lines: Lines = area.contours().flat_map(Polygon::lines).collect();
    let diagram = Diagram::repaired(&lines);
    let mut pp = Skeleton { lines: &lines, diagram, min_width, max_width }.polylines();
    let widest = |w: f32, p: &ThickPolyline| {
        w.max(p.width.iter().copied().fold(f64::MIN, f64::max) as f32)
    };
    let max_w = f64::from(pp.iter().fold(0., widest));
    let mut removed = false;
    pp.retain_mut(|polyline| {
        let points = &polyline.line.points;
        let n = points.len();
        let (front, back) = ([points[1], points[0]], [points[n - 2], points[n - 1]]);
        let [first, last] = polyline.endpoints;
        let new_front = if first { extended(area, front, true, n == 2, max_width) } else { front[1] };
        let new_back = if last { extended(area, back, false, n == 2, max_width) } else { back[1] };
        polyline.line.points[0] = new_front;
        polyline.line.points[n - 1] = new_back;
        let short = (first || last) && polyline.line.length() < max_w * 2.;
        removed |= short;
        !short
    });
    if removed {
        connect(&mut pp);
    }
    out.append(&mut pp);
}

/// Joins polylines that meet, so that loops can be found.
fn connect(pp: &mut Vec<ThickPolyline>) {
    let mut i = 0;
    while i < pp.len() {
        let ends_here = pp[i].endpoints == [true; 2];
        let mut j = if ends_here { pp.len() } else { i + 1 };
        while j < pp.len() {
            let (first, last) = (pp[i].first_point(), pp[i].last_point());
            let (other_first, other_last) = (pp[j].first_point(), pp[j].last_point());
            if last == other_last {
                pp[j].reverse();
            } else if first == other_last {
                pp[i].reverse();
                pp[j].reverse();
            } else if first == other_first {
                pp[i].reverse();
            } else if last != other_first {
                j += 1;
                continue;
            }
            let other = pp.remove(j);
            pp[i].line.points.extend_from_slice(&other.line.points[1..]);
            pp[i].width.extend(other.width);
            pp[i].endpoints[1] = other.endpoints[1];
            j = i + 1;
        }
        i += 1;
    }
}
