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

// Preserve the working-grid location without changing the endpoint
// identity used for stitching and testing against printable material.
#[derive(Clone, Copy)]
struct Junction {
    sample: Sample,
    native: Point,
}

impl Junction {
    fn new(native: Point, spacing: f64) -> Self {
        let p = native.map(|tick| (tick as f64 / GRID as f64).round() as i64);
        Self {
            sample: Sample { p, spacing },
            native,
        }
    }

    fn projected(sample: Sample) -> Self {
        Self {
            sample,
            native: sample.p.map(|x| x * GRID as i64),
        }
    }
}

// generateJunctions snaps by radial distance, even on a shallow
// bisector where the interpolated point may be much further away.
fn at_peak(node: &Node, bead: Bead) -> bool {
    // scaled<coord_t>(0.005) truncates to 499 ticks.
    const SNAP: i64 = (0.005 / MM_PER_UNIT) as i64;
    NativeVertex::ticks(node.radius) - NativeVertex::ticks(bead.offset) < SNAP
}

// VoronoiUtils::to_point rounds the vertex to Studio's 10 nm grid.
// Radius and bead offset are still estimates from our local diagram.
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
    fn junction(self, end: Self, bead: Bead, original: glam::DVec2) -> Junction {
        let fallback = || {
            Junction::projected(Sample {
                p: snap(original),
                spacing: bead.width,
            })
        };
        let span = i128::from(self.radius - end.radius);
        let from_high = i128::from(self.radius - Self::ticks(bead.offset));
        if span <= 0 || !(0..=span).contains(&from_high) {
            return fallback();
        }
        let xy = std::array::from_fn(|i| {
            let a = i128::from(self.xy[i]);
            let delta = i128::from(end.xy[i]) - a;
            (a + delta * from_high / span) as i64
        });
        let result = Junction::new(xy, bead.width);
        // On nearly level bisectors, quantizing the radii can amplify
        // small differences. Never jump outside the original µm cell.
        if (0..2).all(|i| {
            (original[i].floor()..=original[i].ceil()).contains(&(result.sample.p[i] as f64))
        }) {
            result
        } else {
            fallback()
        }
    }
}

fn at(node: &Node, site: Site, bead: Bead) -> Junction {
    let high = NativeVertex::from_node(node);
    if at_peak(node, bead) {
        Junction::new(high.xy, bead.width)
    } else {
        let foot = NativeVertex {
            xy: site.rib_foot(high.xy),
            radius: 0,
        };
        let original = site
            .projection(node.p)
            .lerp(node.p, bead.offset / node.radius);
        high.junction(foot, bead, original)
    }
}

fn section(low: &Node, high: &Node, site: Site, index: usize) -> Option<[Junction; 2]> {
    let &bead = high.beads.get(index)?;
    if bead.offset > high.radius + 1e-6 {
        return None;
    }
    let to = at(high, site, bead);
    let from = if let Some(&b) = low
        .beads
        .get(index)
        .filter(|b| b.offset <= low.radius + 1e-6)
    {
        at(low, site, b)
    } else if bead.offset >= low.radius && high.radius > low.radius {
        // This inset ends on the common bisector before reaching the
        // lower rib. The opposite trapezoid sees the same junction.
        // When the junction on the bisector snaps to its high node,
        // it coincides with the one on the rib. No spur to stitch.
        if at_peak(high, bead) {
            return None;
        }
        let t = (bead.offset - low.radius) / (high.radius - low.radius);
        NativeVertex::from_node(high).junction(
            NativeVertex::from_node(low),
            bead,
            low.p.lerp(high.p, t),
        )
    } else {
        return None;
    };
    (from.sample.p != to.sample.p).then_some([from, to])
}

// Both trapezoids of an odd bead offer the same segment in opposite
// directions. Keep its first visit independently of bisector storage order.
#[derive(Clone, Copy)]
struct Visit {
    order: usize,
    from: Point,
}

struct Endpoint {
    arms: Vec<usize>,
    native: Option<Point>,
}

#[derive(Default)]
struct Inset {
    links: Vec<Option<Link>>,
    adjacent: BTreeMap<Point, Endpoint>,
    visited: BTreeMap<Segment, Option<Visit>>,
}

impl Inset {
    #[cfg(test)]
    fn insert(&mut self, link: Link, visit: Option<Visit>) {
        self.add(link.map(Junction::projected), visit);
    }

