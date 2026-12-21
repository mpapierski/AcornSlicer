// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, SkeletalTrapezoidation::generateJunctions,
//! connectJunctions and WallToolPaths::stitchToolPaths. Only join points
//! on a common inset. The material check also covers concave corners.
use super::{
    skeleton::{Node, Site, Skeleton, snap},
    spacing::Bead,
};
use crate::{Point, Regions, Segment, bead::Sample, geometry};
use std::collections::{BTreeMap, btree_map::Entry};

type Link = [Sample; 2];

// generateJunctions snaps by radial distance, even on a shallow
// bisector where the interpolated point may be much further away.
fn at_peak(node: &Node, bead: Bead) -> bool {
    node.radius - bead.offset < 5.
}

// VoronoiUtils::to_point rounds the vertex to Studio's 10 nm grid.
// Project the existing radius estimate onto it for interpolation only.
#[derive(Clone, Copy)]
struct NativeVertex {
    xy: [i64; 2],
    radius: i64,
}

impl NativeVertex {
    fn ticks(v: f64) -> i64 {
        (v * GRID as f64).round() as i64
    }

    fn from_node(node: &Node) -> Self {
        Self {
            xy: node.p.to_array().map(Self::ticks),
            radius: Self::ticks(node.radius),
        }
    }

    // SkeletalTrapezoidation::generateJunctions interpolates from high
    // to low, truncating the signed displacement before adding the start.
    fn junction(self, end: Self, offset: f64, original: glam::DVec2) -> Point {
        let span = i128::from(self.radius - end.radius);
        let from_high = i128::from(self.radius - Self::ticks(offset));
        if span <= 0 || !(0..=span).contains(&from_high) {
            return snap(original);
        }
        let p = std::array::from_fn(|i| {
            let a = i128::from(self.xy[i]);
            let delta = i128::from(end.xy[i]) - a;
            let tick = a + delta * from_high / span;
            (tick as f64 / GRID as f64).round() as i64
        });
        // On nearly level bisectors, quantizing the radii can amplify
        // small differences. Never jump outside the original µm cell.
        if (0..2).all(|i| (original[i].floor()..=original[i].ceil()).contains(&(p[i] as f64))) {
            p
        } else {
            snap(original)
        }
    }
}

fn at(node: &Node, site: Site, bead: Bead) -> Point {
    if at_peak(node, bead) {
        snap(node.p)
    } else {
        let high = NativeVertex::from_node(node);
        let foot = NativeVertex {
            xy: site.rib_foot(high.xy),
            radius: 0,
        };
        let original = site
            .projection(node.p)
            .lerp(node.p, bead.offset / node.radius);
        high.junction(foot, bead.offset, original)
    }
}

fn section(low: &Node, high: &Node, site: Site, index: usize) -> Option<Link> {
    let &bead = high.beads.get(index)?;
    if bead.offset > high.radius + 1e-6 {
        return None;
    }
    let to = Sample {
        p: at(high, site, bead),
        spacing: bead.width,
    };
    let from = if let Some(&b) = low
        .beads
        .get(index)
        .filter(|b| b.offset <= low.radius + 1e-6)
    {
        Sample {
            p: at(low, site, b),
            spacing: b.width,
        }
    } else if bead.offset >= low.radius && high.radius > low.radius {
        // This inset ends on the common bisector before reaching the
        // lower rib. The opposite trapezoid sees the same junction.
        // When the junction on the bisector snaps to its high node,
        // it coincides with the one on the rib. No spur to stitch.
        if at_peak(high, bead) {
            return None;
        }
        let t = (bead.offset - low.radius) / (high.radius - low.radius);
        Sample {
            p: NativeVertex::from_node(high).junction(
                NativeVertex::from_node(low),
                bead.offset,
                low.p.lerp(high.p, t),
            ),
            spacing: bead.width,
        }
    } else {
        return None;
    };
    (from.p != to.p).then_some([from, to])
}

// Both trapezoids of an odd bead offer the same segment in opposite
// directions. Keep its first visit independently of bisector storage order.
#[derive(Clone, Copy)]
struct Visit {
    order: usize,
    from: Point,
}

