// SPDX-License-Identifier: AGPL-3.0-only
//! The sweep line of Clipper 2.1.5.2, clipper.engine.cpp (Angus Johnson, Boost Software
//! License 1.0), without the even-odd rule, exclusive or and nested output.
use super::{P, closest, cross, dot, intersection, is_collinear, line_distance_squared};
use clipper6::sort::std_sort;
use std::collections::BinaryHeap;

/// `ClipType`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Intersection,
    Union,
    Difference,
}

/// `FillRule`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    NonZero,
    Positive,
    Negative,
}

impl Fill {
    /// A winding number that is positive inside.
    fn count(self, winds: i32) -> i32 {
        match self {
            Fill::NonZero => winds.abs(),
            Fill::Positive => winds,
            Fill::Negative => -winds,
        }
    }
}

/// `VertexFlags`.
mod flag {
    pub const OPEN_START: u8 = 1;
    pub const OPEN_END: u8 = 2;
    pub const LOCAL_MAX: u8 = 4;
    pub const LOCAL_MIN: u8 = 8;
}

#[derive(Clone, Copy, Default)]
struct Vertex {
    pt: P,
    next: usize,
    prev: usize,
    flags: u8,
}

/// `LocalMinima`.
#[derive(Clone, Copy)]
struct LocalMinimum {
    vertex: usize,
    is_clip: bool,
    is_open: bool,
}

/// `JoinWith`: a neighbour that this edge shares its line with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Joined {
    No,
    Left,
    Right,
}

/// `Active`: an edge at the sweep line. Links are indices in `Clipper::edges`.
#[derive(Clone, Copy)]
struct Edge {
    bot: P,
    top: P,
    curr_x: i64,
    dx: f64,
    wind_dx: i32,
    wind_cnt: i32,
    /// Winds of the other kind of polygons.
    wind_cnt2: i32,
    outrec: Option<usize>,
    prev: Option<usize>,
    next: Option<usize>,
    prev_in_sel: Option<usize>,
    next_in_sel: Option<usize>,
    jump: Option<usize>,
    vertex_top: usize,
    minimum: usize,
    is_left_bound: bool,
    joined: Joined,
}

impl Edge {
    fn is_horizontal(&self) -> bool {
        self.top.y == self.bot.y
    }

    /// `SetDx()`.
    fn set_dx(&mut self) {
        let dy = (self.top.y - self.bot.y) as f64;
        self.dx = if dy != 0. {
            (self.top.x - self.bot.x) as f64 / dy
        } else if self.top.x > self.bot.x {
            -f64::MAX
        } else {
            f64::MAX
        };
    }

    /// `TopX()`.
    fn x_at(&self, y: i64) -> i64 {
        if y == self.top.y || self.top.x == self.bot.x {
            self.top.x
        } else if y == self.bot.y {
            self.bot.x
        } else {
            self.bot.x + (self.dx * (y - self.bot.y) as f64).round_ties_even() as i64
        }
    }
}

/// `OutPt`: a point in a ring of `Clipper::points`.
#[derive(Clone, Copy)]
struct OutPoint {
    pt: P,
    next: usize,
    prev: usize,
    output: usize,
    starts_horizontal: bool,
}

/// `OutRec`. `points` is the point of the front edge and the next one that of the back edge.
#[derive(Default)]
struct Output {
    front: Option<usize>,
    back: Option<usize>,
    points: Option<usize>,
    owner: Option<usize>,
    is_open: bool,
}

/// `HorzSegment`.
#[derive(Clone, Copy)]
struct Horizontal {
    left: usize,
    right: Option<usize>,
    left_to_right: bool,
}

#[derive(Clone, Copy)]
struct Node {
    pt: P,
    edges: [usize; 2],
}

const HOT: &str = "a hot edge has points";

pub struct Clipper {
    operation: Operation,
    fill: Fill,
    pub preserve_collinear: bool,
    pub reverse_solution: bool,
    /// The values of z of each two lines that cross. If set, the point where they do gets
    /// the negative length of this list as z: `Clipper2ZIntersectionVisitor`.
    pub crossings: Option<Vec<[i64; 2]>>,
    vertices: Vec<Vertex>,
    minima: Vec<LocalMinimum>,
    next_minimum: usize,
    edges: Vec<Edge>,
    /// `actives_`: the leftmost edge.
    first: Option<usize>,
    /// `sel_`.
    selected: Option<usize>,
    scanlines: BinaryHeap<i64>,
    bot_y: i64,
    nodes: Vec<Node>,
    outputs: Vec<Output>,
    points: Vec<OutPoint>,
    horizontals: Vec<Horizontal>,
    joins: Vec<[usize; 2]>,
    succeeded: bool,
}

/// Closed and open paths.
pub struct Solution {
    pub closed: Vec<Vec<P>>,
    pub open: Vec<Vec<P>>,
    pub crossings: Vec<[i64; 2]>,
}

impl Clipper {
    pub fn new(operation: Operation, fill: Fill) -> Self {
        Self {
            operation,
            fill,
            preserve_collinear: true,
            reverse_solution: false,
            crossings: None,
            vertices: Vec::new(),
            minima: Vec::new(),
            next_minimum: 0,
            edges: Vec::new(),
            first: None,
            selected: None,
            scanlines: BinaryHeap::new(),
            bot_y: 0,
            nodes: Vec::new(),
            outputs: Vec::new(),
            points: Vec::new(),
            horizontals: Vec::new(),
            joins: Vec::new(),
            succeeded: true,
        }
    }

    pub fn add_subject(&mut self, path: impl IntoIterator<Item = P>) {
        self.add_path(path, false, false);
    }

    pub fn add_open_subject(&mut self, path: impl IntoIterator<Item = P>) {
        self.add_path(path, false, true);
    }

    pub fn add_clip(&mut self, path: impl IntoIterator<Item = P>) {
        self.add_path(path, true, false);
    }

    /// `AddPaths_()` for one path.
    fn add_path(&mut self, path: impl IntoIterator<Item = P>, is_clip: bool, is_open: bool) {
        let v0 = self.vertices.len();
        for pt in path {
            let at = self.vertices.len();
            if at == v0 || self.vertices[at - 1].pt != pt {
                let prev = at.wrapping_sub(1);
                self.vertices.push(Vertex { pt, next: at + 1, prev, flags: 0 });
            }
        }
        let count = self.vertices.len() - v0;
        if count < 2 {
            self.vertices.truncate(v0);
            return;
        }
        let mut last = v0 + count - 1;
        if !is_open && self.vertices[last].pt == self.vertices[v0].pt {
            last -= 1;
        }
        self.vertices[last].next = v0;
        self.vertices[v0].prev = last;
        if count == 2 && !is_open {
            return;
        }
        let y = |s: &Self, v: usize| s.vertices[v].pt.y;
        let minimum = |s: &mut Self, vertex: usize| {
            let flags = &mut s.vertices[vertex].flags;
            if *flags & flag::LOCAL_MIN == 0 {
                *flags |= flag::LOCAL_MIN;
                s.minima.push(LocalMinimum { vertex, is_clip, is_open });
            }
        };
        let mut going_up;
        if is_open {
            let mut v = self.vertices[v0].next;
            while v != v0 && y(self, v) == y(self, v0) {
                v = self.vertices[v].next;
            }
            going_up = y(self, v) <= y(self, v0);
            if going_up {
                self.vertices[v0].flags = flag::OPEN_START;
                minimum(self, v0);
            } else {
                self.vertices[v0].flags = flag::OPEN_START | flag::LOCAL_MAX;
            }
        } else {
            let mut v = self.vertices[v0].prev;
            while v != v0 && y(self, v) == y(self, v0) {
                v = self.vertices[v].prev;
            }
            if v == v0 {
                return;
            }
            going_up = y(self, v) > y(self, v0);
        }
        let going_up0 = going_up;
        let (mut prev, mut v) = (v0, self.vertices[v0].next);
        while v != v0 {
            if y(self, v) > y(self, prev) && going_up {
                self.vertices[prev].flags |= flag::LOCAL_MAX;
                going_up = false;
            } else if y(self, v) < y(self, prev) && !going_up {
                going_up = true;
                minimum(self, prev);
            }
            prev = v;
            v = self.vertices[v].next;
        }
        if is_open {
            self.vertices[prev].flags |= flag::OPEN_END;
            if going_up {
                self.vertices[prev].flags |= flag::LOCAL_MAX;
            } else {
                minimum(self, prev);
            }
        } else if going_up != going_up0 {
            if going_up0 {
                minimum(self, prev);
            } else {
                self.vertices[prev].flags |= flag::LOCAL_MAX;
            }
        }
    }