    fn add(&mut self, ends: [Junction; 2], visit: Option<Visit>) {
        // Several ribs can quantize to the same endpoint. An ambiguous
        // vertex has no unique preimage, even on a duplicate link.
        for j in ends {
            let at = self.adjacent.entry(j.sample.p).or_insert_with(|| Endpoint {
                arms: Vec::new(),
                native: Some(j.native),
            });
            if at.native != Some(j.native) {
                at.native = None;
            }
        }
        let link = ends.map(|j| j.sample);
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
                    self.adjacent
                        .get_mut(&p)
                        .unwrap()
                        .arms
                        .push(self.links.len());
                }
                self.links.push(Some(link));
            }
        }
    }

    fn junction(&self, sample: Sample) -> Junction {
        match self.adjacent.get(&sample.p).and_then(|at| at.native) {
            Some(native) => Junction { sample, native },
            None => Junction::projected(sample),
        }
    }

    fn reduce(&self, mut chain: Chain) -> Chain {
        // SkeletalTrapezoidation::addToolpathSegment supplies clockwise
        // contours and counterclockwise holes to ExtrusionLine::simplify.
        // Shell seams reverse every closed path, including center loops.
        // Test short edges in that direction, then restore storage order.
        let reverse = closed(&chain);
        if reverse {
            chain.reverse();
        }
        let mut out = simplify_with(&chain, |s| self.junction(s));
        if reverse {
            out.reverse();
        }
        out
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
            let arms = &self.adjacent[&p].arms;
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
            .filter(|(_, at)| at.arms.len() != 2)
            .flat_map(|(&p, at)| at.arms.iter().map(move |&i| (p, i)))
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
    /// Retained loop vertices before taper subdivision, in working ticks.
    pub native_loop: crate::Ring,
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
fn extrusion_area_error([a, b, c]: [Junction; 3], ac2: i128) -> i128 {
    let [wa, wb, wc] = [a, b, c].map(|s| (s.sample.spacing * GRID as f64).round() as i128);
    let change = (wb - wa).abs().max((wc - wb).abs());
    if change == 0 {
        return 0;
    }
    let ab = length_squared(a.native, b.native).isqrt();
    let bc = length_squared(b.native, c.native).isqrt();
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
    let [dx, dy] = [0, 1].map(|axis| i128::from(a[axis] - b[axis]));
    dx * dx + dy * dy
}

fn forward([a, b, c]: [Point; 3]) -> bool {
    let projection = (0..2)
        .map(|k| i128::from(b[k] - a[k]) * i128::from(c[k] - a[k]))
        .sum::<i128>();
    projection > 0 && projection < length_squared(a, c)
}

// Line.hpp:90–111,192–193. Match the projection onto the infinite
// line in double precision, including near equality at one micron.
fn near_line(a: Point, b: Point, c: Point) -> bool {
    let [ux, uy] = [0, 1].map(|i| (b[i] - a[i]) as f64);
    let [vx, vy] = [0, 1].map(|i| (c[i] - a[i]) as f64);
    let t = (ux * vx + uy * vy) / (vx * vx + vy * vy);
    let (dx, dy) = (t * vx - ux, t * vy - uy);
    (dx * dx + dy * dy).sqrt() <= GRID as f64
}

// ExtrusionLine.cpp:96–172. The short-edge test is directional. Its
// reference point is the last retained junction, including across skips.
fn removable(triple: [Junction; 3], area2: i128, local: i128) -> bool {
    let native = triple.map(|j| j.native);
    let printed = triple.map(|j| j.sample.p);
    // Keep reversals on both grids, including zero-length chords. An
    // intersection across a fold could erase a deposited return.
    if !forward(native) || !forward(printed) {
        return false;
    }

    let [a, b, c] = native;
    let base2 = length_squared(a, c);
    // Studio truncates the squared height. The second test prevents
    // cancelling areas from hiding a deviation of the current point.
    let height2 = ((area2 as f64).powi(2) / base2 as f64) as i128;
    if height2 <= GRID && near_line(a, b, c) && extrusion_area_error(triple, base2) <= AREA_ERROR {
        return true;
    }

    if length_squared(a, b) >= RESOLUTION * RESOLUTION
        || height2 > DEVIATION * DEVIATION
        || length_squared(b, c) > 4 * RESOLUTION * RESOLUTION
        || (local as f64).powi(2) > (DEVIATION * DEVIATION * base2) as f64
    {
        return false;
    }
    // Preserve the local clearance and spacing bounds on the actual
    // printed segments even when the native chord passes both tests.
    let [a, b, c] = printed;
    let [start, middle, end] = triple.map(|j| j.sample.spacing);
    let t = (length_squared(a, b) as f64 / length_squared(a, c) as f64).sqrt();
    let max = DEVIATION as f64 / GRID as f64;
    (geometry::cross(a, b, c) as f64).powi(2) <= max * max * length_squared(a, c) as f64
        && (start + (end - start) * t - middle).abs() <= max
}

fn simplify_with(chain: &[Sample], locate: impl Fn(Sample) -> Junction) -> Vec<Sample> {
    if chain.len() <= 2 || chain.len() == 3 && closed(chain) {
        return chain.to_vec();
    }
    let mut out = Vec::with_capacity(chain.len());
    let mut a = locate(chain[0]);
    let mut b = locate(chain[1]);
    out.push(a.sample);
    // Anchor the entire fan at the last retained junction. Resolve each
    // vertex once, before accumulating any signed areas.
    let mut area2 = 0;
    let mut printed_area2 = 0;
    for c in chain[2..].iter().copied().map(locate) {
        let local = geometry::cross(a.native, b.native, c.native);
        area2 += local;
        // A fan just inside the working-grid tolerance can exceed it
        // after rounding. Keep the error bound on the printed fan too.
        printed_area2 += geometry::cross(a.sample.p, b.sample.p, c.sample.p);
        let limit2 = (DEVIATION as f64 / GRID as f64).powi(2)
            * length_squared(a.sample.p, c.sample.p) as f64;
        if (printed_area2 as f64).powi(2) > limit2 || !removable([a, b, c], area2, local) {
            out.push(b.sample);
            a = b;
            area2 = 0;
            printed_area2 = 0;
        }
        b = c;
    }
    out.push(b.sample);
    out
}

#[cfg(test)]
fn simplify(chain: &[Sample]) -> Vec<Sample> {
    simplify_with(chain, Junction::projected)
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
                    let endpoints = link.map(|j| j.sample.p);
                    // Both ribs of a single center bead must meet on the
                    // same native nodes. Comparing a twice-rounded endpoint
                    // to snap(node.p) can split an arm at a half-micron tie.
                    let odd = edge.central
                        && link.map(|j| j.native)
                            == [
                                NativeVertex::from_node(low).xy,
                                NativeVertex::from_node(high).xy,
                            ];
                    let side =
                        geometry::cross(endpoints[0], endpoints[1], snap(site.projection(high.p)));
                    // connectJunctions emits an odd segment only for the first
                    // trapezoid. PolylineStitcher leaves its open chain reversed,
                    // with that boundary site to the right of the stroke.
                    let visit = (side != 0).then(|| Visit {
                        order: site.visit_order(low, odd),
                        from: endpoints[usize::from(side > 0)],
                    });
                    if !odd && side > 0 {
                        link.reverse();
                    }
                    layers.entry((i, odd)).or_default().add(link, visit);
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
            let sample = Junction::projected(Sample {
                p,
                spacing: bead.width,
            });
            if let Some(from) = previous {
                layers
                    .entry((i, true))
                    .or_default()
                    .add([from, sample], None);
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
            let reduced = layer.reduce(chain);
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
                native_loop: if closed(&reduced) {
                    reduced.iter().map(|&s| layer.junction(s).native).collect()
                } else {
                    vec![]
                },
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
            assert_eq!(
                a.junction(
                    b,
                    Bead {
                        offset: 188.5,
                        width: 377.
                    },
                    projected
                )
                .sample
                .p,
                [sign * 189, 0]
            );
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
        assert_eq!(
            high.junction(
                low,
                Bead {
                    offset: 188.5,
                    width: 377.
                },
                projected
            )
            .sample
            .p,
            [sign * 117, 226]
        );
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
        high.junction(
            low,
            Bead {
                offset: 993.504,
                width: 377.
            },
            glam::DVec2::new(3504., 0.)
        )
        .sample
        .p,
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
    graph.nodes[hi].beads[0].offset = 395.02;
    for site in edge.sites {
        assert!(section(&graph.nodes[lo], &graph.nodes[hi], site, 0).is_none());
    }
    for (offset, tick) in [(395.01, 39501), (395., 39500)] {
        graph.nodes[hi].beads[0].offset = offset;
        for site in edge.sites {
            let [a, b] = section(&graph.nodes[lo], &graph.nodes[hi], site, 0).unwrap();
            assert_eq!(a.native, [tick, tick]);
            assert_eq!(a.sample.p, [395, 395]);
            assert_ne!(a.sample.p, b.sample.p);
        }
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
fn closed_contours_are_simplified_in_extrusion_order_and_stored_canonically() {
    let inset = Inset::default();
    for (x, keep) in [(250, true), (850, false)] {
        let points = [[0, 0], [x, 10], [1100, 0], [1100, 900], [0, 900], [0, 0]];
        let chain = points.map(|p| Sample { p, spacing: 377. }).to_vec();
        let reduced = inset.reduce(chain);
        let ring: Vec<_> = reduced.iter().map(|j| j.p).collect();
        assert_eq!(ring.contains(&points[1]), keep);
        assert!(geometry::twice_area(&ring) > 0);
        assert_eq!(ring.first(), ring.last());
        assert_eq!(ring[0], points[0]);
    }
}

#[test]
fn simplification_uses_the_working_grid_before_output_rounding() {
    // All coordinates here are 10 nm ticks. The two versions of each
    // triple round to exactly the same printable vertices.
    let count = |p: [Point; 3]| {
        let junctions = p.map(|xy| Junction::new(xy, 377.));
        let mut layer = Inset::default();
        for &edge in junctions.array_windows() {
            layer.add(edge, None);
        }
        let chain = layer.chains().pop().unwrap();
        simplify_with(&chain, |s| layer.junction(s)).len()
    };
    for (delta, n) in [(10, 2), (11, 3)] {
        assert_eq!(count([[0, 0], [100000, delta], [200000, 0]]), n);
    }
    // A truly straight diagonal can gain a bend on the printable grid.
    assert_eq!(count([[0, 0], [100000, 51], [200000, 102]]), 2);
    for (delta, n) in [(2500, 2), (2501, 3)] {
        assert_eq!(count([[0, 0], [30000, delta], [60000, 0]]), n);
    }
    for (len, n) in [(99998, 2), (99999, 3)] {
        assert_eq!(count([[0, 0], [30000, 500], [30000 + len, 500]]), n);
    }
}

#[test]
fn cumulative_deviation_still_fits_after_projection() {
    // Removing both middle points gives a working-grid fan height of
    // 24.93 µm, but at y = 19 µm the printable fan would reach 25.33.
    let points = [[0, 0], [20000, 1870], [40000, 1870], [60000, 0]];
    let mut layer = Inset::default();
    for &edge in points.array_windows() {
        layer.add(edge.map(|p| Junction::new(p, 377.)), None);
    }
    let chain = layer.chains().pop().unwrap();
    let reduced = layer.reduce(chain);
    assert_eq!(reduced.len(), 3);
    assert_eq!(reduced[1].p, [400, 19]);
}

#[test]
fn duplicate_link_cannot_choose_between_two_collapsed_junctions() {
    let a = Junction::new([0, 0], 377.);
    let b = Junction::new([100000, 11], 377.);
    let other = Junction::new([100000, 10], 377.);
    let c = Junction::new([200000, 0], 377.);
    for pair in [[b, other], [other, b]] {
        let mut layer = Inset::default();
        for end in pair {
            layer.add([a, end], None);
        }
        layer.add([b, c], None);
        assert_eq!(layer.links.len(), 2);
        let chain = layer.chains().pop().unwrap();
        assert_eq!(layer.junction(chain[1]).native, [100000, 0]);
        assert_eq!(simplify_with(&chain, |s| layer.junction(s)).len(), 2);
    }
}

#[test]
fn a_cancelled_fan_still_tests_the_current_junction_against_the_line() {
    let kept = |points: [Point; 4]| {
        let chain = points.map(|p| Sample { p, spacing: 377. });
        simplify(&chain).len()
    };
    // The local projection is just over 100 ticks in the first case
    // and exactly 100 in the second. Both signed fans sum to zero.
    assert_eq!(kept([[0, 0], [197, 261], [301, 403], [498, 664]]), 3);
    assert_eq!(kept([[0, 0], [74, 97], [301, 403], [375, 500]]), 2);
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
