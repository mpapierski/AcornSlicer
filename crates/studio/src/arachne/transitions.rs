// SPDX-License-Identifier: AGPL-3.0-only
//! Where the skeleton is significant, how many beads it gets and where that number
//! changes: Bambu Studio v02.09.02.62, the transitioning part of
//! Arachne/SkeletalTrapezoidation.cpp (Ultimaker, Prusa Research, Bambu Lab and
//! contributors).
use super::beading::Strategy;
use super::graph::{End, Graph, Middle};
use super::{is_shorter, normal, scaled};

/// `transition_filter_dist`: transitions closer than this are dissolved.
const FILTER_DISTANCE: i32 = (100_f32 / clipper6::SCALING_FACTOR as f32) as i32;

struct Transitions<'a> {
    graph: &'a mut Graph,
    strategy: &'a Strategy,
    /// `allowed_filter_deviation`: how much dissolving may change the width of a bead.
    max_deviation: i32,
    ids: usize,
}

/// The steps of `generateToolpaths()` before `generateSegments()`.
pub(super) fn place(graph: &mut Graph, strategy: &Strategy, max_deviation: i32) {
    let mut steps = Transitions { graph, strategy, max_deviation, ids: 0 };
    steps.mark_central();
    steps.count_beads();
    steps.fill_gaps();
    steps.place_middles();
    steps.filter_middles();
    steps.place_ends();
    steps.split_edges();
}

/// Direction and extent of one half of a transition.
#[derive(Clone, Copy)]
struct Half {
    lower: i32,
    length: i32,
    /// How far the transition is at its end: 0 or 1.
    end_rest: f64,
}