#[derive(Default)]
struct Inset {
    links: Vec<Option<Link>>,
    adjacent: BTreeMap<Point, Vec<usize>>,
    visited: BTreeMap<Segment, Option<Visit>>,
}

impl Inset {
    fn insert(&mut self, link: Link, visit: Option<Visit>) {
        let mut key = link.map(|s| s.p);
        key.sort_unstable();
        match self.visited.entry(key) {
            Entry::Occupied(mut entry) => {
                if let Some(new) = visit
                    && entry.get().is_none_or(|old| new.order < old.order)
                {
                    entry.insert(Some(new));
                }
            }
            Entry::Vacant(entry) => {
                entry.insert(visit);
                for p in key {
                    self.adjacent.entry(p).or_default().push(self.links.len());
                }
                self.links.push(Some(link));
            }
        }
    }

    fn visit(&self, a: Point, b: Point) -> Option<Visit> {
        let mut key = [a, b];
        key.sort_unstable();
        *self.visited.get(&key)?
    }

    // connectJunctions visits one boundary site at a time. Recover the
    // entry to its first run, even if chain tracing began inside that run.
    // A stitched connector has no source site and cannot own the opening.
    // Closed rings retain their winding. Only open odd strokes run in the
    // direction recorded by Visit after PolylineStitcher's reverse search.
    fn seed_loop(&self, chain: &mut [Sample]) -> Option<usize> {
        let n = chain.len() - 1;
        let (order, start) = chain
            .array_windows()
            .enumerate()
            .filter_map(|(i, [a, b])| {
                let visit = self.visit(a.p, b.p)?;
                let (entry, prior) = if visit.from == a.p {
                    ((i + 1) % n, (i + 1) % n)
                } else {
                    (i, (i + n - 1) % n)
                };
                if self
                    .visit(chain[prior].p, chain[prior + 1].p)
                    .is_some_and(|v| v.order == visit.order)
                {
                    return None;
                }
                Some((visit.order, entry))
            })
            .min()?;
        if start != 0 {
            chain[0].spacing = 0.5 * (chain[0].spacing + chain[n].spacing);
            chain[..n].rotate_left(start);
            chain[n] = chain[0];
        }
        Some(order)
    }

    // connectJunctions appends in quad order. PolylineStitcher processes
    // these lines in insertion order. Our exact-endpoint trace visits open
    // fragments before cycles, so a rejoined hole can precede its contour.
    // Restore the visit order only among ranked even loops of this inset.
    fn seeded(&self, chains: Vec<Chain>, odd: bool) -> impl Iterator<Item = Chain> {
        let mut paths: Vec<_> = chains
            .into_iter()
            .map(|mut chain| {
                let rank = if closed(&chain) {
                    self.seed_loop(&mut chain)
                } else {
                    None
                };
                (rank, chain)
            })
            .collect();
        if !odd {
            for siblings in paths.split_mut(|(rank, _)| rank.is_none()) {
                siblings.sort_by_key(|(rank, _)| *rank);
            }
        }
        paths.into_iter().map(|(_, chain)| chain)
    }

    // Only whole open centre beads can turn around.
    fn orient_odd(&self, chain: &mut [Sample]) -> Option<usize> {
        if closed(chain) {
            return None;
        }
        let (order, reverse) = chain
            .array_windows()
            .filter_map(|[a, b]| {
                let visit = self.visit(a.p, b.p)?;
                Some((visit.order, visit.from != a.p))
            })
            .min_by_key(|&(order, _)| order)?;
        if reverse {
            chain.reverse();
        }
        Some(order)
    }

