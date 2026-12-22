// SPDX-License-Identifier: AGPL-3.0-only
//! The skeleton with its ribs as a half-edge graph: Bambu Studio v02.09.02.62,
//! Arachne/SkeletalTrapezoidationGraph.{hpp,cpp} (Ultimaker, Prusa Research, Bambu Lab and
//! contributors). Every quad starts and ends on the outline: its first edge has no `prev`
//! and its last one no `next`.
use super::{Junction, is_shorter, norm};
use clipper6::{Line, Point};

/// Index of an edge or a node that is not known yet.
pub(super) const NONE: usize = usize::MAX;

#[derive(Clone, Debug)]
pub(super) struct Node {
    pub p: Point,
    /// An edge that starts here.
    pub edge: usize,
    /// Distance to the outline.
    pub distance: i32,
    /// Beads across the skeleton here; negative if unknown.
    pub beads: i32,
    /// How far a transition to one more bead has come.
    pub transition: f32,
    pub beading: Option<usize>,
}

/// `TransitionMiddle`: where along the edge one bead more fits.
#[derive(Clone, Copy, Debug)]
pub(super) struct Middle {
    pub id: usize,
    pub pos: i32,
    pub lower: i32,
    pub radius: i32,
}

/// `TransitionEnd`.
#[derive(Clone, Copy, Debug)]
pub(super) struct End {
    pub pos: i32,
    pub lower: i32,
    pub is_lower: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Edge {
    pub from: usize,
    pub to: usize,
    pub twin: usize,
    pub next: Option<usize>,
    pub prev: Option<usize>,
    /// `EXTRA_VD`: a rib from the skeleton to the outline.
    pub rib: bool,
    /// Whether the skeleton is significant here; unknown at first.
    pub central: Option<bool>,
    pub middles: Vec<Middle>,
    pub ends: Vec<End>,
    /// From the skeleton to the outline.
    pub junctions: Vec<Junction>,
}

/// Studio keeps edges and nodes in lists. New ones go to the front while the graph is
/// built and to the back afterwards.
#[derive(Debug, Default)]
pub(super) struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub node_order: Vec<usize>,
    pub edge_order: Vec<usize>,
}

impl Graph {
    pub fn add_node(&mut self, p: Point) -> usize {
        self.nodes.push(Node {
            p,
            edge: NONE,
            distance: -1,
            beads: -1,
            transition: 0.,
            beading: None,
        });
        self.nodes.len() - 1
    }

    pub fn add_edge(&mut self, from: usize, to: usize) -> usize {
        self.edges.push(Edge {
            from,
            to,
            twin: NONE,
            next: None,
            prev: None,
            rib: false,
            central: None,
            middles: Vec::new(),
            ends: Vec::new(),
            junctions: Vec::new(),
        });
        self.edges.len() - 1
    }

    pub fn from(&self, edge: usize) -> &Node {
        &self.nodes[self.edges[edge].from]
    }

    pub fn to(&self, edge: usize) -> &Node {
        &self.nodes[self.edges[edge].to]
    }

    pub fn to_mut(&mut self, edge: usize) -> &mut Node {
        &mut self.nodes[self.edges[edge].to]
    }

    pub fn length(&self, edge: usize) -> i32 {
        norm(self.to(edge).p - self.from(edge).p) as i32
    }

    pub fn is_central(&self, edge: usize) -> bool {
        self.edges[edge].central == Some(true)
    }

    pub fn set_central(&mut self, edge: usize, central: bool) {
        let twin = self.edges[edge].twin;
        self.edges[edge].central = Some(central);
        self.edges[twin].central = Some(central);
    }

    /// Edges that lead on from the end of `edge`, except back along it.
    pub fn onwards(&self, edge: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut at = self.edges[edge].next;
        while let Some(e) = at.filter(|&e| e != self.edges[edge].twin) {
            out.push(e);
            at = self.edges[self.edges[e].twin].next;
        }
        out
    }

    /// Edges that start at `node`, and whether they surround it.
    pub fn around(&self, node: usize) -> (Vec<usize>, bool) {
        let first = self.nodes[node].edge;
        if first == NONE {
            return (Vec::new(), false);
        }
        let mut out = vec![first];
        let mut edge = first;
        loop {
            match self.edges[self.edges[edge].twin].next {
                Some(next) if next == first => return (out, true),
                Some(next) => edge = next,
                None => return (out, false),
            }
            out.push(edge);
        }
    }

    fn ends_at_outline(&self, edge: usize) -> bool {
        self.edges[self.edges[edge].twin].next.is_none()
    }