    fn is_open(&self, e: usize) -> bool {
        self.minima[self.edges[e].minimum].is_open
    }

    /// `GetPolyType()`.
    fn is_clip(&self, e: usize) -> bool {
        self.minima[self.edges[e].minimum].is_clip
    }

    fn is_open_end(&self, vertex: usize) -> bool {
        self.vertices[vertex].flags & (flag::OPEN_START | flag::OPEN_END) != 0
    }

    fn ends_open(&self, e: usize) -> bool {
        self.is_open_end(self.edges[e].vertex_top)
    }

    fn is_maxima(&self, e: usize) -> bool {
        self.vertices[self.edges[e].vertex_top].flags & flag::LOCAL_MAX != 0
    }

    fn is_front(&self, e: usize) -> bool {
        self.edges[e].outrec.is_some_and(|o| self.outputs[o].front == Some(e))
    }

    fn is_hot(&self, e: usize) -> bool {
        self.edges[e].outrec.is_some()
    }

    fn next_vertex(&self, e: usize) -> usize {
        let vertex = &self.vertices[self.edges[e].vertex_top];
        if self.edges[e].wind_dx > 0 { vertex.next } else { vertex.prev }
    }

    fn next_point(&self, e: usize) -> P {
        self.vertices[self.next_vertex(e)].pt
    }

    fn prev_prev_point(&self, e: usize) -> P {
        let (v, up) = (&self.vertices, self.edges[e].wind_dx > 0);
        let back = |i: usize| if up { v[i].prev } else { v[i].next };
        v[back(back(self.edges[e].vertex_top))].pt
    }

    /// `GetCurrYMaximaVertex()` and its variant for open paths.
    fn maxima_vertex(&self, e: usize) -> Option<usize> {
        let (open, up) = (self.is_open(e), self.edges[e].wind_dx > 0);
        let mut at = self.edges[e].vertex_top;
        loop {
            let vertex = &self.vertices[at];
            let next = if up { vertex.next } else { vertex.prev };
            let ends = open && vertex.flags & (flag::OPEN_END | flag::LOCAL_MAX) != 0;
            if ends || self.vertices[next].pt.y != vertex.pt.y {
                return (vertex.flags & flag::LOCAL_MAX != 0).then_some(at);
            }
            at = next;
        }
    }

    fn pop_scanline(&mut self) -> Option<i64> {
        let y = self.scanlines.pop()?;
        while self.scanlines.peek() == Some(&y) {
            self.scanlines.pop();
        }
        Some(y)
    }

    /// `IsValidAelOrder()`.
    fn is_valid_order(&self, resident: usize, newcomer: usize) -> bool {
        let (r, n) = (&self.edges[resident], &self.edges[newcomer]);
        if n.curr_x != r.curr_x {
            return n.curr_x > r.curr_x;
        }
        let d = cross(r.top, n.bot, n.top);
        if d != 0. {
            return d < 0.;
        }
        if !self.is_maxima(resident) && r.top.y > n.top.y {
            return cross(n.bot, r.top, self.next_point(resident)) <= 0.;
        }
        if !self.is_maxima(newcomer) && n.top.y > r.top.y {
            return cross(n.bot, n.top, self.next_point(newcomer)) >= 0.;
        }
        let minimum = self.vertices[self.minima[r.minimum].vertex].pt;
        if r.bot.y != n.bot.y || minimum.y != n.bot.y || r.is_left_bound != n.is_left_bound {
            return n.is_left_bound;
        }
        let from = self.prev_prev_point(resident);
        is_collinear(from, r.bot, r.top)
            || (cross(from, n.bot, self.prev_prev_point(newcomer)) > 0.) == n.is_left_bound
    }

    /// Puts `e` right of `at`, or first.
    fn insert(&mut self, e: usize, at: Option<usize>) {
        let next = match at {
            Some(at) => self.edges[at].next.replace(e),
            None => self.first.replace(e),
        };
        self.edges[e].prev = at;
        self.edges[e].next = next;
        if let Some(next) = next {
            self.edges[next].prev = Some(e);
        }
    }

    fn insert_left_edge(&mut self, e: usize) {
        let mut at = None;
        let mut next = self.first;
        while let Some(resident) = next
            && self.is_valid_order(resident, e)
        {
            at = next;
            next = self.edges[resident].next;
        }
        if at.is_some_and(|at| self.edges[at].joined == Joined::Right) {
            at = next;
        }
        self.insert(e, at);
    }

    /// `SetWindCountForClosedPathEdge()`.
    fn set_wind_count(&mut self, e: usize) {
        let is_clip = self.is_clip(e);
        let mut left = self.edges[e].prev;
        while let Some(at) = left
            && (self.is_clip(at) != is_clip || self.is_open(at))
        {
            left = self.edges[at].prev;
        }
        let wind_dx = self.edges[e].wind_dx;
        let mut at = self.first;
        if let Some(left) = left.map(|left| &self.edges[left]) {
            let outside = left.wind_cnt * left.wind_dx < 0;
            let wind_cnt = if outside && left.wind_cnt.abs() <= 1 {
                wind_dx
            } else if left.wind_dx * wind_dx < 0 {
                left.wind_cnt
            } else {
                left.wind_cnt + wind_dx
            };
            at = left.next;
            let wind_cnt2 = left.wind_cnt2;
            self.edges[e].wind_cnt = wind_cnt;
            self.edges[e].wind_cnt2 = wind_cnt2;
        } else {
            self.edges[e].wind_cnt = wind_dx;
        }
        while let Some(other) = at
            && other != e
        {
            if self.is_clip(other) != is_clip && !self.is_open(other) {
                self.edges[e].wind_cnt2 += self.edges[other].wind_dx;
            }
            at = self.edges[other].next;
        }
    }

    /// `SetWindCountForOpenPathEdge()`.
    fn set_open_wind_count(&mut self, e: usize) {
        let mut at = self.first;
        while let Some(left) = at
            && left != e
        {
            let wind_dx = self.edges[left].wind_dx;
            if self.is_clip(left) {
                self.edges[e].wind_cnt2 += wind_dx;
            } else if !self.is_open(left) {
                self.edges[e].wind_cnt += wind_dx;
            }
            at = self.edges[left].next;
        }
    }