    fn trace(&mut self, start: Point, mut edge: usize) -> Vec<Sample> {
        let reversed = self.links[edge].unwrap()[0].p != start;
        let mut p = start;
        let mut chain: Vec<Sample> = vec![];
        while let Some([a, b]) = self.links[edge].take() {
            let (a, b) = if a.p == p { (a, b) } else { (b, a) };
            if let Some(tip) = chain.last_mut() {
                tip.spacing = 0.5 * (tip.spacing + a.spacing);
            } else {
                chain.push(a);
            }
            chain.push(b);
            p = b.p;
            if p == start {
                break;
            }
            let arms = &self.adjacent[&p];
            if arms.len() != 2 {
                break;
            }
            edge = if arms[0] == edge { arms[1] } else { arms[0] };
        }
        if reversed {
            chain.reverse();
        }
        chain
    }

    fn chains(&mut self) -> Vec<Vec<Sample>> {
        let mut out = vec![];
        let branches: Vec<_> = self
            .adjacent
            .iter()
            .filter(|(_, arms)| arms.len() != 2)
            .flat_map(|(&p, arms)| arms.iter().map(move |&i| (p, i)))
            .collect();
        for (start, edge) in branches {
            if self.links[edge].is_some() {
                out.push(self.trace(start, edge));
            }
        }
        for i in 0..self.links.len() {
            if let Some([a, _]) = self.links[i] {
                out.push(self.trace(a.p, i));
            }
        }
        out
    }
}

fn distance(a: Point, b: Point) -> f64 {
    ((a[0] - b[0]) as f64).hypot((a[1] - b[1]) as f64)
}

type Chain = Vec<Sample>;
pub(super) struct Pass {
    pub depth: usize,
    pub odd: bool,
    /// First contributing site for an open odd arm, before simplification.
    pub arm_visit: Option<usize>,
    pub samples: Chain,
}

fn length(path: &[Sample]) -> f64 {
    path.array_windows().map(|[a, b]| distance(a.p, b.p)).sum()
}

fn closed(path: &[Sample]) -> bool {
    path[0].p == path.last().unwrap().p
}

// Arachne/utils/PolylineStitcher. Join the two ends of the same kind
// of line on this inset, preferring the closest unvisited endpoint.
// Even walls keep their contour orientation. A connector has to fit
// inside this island, including the holes cut from its material.
fn stitch(
    mut pieces: Vec<Chain>,
    odd: bool,
    pitch: i64,
    island: &Regions,
) -> pipeline::Result<Vec<Chain>> {
    const SNAP: f64 = 10.;
    let reach = pitch as f64;
    let mut result = vec![];
    for i in 0..pieces.len() {
        let mut path = std::mem::take(&mut pieces[i]);
        if path.is_empty() {
            continue;
        }
        if !closed(&path) {
            for backwards in [false, true] {
                if backwards {
                    path.reverse();
                }
                let mut span = length(&path);
                loop {
                    let from = path.last().unwrap().p;
                    let first = path[0].p;
                    let gap = distance(from, first);
                    let can_close = gap < reach
                        && path.len() > 2
                        && span + gap >= 3. * reach
                        && geometry::covers(island, [from, first])?;
                    let mut closest = if can_close {
                        gap + if odd { -SNAP } else { SNAP }
                    } else {
                        reach
                    };
                    let mut best = None;
                    for (j, other) in pieces.iter().enumerate().skip(i + 1) {
                        if other.is_empty() || closed(other) {
                            continue;
                        }
                        for reverse in [false, true] {
                            if !odd && backwards != reverse {
                                continue;
                            }
                            let to = if reverse {
                                other.last().unwrap().p
                            } else {
                                other[0].p
                            };
                            let d = distance(from, to);
                            if d >= reach || d >= closest || distance(to, first) < SNAP {
                                continue;
                            }
                            if d > 0. && !geometry::covers(island, [from, to])? {
                                continue;
                            }
                            closest = d;
                            best = Some((j, reverse));
                        }
                    }
                    let Some((j, reverse)) = best else {
                        if can_close {
                            path.push(path[0]);
                        }
                        break;
                    };
                    let mut other = std::mem::take(&mut pieces[j]);
                    if reverse {
                        other.reverse();
                    }
                    span += closest + length(&other);
                    path.extend(other.into_iter().skip(usize::from(closest < SNAP)));
                    if closed(&path) {
                        break;
                    }
                }
                // PolylineStitcher leaves an open odd centreline in
                // the second search direction. A closed contour or an
                // oriented wall must recover its original winding.
                if backwards && (!odd || closed(&path)) {
                    path.reverse();
                }
                if closed(&path) {
                    break;
                }
            }
        }
        result.push(path);
    }
    Ok(result)
}

