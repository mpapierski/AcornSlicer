// SPDX-License-Identifier: AGPL-3.0-only
//! Fortune's sweep: Boost.Polygon 1.84, voronoi_builder.hpp and voronoi_diagram.hpp (Andrii
//! Sydorchuk, Boost Software License 1.0).
use super::circle::{Circle, circle};
use super::site::{Bisector, Site, ULPS, compare, point_before, site_before};
use super::tree::{END, Tree};
use super::{Cell, Diagram, Edge, OPEN, Source};
use clipper6::point::Vec2d;
use clipper6::sort::{pop_heap, push_heap, std_sort};
use clipper6::{Line, Point};
use std::cmp::Ordering;

/// Candidate for the end of an arc.
struct Event {
    circle: Circle,
    /// Bisector on the right of the arc.
    node: usize,
    active: bool,
}

/// Half-edge under construction.
#[derive(Clone, Copy)]
struct Half {
    cell: usize,
    vertex0: Option<usize>,
    next: Option<usize>,
    prev: Option<usize>,
    primary: bool,
}

#[derive(Default)]
struct Draft {
    cells: Vec<Cell>,
    edges: Vec<Half>,
    vertices: Vec<Vec2d>,
}

struct Builder {
    sites: Vec<Site>,
    next: usize,
    line: Tree<Bisector>,
    events: Vec<Event>,
    /// Heap of the events.
    queue: Vec<usize>,
    /// Heap of the segments' far ends, with the nodes that vanish there.
    ends: Vec<(Point, usize)>,
    out: Draft,
}

fn later(events: &[Event]) -> impl Fn(&usize, &usize) -> bool {
    let key = |i: usize| (events[i].circle.lower_x, events[i].circle.y);
    move |&a, &b| {
        let (a, b) = (key(a), key(b));
        if b.0 != a.0 { b.0 < a.0 } else { b.1 < a.1 }
    }
}

fn end_later(a: &(Point, usize), b: &(Point, usize)) -> bool {
    point_before(b.0, a.0)
}

pub fn build(lines: &[Line]) -> Diagram {
    let mut sites = Vec::with_capacity(3 * lines.len());
    for (i, &Line { a, b }) in lines.iter().enumerate() {
        sites.push(Site::new([a, a], i, Source::Start));
        sites.push(Site::new([b, b], i, Source::End));
        let ends = if point_before(a, b) { [a, b] } else { [b, a] };
        sites.push(Site::new(ends, i, Source::Segment));
    }
    std_sort(&mut sites, site_before);
    sites.dedup_by(|a, b| a.ends == b.ends);
    for (i, site) in sites.iter_mut().enumerate() {
        site.order = i;
    }
    let mut builder = Builder {
        sites,
        next: 0,
        line: Tree::new(),
        events: Vec::new(),
        queue: Vec::new(),
        ends: Vec::new(),
        out: Draft::default(),
    };
    builder.start();
    builder.sweep();
    builder.out.finish()
}

impl Builder {
    /// `init_beach_line()`.
    fn start(&mut self) {
        match self.sites[..] {
            [] => {}
            [site] => {
                self.out.add_cell(&site);
                self.next = 1;
            }
            [first, second, ..] => {
                let on_line = |s: &&Site| s.is_vertical() && s.start().x == first.start().x;
                self.next = self.sites.iter().take_while(on_line).count();
                if self.next == 1 {
                    self.insert_arc(first, first, second, END);
                    self.next = 2;
                    return;
                }
                for i in 1..self.next {
                    let (a, b) = (self.sites[i - 1], self.sites[i]);
                    let edge = self.out.split(&a, &b);
                    self.insert(END, Bisector::new(a, b, Some(edge)));
                }
            }
        }
    }

    /// The loop of `construct()`.
    fn sweep(&mut self) {
        loop {
            let site = self.sites.get(self.next);
            let event = self.queue.first().map(|&e| &self.events[e].circle);
            match (site, event) {
                (None, None) => return,
                (Some(site), Some(circle)) => {
                    let x = f64::from(site.start().x);
                    if compare(x, circle.lower_x, ULPS) == Ordering::Less {
                        self.site_event();
                    } else {
                        self.circle_event();
                    }
                }
                (Some(_), None) => self.site_event(),
                (None, Some(_)) => self.circle_event(),
            }
            while self.queue.first().is_some_and(|&e| !self.events[e].active) {
                self.pop_event();
            }
        }
    }

    fn pop_event(&mut self) {
        pop_heap(&mut self.queue, &later(&self.events));
        self.queue.pop();
    }

    fn insert(&mut self, hint: usize, node: Bisector) -> usize {
        self.line.insert(hint, node, Bisector::is_below)
    }

