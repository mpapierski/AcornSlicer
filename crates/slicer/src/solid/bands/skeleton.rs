// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, Arachne/SkeletalTrapezoidation.cpp.
//! A finite medial edge and its two boundary sites describe the two
//! trapezoids sharing that edge. Keep vertex identity until sampling the
//! ribs. Rounding the diagram first can connect opposite sides of a hole.
use super::spacing::{Bead, Strategy};
use crate::{Point, Regions, Segment, geometry};
use boostvoronoi::{
    diagram::Cell,
    prelude::{Builder, BvError},
};
use glam::DVec2;
use std::collections::BTreeMap;

fn xy(p: Point) -> DVec2 {
    DVec2::new(p[0] as f64, p[1] as f64)
}
pub(super) fn snap(p: DVec2) -> Point {
    [p.x.round() as i64, p.y.round() as i64]
}

#[derive(Clone, Copy)]
pub(super) struct Site {
    order: SiteOrder,
    cell: usize,
    a: DVec2,
    b: DVec2,
}

#[derive(Clone, Copy, Debug, Default)]
struct SiteOrder {
    body: usize,
    end: usize,
}

// SkeletalTrapezoidation::transferEdge and makeRib prepend each
// half-edge. The last inward rib of the final segment cell is the first
// quad start in connectJunctions. Its quad ends on the boundary and can
// carry even insets, but never an odd centre bead. getNextUnconnected
// then walks the preceding sites before returning to the rest of that
// seed cell. Reserve one rank for its terminal quad on each boundary.
fn domain_order(
    domains: &[std::ops::Range<usize>],
    seeds: impl Iterator<Item = usize>,
) -> Vec<SiteOrder> {
    let count = domains.last().map_or(0, |r| r.end);
    let mut order = vec![SiteOrder::default(); count];
    let mut rank = 0;
    for seed in seeds {
        if order[seed].body != 0 {
            continue;
        }
        let ring = &domains[domains.partition_point(|r| r.end <= seed)];
        let first = rank;
        for j in (ring.start..seed).rev().chain((seed..ring.end).rev()) {
            rank += 1;
            order[j] = SiteOrder {
                body: rank,
                end: rank,
            };
        }
        order[seed].end = first;
        rank += 1;
    }
    order
}

impl Site {
    fn new(cell: &Cell, sites: &[Segment], order: &[SiteOrder]) -> Self {
        let index = cell.source_index().usize();
        let order = order[index];
        let sweep = cell.id().usize();
        let [a, b] = sites[index].map(xy);
        if cell.contains_segment() {
            Self {
                a,
                b,
                order,
                cell: sweep,
            }
        } else {
            let p = if cell.contains_segment_startpoint() {
                a
            } else {
                b
            };
            Self {
                a: p,
                b: p,
                order,
                cell: sweep,
            }
        }
    }

    // Studio walks opposite our material-left rings. Only a section
    // reaching this segment's first endpoint belongs to the last quad.
    // If that quad ends before this inset, the normal site order wins.
    pub fn visit_order(self, low: &Node, odd: bool) -> usize {
        if !odd && self.a != self.b && low.p == self.a {
            self.order.end
        } else {
            self.order.body
        }
    }

    // makeRib projects the rounded Voronoi vertex on the native grid.
    // The projected foot is truncated (Line.hpp:102), not rounded.
    pub fn rib_foot(self, vertex: [i64; 2]) -> [i64; 2] {
        let scale = geometry::FinePolygons::UNITS_PER_UM as f64;
        let native = Self {
            a: self.a * scale,
            b: self.b * scale,
            ..self
        };
        native.projection(xy(vertex)).to_array().map(|x| x as i64)
    }

    pub fn projection(self, p: DVec2) -> DVec2 {
        let v = self.b - self.a;
        if v == DVec2::ZERO {
            return self.a;
        }
        self.a + v * ((p - self.a).dot(v) / v.length_squared()).clamp(0., 1.)
    }
}