// Arachne/utils/ExtrusionLine.cpp:194–235. The source multiplies integral
// lengths by integral spacings in its 10 nm coordinates. Reconstruct the
// nearest such spacing from our unrounded skeleton samples.
fn extrusion_area_error([a, b, c]: [Sample; 3], ac2: i128) -> i128 {
    let [wa, wb, wc] = [a, b, c].map(|s| (s.spacing * GRID as f64).round() as i128);
    let change = (wb - wa).abs().max((wc - wb).abs());
    if change == 0 {
        return 0;
    }
    let ab = length_squared(a.p, b.p).isqrt();
    let bc = length_squared(b.p, c.p).isqrt();
    if change == 1 {
        return ab.min(bc);
    }
    let left = (wa + wb) / 2;
    let right = (wb + wc) / 2;
    let mean = (ab * left + bc * right) / ac2.isqrt();
    ab * (left - mean).abs() + bc * (right - mean).abs()
}

const GRID: i128 = geometry::FinePolygons::UNITS_PER_UM as i128;

// WallToolPaths.hpp:19–21 and Point.hpp:537–541. Converting scaled()
// to coord_t truncates 0.5 mm and 2.0 mm to 49_999 and 199_999 ticks.
const MM_PER_UNIT: f64 = 0.001 / GRID as f64;
const RESOLUTION: i128 = (0.5 / MM_PER_UNIT) as i128;
const DEVIATION: i128 = (0.025 / MM_PER_UNIT) as i128;
const AREA_ERROR: i128 = (2. / MM_PER_UNIT) as i128;

fn length_squared(a: Point, b: Point) -> i128 {
    let [dx, dy] = [0, 1].map(|axis| i128::from(a[axis] - b[axis]) * GRID);
    dx * dx + dy * dy
}

// ExtrusionLine.cpp:96–172. The short-edge test is directional. Its
// reference point is the last retained junction, including across skips.
fn removable(samples: [Sample; 3], area2: i128, local: i128) -> bool {
    let [a, b, c] = samples.map(|s| s.p);
    let base2 = length_squared(a, c);
    // Keep reversals, including a zero-length chord. Extending the
    // adjoining edges through a fold can erase a deposited return.
    let projection = (0..2)
        .map(|k| i128::from(b[k] - a[k]) * i128::from(c[k] - a[k]))
        .sum::<i128>();
    if projection <= 0 || projection * GRID * GRID >= base2 {
        return false;
    }

    // Studio compares a truncated *squared* height to scaled(0.001).
    // Check the current junction separately to catch area cancellation.
    let native = |area: i128| (area * GRID * GRID) as f64;
    let height2 = (native(area2).powi(2) / base2 as f64) as i128;
    let local2 = native(local).powi(2);
    if height2 <= GRID
        && local2 <= (GRID * GRID * base2) as f64
        && extrusion_area_error(samples, base2) <= AREA_ERROR
    {
        return true;
    }

    let incoming2 = length_squared(a, b);
    if incoming2 >= RESOLUTION * RESOLUTION
        || height2 > DEVIATION * DEVIATION
        || length_squared(b, c) > 4 * RESOLUTION * RESOLUTION
    {
        // Studio may intersect the adjacent infinite lines at a tight
        // fold before a long edge. Such folds retain both points here.
        return false;
    }
    // Keep the existing local clearance and spacing bounds even when
    // accumulated signed area cancels or the junction width jumps.
    let [start, middle, end] = samples.map(|s| s.spacing);
    let t = (incoming2 as f64 / base2 as f64).sqrt();
    local2 <= (DEVIATION * DEVIATION * base2) as f64
        && (start + (end - start) * t - middle).abs() <= DEVIATION as f64 / GRID as f64
}