    /// `IsContributingClosed()` and `IsContributingOpen()`.
    fn is_contributing(&self, e: usize) -> bool {
        let count = |winds| self.fill.count(winds);
        let Edge { wind_cnt, wind_cnt2, .. } = self.edges[e];
        let in_other = count(wind_cnt2) > 0;
        if self.is_open(e) {
            return match self.operation {
                Operation::Intersection => in_other,
                Operation::Union => count(wind_cnt) <= 0 && !in_other,
                Operation::Difference => !in_other,
            };
        }
        count(wind_cnt) == 1
            && match self.operation {
                Operation::Intersection => in_other,
                Operation::Union => !in_other,
                Operation::Difference => in_other == self.is_clip(e),
            }
    }

    /// One bound of a local minimum.
    fn new_edge(&mut self, minimum: usize, wind_dx: i32) -> usize {
        let vertex = &self.vertices[self.minima[minimum].vertex];
        let vertex_top = if wind_dx > 0 { vertex.next } else { vertex.prev };
        let mut edge = Edge {
            bot: vertex.pt,
            top: self.vertices[vertex_top].pt,
            curr_x: vertex.pt.x,
            dx: 0.,
            wind_dx,
            wind_cnt: 0,
            wind_cnt2: 0,
            outrec: None,
            prev: None,
            next: None,
            prev_in_sel: None,
            next_in_sel: None,
            jump: None,
            vertex_top,
            minimum,
            is_left_bound: false,
            joined: Joined::No,
        };
        edge.set_dx();
        self.edges.push(edge);
        self.edges.len() - 1
    }

    /// `InsertLocalMinimaIntoAEL()`.
    fn insert_minima(&mut self, bot_y: i64) {
        while let Some(&LocalMinimum { vertex, is_open, .. }) = self.minima.get(self.next_minimum) {
            let Vertex { pt, flags, .. } = self.vertices[vertex];
            if pt.y != bot_y {
                return;
            }
            let minimum = self.next_minimum;
            self.next_minimum += 1;
            let left = (flags & flag::OPEN_START == 0).then(|| self.new_edge(minimum, -1));
            let right = (flags & flag::OPEN_END == 0).then(|| self.new_edge(minimum, 1));
            let (left, right) = match (left, right) {
                (Some(l), Some(r)) => {
                    let (a, b) = (&self.edges[l], &self.edges[r]);
                    let swap = if a.is_horizontal() {
                        a.dx == -f64::MAX
                    } else if b.is_horizontal() {
                        b.dx == f64::MAX
                    } else {
                        a.dx < b.dx
                    };
                    if swap { (r, Some(l)) } else { (l, Some(r)) }
                }
                (Some(only), None) | (None, Some(only)) => (only, None),
                (None, None) => continue,
            };
            self.edges[left].is_left_bound = true;
            self.insert_left_edge(left);
            if is_open {
                self.set_open_wind_count(left);
            } else {
                self.set_wind_count(left);
            }
            let contributing = self.is_contributing(left);
            if let Some(right) = right {
                self.edges[right].wind_cnt = self.edges[left].wind_cnt;
                self.edges[right].wind_cnt2 = self.edges[left].wind_cnt2;
                self.insert(right, Some(left));
                if contributing {
                    self.add_local_min(left, right, pt, true);
                    if !self.edges[left].is_horizontal() {
                        self.check_join_left(left, pt, false);
                    }
                }
                while let Some(next) = self.edges[right].next
                    && self.is_valid_order(next, right)
                {
                    self.intersect(right, next, pt);
                    self.swap_positions(right, next);
                }
                if self.edges[right].is_horizontal() {
                    self.push_horizontal(right);
                } else {
                    self.check_join_right(right, pt, false);
                    self.scanlines.push(self.edges[right].top.y);
                }
            } else if contributing {
                self.start_open_path(left, pt);
            }
            if self.edges[left].is_horizontal() {
                self.push_horizontal(left);
            } else {
                self.scanlines.push(self.edges[left].top.y);
            }
        }
    }

    fn push_horizontal(&mut self, e: usize) {
        self.edges[e].next_in_sel = self.selected.replace(e);
    }

    fn set_sides(&mut self, outrec: usize, front: usize, back: usize) {
        self.outputs[outrec].front = Some(front);
        self.outputs[outrec].back = Some(back);
    }

    /// A ring of one point.
    fn new_point(&mut self, pt: P, output: usize) -> usize {
        let at = self.points.len();
        self.points.push(OutPoint { pt, next: at, prev: at, output, starts_horizontal: false });
        at
    }

    fn link(&mut self, a: usize, b: usize) {
        self.points[a].next = b;
        self.points[b].prev = a;
    }

    fn new_output(&mut self, is_open: bool) -> usize {
        self.outputs.push(Output { is_open, ..Default::default() });
        self.outputs.len() - 1
    }

    /// `GetRealOutRec()`.
    fn real_output(&self, output: usize) -> Option<usize> {
        let mut at = Some(output);
        while let Some(i) = at
            && self.outputs[i].points.is_none()
        {
            at = self.outputs[i].owner;
        }
        at
    }

    /// `SetOwner()`.
    fn set_owner(&mut self, output: usize, owner: usize) {
        while let Some(above) = self.outputs[owner].owner
            && self.outputs[above].points.is_none()
        {
            self.outputs[owner].owner = self.outputs[above].owner;
        }
        let mut at = Some(owner);
        while let Some(i) = at
            && i != output
        {
            at = self.outputs[i].owner;
        }
        if at.is_some() {
            self.outputs[owner].owner = self.outputs[output].owner;
        }
        self.outputs[output].owner = Some(owner);
    }

    /// `GetPrevHotEdge()`.
    fn hot_edge_before(&self, e: usize) -> Option<usize> {
        let mut at = self.edges[e].prev;
        while let Some(i) = at
            && (self.is_open(i) || !self.is_hot(i))
        {
            at = self.edges[i].prev;
        }
        at
    }

    /// `AddLocalMinPoly()`.
    fn add_local_min(&mut self, e1: usize, e2: usize, pt: P, is_new: bool) -> usize {
        let is_open = self.is_open(e1);
        let outrec = self.new_output(is_open);
        self.edges[e1].outrec = Some(outrec);
        self.edges[e2].outrec = Some(outrec);
        let forwards = if is_open {
            self.edges[e1].wind_dx > 0
        } else {
            match self.hot_edge_before(e1) {
                Some(before) => self.is_front(before) != is_new,
                None => is_new,
            }
        };
        if forwards {
            self.set_sides(outrec, e1, e2);
        } else {
            self.set_sides(outrec, e2, e1);
        }
        let point = self.new_point(pt, outrec);
        self.outputs[outrec].points = Some(point);
        point
    }

    fn start_open_path(&mut self, e: usize, pt: P) -> usize {
        let outrec = self.new_output(true);
        let output = &mut self.outputs[outrec];
        let side = if self.edges[e].wind_dx > 0 { &mut output.front } else { &mut output.back };
        *side = Some(e);
        self.edges[e].outrec = Some(outrec);
        let point = self.new_point(pt, outrec);
        self.outputs[outrec].points = Some(point);
        point
    }