pub(super) struct Node {
    pub p: DVec2,
    pub radius: f64,
    pub beads: Vec<Bead>,
    pub central: bool,
    pub maximum: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Edge {
    pub ends: [usize; 2],
    pub sites: [Site; 2],
    pub central: bool,
}

#[derive(Default)]
pub(super) struct Skeleton {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

// A pair of opposite transitions along central edges may be several
// bead widths apart. WallToolPaths.cpp:517–518 limits the walk itself
// independently of the tolerance on the width of each replacement bead.
const FILTER_DISTANCE_UM: f64 = 100_000.;

impl Skeleton {
    fn add(&mut self, p: DVec2, site: Site) -> usize {
        let id = self.nodes.len();
        self.nodes.push(Node {
            p,
            radius: p.distance(site.projection(p)),
            beads: vec![],
            central: false,
            maximum: true,
        });
        id
    }

    // Discretize the parabolic bisector in its directrix coordinates.
    // Preserve the upstream one-sided treatment of short shoulders.
    fn samples(a: DVec2, b: DVec2, [left, right]: [Site; 2]) -> Vec<DVec2> {
        const STEP: f64 = 800.;
        let (point, other) = if left.a == left.b {
            (left.a, right)
        } else if right.a == right.b {
            (right.a, left)
        } else {
            return vec![];
        };
        let both_points = other.a == other.b;
        let delta = if both_points {
            other.a - point
        } else {
            other.b - other.a
        };
        let unit = delta.normalize_or_zero();
        let axis = if both_points { unit.perp() } else { unit };
        let origin = if both_points {
            (point + other.a) / 2.
        } else {
            other.a + axis * (point - other.a).dot(axis)
        };
        let height = point.distance(origin);
        if height < 1e-6 {
            return vec![];
        }
        let normal = (point - origin) / height;
        let x0 = (a - origin).dot(axis);
        let x1 = (b - origin).dot(axis);
        // transferEdge only discretizes the first half-edge in the cell
        // sweep. The twin reuses the same samples in reverse. For a point
        // and a segment, VoronoiUtils::discretize_parabola rounds the
        // projected span to a number of intervals. With two point sites
        // SkeletalTrapezoidation::discretize rounds up to an even count.
        let mut n = ((x1 - x0).abs() / STEP).round() as usize;
        if both_points {
            n += n % 2;
        }
        let mut cuts: Vec<_> = (1..n)
            .map(|i| x0 + (x1 - x0) * i as f64 / n as f64)
            .collect();
        let angle = 5_f64.to_radians();
        let tangent = height
            * if both_points {
                angle.tan()
            } else {
                angle.atan()
            };
        let direction = (x1 - x0).signum();
        // The entering marker is emitted before the first interior step
        // beyond it. The apex and exit marker may also precede the end.
        let entry = -direction * tangent;
        if (entry - x0) * direction > 0.
            && cuts.last().is_some_and(|x| (x - entry) * direction > 0.)
        {
            cuts.push(entry);
        }
        if !both_points && x0 * x1 < 0. {
            cuts.push(0.);
        }
        if x0 * direction < tangent && tangent < x1 * direction {
            cuts.push(direction * tangent);
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        if x1 < x0 {
            cuts.reverse();
        }
        cuts.into_iter()
            .map(|x| {
                let y = if both_points {
                    0.
                } else {
                    (x * x + height * height) / (2. * height)
                };
                origin + axis * x + normal * y
            })
            .collect()
    }

    pub fn build(island: &Regions, s: Strategy) -> Result<Self, BvError> {
        let mut sites = Vec::new();
        let mut domains = Vec::with_capacity(island.len());
        for ring in island {
            let first = sites.len();
            sites.extend(geometry::edges(ring).filter(|[a, b]| a != b));
            domains.push(first..sites.len());
        }
        let diagram = Builder::<i64>::default()
            .with_segments(sites.iter().map(|&[[x, y], [u, v]]| [x, y, u, v]))?
            .build()?;
        let seeds = diagram
            .cells()
            .iter()
            .rev()
            .filter(|c| c.contains_segment())
            .map(|c| c.source_index().usize());
        let order = domain_order(&domains, seeds);
        let mut graph = Self::default();
        let mut vertices = BTreeMap::new();
        for e in diagram.edges().iter().filter(|e| e.is_primary()) {
            let twin = diagram.edge(e.twin()?)?;
            if e.id() > twin.id() {
                continue;
            }
            let (Some(a), Some(b)) = (e.vertex0(), twin.vertex0()) else {
                continue;
            };
            let coordinates = |id| -> Result<_, BvError> {
                let v = diagram.vertex(id)?;
                Ok(DVec2::new(v.x(), v.y()))
            };
            let (p, q) = (coordinates(a)?, coordinates(b)?);
            let side = [
                Site::new(diagram.cell(e.cell()?)?, &sites, &order),
                Site::new(diagram.cell(twin.cell()?)?, &sites, &order),
            ];
            // A primary edge cannot cross the boundary. Test the endpoint
            // with larger clearance so rounding at an acute tip is harmless.
            let inside = if p.distance_squared(side[0].projection(p))
                > q.distance_squared(side[0].projection(q))
            {
                p
            } else {
                q
            };
            let probe = snap(inside);
            if !geometry::contains(&island[0], probe)
                || island[1..]
                    .iter()
                    .any(|hole| geometry::contains(hole, probe))
            {
                continue;
            }
            let mut last = *vertices
                .entry(a.usize())
                .or_insert_with(|| graph.add(p, side[0]));
            let end = *vertices
                .entry(b.usize())
                .or_insert_with(|| graph.add(q, side[0]));
            let samples = if side[0].cell < side[1].cell {
                Self::samples(p, q, side)
            } else {
                let mut reversed = Self::samples(q, p, side);
                reversed.reverse();
                reversed
            };
            for point in samples {
                let next = graph.add(point, side[0]);
                graph.link(last, next, side, s);
                last = next;
            }
            graph.link(last, end, side, s);
        }
        Ok(graph)
    }

    fn link(&mut self, a: usize, b: usize, sites: [Site; 2], s: Strategy) {
        let distance = self.nodes[a].p.distance(self.nodes[b].p);
        if distance < 1e-6 {
            return;
        }
        let (ra, rb) = (self.nodes[a].radius, self.nodes[b].radius);
        // WallToolPaths uses generateToolpaths with filter_outermost_central_edges
        // disabled. A shallow bisector may start on the boundary. The 0 → 1
        // transition clips its bead at the minimum feature inside the tip.
        let central = ra.max(rb) * 2. >= s.min_feature
            && (ra - rb).abs() < distance * 5_f64.to_radians().sin();
        self.nodes[a].central |= central;
        self.nodes[b].central |= central;
        self.nodes[a].maximum &= ra >= rb;
        self.nodes[b].maximum &= rb >= ra;
        self.edges.push(Edge {
            ends: [a, b],
            sites,
            central,
        });
    }

    // filterNoncentralRegions. A bend may have a steep piece between two
    // nearly parallel stretches. Follow it uphill to the next central
    // edge or peak. Studio allows a one-bead change only over short gaps.
    fn restore_central(&mut self, s: Strategy) {
        // SkeletalTrapezoidation.cpp:750–792, Point.hpp:349. Even a
        // descending shoulder may continue the walk within a thin waist.
        // Compare snapped endpoints with scaled<coord_t>(0.01).
        const GRID: f64 = geometry::FinePolygons::UNITS_PER_UM as f64;
        const SHORT: i64 = (0.01 / (0.001 / GRID)) as i64;
        let short = |a: DVec2, b: DVec2| {
            (a * GRID).round().distance_squared((b * GRID).round()) <= (SHORT * SHORT) as f64
        };
        let count = |node: &Node| s.count(node.radius * 2.);
        let mut uphill = vec![Vec::new(); self.nodes.len()];
        let mut incoming = vec![0; self.nodes.len()];
        for (i, e) in self.edges.iter().enumerate() {
            let [a, b] = e.ends;
            if e.central {
                incoming[a] += 1;
                incoming[b] += 1;
                // filterNoncentralRegions starts at the *next* half-edge.
                // The incoming central edge can also lead uphill from a
                // local minimum. It is never a second continuation.
                continue;
            }
            for (p, q) in [(a, b), (b, a)] {
                let (from, to) = (&self.nodes[p], &self.nodes[q]);
                if from.radius < to.radius
                    || (count(from) == 0
                        && count(to) == 0
                        && (from.radius == to.radius || short(from.p, to.p)))
                {
                    uphill[p].push((i, q));
                }
            }
        }
        let mut track = vec![];
        let mut seen = vec![usize::MAX; self.nodes.len()];
        for (a, degree) in incoming.into_iter().enumerate() {
            if degree != 1 {
                continue;
            }
            let origin = count(&self.nodes[a]);
            let mut here = a;
            let mut length = 0.;
            track.clear();
            // Level and short edges may be traversable in both directions.
            // Exclude the incoming twin and stop at cycles or ambiguous forks.
            let mut previous = None;
            loop {
                seen[here] = a;
                let mut next = uphill[here].iter().filter(|&&(i, _)| Some(i) != previous);
                let Some(&(edge, b)) = next.next() else { break };
                if next.next().is_some()
                    || self.edges[edge].central
                    || seen[b] == a
                    || self.nodes[b].radius == 0.
                    || (origin == 0 && count(&self.nodes[b]) != 0)
                {
                    break;
                }
                previous = Some(edge);
                track.push((edge, b));
                length += self.nodes[here].p.distance(self.nodes[b].p);
                if self.nodes[b].central || self.nodes[b].maximum {
                    let change = origin.abs_diff(count(&self.nodes[b]));
                    if change == 0 || (length < 400. && change == 1) {
                        for &(i, q) in &track {
                            self.edges[i].central = true;
                            self.nodes[q].central = true;
                        }
                    }
                    break;
                }
                here = b;
            }
        }
    }

    // SkeletalTrapezoidation::filterTransitionMids. The two sides of a
    // transition compete with other local extrema. Visit the upward half
    // edges in reverse cell order and try the high side before the low.
    fn counts(&self, s: Strategy) -> Vec<usize> {
        let thickness = |i: usize| self.nodes[i].radius * 2.;
        let mut counts: Vec<usize> = (0..self.nodes.len())
            .map(|i| s.count(thickness(i)))
            .collect();
        let mut adjacent = vec![vec![]; counts.len()];
        let mut origins = vec![];
        for e in self.edges.iter().filter(|e| e.central) {
            let [a, b] = e.ends;
            adjacent[a].push(b);
            adjacent[b].push(a);
            // Keep multiple thresholds on one edge.
            if counts[a].abs_diff(counts[b]) != 1 {
                continue;
            }
            let reverse = counts[a] > counts[b];
            let (low, high) = if reverse { (b, a) } else { (a, b) };
            let site = e.sites[usize::from(reverse)];
            let position = (self.nodes[low].p - site.a).dot(site.b - site.a);
            origins.push((site.cell, position, low, high));
        }
        origins.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.total_cmp(&b.1)));