// Remove diagram tessellation only where both the geometry and the
// deposited width remain within the resolution of the generator.
fn simplify(chain: &[Sample]) -> Vec<Sample> {
    if chain.len() <= 2 || chain.len() == 3 && closed(chain) {
        return chain.to_vec();
    }
    let mut out = Vec::with_capacity(chain.len());
    out.push(chain[0]);
    // Keep the fan anchored at the last retained junction through both
    // straight and short-edge removals.
    let mut area2 = 0;
    for i in 1..chain.len() - 1 {
        let a = out.last().unwrap();
        let b = chain[i];
        let c = chain[i + 1];
        let local = geometry::cross(a.p, b.p, c.p);
        area2 += local;
        if removable([*a, b, c], area2, local) {
            continue;
        }
        out.push(b);
        area2 = 0;
    }
    out.push(*chain.last().unwrap());
    out
}

pub(super) fn paths(
    graph: &Skeleton,
    island: &Regions,
    pitch: i64,
) -> pipeline::Result<Option<Vec<Pass>>> {
    let mut layers = BTreeMap::<(usize, bool), Inset>::new();
    for edge in &graph.edges {
        let [lo, hi] = edge.ends;
        let (low, high) = (&graph.nodes[lo], &graph.nodes[hi]);
        for i in 0..high.beads.len() {
            for site in edge.sites {
                if let Some(mut link) = section(low, high, site, i) {
                    let odd = edge.central && link.map(|s| s.p) == [snap(low.p), snap(high.p)];
                    let side = geometry::cross(link[0].p, link[1].p, snap(site.projection(high.p)));
                    // connectJunctions emits an odd segment only for the first
                    // trapezoid. PolylineStitcher leaves its open chain reversed,
                    // with that boundary site to the right of the stroke.
                    let visit = (side != 0).then(|| Visit {
                        order: site.visit_order(low, odd),
                        from: link[usize::from(side > 0)].p,
                    });
                    if !odd && side > 0 {
                        link.reverse();
                    }
                    layers.entry((i, odd)).or_default().insert(link, visit);
                }
            }
        }
    }
    // generateLocalMaximaSingleBeads. A square pocket can have an odd
    // innermost bead but no central edge to carry it. Studio draws six
    // junctions around that isolated peak, leaving the last side open.
    for node in graph.nodes.iter().filter(|n| n.maximum && !n.central) {
        let Some((i, bead)) = node.beads.iter().enumerate().next_back() else {
            continue;
        };
        if (bead.offset - node.radius).abs() > 1e-6 {
            continue;
        }
        let mut previous = None;
        for side in 0..6 {
            let angle = std::f64::consts::TAU * f64::from(side) / 6.;
            let p = snap(node.p + glam::DVec2::from_angle(angle) * (bead.width / 8.));
            let sample = Sample {
                p,
                spacing: bead.width,
            };
            if let Some(from) = previous {
                layers
                    .entry((i, true))
                    .or_default()
                    .insert([from, sample], None);
            }
            previous = Some(sample);
        }
    }
    let mut paths = vec![];
    for ((depth, odd), mut layer) in layers {
        let chains = stitch(layer.chains(), odd, pitch, island)?;
        // ExtrusionLine::simplify preserves the initial junction.
        for mut chain in layer.seeded(chains, odd) {
            let arm_visit = if odd {
                layer.orient_odd(&mut chain)
            } else {
                None
            };
            let length = length(&chain);
            let width = chain
                .iter()
                .map(|p| p.spacing)
                .fold(f64::INFINITY, f64::min);
            if odd
                && !closed(&chain)
                && length + distance(chain[0].p, chain.last().unwrap().p) < width * 0.5
            {
                continue;
            }
            let reduced = simplify(&chain);
            let line: Vec<_> = reduced.iter().map(|p| p.p).collect();
            if line.len() < 2 || line[0] == *line.last().unwrap() && line.len() < 4 {
                continue;
            }
            if !geometry::covers_path(island, &line)? {
                return Ok(None);
            }
            paths.push(Pass {
                depth,
                odd,
                arm_visit,
                samples: reduced,
            });
        }
    }
    // WallToolPaths appends the closed polygons to the open strokes
    // of each inset before choosing the first floating junction.
    paths.sort_by_key(|p| (p.depth, closed(&p.samples)));
    Ok((!paths.is_empty()).then_some(paths))
}