    /// `AddOutPt()` for a hot edge.
    fn add_point(&mut self, e: usize, pt: P) -> usize {
        let front = self.is_front(e);
        let outrec = self.edges[e].outrec.expect(HOT);
        let op_front = self.outputs[outrec].points.expect(HOT);
        let op_back = self.points[op_front].next;
        let end = if front { op_front } else { op_back };
        if self.points[end].pt == pt {
            return end;
        }
        let new = self.new_point(pt, outrec);
        self.link(new, op_back);
        self.link(op_front, new);
        if front {
            self.outputs[outrec].points = Some(new);
        }
        new
    }

    /// Ends the output of an open edge.
    fn release(&mut self, e: usize) {
        if let Some(outrec) = self.edges[e].outrec.take() {
            let output = &mut self.outputs[outrec];
            let side = if output.front == Some(e) { &mut output.front } else { &mut output.back };
            *side = None;
        }
    }

    /// `AddLocalMaxPoly()`.
    fn add_local_max(&mut self, e1: usize, e2: usize, pt: P) -> Option<usize> {
        self.split_if_joined(e1, pt);
        self.split_if_joined(e2, pt);
        let [o1, o2] = [e1, e2].map(|e| self.edges[e].outrec.expect(HOT));
        if self.is_front(e1) == self.is_front(e2) {
            let swapped = if self.ends_open(e1) {
                o1
            } else if self.ends_open(e2) {
                o2
            } else {
                self.succeeded = false;
                return None;
            };
            let output = &mut self.outputs[swapped];
            std::mem::swap(&mut output.front, &mut output.back);
            output.points = Some(self.points[output.points.expect(HOT)].next);
        }
        let result = self.add_point(e1, pt);
        if o1 == o2 {
            let output = &mut self.outputs[o1];
            output.points = Some(result);
            for e in [output.front.take(), output.back.take()].into_iter().flatten() {
                self.edges[e].outrec = None;
            }
            if let Some(owner) = self.outputs[o1].owner
                && self.outputs[owner].front.is_none()
            {
                self.outputs[o1].owner = self.real_output(owner);
            }
        } else {
            let first = if self.is_open(e1) { self.edges[e1].wind_dx < 0 } else { o1 < o2 };
            if first {
                self.join_outputs(e1, e2);
            } else {
                self.join_outputs(e2, e1);
            }
        }
        Some(result)
    }

    /// `JoinOutrecPaths()`: the output of `e2` moves into that of `e1`.
    fn join_outputs(&mut self, e1: usize, e2: usize) {
        let [o1, o2] = [e1, e2].map(|e| self.edges[e].outrec.expect(HOT));
        let [start1, start2] = [o1, o2].map(|o| self.outputs[o].points.expect(HOT));
        let [end1, end2] = [start1, start2].map(|p| self.points[p].next);
        self.link(start1, end2);
        self.link(start2, end1);
        let side = if self.is_front(e1) {
            self.outputs[o1].points = Some(start2);
            let front = self.outputs[o2].front;
            self.outputs[o1].front = front;
            front
        } else {
            let back = self.outputs[o2].back;
            self.outputs[o1].back = back;
            back
        };
        if let Some(edge) = side {
            self.edges[edge].outrec = Some(o1);
        }
        let output = &mut self.outputs[o2];
        (output.front, output.back, output.points) = (None, None, None);
        if self.ends_open(e1) {
            self.outputs[o2].points = self.outputs[o1].points.take();
        } else {
            self.set_owner(o2, o1);
        }
        self.edges[e1].outrec = None;
        self.edges[e2].outrec = None;
    }

    /// `FindEdgeWithMatchingLocMin()`.
    fn matching_minimum(&self, e: usize) -> Option<usize> {
        let edge = &self.edges[e];
        for forward in [true, false] {
            let step = |e: &Edge| if forward { e.next } else { e.prev };
            let mut at = step(edge);
            while let Some(i) = at {
                let other = &self.edges[i];
                if other.minimum == edge.minimum {
                    return at;
                }
                if !other.is_horizontal() && edge.bot != other.bot {
                    break;
                }
                at = step(other);
            }
        }
        None
    }

    /// `SetZ()` with the visitor of Studio.
    fn set_z(&mut self, e1: usize, e2: usize, point: usize) {
        if let Some(crossings) = &mut self.crossings {
            let [a, b] = [e1, e2].map(|e| self.edges[e].bot.z);
            self.points[point].pt.z = if a == b {
                a
            } else {
                crossings.push([a.min(b), a.max(b)]);
                -(crossings.len() as i64)
            };
        }
    }

    /// `IntersectEdges()` for an open path and a polygon.
    fn intersect_open(&mut self, open: usize, closed: usize, pt: P) {
        self.split_if_joined(closed, pt);
        let hidden = match self.operation {
            Operation::Union => !self.is_hot(closed),
            _ => !self.is_clip(closed),
        };
        if hidden || self.fill.count(self.edges[closed].wind_cnt) != 1 {
            return;
        }
        let minimum = self.minima[self.edges[open].minimum].vertex;
        let point = if self.is_hot(open) {
            let point = self.add_point(open, pt);
            self.release(open);
            point
        } else if pt == self.vertices[minimum].pt
            && !self.is_open_end(minimum)
            && let Some(other) = self.matching_minimum(open)
            && let Some(outrec) = self.edges[other].outrec
        {
            self.edges[open].outrec = Some(outrec);
            if self.edges[open].wind_dx > 0 {
                self.set_sides(outrec, open, other);
            } else {
                self.set_sides(outrec, other, open);
            }
            return;
        } else {
            self.start_open_path(open, pt)
        };
        self.set_z(open, closed, point);
    }

    /// `IntersectEdges()`.
    fn intersect(&mut self, e1: usize, e2: usize, pt: P) {
        match (self.is_open(e1), self.is_open(e2)) {
            (true, true) => return,
            (true, false) => return self.intersect_open(e1, e2, pt),
            (false, true) => return self.intersect_open(e2, e1, pt),
            (false, false) => {}
        }
        self.split_if_joined(e1, pt);
        self.split_if_joined(e2, pt);
        let [dx1, dx2] = [e1, e2].map(|e| self.edges[e].wind_dx);
        let same_type = self.is_clip(e1) == self.is_clip(e2);
        if same_type {
            let turn = |count: &mut i32, by: i32| {
                *count = if *count + by == 0 { -*count } else { *count + by };
            };
            turn(&mut self.edges[e1].wind_cnt, dx2);
            turn(&mut self.edges[e2].wind_cnt, -dx1);
        } else {
            self.edges[e1].wind_cnt2 += dx2;
            self.edges[e2].wind_cnt2 -= dx1;
        }
        let [count1, count2] = [e1, e2].map(|e| self.fill.count(self.edges[e].wind_cnt));
        let [at_edge1, at_edge2] = [count1, count2].map(|count| count == 0 || count == 1);
        let [hot1, hot2] = [e1, e2].map(|e| self.is_hot(e));
        if !hot1 && !at_edge1 || !hot2 && !at_edge2 {
            return;
        }
        if hot1 && hot2 {
            if !at_edge1 || !at_edge2 || !same_type {
                if let Some(point) = self.add_local_max(e1, e2, pt) {
                    self.set_z(e1, e2, point);
                }
            } else if self.is_front(e1) || self.edges[e1].outrec == self.edges[e2].outrec {
                let max = self.add_local_max(e1, e2, pt);
                let min = self.add_local_min(e1, e2, pt, false);
                if let Some(point) = max {
                    self.set_z(e1, e2, point);
                }
                self.set_z(e1, e2, min);
            } else {
                let points = [e1, e2].map(|e| self.add_point(e, pt));
                points.into_iter().for_each(|point| self.set_z(e1, e2, point));
                self.swap_outputs(e1, e2);
            }
        } else if hot1 || hot2 {
            let point = self.add_point(if hot1 { e1 } else { e2 }, pt);
            self.set_z(e1, e2, point);
            self.swap_outputs(e1, e2);
        } else {
            let inside = |e: usize| self.fill.count(self.edges[e].wind_cnt2) > 0;
            let starts = !same_type
                || count1 == 1
                    && count2 == 1
                    && match self.operation {
                        Operation::Intersection => inside(e1) && inside(e2),
                        Operation::Union => !inside(e1) && !inside(e2),
                        Operation::Difference => {
                            [e1, e2].iter().all(|&e| inside(e) == self.is_clip(e1))
                        }
                    };
            if starts {
                let point = self.add_local_min(e1, e2, pt, false);
                self.set_z(e1, e2, point);
            }
        }
    }