        // dissolveNearbyTransitions must reach the same threshold on
        // *every* central arm. Carry each arm's distance from the origin
        // independently. A dead end, cycle or different count blocks the
        // whole replacement. Change counts only after the entire walk.
        let mut seen = vec![false; counts.len()];
        let mut walk = Vec::new();
        for (_, _, low, high) in origins {
            if counts[high] != counts[low] + 1 {
                continue;
            }
            let threshold = s.threshold(counts[low]);
            let [before, after] = s.transition(counts[low]);
            let distance_to_mid = |a: usize, b: usize| {
                let fraction = (threshold - thickness(a)) / (thickness(b) - thickness(a));
                self.nodes[a].p.distance(self.nodes[b].p) * fraction.clamp(0., 1.)
            };
            for (prev, start, half_length) in [(low, high, after), (high, low, before)] {
                let from = counts[start];
                let to = counts[prev];
                // A zero-count waist must return to one bead on every arm.
                // Preserve isolated printable peaks and unpaired tip caps.
                if to == 0 {
                    continue;
                }
                // Only one centre bead, or the innermost pair, can
                // absorb the difference with wall_distribution_count=1.
                let allowed = 0.25 * s.nozzle * if to % 2 == 1 { 1. } else { 2. };
                let mut paired = true;
                let mut cap = from != 0;
                walk.push((prev, start, distance_to_mid(start, prev)));
                seen[start] = true;
                let mut at = 0;
                while at < walk.len() && (paired || cap) {
                    let (parent, a, distance) = walk[at];
                    at += 1;
                    if distance >= FILTER_DISTANCE_UM
                        || s.layout(thickness(a), to).iter().any(|b| b.width <= 0.)
                    {
                        paired = false;
                        cap = false;
                        break;
                    }
                    paired &= (thickness(a) - threshold).abs() <= allowed;
                    // filterEndOfCentralTransition uses the distance to
                    // the terminal rib, independent of the width check.
                    cap &= distance < half_length;
                    if adjacent[a].len() == 1 {
                        paired = false;
                    }
                    for &b in &adjacent[a] {
                        if b == parent {
                            continue;
                        }
                        if seen[b] {
                            paired = false;
                            cap = false;
                            break;
                        }
                        if counts[b] == from {
                            let length = self.nodes[a].p.distance(self.nodes[b].p);
                            seen[b] = true;
                            walk.push((a, b, distance + length));
                        } else {
                            cap = false;
                            paired &= counts[b] == to
                                && distance + distance_to_mid(a, b) < FILTER_DISTANCE_UM;
                        }
                    }
                }
                for (_, i, _) in walk.drain(..) {
                    seen[i] = false;
                    if paired || cap {
                        counts[i] = to;
                    }
                }
                if paired || cap {
                    break;
                }
            }
        }
        counts
    }