#[test]
fn earliest_odd_visit_orients_a_complete_stroke_without_rewinding_loops() {
    let point = |x| Sample {
        p: [x, 0],
        spacing: 400. + x as f64,
    };
    let [a, b, c] = [0, 10, 20].map(point);
    let mut inset = Inset::default();
    inset.insert(
        [a, b],
        Some(Visit {
            order: 4,
            from: a.p,
        }),
    );
    inset.insert(
        [b, c],
        Some(Visit {
            order: 3,
            from: b.p,
        }),
    );
    // The earlier incident quadrilateral was stored later.
    inset.insert(
        [c, b],
        Some(Visit {
            order: 2,
            from: c.p,
        }),
    );
    assert_eq!(inset.links.len(), 2);
    let mut chain = [a, b, c];
    inset.orient_odd(&mut chain);
    assert_eq!(chain.map(|s| s.p), [c.p, b.p, a.p]);
    assert_eq!(chain.map(|s| s.spacing), [420., 410., 400.]);
    inset.orient_odd(&mut chain);
    assert_eq!(chain.map(|s| s.p), [c.p, b.p, a.p]);
    let mut ring = [a, b, c, a];
    inset.orient_odd(&mut ring);
    assert_eq!(ring.map(|s| s.p), [a.p, b.p, c.p, a.p]);
}

#[test]
fn the_same_perpendicular_inset_keeps_a_half_micron_tie_across_ribs() {
    // At 188.5 µm from x=0, one ULP in the radius can put a floating
    // lerp on opposite sides of the rounding boundary at adjacent ribs.
    for sign in [-1, 1] {
        let b = NativeVertex {
            xy: [0, 0],
            radius: 0,
        };
        for radius in [400., 400_f64.next_up()] {
            let a = NativeVertex::from_node(&Node {
                p: glam::DVec2::new(sign as f64 * 400., 0.),
                radius,
                beads: vec![],
                central: false,
                maximum: false,
            });
            let projected = glam::DVec2::new(sign as f64 * 400. * (188.5 / radius), 0.);
            assert_eq!(a.junction(b, 188.5, projected), [sign * 189, 0]);
        }
    }
}

#[test]
fn bisectors_truncate_the_displacement_from_the_high_radius() {
    for sign in [-1, 1] {
        let high = NativeVertex {
            xy: [sign * 30900, 60000],
            radius: 50000,
        };
        let low = NativeVertex {
            xy: [0, 0],
            radius: 0,
        };
        let projected = glam::DVec2::new(sign as f64 * 116.493, 226.2);
        // 30,900 - trunc(30,900 * 31,150 / 50,000) = 11,650 ticks.
        assert_eq!(high.junction(low, 188.5, projected), [sign * 117, 226]);
    }
}

#[test]
fn nearly_level_bisectors_cannot_amplify_a_rounded_radius() {
    let high = NativeVertex {
        xy: [1000000, 0],
        radius: 100000,
    };
    let low = NativeVertex {
        xy: [0, 0],
        radius: 99000,
    };
    // A native tick would turn 3,504 µm into 3,500 µm on this shallow
    // bisector. Keep the unquantized crossing inside its cell.
    assert_eq!(
        high.junction(low, 993.504, glam::DVec2::new(3504., 0.)),
        [3504, 0]
    );
}