    /// `process_site_event()`.
    fn site_event(&mut self) {
        let site = self.sites[self.next];
        let mut last = self.next + 1;
        if site.is_segment() {
            let same = |s: &&Site| s.is_segment() && s.start() == site.start();
            last += self.sites[last..].iter().take_while(same).count();
        } else {
            while self.ends.first().is_some_and(|end| end.0 == site.start()) {
                let node = self.ends[0].1;
                pop_heap(&mut self.ends, &end_later);
                self.ends.pop();
                self.line.remove(node);
            }
        }
        let new = Bisector::new(site, site, None);
        let mut right = self.line.lower_bound(&new, Bisector::is_below);
        while self.next < last {
            let site = self.sites[self.next];
            let turned = if site.is_segment() { site.inverse() } else { site };
            if right == END {
                let left = self.line.prev(right);
                let Bisector { left: before, right: arc, .. } = *self.line.value(left);
                right = self.insert_arc(arc, arc, site, right);
                self.activate(&before, &arc, &site, right);
            } else if right == self.line.first() {
                let Bisector { left: arc, right: after, .. } = *self.line.value(right);
                let left = self.insert_arc(arc, arc, site, right);
                self.activate(&turned, &arc, &after, right);
                right = left;
            } else {
                let Bisector { left: arc2, right: after, .. } = *self.line.value(right);
                self.deactivate(right);
                let left = self.line.prev(right);
                let Bisector { left: before, right: arc1, .. } = *self.line.value(left);
                let new = self.insert_arc(arc1, arc2, site, right);
                self.activate(&before, &arc1, &site, new);
                self.activate(&turned, &arc2, &after, right);
                right = new;
            }
            self.next += 1;
        }
    }

    /// `process_circle_event()`: the arc between two bisectors vanishes.
    fn circle_event(&mut self) {
        let Event { circle, node: last, .. } = self.events[self.queue[0]];
        let Bisector { right: mut site3, edge: edge2, .. } = *self.line.value(last);
        let first = self.line.prev(last);
        let Bisector { left: site1, edge: edge1, .. } = *self.line.value(first);
        if !site1.is_segment() && site3.is_segment() && site3.end() == site1.start() {
            site3 = site3.inverse();
        }
        let halves = [edge1, edge2].map(|e| e.expect("a temporary bisector has no circle"));
        let edge = self.out.join(&site1, &site3, circle, halves);
        let node = self.line.value_mut(first);
        node.right = site3;
        node.edge = Some(edge);
        self.line.remove(last);
        self.pop_event();
        if first != self.line.first() {
            self.deactivate(first);
            let before = self.line.value(self.line.prev(first)).left;
            self.activate(&before, &site1, &site3, first);
        }
        let next = self.line.next(first);
        if next != END {
            self.deactivate(next);
            let after = self.line.value(next).right;
            self.activate(&site1, &site3, &after, next);
        }
    }

    /// `insert_new_arc()`.
    fn insert_arc(&mut self, arc1: Site, arc2: Site, site: Site, position: usize) -> usize {
        let turned = if site.is_segment() { site.inverse() } else { site };
        let edge = self.out.split(&arc2, &site);
        let right = Bisector::new(turned, arc2, Some(edge ^ 1));
        let mut position = self.insert(position, right);
        if site.is_segment() {
            position = self.insert(position, Bisector::new(site, turned, None));
            self.ends.push((site.end(), position));
            push_heap(&mut self.ends, &end_later);
        }
        self.insert(position, Bisector::new(arc1, site, Some(edge)))
    }

    /// `activate_circle_event()`: `node` is the bisector of the last two sites.
    fn activate(&mut self, site1: &Site, site2: &Site, site3: &Site, node: usize) {
        if let Some(circle) = circle(site1, site2, site3) {
            let event = self.events.len();
            self.events.push(Event { circle, node, active: true });
            self.queue.push(event);
            push_heap(&mut self.queue, &later(&self.events));
            self.line.value_mut(node).circle = Some(event);
        }
    }

    fn deactivate(&mut self, node: usize) {
        if let Some(event) = self.line.value_mut(node).circle.take() {
            self.events[event].active = false;
        }
    }
}

/// `is_primary_edge()`.
fn is_primary(site1: &Site, site2: &Site) -> bool {
    match (site1.is_segment(), site2.is_segment()) {
        (true, false) => !site1.ends.contains(&site2.start()),
        (false, true) => !site2.ends.contains(&site1.start()),
        _ => true,
    }
}

impl Draft {
    fn add_cell(&mut self, site: &Site) {
        let Site { segment, source, .. } = *site;
        self.cells.push(Cell { segment, source, incident_edge: None });
    }

    /// A pair of half-edges; returns the first.
    fn add_edges(&mut self, site1: &Site, site2: &Site) -> usize {
        let primary = is_primary(site1, site2);
        for site in [site1, site2] {
            let cell = site.order;
            self.edges.push(Half { cell, vertex0: None, next: None, prev: None, primary });
        }
        self.edges.len() - 2
    }

    /// `_insert_new_edge()` for a site event.
    fn split(&mut self, site1: &Site, site2: &Site) -> usize {
        if self.cells.is_empty() {
            self.add_cell(site1);
        }
        self.add_cell(site2);
        self.add_edges(site1, site2)
    }