    // Add paired transition ribs at a change in count, measured along the
    // bisector. Each side of an odd-to-even split meets the same single
    // centreline at its lower end. A new odd line starts at the upper end.
    fn transitions(&mut self, s: Strategy, counts: &[usize]) {
        for edge in std::mem::take(&mut self.edges) {
            let [mut a, mut b] = edge.ends;
            if self.nodes[a].radius > self.nodes[b].radius {
                std::mem::swap(&mut a, &mut b);
            }
            let (low, high) = (&self.nodes[a], &self.nodes[b]);
            let (x, y) = (low.radius * 2., high.radius * 2.);
            let (n, m) = (counts[a], counts[b]);
            if !edge.central || n == m {
                self.edges.push(Edge {
                    ends: [a, b],
                    ..edge
                });
                continue;
            }
            let (start, end) = (low.p, high.p);
            let distance = start.distance(end);
            let mut last = a;
            for k in n..m {
                let mid = distance * (s.threshold(k) - x) / (y - x);
                let [before, after] = s.transition(k);
                for (d, count) in [(mid - before, k), (mid + after, k + 1)] {
                    if d < 1. || d > distance - 1. {
                        continue;
                    }
                    let p = start.lerp(end, d / distance);
                    let i = self.add(p, edge.sites[0]);
                    let v = &mut self.nodes[i];
                    v.central = true;
                    v.beads = s.layout(2. * v.radius, count);
                    self.edges.push(Edge {
                        ends: [last, i],
                        ..edge
                    });
                    last = i;
                }
            }
            self.edges.push(Edge {
                ends: [last, b],
                ..edge
            });
        }
    }