#[test]
fn the_bisector_and_both_ribs_snap_to_the_same_junction() {
    use super::spacing::Strategy;
    use crate::bead::Line;

    // Along a square corner bisector, four microns radially is more
    // than five microns of travel. Both trapezoids must agree.
    let strategy = Strategy::new(
        Line {
            width_um: 420,
            pitch_um: 377,
        },
        400,
    );
    let island = vec![vec![[0, 0], [4000, 0], [4000, 800], [0, 800]]];
    let mut graph = Skeleton::build(&island, strategy).unwrap();
    graph.distribute(strategy);
    let edge = graph
        .edges
        .iter()
        .find(|e| snap(graph.nodes[e.ends[0]].p) == [0, 0])
        .unwrap();
    let [lo, hi] = edge.ends;
    graph.nodes[lo].beads.clear();
    graph.nodes[hi].beads = vec![Bead {
        offset: 396.,
        width: 377.,
    }];
    for site in edge.sites {
        assert!(section(&graph.nodes[lo], &graph.nodes[hi], site, 0).is_none());
    }
    // A crossing exactly five microns below the peak stays distinct.
    graph.nodes[hi].beads[0].offset = 395.;
    for site in edge.sites {
        let [a, b] = section(&graph.nodes[lo], &graph.nodes[hi], site, 0).unwrap();
        assert_eq!(a.p, [395, 395]);
        assert_ne!(a.p, b.p);
    }
}

#[test]
fn the_first_boundary_run_seeds_a_closed_loop_across_the_trace_origin() {
    let point = |i: usize| Sample {
        p: [[0, 0], [1, 0], [2, 0], [2, 2], [0, 2]][i],
        spacing: 400. + i as f64,
    };
    let [a, b, c, d, e] = [0, 1, 2, 3, 4].map(point);
    let mut inset = Inset::default();
    for (from, to, order) in [(c, d, 4), (d, e, 3), (e, a, 2), (a, b, 1), (b, c, 1)] {
        inset.insert(
            [from, to],
            Some(Visit {
                order,
                from: from.p,
            }),
        );
    }
    // b splits the first site. Studio visits c→b→a. Neither storage
    // direction nor the arbitrary origin of the trace changes that.
    let mut ring = [b, c, d, e, a, b];
    assert_eq!(inset.seed_loop(&mut ring), Some(1));
    assert_eq!(ring.map(|s| s.p), [c.p, d.p, e.p, a.p, b.p, c.p]);
    assert_eq!(
        ring.map(|s| s.spacing),
        [402., 403., 404., 400., 401., 402.]
    );
    ring.reverse();
    assert_eq!(inset.seed_loop(&mut ring), Some(1));
    assert_eq!(ring.map(|s| s.p), [c.p, b.p, a.p, e.p, d.p, c.p]);
}

#[test]
fn closing_a_one_micron_break_keeps_the_hole_after_the_outer_contour() {
    let point = |p| Sample { p, spacing: 400. };
    let outer = [[0, 0], [6000, 0], [6000, 6000], [0, 6000], [0, 0]].map(point);
    let inner = [
        [1000, 1000],
        [1000, 5000],
        [5000, 5000],
        [5000, 1000],
        [1001, 1000],
    ]
    .map(point);
    let mut inset = Inset::default();
    for (base, ring) in [(0, outer), (4, inner)] {
        for (i, &edge) in ring.array_windows().enumerate() {
            inset.insert(
                edge,
                Some(Visit {
                    order: base + i,
                    from: edge[0].p,
                }),
            );
        }
    }
    let material = vec![
        outer[..4].iter().map(|s| s.p).collect(),
        vec![[1500, 1500], [1500, 4500], [4500, 4500], [4500, 1500]],
    ];
    let pieces = inset.chains();
    assert!(!closed(&pieces[0]) && closed(&pieces[1]));
    let mut joined = stitch(pieces, false, 377, &material).unwrap();
    assert_eq!(joined.len(), 2);
    assert!(joined.iter().all(|p| closed(p)));
    let starts = |chains| {
        inset
            .seeded(chains, false)
            .map(|p| p[0].p)
            .collect::<Vec<_>>()
    };
    assert_eq!(starts(joined.clone()), [outer[1].p, inner[1].p]);
    // Never exchange loops across an active open arm.
    let arm = [point([500, 500]), point([500, 5500])];
    joined.insert(1, arm.to_vec());
    assert_eq!(starts(joined), [inner[1].p, arm[0].p, outer[1].p]);
}