    /// `canGoUp()`: whether the distance grows along the edge or somewhere after it.
    fn can_go_up(&self, edge: usize, strict: bool) -> bool {
        let (from, to) = (self.from(edge).distance, self.to(edge).distance);
        if to != from || strict {
            return to > from;
        }
        let up = |&e: &usize| self.can_go_up(e, false) || self.ends_at_outline(e);
        self.onwards(edge).iter().any(up)
    }

    /// `distToGoUp()`: length of the level part before the distance grows.
    pub fn distance_to_go_up(&self, edge: usize) -> Option<i32> {
        let (from, to) = (self.from(edge).distance, self.to(edge).distance);
        if to != from {
            return (to > from).then_some(0);
        }
        let mut out: Option<i32> = None;
        for e in self.onwards(edge) {
            if let Some(d) = self.distance_to_go_up(e) {
                out = Some(out.map_or(d, |o| o.min(d)));
            }
            if self.ends_at_outline(e) {
                return Some(0);
            }
        }
        out.map(|d| d + self.length(edge))
    }

    /// `isUpward()`: exactly one of an edge and its twin is.
    pub fn is_upward(&self, edge: usize) -> bool {
        let (from, to) = (self.from(edge), self.to(edge));
        if to.distance != from.distance {
            return to.distance > from.distance;
        }
        let back = self.edges[edge].twin;
        match (self.distance_to_go_up(edge), self.distance_to_go_up(back)) {
            (Some(forward), Some(backward)) => forward < backward,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => (to.p.x, to.p.y) < (from.p.x, from.p.y),
        }
    }

    /// `getNextUnconnected()`: the start of the quad that follows along the outline.
    pub fn next_unconnected(&self, edge: usize) -> usize {
        self.edges[self.last_of(edge)].twin
    }

    /// `isMultiIntersection()`: whether more than two central edges meet here.
    pub fn is_intersection(&self, node: usize) -> bool {
        let (edges, inside) = self.around(node);
        inside && edges.into_iter().filter(|&e| self.is_central(e)).count() > 2
    }

    /// `isCentral()` of a node.
    pub fn has_central_edge(&self, node: usize) -> bool {
        self.around(node).0.into_iter().any(|e| self.is_central(e))
    }

    /// `isLocalMaximum()`.
    pub fn is_local_maximum(&self, node: usize, strict: bool) -> bool {
        if self.nodes[node].distance == 0 {
            return false;
        }
        let (edges, inside) = self.around(node);
        inside && !edges.into_iter().any(|e| self.can_go_up(e, strict))
    }

    /// `isEndOfCentral()`.
    pub fn is_end_of_central(&self, edge: usize) -> bool {
        self.is_central(edge) && !self.onwards(edge).into_iter().any(|e| self.is_central(e))
    }

    fn first_of(&self, mut edge: usize) -> usize {
        while let Some(prev) = self.edges[edge].prev {
            edge = prev;
        }
        edge
    }

    pub fn last_of(&self, mut edge: usize) -> usize {
        while let Some(next) = self.edges[edge].next {
            edge = next;
        }
        edge
    }

    /// `makeRib()`: from the end of `edge` to the outline and back. Returns the way back.
    pub fn make_rib(&mut self, edge: usize, outline: &Line) -> usize {
        let top = self.edges[edge].to;
        let p = self.nodes[top].p;
        let foot = projection(outline, p);
        self.nodes[top].distance = norm(p - foot) as i32;
        let bottom = self.add_node(foot);
        self.nodes[bottom].distance = 0;
        let forth = self.add_edge(top, bottom);
        let back = self.add_edge(bottom, top);
        self.edges[forth].rib = true;
        self.edges[back].rib = true;
        self.edges[edge].next = Some(forth);
        self.edges[forth].prev = Some(edge);
        self.edges[forth].twin = back;
        self.edges[back].twin = forth;
        self.nodes[bottom].edge = back;
        back
    }

