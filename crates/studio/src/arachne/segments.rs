// SPDX-License-Identifier: AGPL-3.0-only
//! Beads along the skeleton to lines: Bambu Studio v02.09.02.62, the toolpath generation in
//! Arachne/SkeletalTrapezoidation.cpp (Ultimaker, Prusa Research, Bambu Lab and
//! contributors).
use super::beading::{Beading, Strategy};
use super::build::scaled_by;
use super::graph::Graph;
use super::{ExtrusionLine, Junction, is_shorter, scaled};
use clipper6::Point;
use clipper6::sort::{pop_heap, push_heap, std_sort};
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;

/// `BeadingPropagation`: beads of a node, or of the nearest one that has any.
#[derive(Clone)]
struct Propagated {
    beading: Beading,
    to_bottom: i32,
    from_top: i32,
}

impl From<Beading> for Propagated {
    fn from(beading: Beading) -> Self {
        Self { beading, to_bottom: 0, from_top: 0 }
    }
}

/// `interpolate()`: `share` of `left` and the rest of `right`.
fn mix(left: &Beading, share: f64, right: &Beading) -> Beading {
    let rest = (1. - share) as f32;
    let mix = |l: i32, r: i32| share.mul_add(f64::from(l), f64::from(rest * r as f32)) as i32;
    let mut out = if left.thickness > right.thickness { left } else { right }.clone();
    for i in 0..left.widths.len().min(right.widths.len()) {
        let (l, r) = (left.widths[i], right.widths[i]);
        out.widths[i] = if l == 0 || r == 0 { 0 } else { mix(l, r) };
        out.locations[i] = mix(left.locations[i], right.locations[i]);
    }
    out
}

/// `interpolate()` that keeps the innermost bead below `radius`.
fn mix_within(left: &Beading, share: f64, right: &Beading, radius: i32) -> Beading {
    let out = mix(left, share, right);
    let Some(inset) = left.locations.iter().rposition(|&at| radius > at) else { return out };
    if inset + 1 == left.locations.len() || out.locations[inset] <= radius {
        return out;
    }
    let Some(&r) = right.locations.get(inset) else { return out };
    let share = (radius - r) as f32 / (left.locations[inset] - r) as f32;
    mix(left, f64::from(f64::min(1., f64::from(share) + 0.1) as f32), right)
}

/// `ankerl::unordered_dense::set`: the last element fills the place of a removed one.
struct DenseSet {
    values: Vec<usize>,
    places: HashMap<usize, usize>,
}

impl DenseSet {
    fn new(values: Vec<usize>) -> Self {
        let places = values.iter().enumerate().map(|(i, &v)| (v, i)).collect();
        Self { values, places }
    }

    fn remove(&mut self, value: usize) {
        if let Some(place) = self.places.remove(&value) {
            self.values.swap_remove(place);
            if let Some(&moved) = self.values.get(place) {
                self.places.insert(moved, place);
            }
        }
    }
}

struct Segments<'a> {
    graph: &'a mut Graph,
    strategy: &'a Strategy,
    /// `beading_propagation_transition_dist`.
    transition_length: i32,
    beadings: Vec<Propagated>,
    /// Lines of each inset.
    out: Vec<Vec<ExtrusionLine>>,
}

/// `generateSegments()`.
pub(super) fn generate(
    graph: &mut Graph,
    strategy: &Strategy,
    transition_length: i32,
) -> Vec<Vec<ExtrusionLine>> {
    let mut steps =
        Segments { graph, strategy, transition_length, beadings: Vec::new(), out: Vec::new() };
    let mids = steps.upward_mids();
    steps.compute_beadings();
    steps.propagate_up(&mids);
    steps.propagate_down(&mids);
    steps.place_junctions();
    steps.connect();
    steps.fill_maxima();
    steps.out
}