    /// `SwapOutrecs()`.
    fn swap_outputs(&mut self, e1: usize, e2: usize) {
        let [o1, o2] = [e1, e2].map(|e| self.edges[e].outrec);
        if o1 == o2 {
            if let Some(o) = o1 {
                let output = &mut self.outputs[o];
                std::mem::swap(&mut output.front, &mut output.back);
            }
            return;
        }
        for (output, old, new) in [(o1, e1, e2), (o2, e2, e1)] {
            if let Some(output) = output.map(|o| &mut self.outputs[o]) {
                let front = output.front == Some(old);
                *(if front { &mut output.front } else { &mut output.back }) = Some(new);
            }
        }
        self.edges[e1].outrec = o2;
        self.edges[e2].outrec = o1;
    }

    /// `SwapPositionsInAEL()` for `e1` just left of `e2`.
    fn swap_positions(&mut self, e1: usize, e2: usize) {
        let (prev, next) = (self.edges[e1].prev, self.edges[e2].next);
        if let Some(next) = next {
            self.edges[next].prev = Some(e1);
        }
        match prev {
            Some(prev) => self.edges[prev].next = Some(e2),
            None => self.first = Some(e2),
        }
        (self.edges[e2].prev, self.edges[e2].next) = (prev, Some(e1));
        (self.edges[e1].prev, self.edges[e1].next) = (Some(e2), next);
    }

    fn delete(&mut self, e: usize) {
        let Edge { prev, next, .. } = self.edges[e];
        if prev.is_none() && next.is_none() && self.first != Some(e) {
            return;
        }
        match prev {
            Some(prev) => self.edges[prev].next = next,
            None => self.first = next,
        }
        if let Some(next) = next {
            self.edges[next].prev = prev;
        }
    }

    /// `UpdateEdgeIntoAEL()` with `TrimHorz()`: goes on to the next edge of the bound.
    fn advance(&mut self, e: usize) {
        self.edges[e].bot = self.edges[e].top;
        self.edges[e].curr_x = self.edges[e].bot.x;
        self.step(e);
        self.edges[e].set_dx();
        let bot = self.edges[e].bot;
        self.split_if_joined(e, bot);
        if !self.edges[e].is_horizontal() {
            self.scanlines.push(self.edges[e].top.y);
            self.check_join_left(e, bot, false);
            self.check_join_right(e, bot, true);
            return;
        }
        if self.is_open(e) {
            return;
        }
        while self.next_point(e).y == self.edges[e].top.y {
            let top = self.edges[e].top;
            // A spike keeps its tip.
            if self.preserve_collinear && (self.next_point(e).x < top.x) != (bot.x < top.x) {
                break;
            }
            self.step(e);
            self.edges[e].set_dx();
            if self.is_maxima(e) {
                break;
            }
        }
    }

    fn step(&mut self, e: usize) {
        let vertex = self.next_vertex(e);
        self.edges[e].vertex_top = vertex;
        self.edges[e].top = self.vertices[vertex].pt;
    }

    /// `Split()` of an edge that is joined with a neighbour.
    fn split_if_joined(&mut self, e: usize, pt: P) {
        let neighbour = match self.edges[e].joined {
            Joined::No => return,
            Joined::Right => self.edges[e].next,
            Joined::Left => self.edges[e].prev,
        };
        let neighbour = neighbour.expect("a joined edge has a neighbour");
        let (left, right) =
            if self.edges[e].joined == Joined::Right { (e, neighbour) } else { (neighbour, e) };
        self.edges[e].joined = Joined::No;
        self.edges[neighbour].joined = Joined::No;
        self.add_local_min(left, right, pt, true);
    }

    /// `CheckJoinLeft()`.
    fn check_join_left(&mut self, e: usize, pt: P, check_curr_x: bool) {
        if let Some(prev) = self.edges[e].prev
            && self.can_join(e, prev, pt, check_curr_x.then_some(0.25))
        {
            self.join_edges(prev, e, e, pt);
        }
    }

    /// `CheckJoinRight()`.
    fn check_join_right(&mut self, e: usize, pt: P, check_curr_x: bool) {
        if let Some(next) = self.edges[e].next
            && self.can_join(e, next, pt, check_curr_x.then_some(0.35))
        {
            self.join_edges(e, next, e, pt);
        }
    }

    fn can_join(&self, e: usize, other: usize, pt: P, max_distance: Option<f64>) -> bool {
        let (a, b) = (&self.edges[e], &self.edges[other]);
        if [e, other].iter().any(|&e| !self.is_hot(e) || self.is_open(e))
            || a.is_horizontal()
            || b.is_horizontal()
        {
            return false;
        }
        let trivial = (pt.y < a.top.y + 2 || pt.y < b.top.y + 2)
            && (a.bot.y > pt.y || b.bot.y > pt.y);
        let touches = match max_distance {
            Some(max) => line_distance_squared(pt, b.bot, b.top) <= max,
            None => a.curr_x == b.curr_x,
        };
        !trivial && touches && is_collinear(a.top, pt, b.top)
    }

    /// `e` is the edge that Clipper checked, which is the left or the right one.
    fn join_edges(&mut self, left: usize, right: usize, e: usize, pt: P) {
        let other = if e == left { right } else { left };
        if self.edges[left].outrec == self.edges[right].outrec {
            self.add_local_max(left, right, pt);
        } else if self.edges[e].outrec < self.edges[other].outrec {
            self.join_outputs(e, other);
        } else {
            self.join_outputs(other, e);
        }
        self.edges[left].joined = Joined::Right;
        self.edges[right].joined = Joined::Left;
    }