impl Transitions<'_> {
    /// `updateIsCentral()`: an edge is significant where the outline opens slowly.
    fn mark_central(&mut self) {
        let min_distance = self.strategy.transition_thickness(0) / 2;
        let cap = (self.strategy.transitioning_angle * 0.5).sin() as f32;
        for &edge in &self.graph.edge_order.clone() {
            let e = &self.graph.edges[edge];
            let (from, to) = (self.graph.from(edge).distance, self.graph.to(edge).distance);
            let central = self.graph.edges[e.twin].central.unwrap_or_else(|| {
                !e.rib
                    && from.max(to) >= min_distance
                    && ((to - from).abs() as f32) < self.graph.length(edge) as f32 * cap
            });
            self.graph.edges[edge].central = Some(central);
        }
    }

    /// `updateBeadCount()`.
    fn count_beads(&mut self) {
        let central = |&edge: &usize| self.graph.is_central(edge);
        let mut nodes: Vec<_> = self.graph.edge_order.iter().copied().filter(central).collect();
        nodes.iter_mut().for_each(|edge| *edge = self.graph.edges[*edge].to);
        let maximum = |&node: &usize| self.graph.is_local_maximum(node, false);
        nodes.extend(self.graph.node_order.iter().copied().filter(maximum));
        for node in nodes {
            let node = &mut self.graph.nodes[node];
            node.beads = self.strategy.count(node.distance * 2);
        }
    }

    /// `filterNoncentralRegions()`: joins central regions over short gaps.
    fn fill_gaps(&mut self) {
        for edge in self.graph.edge_order.clone() {
            if self.graph.is_end_of_central(edge) {
                self.fill_gap(edge, self.graph.to(edge).beads, 0);
            }
        }
    }

    fn fill_gap(&mut self, edge: usize, beads: i32, travelled: i32) -> bool {
        let distance = self.graph.to(edge).distance;
        let up = self.graph.onwards(edge).into_iter().find(|&next| {
            let (from, to) = (self.graph.from(next), self.graph.to(next));
            to.distance >= distance || is_shorter(to.p - from.p, scaled(0.01))
        });
        let Some(next) = up else { return false };
        let travelled = travelled + self.graph.length(next);
        let there = self.graph.to(next).beads;
        let fill = if there == beads {
            true
        } else if there < 0 {
            self.fill_gap(next, beads, travelled)
        } else {
            travelled < scaled(0.4) && (there - beads).abs() == 1
        };
        if fill {
            self.graph.set_central(next, true);
            let count = self.strategy.count(self.graph.to(next).distance * 2);
            let node = self.graph.to_mut(next);
            node.beads = count;
            node.transition = 0.;
        }
        fill
    }

    /// `generateTransitionMids()`.
    fn place_middles(&mut self) {
        for &edge in &self.graph.edge_order.clone() {
            let (from, to) = (self.graph.from(edge), self.graph.to(edge));
            if !self.graph.is_central(edge) || from.distance >= to.distance {
                continue;
            }
            let (start, end) = (from.distance, to.distance);
            let length = i64::from(self.graph.length(edge));
            for lower in from.beads..to.beads {
                let radius = self.strategy.transition_thickness(lower) / 2;
                let radius = if radius > end { end } else { radius.max(start) };
                let pos = (length * i64::from(radius - start) / i64::from(end - start)) as i32;
                self.ids += 1;
                let middle = Middle { id: self.ids, pos, lower, radius };
                self.graph.edges[edge].middles.push(middle);
            }
        }
    }

    /// `filterTransitionMids()`: removes transitions that are undone soon after, and those
    /// that do not fit before the central region ends.
    fn filter_middles(&mut self) {
        for edge in self.graph.edge_order.clone() {
            let length = self.graph.length(edge);
            let twin = self.graph.edges[edge].twin;
            let Some(&last) = self.graph.edges[edge].middles.last() else { continue };
            let near = self.nearby(edge, &last, length - last.pos, true);
            let mut dissolve = !near.is_empty();
            for middle in near {
                if let Some(last) = self.graph.edges[edge].middles.last().copied() {
                    self.dissolve_region(edge, last.lower + 1, last.lower);
                }
                self.remove_middle(middle);
            }
            let Some(&last) = self.graph.edges[edge].middles.last() else { continue };
            let share = 1. - f64::from(self.strategy.transition_anchor(last.lower));
            let half = (share * f64::from(self.strategy.transitioning_length(last.lower))) as i32;
            dissolve |= self.ends_within(edge, length - last.pos, half, last.lower);
            if dissolve {
                self.graph.edges[edge].middles.pop();
            }

            let Some(&first) = self.graph.edges[edge].middles.first() else { continue };
            let near = self.nearby(twin, &first, first.pos, false);
            let mut dissolve = !near.is_empty();
            for middle in near {
                if let Some(first) = self.graph.edges[edge].middles.first().copied() {
                    self.dissolve_region(twin, first.lower, first.lower + 1);
                }
                self.remove_middle(middle);
            }
            let Some(&first) = self.graph.edges[edge].middles.first() else { continue };
            let anchor = self.strategy.transition_anchor(first.lower);
            let half = (anchor * self.strategy.transitioning_length(first.lower) as f32) as i32;
            dissolve |= self.ends_within(twin, first.pos, half, first.lower + 1);
            if dissolve {
                self.graph.edges[edge].middles.remove(0);
            }
        }
    }

    fn remove_middle(&mut self, (edge, id): (usize, usize)) {
        self.graph.edges[edge].middles.retain(|middle| middle.id != id);
    }

    /// `dissolveNearbyTransitions()`: transitions back to where `origin` came from, if
    /// every way onwards has one within the filter distance.
    fn nearby(&self, start: usize, origin: &Middle, travelled: i32, up: bool) -> Vec<(usize, usize)> {
        if travelled > FILTER_DISTANCE {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut dissolve = true;
        for edge in self.graph.onwards(start) {
            if !self.graph.is_central(edge) {
                continue;
            }
            let length = self.graph.length(edge);
            let aligned = self.graph.is_upward(edge);
            let upward = if aligned { edge } else { self.graph.edges[edge].twin };
            let deviation = (origin.radius - self.graph.from(edge).distance).abs() * 2;
            // Either the middle bead takes all of it or two beads share it.
            let odd = (origin.lower % 2 != 0) == up;
            if (if odd { deviation } else { deviation / 2 }) > self.max_deviation {
                dissolve = false;
            }
            if !dissolve {
                continue;
            }
            let found = out.len();
            for middle in &self.graph.edges[upward].middles {
                let pos = if aligned { middle.pos } else { length - middle.pos };
                if travelled + pos < FILTER_DISTANCE && middle.lower == origin.lower {
                    out.push((upward, middle.id));
                }
            }
            if out.len() == found {
                let further = self.nearby(edge, origin, travelled + length, up);
                if further.is_empty() {
                    return Vec::new();
                }
                out.extend(further);
            }
        }
        if dissolve { out } else { Vec::new() }
    }

    /// `dissolveBeadCountRegion()`.
    fn dissolve_region(&mut self, edge: usize, from: i32, to: i32) {
        if self.graph.to(edge).beads != from {
            return;
        }
        self.graph.to_mut(edge).beads = to;
        for next in self.graph.onwards(edge) {
            if self.graph.is_central(next) {
                self.dissolve_region(next, from, to);
            }
        }
    }

    /// `filterEndOfCentralTransition()`: whether the central region ends before `max`; if
    /// so, it gets `beads` all the way.
    fn ends_within(&mut self, edge: usize, travelled: i32, max: i32, beads: i32) -> bool {
        if travelled > max {
            return false;
        }
        let mut is_end = true;
        let mut dissolve = false;
        for next in self.graph.onwards(edge) {
            if self.graph.is_central(next) {
                let travelled = travelled + self.graph.length(next);
                dissolve |= self.ends_within(next, travelled, max, beads);
                is_end = false;
            }
        }
        dissolve |= is_end && travelled < max;
        if dissolve {
            self.graph.to_mut(edge).beads = beads;
        }
        dissolve
    }

    /// `generateAllTransitionEnds()`.
    fn place_ends(&mut self) {
        for edge in self.graph.edge_order.clone() {
            for Middle { pos, lower, .. } in self.graph.edges[edge].middles.clone() {
                let length = self.strategy.transitioning_length(lower);
                let anchor = self.strategy.transition_anchor(lower);
                let rest = f64::from(anchor);
                let start = self.graph.length(edge) - pos;
                let down = Half { lower, length: (anchor * length as f32) as i32, end_rest: 0. };
                self.place_end(self.graph.edges[edge].twin, start, start + down.length, rest, down);
                let share = (1. - rest) * f64::from(length);
                let up = Half { lower, length: share as i32, end_rest: 1. };
                self.place_end(edge, pos, pos + up.length, rest, up);
            }
        }
    }

    /// `generateTransitionEnd()`: walks on from `start` until the transition is complete.
    /// Returns whether it only led down.
    fn place_end(&mut self, edge: usize, start: i32, end: i32, start_rest: f64, half: Half) -> bool {
        let length = self.graph.length(edge);
        let going_up = half.end_rest > start_rest;
        if !self.graph.is_central(edge) {
            return false;
        }
        if end <= length {
            let upward = self.graph.is_upward(edge);
            let (target, pos) =
                if upward { (edge, end) } else { (self.graph.edges[edge].twin, length - end) };
            let new = End { pos, lower: half.lower, is_lower: half.end_rest == 0. };
            let ends = &mut self.graph.edges[target].ends;
            let first = ends.first().is_none_or(|first| pos < first.pos);
            ends.insert(if first { 0 } else { ends.len() }, new);
            return false;
        }
        let over = end - length;
        let rest = half.end_rest
            - (start_rest - half.end_rest) * f64::from(over) / f64::from(start - end);
        let rest = rest as f32;
        let mut onwards = self.graph.onwards(edge);
        onwards.retain(|&next| self.graph.is_central(next));
        let fork = onwards.len() > 1;
        let mut only_down = true;
        let mut walked = false;
        for next in onwards {
            // Of a fork on the way up, leave out the ways that lead down again.
            if fork && going_up && self.leads_down(next, 0, over + half.length, half.lower) {
                continue;
            }
            only_down &= self.place_end(next, 0, over, rest.into(), half);
            walked = true;
        }
        if !going_up || (walked && !only_down) {
            let node = self.graph.to_mut(edge);
            node.transition = rest;
            node.beads = half.lower;
        }
        only_down
    }

    /// `isGoingDown()`.
    fn leads_down(&self, edge: usize, travelled: i32, max: i32, lower: i32) -> bool {
        let (from, to) = (self.graph.from(edge), self.graph.to(edge));
        if to.distance == 0 {
            return true;
        }
        if to.beads > lower + 1 {
            return false;
        }
        let up = to.distance >= from.distance;
        let length = self.graph.length(edge);
        let upward = if up { edge } else { self.graph.edges[edge].twin };
        let middles = &self.graph.edges[upward].middles;
        if let Some(middle) = if up { middles.first() } else { middles.last() } {
            let pos = if up { middle.pos } else { length - middle.pos };
            if middle.lower == lower && pos + travelled < max {
                return true;
            }
        }
        if travelled + length > max {
            return false;
        }
        if to.beads <= lower && !(to.beads == lower && to.transition > 0.) {
            return true;
        }
        let mut onwards = self.graph.onwards(edge);
        onwards.retain(|&next| self.graph.is_central(next));
        !onwards.is_empty()
            && onwards.into_iter().all(|next| self.leads_down(next, travelled + length, max, lower))
    }

    /// `applyTransitions()`: a node with a rib at every end of a transition.
    fn split_edges(&mut self) {
        let order = self.graph.edge_order.clone();
        for &edge in &order {
            let twin = self.graph.edges[edge].twin;
            let length = self.graph.length(edge);
            let ends = std::mem::take(&mut self.graph.edges[twin].ends);
            let turned = ends.into_iter().map(|end| End { pos: length - end.pos, ..end });
            self.graph.edges[edge].ends.extend(turned);
        }
        for edge in order {
            let mut ends = std::mem::take(&mut self.graph.edges[edge].ends);
            ends.sort_by_key(|end| end.pos);
            let length = self.graph.length(edge);
            let [from, to] = [self.graph.edges[edge].from, self.graph.edges[edge].to];
            let [a, b] = [from, to].map(|node| self.graph.nodes[node].p);
            let mut last = edge;
            for end in ends {
                let beads = if end.is_lower { end.lower } else { end.lower + 1 };
                let snap = scaled(0.02);
                let close = if end.pos < length / 2 { from } else { to };
                let close = &mut self.graph.nodes[close];
                if (end.pos < snap || end.pos > length - snap) && close.beads == beads {
                    close.transition = 0.;
                    continue;
                }
                last = self.graph.insert_node(last, a + normal(b - a, end.pos), beads);
            }
        }
    }
}