impl Segments<'_> {
    /// Edges between two sides of a quad, from the highest to the lowest.
    fn upward_mids(&self) -> Vec<usize> {
        let graph = &*self.graph;
        let mut mids = graph.edge_order.clone();
        mids.retain(|&e| {
            let edge = &graph.edges[e];
            edge.prev.is_some() && edge.next.is_some() && graph.is_upward(e)
        });
        let below_up = |e: usize| {
            let up = |e: usize| graph.distance_to_go_up(e).unwrap_or(i32::MAX);
            up(e).min(up(graph.edges[e].twin)) - graph.length(e)
        };
        std_sort(&mut mids, |&a, &b| {
            let (to_a, to_b) = (graph.to(a).distance, graph.to(b).distance);
            if to_a == to_b {
                let level = [(a, to_a), (b, to_b)].map(|(e, to)| graph.from(e).distance == to);
                match level {
                    [true, true] => return below_up(a) < below_up(b),
                    [true, false] => return true,
                    [false, true] => return false,
                    [false, false] => {}
                }
            }
            to_a > to_b
        });
        mids
    }

    fn set_beading(&mut self, node: usize, beading: impl Into<Propagated>) {
        self.graph.nodes[node].beading = Some(self.beadings.len());
        self.beadings.push(beading.into());
    }

    fn compute_beadings(&mut self) {
        for node in self.graph.node_order.clone() {
            let n = &self.graph.nodes[node];
            if n.beads <= 0 {
                continue;
            }
            let thickness = n.distance * 2;
            let mut beading = self.strategy.compute(thickness, n.beads);
            if n.transition != 0. {
                let more = self.strategy.compute(thickness, n.beads + 1);
                beading = mix(&beading, 1. - f64::from(n.transition), &more);
            }
            self.set_beading(node, beading);
        }
    }

    /// `propagateBeadingsUpward()`.
    fn propagate_up(&mut self, mids: &[usize]) {
        for &edge in mids.iter().rev() {
            let to = self.graph.to(edge);
            let Some(lower) = self.graph.from(edge).beading else { continue };
            if to.beads >= 0 || to.beading.is_some() {
                continue;
            }
            let mut upper = self.beadings[lower].clone();
            upper.to_bottom += self.graph.length(edge);
            self.set_beading(self.graph.edges[edge].to, upper);
        }
    }

    /// `propagateBeadingsDownward()`.
    fn propagate_down(&mut self, mids: &[usize]) {
        for &edge in mids {
            if self.graph.is_central(edge) {
                continue;
            }
            let (from, to) = (self.graph.from(edge), self.graph.to(edge));
            let level = from.distance == to.distance;
            if level && from.beading.is_some() && to.beading.is_none() {
                self.propagate_from_top(self.graph.edges[edge].twin);
            } else {
                self.propagate_from_top(edge);
            }
        }
    }

    fn propagate_from_top(&mut self, edge: usize) {
        let length = self.graph.length(edge);
        let top = self.beading_of(self.graph.edges[edge].to);
        let mut top = self.beadings[top].clone();
        let from = self.graph.edges[edge].from;
        let node = &self.graph.nodes[from];
        let Some(bottom) = node.beading else {
            top.from_top += length;
            self.set_beading(from, top);
            return;
        };
        let to_bottom = self.beadings[bottom].to_bottom;
        let total = top.from_top + length + to_bottom;
        let share = to_bottom as f32 / total.min(self.transition_length) as f32;
        // Zero if there is no distance at all.
        let share = f64::from(share).max(0.);
        self.beadings[bottom] = if share >= 1. {
            top.from_top += length;
            top
        } else {
            let bottom = &self.beadings[bottom].beading;
            mix_within(&top.beading, share, bottom, node.distance).into()
        };
    }

    /// `getOrCreateBeading()`: index of the beads at a node.
    fn beading_of(&mut self, node: usize) -> usize {
        if let Some(beading) = self.graph.nodes[node].beading {
            return beading;
        }
        if self.graph.nodes[node].beads == -1 {
            if let Some(beading) = self.nearest_beading(node) {
                return beading;
            }
            let distances = self.graph.around(node).0.into_iter();
            let distances = distances.map(|e| self.graph.to(e).distance + self.graph.length(e));
            let distance = distances.min().unwrap_or(i32::MAX);
            self.graph.nodes[node].beads = self.strategy.count(distance.wrapping_mul(2));
        }
        let n = &self.graph.nodes[node];
        self.set_beading(node, self.strategy.compute(n.distance * 2, n.beads));
        self.beadings.len() - 1
    }

    /// `getNearestBeading()`.
    fn nearest_beading(&self, node: usize) -> Option<usize> {
        let farther = |a: &(usize, i32), b: &(usize, i32)| a.1 > b.1;
        let mut queue = Vec::new();
        let push = |queue: &mut Vec<(usize, i32)>, edge, travelled: i32| {
            queue.push((edge, travelled + self.graph.length(edge)));
            push_heap(queue, &farther);
        };
        for edge in self.graph.around(node).0 {
            push(&mut queue, edge, 0);
        }
        for _ in 0..1000 {
            pop_heap(&mut queue, &farther);
            let (edge, distance) = queue.pop()?;
            if distance > scaled(0.1) {
                return None;
            }
            if let Some(beading) = self.graph.to(edge).beading {
                return Some(beading);
            }
            for next in self.graph.onwards(edge) {
                push(&mut queue, next, distance);
            }
        }
        None
    }

    /// `generateJunctions()`: where the beads cross the upward edges.
    fn place_junctions(&mut self) {
        for edge in self.graph.edge_order.clone() {
            let (from, to) = (self.graph.from(edge), self.graph.to(edge));
            let (start, end) = (to.distance, from.distance);
            if end >= start || (from.beads == to.beads && from.beads >= 0) {
                continue;
            }
            let (a, ab) = (to.p, from.p - to.p);
            let beading = self.beading_of(self.graph.edges[edge].to);
            let beading = &self.beadings[beading].beading;
            let locations = &beading.locations;
            let count = locations.len();
            let first = (count.max(1) - 1) / 2;
            let mut inset = (0..count.min(first + 1)).rev().find(|&i| locations[i] <= start + 1);
            // An odd bead may lie just outside of the range.
            let next = inset.map_or(0, |i| i + 1);
            let close = start + scaled(0.005);
            if next < count && locations[next] <= close && beading.thickness < close {
                inset = Some(next);
            }
            let junction = |i: usize| {
                let radius = locations[i];
                let share = i64::from(radius - start);
                let at_start = radius > start - scaled(0.005);
                let p = if at_start { a } else { a + scaled_by(ab, share, (end - start).into()) };
                Junction { p, w: beading.widths[i], inset: i }
            };
            let insets = (0..inset.map_or(0, |i| i + 1)).rev();
            let junctions = insets.take_while(|&i| locations[i] >= end).map(junction).collect();
            self.graph.edges[edge].junctions = junctions;
        }
    }

    /// `getQuadMaxRedgeTo()`: the edge of a quad that ends at its highest point.
    fn edge_to_peak(&self, start: usize) -> usize {
        let edges = &self.graph.edges;
        let mut max = -1;
        let mut out = start;
        let mut at = Some(start);
        while let Some(edge) = at {
            if self.graph.to(edge).distance > max {
                max = self.graph.to(edge).distance;
                out = edge;
            }
            at = edges[edge].next;
        }
        let level = self.graph.to(out).distance - scaled(0.005) < self.graph.from(out).distance;
        match edges[out].prev {
            Some(prev) if level && edges[out].next.is_none() => prev,
            _ => out,
        }
    }

    /// `connectJunctions()`: connects the junctions of both sides of every quad, along each
    /// outline in turn.
    fn connect(&mut self) {
        let mut starts = self.graph.edge_order.clone();
        starts.retain(|&edge| self.graph.edges[edge].prev.is_none());
        let mut starts = DenseSet::new(starts);
        let mut passed = HashSet::new();
        while let Some(&domain) = starts.values.first() {
            let mut start = domain;
            loop {
                starts.remove(start);
                self.connect_quad(start, start == domain, &mut passed);
                start = self.graph.next_unconnected(start);
                if start == domain {
                    break;
                }
            }
        }
    }

    fn connect_quad(&mut self, start: usize, is_first: bool, passed: &mut HashSet<usize>) {
        /// Those of `inner`, then those of the edge closer to the outline.
        fn join(inner: &[Junction], outer: Option<&[Junction]>) -> Vec<Junction> {
            let mut out = inner.to_vec();
            let outer = outer.unwrap_or(&[]);
            if let Some(first) = outer.first() {
                while out.last().is_some_and(|last| last.inset <= first.inset) {
                    out.pop();
                }
            }
            out.extend_from_slice(outer);
            out
        }
        let graph = &*self.graph;
        let edges = &graph.edges;
        let end = graph.last_of(start);
        let up = self.edge_to_peak(start);
        let Some(down) = edges[up].next else { return };
        let junctions = |edge: usize| &edges[edge].junctions[..];
        let from = join(junctions(up), edges[up].prev.map(junctions));
        let twin = |edge: usize| edges[edge].twin;
        let to = join(junctions(twin(down)), edges[down].next.map(|next| junctions(twin(next))));

        let count = from.len().min(to.len());
        let sides = [edges[start].to, edges[end].from];
        let after = edges[start].next;
        let mut segments = Vec::new();
        for i in 0..count {
            let pair = [from[from.len() - 1 - i], to[to.len() - 1 - i]];
            let is_odd = |side: usize| {
                let node = &graph.nodes[sides[side]];
                node.beads > 0
                    && node.beads % 2 == 1
                    && node.transition == 0.
                    && i == count - 1
                    && is_shorter(pair[side].p - node.p, scaled(0.005))
            };
            let odd = [is_odd(0), is_odd(1)];
            // The other side of the skeleton has the same middle bead.
            let single = odd == [true, true];
            if single && after.is_some_and(|next| passed.contains(&twin(next))) {
                continue;
            }
            let crossing = [0, 1].map(|side| odd[side] && graph.is_intersection(sides[side]));
            passed.extend(after);
            segments.push((pair, single, crossing));
        }
        for (pair, single, crossing) in segments {
            self.add_segment(pair, single, is_first, crossing);
        }
    }

    fn inset(&mut self, inset: usize) -> &mut Vec<ExtrusionLine> {
        if inset >= self.out.len() {
            self.out.resize_with(inset + 1, Vec::new);
        }
        &mut self.out[inset]
    }

    /// `addToolpathSegment()`: extends the last line of the inset if it ends here.
    fn add_segment(&mut self, [from, to]: [Junction; 2], is_odd: bool, new: bool, crossing: [bool; 2]) {
        if from == to {
            return;
        }
        let inset = from.inset;
        let lines = self.inset(inset);
        let near = |a: Junction, b: Junction| {
            is_shorter(a.p - b.p, scaled(0.01)) && (a.w - b.w).abs() < scaled(0.01)
        };
        if let Some(line) = lines.last_mut().filter(|line| !new && line.is_odd == is_odd)
            && let Some(&last) = line.junctions.last()
            && last.inset == inset
        {
            if near(last, from) && !crossing[0] {
                line.junctions.push(to);
                return;
            }
            if near(last, to) && !crossing[1] {
                line.junctions.push(from);
                return;
            }
        }
        lines.push(ExtrusionLine { inset, is_odd, is_closed: false, junctions: vec![from, to] });
    }

    /// `generateLocalMaximaSingleBeads()`: a small circle where a single bead has no length.
    fn fill_maxima(&mut self) {
        for node in self.graph.node_order.clone() {
            let Some(beading) = self.graph.nodes[node].beading else { continue };
            let widths = &self.beadings[beading].beading.widths;
            let inset = widths.len() / 2;
            if widths.len().is_multiple_of(2)
                || !self.graph.is_local_maximum(node, true)
                || self.graph.has_central_edge(node)
            {
                continue;
            }
            let w = widths[inset];
            let radius = (w / 8) as f32;
            let center = self.graph.nodes[node].p;
            let junction = |segment: i32| {
                let angle = (2. * PI / 6. * f64::from(segment)) as f32;
                let (x, y) = (radius * angle.cos(), radius * angle.sin());
                Junction { p: center + Point::lrint(x.into(), y.into()), w, inset }
            };
            let junctions = (0..6).map(junction).collect();
            let line = ExtrusionLine { inset, is_odd: true, is_closed: false, junctions };
            self.inset(inset).push(line);
        }
    }
}