    pub fn distribute(&mut self, s: Strategy) {
        self.restore_central(s);
        let counts = self.counts(s);
        self.transitions(s, &counts);
        for (node, count) in self.nodes.iter_mut().zip(counts) {
            if node.central || node.maximum {
                node.beads = s.layout(node.radius * 2., count);
            }
        }
        // Non-central ribs (corners and caps) inherit a layout from above.
        // Clipping the offsets at their local radius gives intersecting
        // tracks a common endpoint instead of one more bead in a corner.
        let mut descending: Vec<_> = self
            .edges
            .iter()
            .filter(|e| !e.central)
            .map(|e| e.ends)
            .collect();
        descending.sort_by(|a, b| self.nodes[b[1]].radius.total_cmp(&self.nodes[a[1]].radius));
        for [low, high] in descending {
            if self.nodes[low].radius > 0. && self.nodes[low].beads.is_empty() {
                self.nodes[low].beads = self.nodes[high].beads.clone();
            }
        }
    }
}

#[test]
fn terminal_quad_starts_each_boundary_but_its_cell_finishes_the_walk() {
    // The second contour appears first in the reverse cell sweep.
    // Its closing site cannot lead the first central edge.
    let seeds = [6, 1, 3, 2, 4, 0, 5].into_iter();
    let order: [SiteOrder; 7] = domain_order(&[0..4, 4..7], seeds).try_into().unwrap();
    assert_eq!(order.map(|s| s.body), [5, 8, 7, 6, 2, 1, 3]);
    assert_eq!(order.map(|s| s.end), [5, 4, 7, 6, 2, 1, 0]);
}

#[test]
fn paired_transitions_use_along_edge_distance_and_per_bead_tolerance() {
    let strategy = Strategy::new(
        crate::bead::Line {
            width_um: 420,
            pitch_um: 377,
        },
        400,
    );
    let counts = |span: i64, outer: i64, middle: i64| {
        let site = Site {
            a: DVec2::ZERO,
            b: xy([span + 4000, 0]),
            order: SiteOrder::default(),
            cell: 0,
        };
        let mut graph = Skeleton::default();
        for (x, w) in [
            (0, outer),
            (2000, middle),
            (2000 + span, middle),
            (4000 + span, outer),
        ] {
            let i = graph.add(xy([x, w / 2]), site);
            if i > 0 {
                graph.link(i - 1, i, [site, site], strategy);
            }
        }
        graph.counts(strategy)
    };
    // Two beads through a shallow waist, or one through a small bulge.
    assert_eq!(counts(3000, 660, 590), [2, 2, 2, 2]);
    assert_eq!(counts(3000, 590, 660), [1, 1, 1, 1]);
    // The full path between the interpolated transition locations counts.
    assert_eq!(counts(100_000, 660, 590), [2, 1, 1, 2]);
    // A deviation over the limit on either bead preserves both transitions.
    assert_eq!(counts(3000, 660, 400), [2, 1, 1, 2]);
    assert_eq!(counts(3000, 590, 760), [1, 2, 2, 1]);
}

#[test]
fn subminimum_waist_filters_paired_ribs_without_bridging_it() {
    let strategy = Strategy::new(
        crate::bead::Line {
            width_um: 420,
            pitch_um: 377,
        },
        400,
    );
    let site = Site {
        a: DVec2::ZERO,
        b: xy([5000, 0]),
        order: SiteOrder::default(),
        cell: 0,
    };
    let waist = |dx: i64| {
        let mut graph = Skeleton::default();
        for p in [[0, 70], [1000, 40], [1000 + dx, 38], [2000, 44], [3000, 70]] {
            let i = graph.add(xy(p), site);
            if i > 0 {
                graph.link(i - 1, i, [site, site], strategy);
            }
        }
        graph.restore_central(strategy);
        graph
    };
    // Both central ends have zero beads, so the 400 µm change limit
    // does not apply. Enter the waist over a short descending shoulder.
    let mut paired = waist(5);
    assert!(paired.edges.iter().all(|e| e.central));
    assert_eq!(paired.counts(strategy), [1; 5]);
    paired.distribute(strategy);
    assert_eq!(paired.nodes.len(), 5);
    assert!(paired.nodes[1..4].iter().all(|n| n.beads.is_empty()));
    assert_eq!(paired.nodes[0].beads.len(), 1);
    assert_eq!(paired.nodes[4].beads.len(), 1);

    // A longer descent from either side leaves the two tip caps separate.
    let mut separate = waist(10);
    assert_eq!(separate.counts(strategy), [1, 0, 0, 0, 1]);
    separate.distribute(strategy);
    assert_eq!(separate.nodes.len(), 9);
}

#[test]
fn a_zero_count_fork_needs_a_printable_return_on_every_arm() {
    let strategy = Strategy::new(
        crate::bead::Line {
            width_um: 420,
            pitch_um: 377,
        },
        400,
    );
    let site = Site {
        a: DVec2::ZERO,
        b: DVec2::ZERO,
        order: SiteOrder::default(),
        cell: 0,
    };
    let counts = |widths: &[i64]| {
        let mut graph = Skeleton::default();
        for (i, &width) in widths.iter().enumerate() {
            let at = [[0, 0], [-4000, 0], [4000, 0], [0, 4000]][i];
            graph.add(xy(at), site);
            graph.nodes[i].radius = width as f64 / 2.;
            if i > 0 {
                graph.link(0, i, [site, site], strategy);
                graph.edges.last_mut().unwrap().central = true;
            }
        }
        graph.counts(strategy)
    };
    assert_eq!(counts(&[80, 120, 120, 120]), [1; 4]);
    assert_eq!(counts(&[80, 120, 120, 80]), [0, 1, 1, 0]);
    assert_eq!(counts(&[120, 80, 80]), [1, 0, 0]);
}

#[test]
fn narrow_strip_only_crosses_a_printable_waist() {
    let strategy = Strategy::new(
        crate::bead::Line {
            width_um: 420,
            pitch_um: 377,
        },
        400,
    );
    let strips = |waist: i64| {
        let island = vec![vec![
            [0, 0],
            [3000, 0],
            [3000, 140],
            [2500, 140],
            [1800, waist],
            [1200, waist],
            [500, 140],
            [0, 140],
        ]];
        let mut graph = Skeleton::build(&island, strategy).unwrap();
        graph.distribute(strategy);
        let lines = super::junctions::paths(&graph, &island, 377)
            .unwrap()
            .unwrap();
        let mut limits = Vec::new();
        for line in lines {
            assert!(line.odd);
            let x = line.samples.iter().map(|s| s.p[0]);
            limits.push((x.clone().min().unwrap(), x.max().unwrap()));
        }
        limits.sort_unstable();
        limits
    };
    // Paired 1 → 0 → 1 changes should stop both arms at the shoulders.
    let separate = strips(80);
    assert_eq!(separate.len(), 2);
    assert!(separate[0].1 <= 500 && separate[1].0 >= 2500);
    // At the minimum width the same outline supports one continuous line.
    let continuous = strips(100);
    assert_eq!(continuous.len(), 1);
    assert!(continuous[0].0 < 500 && continuous[0].1 > 2500);
}

#[test]
fn branch_dissolution_requires_a_return_on_each_arm() {
    let strategy = Strategy::new(
        crate::bead::Line {
            width_um: 420,
            pitch_um: 377,
        },
        400,
    );
    let site = Site {
        a: DVec2::ZERO,
        b: xy([0, 0]),
        order: SiteOrder::default(),
        cell: 0,
    };
    let fork = |length: i64, last: i64, middle: i64| {
        let mut graph = Skeleton::default();
        for (x, y, w) in [
            (0, 0, 660),
            (-47000, 0, 660),
            (0, 47000, 660),
            (length, 0, middle),
            (-51000, 0, 590),
            (0, 51000, 590),
            (length + 4000, 0, last),
        ] {
            let i = graph.add(xy([x, y]), site);
            graph.nodes[i].radius = w as f64 / 2.;
        }
        for i in 1..=3 {
            graph.link(0, i, [site, site], strategy);
            graph.link(i, i + 3, [site, site], strategy);
        }
        graph.counts(strategy)
    };
    // All pairwise distances are under the limit, though the total
    // length of the three arms exceeds it.
    assert_eq!(fork(47000, 590, 660), [1; 7]);
    // One arm too long, one with no return, one too thick.
    assert_eq!(fork(59000, 590, 660), [2, 2, 2, 2, 1, 1, 1]);
    assert_eq!(fork(47000, 660, 660), [2, 2, 2, 2, 1, 1, 2]);
    assert_eq!(fork(47000, 590, 760), [2, 2, 2, 2, 1, 1, 1]);
}

#[test]
fn one_step_shoulders_do_not_gain_an_entering_marker() {
    let point = Site {
        a: xy([0, 3000]),
        b: xy([0, 3000]),
        order: SiteOrder::default(),
        cell: 0,
    };
    let line = Site {
        a: xy([-2000, 0]),
        b: xy([2000, 0]),
        order: SiteOrder { body: 1, end: 1 },
        cell: 1,
    };
    let apex = xy([0, 1500]);
    let shoulder = xy([900, 1635]);
    assert!(Skeleton::samples(shoulder, apex, [point, line]).is_empty());
    let cuts = Skeleton::samples(apex, shoulder, [point, line]);
    assert_eq!(cuts.len(), 1);
    assert!((cuts[0].x - 3000. * 5_f64.to_radians().atan()).abs() < 1e-6);
}

#[test]
fn the_incoming_edge_is_not_a_continuation_across_a_waist() {
    let strategy = Strategy::new(
        crate::bead::Line {
            width_um: 420,
            pitch_um: 377,
        },
        400,
    );
    let site = Site {
        a: DVec2::ZERO,
        b: xy([5000, 0]),
        order: SiteOrder::default(),
        cell: 0,
    };
    let restored = |height| {
        let mut graph = Skeleton::default();
        for p in [[0, 180], [2000, 150], [2400, height], [4400, height + 10]] {
            let i = graph.add(xy(p), site);
            if i > 0 {
                graph.link(i - 1, i, [site, site], strategy);
            }
        }
        assert!(!graph.edges[1].central);
        graph.restore_central(strategy);
        graph.edges[1].central
    };
    // The central edge leading into the waist and the steep outgoing
    // shoulder both rise from the same vertex. Only the latter is new.
    assert!(restored(220));
    // A one-count change cannot propagate across a long steep edge.
    assert!(!restored(350));
}

#[test]
fn a_central_cycle_without_a_return_cannot_dissolve() {
    let strategy = Strategy::new(
        crate::bead::Line {
            width_um: 420,
            pitch_um: 377,
        },
        400,
    );
    let site = Site {
        a: DVec2::ZERO,
        b: DVec2::ZERO,
        order: SiteOrder::default(),
        cell: 0,
    };
    let mut graph = Skeleton::default();
    for p in [[0, 0], [2000, 0], [4000, 2000], [4000, -2000]] {
        let i = graph.add(xy(p), site);
        graph.nodes[i].radius = if i == 0 { 295. } else { 330. };
    }
    for [a, b] in [[0, 1], [1, 2], [2, 3], [3, 1]] {
        graph.link(a, b, [site, site], strategy);
    }
    assert_eq!(graph.counts(strategy), [1, 2, 2, 2]);
}