    /// `_insert_new_edge()` for a circle event, where two edges meet.
    fn join(&mut self, site1: &Site, site3: &Site, at: Circle, [e12, e23]: [usize; 2]) -> usize {
        let vertex = Some(self.vertices.len());
        self.vertices.push(Vec2d::new(at.x, at.y));
        let new = self.add_edges(site1, site3);
        for edge in [e12, e23, new ^ 1] {
            self.edges[edge].vertex0 = vertex;
        }
        self.link(new, e12);
        self.link(e12 ^ 1, e23);
        self.link(e23 ^ 1, new ^ 1);
        new
    }

    fn link(&mut self, edge: usize, next: usize) {
        self.edges[edge].next = Some(next);
        self.edges[next].prev = Some(edge);
    }

    /// Next edge around the start of this one.
    fn rot_next(&self, edge: usize) -> usize {
        self.edges[edge].prev.expect("a vertex has a full round of edges") ^ 1
    }

    fn rot_prev(&self, edge: usize) -> usize {
        self.edges[edge ^ 1].next.expect("a vertex has a full round of edges")
    }

    /// `remove_edge()`: its second vertex becomes the first.
    fn remove(&mut self, edge: usize) {
        let twin = edge ^ 1;
        let vertex = self.edges[edge].vertex0;
        let mut around = self.rot_next(twin);
        while around != twin {
            self.edges[around].vertex0 = vertex;
            around = self.rot_next(around);
        }
        let (prev1, next1) = (self.rot_prev(edge), self.rot_next(edge));
        let (prev2, next2) = (self.rot_prev(twin), self.rot_next(twin));
        self.link(next1 ^ 1, prev2);
        self.link(next2 ^ 1, prev1);
    }

    /// `_build()`.
    fn finish(mut self) -> Diagram {
        let same = |a: Vec2d, b: Vec2d| {
            [(a.x, b.x), (a.y, b.y)]
                .into_iter()
                .all(|(a, b)| compare(a, b, super::ULPS) == Ordering::Equal)
        };
        let mut kept = 0;
        for edge in (0..self.edges.len()).step_by(2) {
            let ends = (self.edges[edge].vertex0, self.edges[edge + 1].vertex0);
            if let (Some(a), Some(b)) = ends
                && same(self.vertices[a], self.vertices[b])
            {
                self.remove(edge);
                continue;
            }
            if kept != edge {
                for side in 0..2 {
                    let half = self.edges[edge + side];
                    self.edges[kept + side] = half;
                    if let Some(prev) = half.prev {
                        self.edges[prev].next = Some(kept + side);
                    }
                    if let Some(next) = half.next {
                        self.edges[next].prev = Some(kept + side);
                    }
                }
            }
            kept += 2;
        }
        self.edges.truncate(kept);
        let mut incident = vec![None; self.vertices.len()];
        for (i, edge) in self.edges.iter().enumerate() {
            self.cells[edge.cell].incident_edge = Some(i);
            if let Some(v) = edge.vertex0 {
                incident[v] = Some(i);
            }
        }
        let mut count = 0;
        let new: Vec<_> = incident
            .iter()
            .map(|edge| edge.map(|_| (count, count += 1).0))
            .collect();
        let mut used = new.iter();
        self.vertices.retain(|_| used.next().unwrap().is_some());
        for edge in &mut self.edges {
            edge.vertex0 = edge.vertex0.and_then(|v| new[v]);
        }
        self.close();
        let edge = |e: &Half| Edge {
            cell: e.cell,
            vertex0: e.vertex0,
            next: e.next.unwrap_or(OPEN),
            prev: e.prev.unwrap_or(OPEN),
            primary: e.primary,
        };
        let edges = self.edges.iter().map(edge).collect();
        Diagram { cells: self.cells, edges, vertices: self.vertices }
    }

    /// Links the infinite edges of each cell.
    fn close(&mut self) {
        if self.vertices.is_empty() {
            // Parallel lines.
            let Some(last) = self.edges.len().checked_sub(1) else { return };
            self.link(0, 0);
            for edge in (1..last).step_by(2) {
                self.link(edge, edge + 1);
                self.link(edge + 1, edge);
            }
            self.link(last, last);
            return;
        }
        for cell in 0..self.cells.len() {
            let Some(incident) = self.cells[cell].incident_edge else { continue };
            let mut left = incident;
            while let Some(prev) = self.edges[left].prev {
                left = prev;
                if left == incident {
                    break;
                }
            }
            if self.edges[left].prev.is_some() {
                continue;
            }
            let mut right = incident;
            while let Some(next) = self.edges[right].next {
                right = next;
            }
            self.link(right, left);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_lines_can_leave_a_cell_open() {
        let points = [(0, 0), (0, 35), (38, 2), (0, 43)].map(|(x, y)| Point { x, y });
        let lines: Vec<_> = (0..4).map(|i| Line::new(points[i], points[(i + 1) % 4])).collect();
        let is_open = |d: &Diagram| d.edges.iter().any(|e| [e.next, e.prev].contains(&OPEN));
        assert!(is_open(&Diagram::of_segments(&lines)));
        // The defect is found, and the last attempt stays as it is.
        assert!(!Diagram::repaired(&lines).edges.is_empty());
    }
}