    /// `AddNewIntersectNode()`.
    fn add_node(&mut self, e1: usize, e2: usize, top_y: i64) {
        let (a, b) = (&self.edges[e1], &self.edges[e2]);
        let parallel = P { x: a.curr_x, y: top_y, z: 0 };
        let mut pt = intersection(a.bot, a.top, b.bot, b.top).unwrap_or(parallel);
        if pt.y > self.bot_y || pt.y < top_y {
            let (dx1, dx2) = (a.dx.abs(), b.dx.abs());
            if dx1 > 100. && (dx2 <= 100. || dx1 > dx2) {
                pt = closest(pt, a.bot, a.top);
            } else if dx2 > 100. {
                pt = closest(pt, b.bot, b.top);
            } else {
                pt.y = if pt.y < top_y { top_y } else { self.bot_y };
                pt.x = if dx1 < dx2 { a.x_at(pt.y) } else { b.x_at(pt.y) };
            }
        }
        self.nodes.push(Node { pt, edges: [e1, e2] });
    }

    /// `BuildIntersectList()`: a merge sort by the order at the top, one node for each swap.
    fn find_intersections(&mut self, top_y: i64) {
        if self.first.is_none_or(|e| self.edges[e].next.is_none()) {
            return;
        }
        let mut at = self.first;
        self.selected = at;
        while let Some(e) = at {
            let left_x = self.edges[e].prev.map(|prev| self.edges[prev].curr_x);
            let edge = &mut self.edges[e];
            edge.prev_in_sel = edge.prev;
            edge.next_in_sel = edge.next;
            edge.jump = edge.next;
            edge.curr_x = match left_x {
                Some(x) if edge.joined == Joined::Left => x,
                _ => edge.x_at(top_y),
            };
            at = edge.next;
        }
        let mut left = self.selected;
        while left.is_some_and(|l| self.edges[l].jump.is_some()) {
            let mut prev_base: Option<usize> = None;
            while let Some(l) = left
                && let Some(jump) = self.edges[l].jump
            {
                let mut base = l;
                let mut right = Some(jump);
                let mut left_end = right;
                let right_end = self.edges[jump].jump;
                self.edges[l].jump = right_end;
                while left != left_end
                    && right != right_end
                    && let (Some(l), Some(r)) = (left, right)
                {
                    if self.edges[r].curr_x >= self.edges[l].curr_x {
                        left = self.edges[l].next_in_sel;
                        continue;
                    }
                    let mut tmp = self.edges[r].prev_in_sel;
                    while let Some(t) = tmp {
                        self.add_node(t, r, top_y);
                        if t == l {
                            break;
                        }
                        tmp = self.edges[t].prev_in_sel;
                    }
                    right = self.move_before(r, l);
                    left_end = right;
                    if l == base {
                        base = r;
                        self.edges[base].jump = right_end;
                        match prev_base {
                            None => self.selected = Some(base),
                            Some(prev) => self.edges[prev].jump = Some(base),
                        }
                    }
                }
                prev_base = Some(base);
                left = right_end;
            }
            left = self.selected;
        }
    }

    /// `ExtractFromSEL()` and `Insert1Before2InSEL()`; returns what followed `e`.
    fn move_before(&mut self, e: usize, before: usize) -> Option<usize> {
        let Edge { prev_in_sel, next_in_sel, .. } = self.edges[e];
        if let Some(next) = next_in_sel {
            self.edges[next].prev_in_sel = prev_in_sel;
        }
        if let Some(prev) = prev_in_sel {
            self.edges[prev].next_in_sel = next_in_sel;
        }
        let prev = self.edges[before].prev_in_sel.replace(e);
        self.edges[e].prev_in_sel = prev;
        if let Some(prev) = prev {
            self.edges[prev].next_in_sel = Some(e);
        }
        self.edges[e].next_in_sel = Some(before);
        next_in_sel
    }

    /// `ProcessIntersectList()`.
    fn process_intersections(&mut self) {
        let mut nodes = std::mem::take(&mut self.nodes);
        std_sort(&mut nodes, |a, b| {
            if a.pt.y == b.pt.y { a.pt.x < b.pt.x } else { a.pt.y > b.pt.y }
        });
        let adjacent = |s: &Self, node: &Node| {
            let [a, b] = node.edges;
            s.edges[a].next == Some(b) || s.edges[a].prev == Some(b)
        };
        for i in 0..nodes.len() {
            if let Some(ahead) = nodes[i..].iter().position(|node| adjacent(self, node)) {
                nodes.swap(i, i + ahead);
            }
            let Node { pt, edges: [a, b] } = nodes[i];
            self.intersect(a, b, pt);
            self.swap_positions(a, b);
            self.edges[a].curr_x = pt.x;
            self.edges[b].curr_x = pt.x;
            self.check_join_left(b, pt, true);
            self.check_join_right(a, pt, true);
        }
        nodes.clear();
        self.nodes = nodes;
    }

    /// `AddTrialHorzJoin()`.
    fn try_horizontal_join(&mut self, point: usize) {
        if !self.outputs[self.points[point].output].is_open {
            self.horizontals.push(Horizontal { left: point, right: None, left_to_right: true });
        }
    }

    /// `ResetHorzDirection()`: whether it runs right, and its ends.
    fn direction(&self, e: usize, max: Option<usize>) -> (bool, i64, i64) {
        let edge = &self.edges[e];
        if edge.bot.x == edge.top.x {
            let mut at = edge.next;
            while let Some(i) = at
                && Some(self.edges[i].vertex_top) != max
            {
                at = self.edges[i].next;
            }
            (at.is_some(), edge.curr_x, edge.curr_x)
        } else if edge.curr_x < edge.top.x {
            (true, edge.curr_x, edge.top.x)
        } else {
            (false, edge.top.x, edge.curr_x)
        }
    }

    /// `DoHorizontal()`.
    fn horizontal(&mut self, horz: usize) {
        let is_open = self.is_open(horz);
        let y = self.edges[horz].bot.y;
        let max = self.maxima_vertex(horz);
        let (mut rightwards, mut left, mut right) = self.direction(horz, max);
        if self.is_hot(horz) {
            let Edge { curr_x, bot, .. } = self.edges[horz];
            let point = self.add_point(horz, P { x: curr_x, y, z: bot.z });
            self.try_horizontal_join(point);
        }
        loop {
            let beside = |s: &Self| if rightwards { s.edges[horz].next } else { s.edges[horz].prev };
            let mut at = beside(self);
            while let Some(e) = at {
                if Some(self.edges[e].vertex_top) == max {
                    if self.is_hot(horz) {
                        self.split_if_joined(e, self.edges[e].top);
                        while Some(self.edges[horz].vertex_top) != max {
                            self.add_point(horz, self.edges[horz].top);
                            self.advance(horz);
                        }
                        let top = self.edges[horz].top;
                        if rightwards {
                            self.add_local_max(horz, e, top);
                        } else {
                            self.add_local_max(e, horz, top);
                        }
                    }
                    self.delete(e);
                    self.delete(horz);
                    return;
                }
                let x = self.edges[e].curr_x;
                if max != Some(self.edges[horz].vertex_top) || self.ends_open(horz) {
                    if if rightwards { x > right } else { x < left } {
                        break;
                    }
                    if x == self.edges[horz].top.x && !self.edges[e].is_horizontal() {
                        let pt = self.next_point(horz);
                        let over = self.edges[e].x_at(pt.y) - pt.x;
                        let over = if rightwards { over } else { -over };
                        let same_type = self.is_clip(e) == self.is_clip(horz);
                        let free = self.is_open(e) && !same_type && !self.is_hot(e);
                        if over > 0 || over == 0 && !free {
                            break;
                        }
                    }
                }
                let pt = P { x, y, z: 0 };
                if rightwards {
                    self.intersect(horz, e, pt);
                    self.swap_positions(horz, e);
                    self.check_join_left(e, pt, false);
                } else {
                    self.intersect(e, horz, pt);
                    self.swap_positions(e, horz);
                    self.check_join_right(e, pt, false);
                }
                self.edges[horz].curr_x = self.edges[e].curr_x;
                at = beside(self);
                if let Some(outrec) = self.edges[horz].outrec {
                    let last = self.outputs[outrec].points.expect(HOT);
                    let is_front = self.is_front(horz);
                    self.try_horizontal_join(if is_front { last } else { self.points[last].next });
                }
            }
            if is_open && self.ends_open(horz) {
                if self.is_hot(horz) {
                    self.add_point(horz, self.edges[horz].top);
                    self.release(horz);
                }
                self.delete(horz);
                return;
            }
            if self.next_point(horz).y != self.edges[horz].top.y {
                break;
            }
            if self.is_hot(horz) {
                self.add_point(horz, self.edges[horz].top);
            }
            self.advance(horz);
            (rightwards, left, right) = self.direction(horz, max);
        }
        if self.is_hot(horz) {
            let point = self.add_point(horz, self.edges[horz].top);
            self.try_horizontal_join(point);
        }
        self.advance(horz);
    }