    /// `collapseSmallEdges()`: removes quads that are not wider than `snap` at either end.
    pub fn collapse_small_edges(&mut self, snap: i32) {
        let mut removed = vec![false; self.edges.len()];
        let mut removed_nodes = vec![false; self.nodes.len()];
        for i in 0..self.edge_order.len() {
            let start = self.edge_order[i];
            if removed[start] || self.edges[start].prev.is_some() {
                continue;
            }
            let end = self.last_of(start);
            let same = |g: &Self, a: usize, b: usize| is_shorter(g.nodes[a].p - g.nodes[b].p, snap);
            let middle = self.edges[start].next.filter(|&next| next != end);
            if let Some(mid) = middle.filter(|&m| same(self, self.edges[m].from, self.edges[m].to)) {
                let Edge { from, to, twin, .. } = self.edges[mid];
                let mut at = Some(end);
                for _ in 0..1000 {
                    let Some(e) = at.filter(|&e| e != twin) else { break };
                    let back = self.edges[e].twin;
                    self.edges[e].from = from;
                    self.edges[back].to = from;
                    at = self.edges[back].next;
                }
                if self.nodes[from].edge == mid {
                    self.nodes[from].edge = self.edges[twin].next.unwrap_or_else(|| {
                        self.edges[self.edges[mid].prev.expect("a middle has a start")].twin
                    });
                }
                removed_nodes[to] = true;
                for e in [mid, twin] {
                    let Edge { prev, next, .. } = self.edges[e];
                    if let Some(prev) = prev {
                        self.edges[prev].next = next;
                    }
                    if let Some(next) = next {
                        self.edges[next].prev = prev;
                    }
                    removed[e] = true;
                }
            }
            let [s, e] = [start, end].map(|e| self.edges[e].clone());
            if same(self, s.from, e.to) && same(self, s.to, e.from) {
                self.edges[s.twin].to = e.to;
                self.nodes[e.to].edge = e.twin;
                if self.nodes[e.from].edge == end {
                    self.nodes[e.from].edge = self.edges[e.twin].next.unwrap_or_else(|| {
                        self.edges[e.prev.expect("a quad has two sides")].twin
                    });
                }
                removed_nodes[s.from] = true;
                self.edges[s.twin].twin = e.twin;
                self.edges[e.twin].twin = s.twin;
                removed[start] = true;
                removed[end] = true;
            }
        }
        self.edge_order.retain(|&e| !removed[e]);
        self.node_order.retain(|&n| !removed_nodes[n]);
    }

    /// `insertRib()`: splits the quad of `edge` at `middle` and returns the second half of
    /// the edge. Both halves lack their twins.
    fn insert_rib(&mut self, first: usize, middle: usize) -> usize {
        let Edge { prev, next, from, to, .. } = self.edges[first];
        let last = self.last_of(first);
        let outline = Line::new(self.from(self.first_of(first)).p, self.to(last).p);
        let p = self.nodes[middle].p;
        let foot = outline.closest_point(p);
        self.nodes[middle].distance = norm(p - foot) as i32;
        self.nodes[middle].transition = 0.;

        let source = self.add_node(foot);
        self.nodes[source].distance = 0;
        self.node_order.push(source);
        let second = self.add_edge(middle, to);
        let outward = self.add_edge(middle, source);
        let inward = self.add_edge(source, middle);
        self.edge_order.extend([second, outward, inward]);

        self.edges[first].to = middle;
        self.edges[first].next = Some(outward);
        self.edges[outward].prev = Some(first);
        self.edges[inward].next = Some(second);
        self.edges[second].prev = Some(inward);
        self.edges[second].next = next;
        if let Some(prev) = prev {
            self.edges[prev].next = Some(first);
        }
        if let Some(next) = next {
            self.edges[next].prev = Some(second);
            self.nodes[to].edge = next;
        }
        self.nodes[from].edge = first;
        self.nodes[middle].edge = outward;
        self.nodes[source].edge = inward;
        self.edges[outward].twin = inward;
        self.edges[inward].twin = outward;
        self.set_central(outward, false);
        self.edges[first].central = Some(true);
        self.edges[second].central = Some(true);
        second
    }

    /// `insertNode()`: splits `edge` and its twin at `p` and returns the second half.
    pub fn insert_node(&mut self, edge: usize, p: Point, beads: i32) -> usize {
        let middle = self.add_node(p);
        self.node_order.push(middle);
        let twin = self.edges[edge].twin;
        let second = self.insert_rib(edge, middle);
        let second_twin = self.insert_rib(twin, middle);
        for (a, b) in [(edge, second_twin), (second, twin)] {
            self.edges[a].twin = b;
            self.edges[b].twin = a;
        }
        self.nodes[middle].beads = beads;
        second
    }
}

/// Closest point of `distance_to_infinite_squared()`.
pub(super) fn projection(line: &Line, p: Point) -> Point {
    let v = (line.b - line.a).cast();
    let l2 = v.squared_norm();
    if l2 == 0. {
        return line.a;
    }
    let t = (p - line.a).cast().dot(v) / l2;
    (line.a.cast() + v * t).trunc()
}