#[test]
fn remove_long_straight_junctions_before_selecting_the_opening() {
    // All edges are longer than 0.5 mm. The middles are closer to the
    // object origin than either actual corner, changing the opening.
    let points = [
        [4000, -6500],
        [2000, -6500],
        [2000, -500],
        [2000, 750],
        [2000, 7500],
        [4000, 7500],
        [4000, -6500],
    ];
    let samples = points.map(|p| Sample { p, spacing: 377. });
    let kept: Vec<_> = simplify(&samples).into_iter().map(|s| s.p).collect();
    assert_eq!(
        kept,
        [points[0], points[1], points[4], points[5], points[6]]
    );
}

#[test]
fn straight_spans_count_removed_area_and_native_width_error() {
    let input = [[0, 0], [1000, 1], [2090, 2], [3300, 3]].map(|p| Sample { p, spacing: 377. });
    // Both triangle heights alone would qualify. Together they don't.
    let kept: Vec<_> = simplify(&input).into_iter().map(|s| s.p).collect();
    assert_eq!(kept, [[0, 0], [2090, 2], [3300, 3]]);
    let run = |n, spacing| {
        simplify(&[
            Sample {
                p: [0, 0],
                spacing: 377.,
            },
            Sample {
                p: [n, 0],
                spacing: 377.,
            },
            Sample {
                p: [2 * n, 0],
                spacing,
            },
        ])
        .len()
    };
    assert_eq!(run(999, 377.04), 2);
    assert_eq!(run(1000, 377.04), 3);
    assert_eq!(run(1999, 377.01), 2);
    assert_eq!(run(2000, 377.01), 3);

    // Collinearity alone must not erase a turn back on the same line.
    let turn = [[0, 0], [4000, 0], [1000, 0]].map(|p| Sample { p, spacing: 377. });
    assert_eq!(simplify(&turn).len(), 3);
}

#[test]
fn short_edges_use_the_incoming_segment_and_accumulated_height() {
    let keep = |points: [Point; 3]| {
        let line = points.map(|p| Sample { p, spacing: 350. });
        simplify(&line).len() == 3
    };
    assert!(!keep([[0, 0], [499, 0], [1200, 12]]));
    assert!(keep([[0, 0], [500, 0], [1200, 12]]));
    assert!(keep([[1200, 12], [499, 0], [0, 0]]));
    assert!(!keep([[0, 0], [300, 12], [1299, 12]]));
    assert!(keep([[0, 0], [300, 12], [1300, 12]]));
    assert!(!keep([[0, 0], [300, 25], [600, 0]]));
    assert!(keep([[0, 0], [300, 26], [600, 0]]));

    // Both local heights are below 25 µm. Together the two removals
    // would cut a fan of height 26.67 µm. Keep the second point.
    let line = [[0, 0], [200, 20], [400, 20], [600, 0]].map(|p| Sample { p, spacing: 350. });
    let kept: Vec<_> = simplify(&line).iter().map(|s| s.p).collect();
    assert_eq!(kept, [[0, 0], [400, 20], [600, 0]]);
}

#[test]
fn a_short_edge_does_not_override_a_long_taper_or_erase_a_fold() {
    // Width variation fails the straight-run area test. In either
    // direction the adjacent 5 mm span rules out the short-edge shortcut.
    let mut line =
        [(0, 350.), (200, 350.), (5200, 352.)].map(|(y, spacing)| Sample { p: [0, y], spacing });
    assert_eq!(simplify(&line).len(), 3);
    line.reverse();
    assert_eq!(simplify(&line).len(), 3);

    // The pinned implementation intersects the end lines at (360, 0).
    // That would remove the return entirely. Preserve both junctions.
    let fold = [[-650, 0], [0, 0], [-300, 6], [800, -4]].map(|p| Sample { p, spacing: 350. });
    assert_eq!(simplify(&fold).len(), 4);
    let bump = [([0, 0], 350.), ([200, 12], 376.), ([400, 0], 350.)]
        .map(|(p, spacing)| Sample { p, spacing });
    assert_eq!(simplify(&bump).len(), 3);
}