    /// `DoTopOfScanbeam()`.
    fn top_of_scanbeam(&mut self, y: i64) {
        self.selected = None;
        let mut at = self.first;
        while let Some(e) = at {
            if self.edges[e].top.y == y {
                self.edges[e].curr_x = self.edges[e].top.x;
                if self.is_maxima(e) {
                    at = self.maxima(e);
                    continue;
                }
                if self.is_hot(e) {
                    self.add_point(e, self.edges[e].top);
                }
                self.advance(e);
                if self.edges[e].is_horizontal() {
                    self.push_horizontal(e);
                }
            } else {
                self.edges[e].curr_x = self.edges[e].x_at(y);
            }
            at = self.edges[e].next;
        }
    }

    /// `DoMaxima()`: ends a bound and returns the edge to go on with.
    fn maxima(&mut self, e: usize) -> Option<usize> {
        let Edge { prev, next, top, vertex_top, .. } = self.edges[e];
        if self.ends_open(e) {
            if self.is_hot(e) {
                self.add_point(e, top);
            }
            if !self.edges[e].is_horizontal() {
                self.release(e);
                self.delete(e);
            }
            return next;
        }
        let mut pair = next;
        while let Some(i) = pair
            && self.edges[i].vertex_top != vertex_top
        {
            pair = self.edges[i].next;
        }
        let Some(pair) = pair else { return next };
        self.split_if_joined(e, top);
        self.split_if_joined(pair, self.edges[pair].top);
        while let Some(between) = self.edges[e].next
            && between != pair
        {
            self.intersect(e, between, top);
            self.swap_positions(e, between);
        }
        if self.is_hot(e) {
            self.add_local_max(e, pair, top);
        }
        self.delete(e);
        self.delete(pair);
        match prev {
            Some(prev) => self.edges[prev].next,
            None => self.first,
        }
    }

    fn do_horizontals(&mut self) {
        while let Some(e) = self.selected {
            self.selected = self.edges[e].next_in_sel;
            self.horizontal(e);
        }
    }

    /// `UpdateHorzSegment()`: widens a trial to all of its points at the same height.
    fn widen(&mut self, trial: &mut Horizontal) -> bool {
        let point = |i: usize| &self.points[i];
        let output = self.real_output(point(trial.left).output).expect(HOT);
        let output = &self.outputs[output];
        let y = point(trial.left).pt.y;
        let (mut from, mut to) = (trial.left, trial.left);
        let level = |i: usize| point(i).pt.y == y;
        if output.front.is_some() {
            let last = output.points.expect(HOT);
            let first = point(last).next;
            while from != first && level(point(from).prev) {
                from = point(from).prev;
            }
            while to != last && level(point(to).next) {
                to = point(to).next;
            }
        } else {
            while point(from).prev != to && level(point(from).prev) {
                from = point(from).prev;
            }
            while point(to).next != from && level(point(to).next) {
                to = point(to).next;
            }
        }
        let [a, b] = [from, to].map(|i| point(i).pt.x);
        if a != b {
            trial.left_to_right = a < b;
            (trial.left, trial.right) =
                if trial.left_to_right { (from, Some(to)) } else { (to, Some(from)) };
            let start = &mut self.points[trial.left].starts_horizontal;
            return !std::mem::replace(start, true);
        }
        false
    }

    /// `DuplicateOp()`.
    fn duplicate(&mut self, point: usize, after: bool) -> usize {
        let OutPoint { pt, next, prev, output, .. } = self.points[point];
        let new = self.new_point(pt, output);
        if after {
            self.link(new, next);
            self.link(point, new);
        } else {
            self.link(prev, new);
            self.link(new, point);
        }
        new
    }

    /// `ConvertHorzSegsToJoins()`: finds outputs that share a part of a horizontal line.
    fn find_horizontal_joins(&mut self) {
        let mut trials = std::mem::take(&mut self.horizontals);
        trials.retain_mut(|trial| self.widen(trial));
        trials.sort_by_key(|trial| self.points[trial.left].pt.x);
        for i in 0..trials.len() {
            for j in i + 1..trials.len() {
                let [mut a, mut b] = [trials[i], trials[j]];
                let x = |s: &Self, i: usize| s.points[i].pt.x;
                let right = |s: &Self, trial: Horizontal| x(s, trial.right.expect("widened"));
                if x(self, b.left) >= right(self, a)
                    || b.left_to_right == a.left_to_right
                    || right(self, b) <= x(self, a.left)
                {
                    continue;
                }
                let y = self.points[a.left].pt.y;
                let up_to = |s: &Self, mut at: usize, limit: usize, forwards: bool| {
                    let step = |i: usize| {
                        if forwards { s.points[i].next } else { s.points[i].prev }
                    };
                    let limit = x(s, limit);
                    while s.points[step(at)].pt.y == y && x(s, step(at)) <= limit {
                        at = step(at);
                    }
                    at
                };
                a.left = up_to(self, a.left, b.left, a.left_to_right);
                b.left = up_to(self, b.left, a.left, !a.left_to_right);
                (trials[i], trials[j]) = (a, b);
                let (after, before) =
                    if a.left_to_right { (a.left, b.left) } else { (b.left, a.left) };
                let join = [self.duplicate(after, true), self.duplicate(before, false)];
                self.joins.push(join);
            }
        }
    }

    /// `ProcessHorzJoins()`.
    fn join_horizontals(&mut self) {
        for [p1, p2] in std::mem::take(&mut self.joins) {
            let [o1, o2] =
                [p1, p2].map(|p| self.real_output(self.points[p].output).expect(HOT));
            let (after, before) = (self.points[p1].next, self.points[p2].prev);
            self.link(p1, p2);
            self.link(before, after);
            if o1 == o2 {
                let split = self.new_output(false);
                self.outputs[split].points = Some(after);
                let mut at = after;
                loop {
                    self.points[at].output = split;
                    at = self.points[at].next;
                    if at == after {
                        break;
                    }
                }
                if self.points[self.outputs[o1].points.expect(HOT)].output == split {
                    self.outputs[o1].points = Some(p1);
                    self.points[p1].output = o1;
                }
                self.outputs[split].owner = Some(o1);
            } else {
                self.outputs[o2].points = None;
                self.outputs[o2].owner = Some(o1);
            }
        }
    }

    /// `IsValidClosedPath()`.
    fn is_valid_closed(&self, point: usize) -> bool {
        let OutPoint { next, prev, .. } = self.points[point];
        next != point && next != prev && !self.is_very_small(point)
    }

    /// `IsVerySmallTriangle()`.
    fn is_very_small(&self, point: usize) -> bool {
        let OutPoint { pt, next, prev, .. } = self.points[point];
        let [n, p] = [next, prev].map(|i| self.points[i].pt);
        let close = |a: P, b: P| (a.x - b.x).abs() < 2 && (a.y - b.y).abs() < 2;
        self.points[next].next == prev && (close(p, n) || close(pt, n) || close(pt, p))
    }

    /// `CleanCollinear()`.
    fn clean_collinear(&mut self, output: usize) {
        let Some(output) = self.real_output(output) else { return };
        let Some(mut start) = self.outputs[output].points else { return };
        if self.outputs[output].is_open {
            return;
        }
        if !self.is_valid_closed(start) {
            self.outputs[output].points = None;
            return;
        }
        let mut at = start;
        loop {
            let OutPoint { pt, next, prev, .. } = self.points[at];
            let [p, n] = [prev, next].map(|i| self.points[i].pt);
            if is_collinear(p, pt, n)
                && (pt == p || pt == n || !self.preserve_collinear || dot(p, pt, n) < 0.)
            {
                if self.outputs[output].points == Some(at) {
                    self.outputs[output].points = Some(prev);
                }
                self.link(prev, next);
                at = next;
                if !self.is_valid_closed(at) {
                    self.outputs[output].points = None;
                    return;
                }
                start = at;
                continue;
            }
            at = next;
            if at == start {
                break;
            }
        }
        self.fix_self_intersections(output);
    }

    /// `FixSelfIntersects()`.
    fn fix_self_intersections(&mut self, output: usize) {
        let sign = |v: f64| if v == 0. { 0 } else if v > 0. { 1 } else { -1 };
        let mut at = self.outputs[output].points.expect(HOT);
        loop {
            let OutPoint { pt, next, prev, .. } = self.points[at];
            let next_next = self.points[next].next;
            if prev == next_next {
                break;
            }
            let [p, n, nn] = [prev, next, next_next].map(|i| self.points[i].pt);
            let apart = |a, b, c, d| sign(cross(a, c, d)) * sign(cross(b, c, d)) < 0;
            if apart(p, pt, n, nn) && apart(n, nn, p, pt) {
                let points = self.outputs[output].points.expect(HOT);
                if at == points || next == points {
                    self.outputs[output].points = Some(self.points[points].prev);
                }
                self.split_at(output, at);
                let Some(points) = self.outputs[output].points else { break };
                at = points;
                continue;
            }
            at = next;
            if Some(at) == self.outputs[output].points {
                break;
            }
        }
    }

    /// `Area()` of a ring.
    fn area(&self, start: usize) -> f64 {
        let mut result = 0_f64;
        let mut at = start;
        loop {
            let OutPoint { pt, next, prev, .. } = self.points[at];
            let p = self.points[prev].pt;
            result = ((p.y + pt.y) as f64).mul_add((p.x - pt.x) as f64, result);
            at = next;
            if at == start {
                return result * 0.5;
            }
        }
    }

    /// `DoSplitOp()`: cuts off the triangle where the ring crosses itself.
    fn split_at(&mut self, output: usize, split: usize) {
        let OutPoint { next: split_next, prev, .. } = self.points[split];
        let next_next = self.points[split_next].next;
        self.outputs[output].points = Some(prev);
        let [p, s, sn, nn] = [prev, split, split_next, next_next].map(|i| self.points[i].pt);
        let pt = intersection(p, s, sn, nn).unwrap_or_default();
        let area1 = self.area(prev);
        if area1.abs() < 2. {
            self.outputs[output].points = None;
            return;
        }
        let term = |a: P, b: P| [(a.y + b.y) as f64, (a.x - b.x) as f64];
        let [[a, b], [c, d], [e, f]] = [term(sn, pt), term(pt, s), term(s, sn)];
        let area2 = e.mul_add(f, a.mul_add(b, c * d));
        if pt == p || pt == nn {
            self.link(prev, next_next);
        } else {
            let new = self.new_point(pt, self.points[prev].output);
            self.link(prev, new);
            self.link(new, next_next);
        }
        if area2.abs() >= 1. && (area2.abs() > area1.abs() || (area2 > 0.) == (area1 > 0.)) {
            let triangle = self.new_output(false);
            self.outputs[triangle].owner = self.outputs[output].owner;
            self.points[split].output = triangle;
            self.points[split_next].output = triangle;
            let new = self.new_point(pt, triangle);
            self.outputs[triangle].points = Some(new);
            self.link(new, split);
            self.link(split_next, new);
        }
    }

    /// `BuildPath64()`.
    fn build_path(&self, start: usize, is_open: bool) -> Option<Vec<P>> {
        let OutPoint { next, prev, .. } = self.points[start];
        if next == start || !is_open && next == prev {
            return None;
        }
        let first = if self.reverse_solution { start } else { next };
        let mut path: Vec<P> = Vec::new();
        let mut at = first;
        loop {
            if path.last() != Some(&self.points[at].pt) {
                path.push(self.points[at].pt);
            }
            at = if self.reverse_solution { self.points[at].prev } else { self.points[at].next };
            if at == first {
                break;
            }
        }
        (is_open || path.len() != 3 || !self.is_very_small(first)).then_some(path)
    }

    /// `ExecuteInternal()` and `BuildPaths64()`.
    pub fn execute(mut self) -> Solution {
        let vertices = &self.vertices;
        self.minima.sort_by_key(|m| (-vertices[m.vertex].pt.y, vertices[m.vertex].pt.x));
        self.scanlines.extend(self.minima.iter().map(|m| vertices[m.vertex].pt.y));
        let mut scanline = self.pop_scanline();
        while let Some(y) = scanline
            && self.succeeded
        {
            self.insert_minima(y);
            self.do_horizontals();
            self.find_horizontal_joins();
            self.bot_y = y;
            scanline = self.pop_scanline();
            if let Some(top_y) = scanline {
                self.find_intersections(top_y);
                self.process_intersections();
                self.top_of_scanbeam(top_y);
                self.do_horizontals();
            }
        }
        let mut solution = Solution { closed: vec![], open: vec![], crossings: vec![] };
        if self.succeeded {
            self.join_horizontals();
            // Cleaning may add outputs.
            let mut i = 0;
            while i < self.outputs.len() {
                if self.outputs[i].is_open {
                    let path = self.outputs[i].points.and_then(|p| self.build_path(p, true));
                    solution.open.extend(path);
                } else if self.outputs[i].points.is_some() {
                    self.clean_collinear(i);
                    let path = self.outputs[i].points.and_then(|p| self.build_path(p, false));
                    solution.closed.extend(path);
                }
                i += 1;
            }
        }
        solution.crossings = self.crossings.unwrap_or_default();
        solution
    }
}
