// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, LayerRegion.cpp 252–758,
//! BridgeDetector.hpp 77–121 and PrincipalComponents2D.cpp
//! (Bambu Lab, Prusa Research and contributors).
mod through;
use super::{
    BridgeDirection, BridgeSurface, Detection, FillAreas, Regions, SolidPitch, Surfaces, geometry,
};
use crate::{Point, bridge::bounds};
use geometry::FinePolygons;
use pipeline::{Artifact, Result};
use std::collections::{BTreeMap, BTreeSet};
pub(super) use through::Through;

// PrincipalComponents2D.cpp 13–137. Integrate first and second
// moments over signed triangles. Clockwise holes subtract material.
// Translate before accumulating in mm so a distant object origin or
// a more finely tessellated edge does not bias the short axis.
fn minor_axis(body: &Regions) -> BridgeDirection {
    let Some(&[ox, oy]) = body.iter().flatten().next() else {
        return BridgeDirection(0);
    };
    let mut twice_area = 0.;
    let (mut x, mut y) = (0., 0.);
    let (mut xx, mut xy, mut yy) = (0., 0., 0.);
    for [a, b] in body.iter().flat_map(|ring| geometry::edges(ring)) {
        let w = geometry::cross([ox, oy], a, b) as f64;
        let local = |[u, v]: crate::Point| [(u - ox) as f64 / 1000., (v - oy) as f64 / 1000.];
        let [ax, ay] = local(a);
        let [bx, by] = local(b);
        twice_area += w;
        x += w * (ax + bx);
        y += w * (ay + by);
        xx += w * (ax * ax + ax * bx + bx * bx);
        yy += w * (ay * ay + ay * by + by * by);
        xy += w * (2. * ax * ay + ax * by + bx * ay + 2. * bx * by);
    }
    if twice_area <= 0. {
        return BridgeDirection(0);
    }
    x /= 3. * twice_area;
    y /= 3. * twice_area;
    let vx = xx / (6. * twice_area) - x * x;
    let vy = yy / (6. * twice_area) - y * y;
    let cov = xy / (12. * twice_area) - x * y;
    if cov.abs() < 1e-4 {
        return BridgeDirection(if vy > vx { 0 } else { 90_000 });
    }
    BridgeDirection::radians(0.5 * (-2. * cov).atan2(vy - vx))
}

// A clipping point on the edge a → b can round into p's half-micrometre
// cell only when the edge passes this integer cross-product test.
fn rounded_cut(a: Point, b: Point, p: Point) -> bool {
    (0..2).all(|k| (a[k].min(b[k])..=a[k].max(b[k])).contains(&p[k]))
        && 2 * geometry::cross(a, b, p).abs()
            <= i128::from(a[0].abs_diff(b[0])) + i128::from(a[1].abs_diff(b[1]))
}

// LayerRegion::detect_bridge_directions expands the adjacent banks by
// SCALED_EPSILON (0.1 µm). A split between two projected zones has been
// rounded to 1 µm here. If its junction still represents the same body
// edge, recover that edge for the direction test. Do not repair genuine
// free edges or modify the expansion, extrusion or landing geometry.
fn direction_banks(body: &Regions, banks: &Regions) -> Result<Regions> {
    let mut outline = geometry::normalize(banks)?;
    let mut edges = BTreeSet::new();
    let mut junctions = BTreeSet::new();
    for [a, b] in banks.iter().flat_map(|r| geometry::edges(r)) {
        if edges.contains(&[b, a]) {
            junctions.extend([a, b]);
        } else {
            edges.insert([a, b]);
        }
    }
    if junctions.is_empty() {
        return Ok(outline);
    }
    let body_edges: BTreeSet<_> = body.iter().flat_map(|r| geometry::edges(r)).collect();
    for ring in &mut outline {
        let n = ring.len();
        if n <= 3 {
            continue;
        }
        let mut keep = Vec::with_capacity(n);
        for (i, &p) in ring.iter().enumerate() {
            let a = ring[(i + n - 1) % n];
            let b = ring[(i + 1) % n];
            let shared =
                junctions.contains(&p) && body_edges.contains(&[b, a]) && rounded_cut(a, b, p);
            if !shared {
                keep.push(p);
            }
        }
        if keep.len() >= 3 && keep.len() < n {
            *ring = keep;
        }
    }
    Ok(outline)
}

// LayerRegion.cpp 352–354 measures floating edges against the original
// anchor zones. A rounded intersection on the fill boundary can leave
// a sliver of apparent support between opposite edges. Restore a split
// only on a known boundary segment that shares a body endpoint and has
// the opposite body edge in this bank. This affects the direction only.
fn exposed_crossings(
    body: &Regions,
    banks: Regions,
    boundary: &BTreeSet<[Point; 2]>,
) -> Result<Regions> {
    let edges: BTreeSet<_> = banks.iter().flat_map(|r| geometry::edges(r)).collect();
    let mut starts = BTreeMap::new();
    let mut ends = BTreeMap::new();
    for [a, b] in body.iter().flat_map(|r| geometry::edges(r)) {
        if edges.contains(&[b, a]) {
            starts.insert(a, b);
            ends.insert(b, a);
        }
    }
    let mut cuts = BTreeMap::new();
    for &[a, b] in boundary.intersection(&edges) {
        for &p in starts.get(&a).into_iter().chain(ends.get(&b)) {
            if p != a && p != b && rounded_cut(a, b, p) {
                cuts.entry([a, b]).or_insert_with(Vec::new).push(p);
            }
        }
    }
    if cuts.is_empty() {
        return Ok(banks);
    }
    let mut outline = Vec::new();
    for ring in &banks {
        let mut points = Vec::with_capacity(ring.len());
        for [a, b] in geometry::edges(ring) {
            points.push(a);
            if let Some(mut inserts) = cuts.remove(&[a, b]) {
                inserts.sort_by_key(|p| [a[0].abs_diff(p[0]), a[1].abs_diff(p[1])]);
                points.extend(inserts);
            }
        }
        outline.push(points);
    }
    geometry::normalize(&outline)
}

fn direction(body: &Regions, banks: &Regions) -> Result<(BridgeDirection, bool)> {
    let floating = FinePolygons::new(body).exposed(&FinePolygons::new(banks))?;
    if floating.is_empty() {
        // LayerRegion adds PI to the principal vector. Studio's minor
        // eigenvector points up, or to the right for the horizontal axis.
        return Ok((minor_axis(body), true));
    }
    // Minimize the total projection of unsupported edges on an edge
    // normal, retaining one candidate per milliradian.
    let mut normals = BTreeMap::new();
    for &[x, y] in &floating {
        let norm = x.hypot(y);
        if norm > 0. {
            let key = ((-x).atan2(y) * 1000.).ceil() as i32;
            normals.entry(key).or_insert([y / norm, -x / norm]);
        }
    }
    Ok(best_normal(normals.into_values(), &floating).unwrap_or_else(|| (minor_axis(body), true)))
}

fn best_normal(
    normals: impl Iterator<Item = [f64; 2]>,
    floating: &[[f64; 2]],
) -> Option<(BridgeDirection, bool)> {
    let score =
        |[nx, ny]: [f64; 2]| -> f64 { floating.iter().map(|[x, y]| (x * nx + y * ny).abs()).sum() };
    let [nx, ny] = normals.min_by(|&a, &b| score(a).total_cmp(&score(b)))?;
    // Resolve the full turn before separating axis and sweep. A normal
    // just short of 180° can round to the next half-turn.
    let full = (nx.atan2(-ny).to_degrees() * 1000.)
        .round()
        .rem_euclid(360_000.) as u32;
    Some((BridgeDirection(full % 180_000), full >= 180_000))
}

struct Span {
    body: Regions,
    bounds: [Point; 2],
    banks: Vec<usize>,
    area: FinePolygons,
    direction: BridgeDirection,
    reverse_sweep: bool,
    root: usize,
}

// LayerRegion::merge_bridges closes the combined bodies and wavefronts
// on the clipping grid. Rounding them first introduces small teeth that
// grow into false extrema when offset, changing the first and last rows.
fn close(area: &FinePolygons, radius: f64) -> Result<FinePolygons> {
    area.miter(radius)?.miter(-radius)
}

/// LayerRegion::process_external_surfaces computes the wave distances
/// from the perimeter flows. A scaled width can be odd even for a
/// whole-micrometre extrusion, so keep the half tick of the outer wall.
#[derive(Clone, Copy, Hash)]
pub(super) struct Expansion {
    solid: SolidPitch,
    twice_shell: i64,
    inner: SolidPitch,
}

impl Expansion {
    pub(super) fn new(opts: &Detection, solid: SolidPitch) -> Self {
        if opts.walls == 0 {
            // No wall bank to expand into in the wall-free pipeline.
            return Self {
                solid,
                twice_shell: 0,
                inner: SolidPitch(0),
            };
        }
        let spacing = |line| SolidPitch::new(line, opts.bead_shape, opts.layer_um);
        let outer = spacing(opts.outer);
        let inner = spacing(opts.inner);
        let width = if opts.bead_shape == crate::bead::BeadShape::Rounded {
            let mm_per_unit = 1. / (1000. * SolidPitch::SCALE as f64);
            (f64::from(opts.outer.width_um as f32 / 1000.) / mm_per_unit) as i64
        } else {
            opts.outer.width_um * SolidPitch::SCALE
        };
        Self {
            solid,
            twice_shell: width + 2 * (outer.0 + i64::from(opts.walls - 1) * inner.0),
            inner,
        }
    }

    fn solid_reach(self) -> f64 {
        let shell = 0.5 * self.twice_shell as f64;
        f64::from((shell * std::f64::consts::SQRT_2) as f32) / SolidPitch::SCALE as f64
    }

    fn closing_radius(self) -> f64 {
        f64::from(0.55_f32 * 0.65 * 1.05 * self.solid.0 as f32) / SolidPitch::SCALE as f64
    }

    pub(super) fn settings(self) -> String {
        format!(
            "{:.2} µm solid pitch · {:.3} µm shell · {:.2} µm sparse reach",
            self.solid.um(),
            self.twice_shell as f64 / (2 * SolidPitch::SCALE) as f64,
            self.inner.um(),
        )
    }

    pub(super) fn air_surfaces(
        &self,
        air: &Regions,
        interior: &Regions,
        fill: &FillAreas,
        through: &Through,
    ) -> Result<Surfaces> {
        // Surface order matters. Each set of nearly parallel bridges
        // inherits its first member's heading. Keep the polygon sweep
        // order here, while preserving canonical published geometry.
        let contours = geometry::scan_contours(air)?;
        let order: BTreeMap<_, _> = contours
            .iter()
            .enumerate()
            .map(|(i, r)| (r[0], i))
            .collect();
        let mut bodies = geometry::components(&contours);
        bodies.sort_by_key(|r| order[&r[0][0]]);
        let mut spans: Vec<_> = bodies
            .into_iter()
            .enumerate()
            .map(|(root, body)| Span {
                bounds: bounds(&body),
                area: FinePolygons::new(&body),
                body,
                banks: vec![],
                root,
                direction: BridgeDirection(0),
                reverse_sweep: false,
            })
            .collect();

        let reach = self.solid_reach();
        let zones = if let Some(internal) = &fill.internal {
            vec![
                (&**internal, reach),
                (&*fill.sparse, self.inner.um()),
                (&*fill.top, reach),
            ]
        } else {
            vec![
                (&*fill.top, reach),
                (&*fill.bottom, reach),
                (&*fill.sparse, self.inner.um()),
            ]
        };
        let mut banks = vec![];
        for (zone, distance) in zones {
            // LayerRegion::process_external_surfaces uses the already
            // partitioned zones directly. Cutting each one against the
            // bridge a second time can round their shared crossing in
            // opposite directions and create a false unsupported edge.
            let islands = if fill.internal.is_some() {
                geometry::components(zone)
            } else {
                geometry::components(&geometry::difference(zone, air)?)
            };
            for bank in islands {
                expand(&mut spans, &bank, banks.len(), distance)?;
                banks.push(bank);
            }
        }
        let boundary = interior.iter().flat_map(|r| geometry::edges(r)).collect();
        let mut clusters: BTreeMap<usize, Vec<Span>> = BTreeMap::new();
        for mut span in spans {
            let anchors: Regions = span
                .banks
                .iter()
                .flat_map(|&i| banks[i].iter().cloned())
                .collect();
            (span.direction, span.reverse_sweep) = match through.heading(&span.body, &anchors)? {
                Some(heading) => heading,
                None => {
                    let anchors = if fill.internal.is_some() && span.banks.len() > 1 {
                        direction_banks(&span.body, &anchors)?
                    } else {
                        geometry::normalize(&anchors)?
                    };
                    let anchors = exposed_crossings(&span.body, anchors, &boundary)?;
                    direction(&span.body, &anchors)?
                }
            };
            let group = clusters.entry(span.root).or_default();
            if let Some(other) = group.iter_mut().find(|other| {
                let d = other.direction.0.abs_diff(span.direction.0);
                d.min(180000 - d) < 10000
            }) {
                other.area = other.area.union(&span.area)?;
                other.body.extend(span.body);
            } else {
                group.push(span);
            }
        }
        let radius = self.closing_radius();
        let mut out = vec![];
        let mut taken = FinePolygons::new(&[]);
        let interior = FinePolygons::new(interior);
        for mut group in clusters.into_values() {
            let mut all = FinePolygons::new(&[]);
            let split = group.len() > 1;
            for span in &mut group {
                if split {
                    all = all.union(&span.area)?;
                }
                span.area = close(&span.area, radius)?;
            }
            if split {
                partition(&mut group, &close(&all, radius)?, self.solid)?;
                // Fill.cpp 93–95, 460–471. Resolve residual overlap in
                // descending directed angle after allocating the anchors.
                // Reordering before partition would change its tie breaks.
                group.sort_by_key(|s| std::cmp::Reverse((s.reverse_sweep, s.direction)));
            }
            for span in group {
                let area = span.area.intersection(&interior)?.difference(&taken)?;
                if !area.is_empty() {
                    taken = taken.union(&area)?;
                    let detail = area.grid();
                    let area = detail.polygons().into_regions()?;
                    if area.is_empty() {
                        continue;
                    }
                    out.push(BridgeSurface {
                        detail: Some(Artifact::new(detail)),
                        area: Artifact::new(area),
                        direction: span.direction,
                        reverse_sweep: span.reverse_sweep,
                    });
                }
            }
        }
        Ok(out)
    }
}

fn touches([a, b]: [Point; 2], [c, d]: [Point; 2]) -> bool {
    (0..2).all(|i| a[i] <= d[i] && c[i] <= b[i])
}

// Overlap is transitive, and only expansions into the same bank
// establish membership. The original holes never compete for space.
fn expand(spans: &mut [Span], bank: &Regions, bank_id: usize, reach: f64) -> Result<()> {
    let boundary = FinePolygons::new(bank);
    let limit = bounds(bank);
    let mut waves: Vec<(usize, [Point; 2], Regions)> = vec![];
    for i in 0..spans.len() {
        if !touches(spans[i].bounds, limit) {
            continue;
        }
        let Some(wave) = FinePolygons::new(&spans[i].body).wave(&boundary, reach)? else {
            continue;
        };
        spans[i].area = spans[i].area.union(&wave)?;
        let front = wave.into_regions()?;
        spans[i].banks.push(bank_id);
        let bbox = bounds(&front);
        for (j, other_bounds, other) in &waves {
            if spans[*j].root == spans[i].root
                || !touches(bbox, *other_bounds)
                || geometry::intersection(&front, other)?.is_empty()
            {
                continue;
            }
            let (a, b) = (spans[*j].root, spans[i].root);
            for span in &mut *spans {
                if span.root == a.max(b) {
                    span.root = a.min(b);
                }
            }
        }
        waves.push((i, bbox, front));
    }
    Ok(())
}

// LayerRegion::partition_bridge_anchors. Preserve every body, then
// award contested bank pieces in quarter-pitch distance bands.
fn partition(group: &mut [Span], envelope: &FinePolygons, pitch: SolidPitch) -> Result<()> {
    let empty = || FinePolygons::new(&[]);
    let mut covered = empty();
    for i in 0..group.len() {
        let others = FinePolygons::from_rings(
            group
                .iter()
                .enumerate()
                .filter(|(j, _)| i != *j)
                .flat_map(|(_, s)| s.body.iter()),
        );
        let area = group[i].area.difference(&others)?;
        covered = covered.union(&area)?;
        group[i].area = area;
    }
    let gaps = envelope.difference(&covered)?;
    let mut contest = empty();
    covered = empty();
    for span in &mut *group {
        span.area = span.area.union(&gaps)?;
        contest = contest.union(&span.area.intersection(&covered)?)?;
        covered = covered.union(&span.area)?;
    }
    if contest.is_empty() {
        return Ok(());
    }

    if pitch.0 <= 0 || envelope.is_empty() {
        return Err("Invalid shared bridge bank or spacing".into());
    }
    // Keep quarter ticks until the offset. Rounding the solid pitch to
    // whole µm can change which group wins the last contested strip.
    let step = pitch.0 as f32 * 0.25;
    let significant = |pieces: FinePolygons| {
        let min_area = 0.01 * f64::from(step).powi(2);
        geometry::FineRegions::combine(
            pieces
                .grid()
                .components()
                .filter(|p| {
                    let area: i128 = p
                        .working_rings()
                        .iter()
                        .map(|r| geometry::twice_area(r))
                        .sum();
                    area as f64 >= 2. * min_area
                })
                .collect(),
        )
        .polygons()
    };
    let mut fronts = Vec::new();
    let mut reachable = empty();
    for span in &mut *group {
        let candidate = significant(span.area.intersection(&contest)?);
        reachable = reachable.union(&candidate)?;
        span.area = span.area.difference(&contest)?;
        fronts.push((FinePolygons::new(&span.body), candidate));
    }
    let [lo, hi] = bounds(&covered.into_working_rings());
    let extent = |i: usize| (hi[i] - lo[i]) as f64;
    let limit = (extent(0).hypot(extent(1)) / f64::from(step)).ceil() as usize + 1;
    let mut taken = empty();
    let mut claimed = vec![vec![]; group.len()];
    for k in 1..=limit {
        // Recompute the reach from each original body on every step,
        // keeping only the preceding reach and this step's earlier claims.
        let mut next = empty();
        for (strips, (body, candidate)) in claimed.iter_mut().zip(&fronts) {
            if candidate.is_empty() {
                continue;
            }
            let reach = body
                .round_grow(f64::from(k as f32 * step) / SolidPitch::SCALE as f64, 10.)?
                .intersection(candidate)?;
            if !reach.is_empty() {
                strips.push(reach.difference(&taken)?.grid());
                taken = taken.union(&reach)?;
                next = next.union(&reach)?;
            }
        }
        taken = next;
        if significant(reachable.difference(&taken)?).is_empty() {
            break;
        }
        if k == limit {
            return Err("Could not partition bridge anchors".into());
        }
    }
    for (span, strips) in group.iter_mut().zip(complete_claims(&contest, claimed)?) {
        span.area = span.area.union(&strips)?;
    }

    // Reassign a detached patch only if another group's connected area
    // touches it within Studio's 0.01 mm tolerance.
    let mut orphans = vec![];
    let mut near = vec![];
    for (i, s) in group.iter_mut().enumerate() {
        let body = FinePolygons::new(&s.body).grow(10.)?;
        let area = std::mem::replace(&mut s.area, empty()).grid();
        for part in area.components() {
            let part = part.polygons();
            if part.intersection(&body)?.is_empty() {
                orphans.push((i, part));
            } else {
                s.area = s.area.union(&part)?;
            }
        }
        near.push(s.area.grow(10.)?);
    }
    for (i, part) in orphans {
        let mut owner = i;
        for (j, area) in near.iter().enumerate() {
            if i != j && !part.intersection(area)?.is_empty() {
                owner = j;
                break;
            }
        }
        group[owner].area = group[owner].area.union(&part)?;
    }
    Ok(())
}

// The last reach determines when to stop. Rounded offsets may retreat
// along an edge, so only strips unclaimed across *all* steps are residual.
fn complete_claims(
    contest: &FinePolygons,
    mut claimed: Vec<Vec<geometry::FineRegions>>,
) -> Result<Vec<FinePolygons>> {
    let all = geometry::FineRegions::combine(claimed.iter().flatten().cloned().collect());
    claimed[0].push(contest.difference(&all.polygons())?.grid());
    Ok(claimed
        .into_iter()
        .map(|strips| geometry::FineRegions::combine(strips).polygons())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Ring;

    fn rect([x, y]: Point, [u, v]: Point) -> Ring {
        vec![[x, y], [u, y], [u, v], [x, v]]
    }

    #[test]
    fn surrounding_support_uses_area_even_with_uneven_tessellation() {
        let mut body = vec![rect([0, 0], [9000, 3000])];
        let outside = vec![rect([-500, -500], [9500, 3500])];
        let banks = geometry::difference(&outside, &body).unwrap();
        // One quarter of the long edge has a point every 10 µm.
        body[0].splice(1..1, (1..225).map(|i| [i * 10, 0]));
        assert_eq!(
            direction(&body, &banks).unwrap(),
            (BridgeDirection(90_000), true)
        );
        // With only two piers, the floating edges set the long axis.
        let piers = vec![
            rect([-500, -500], [0, 3500]),
            rect([9000, -500], [9500, 3500]),
        ];
        assert_eq!(direction(&body, &piers).unwrap().0, BridgeDirection(0));
    }

    #[test]
    fn signed_moments_subtract_holes_and_survive_translation() {
        let mut body = vec![rect([0, 0], [8000, 7000]), rect([500, 1500], [7500, 5500])];
        // Cutting out a sufficiently wide central strip makes Y the
        // longest axis even though X is wider at the outermost points.
        body[1].reverse();
        assert_eq!(minor_axis(&body), BridgeDirection(0));
        for p in body.iter_mut().flatten() {
            *p = [1_000_000 + p[0] - p[1], -2_000_000 + p[0] + p[1]];
        }
        assert_eq!(minor_axis(&body), BridgeDirection(45_000));
        assert_eq!(minor_axis(&vec![]), BridgeDirection(0));
    }

    #[test]
    fn a_wave_cannot_cross_a_slit_narrower_than_its_first_step() {
        let span = FinePolygons::new(&[rect([0, 0], [3000, 3000])]);
        let touching = FinePolygons::new(&[rect([3000, 0], [6000, 3000])]);
        let detached = FinePolygons::new(&[rect([3020, 0], [6000, 3000])]);
        let front = span.wave(&touching, 1000.).unwrap().unwrap();
        assert!(!front.is_empty());
        assert!(front.difference(&touching).unwrap().is_empty());
        assert!(span.wave(&detached, 1000.).unwrap().is_none());
    }

    #[test]
    fn only_a_shared_clipping_vertex_can_inherit_the_body_edge() {
        let a = [0, 0];
        let b = [1000, 250];
        let body = vec![vec![[0, -1000], [1000, -1000], b, a]];
        let split = |height| {
            let p = [503, height];
            let end = [503, 1000];
            vec![vec![a, p, end, [0, 1000]], vec![p, b, [1000, 1000], end]]
        };
        let has_edge = |rings: &Regions| {
            rings
                .iter()
                .flat_map(|r| geometry::edges(r))
                .any(|e| e == [a, b])
        };
        // At x=503 the exact height is 125.75 µm. Rounding to 126
        // puts the two adjacent bank edges outside the safety offset.
        let banks = split(126);
        let single = geometry::normalize(&banks).unwrap();
        assert!(!has_edge(&single));
        assert!(has_edge(&direction_banks(&body, &banks).unwrap()));
        // A real notch, a single bank or an unrelated boundary lacks
        // evidence of a shared cut on the bridge edge.
        assert!(!has_edge(&direction_banks(&body, &split(127)).unwrap()));
        assert!(!has_edge(&direction_banks(&body, &single).unwrap()));
        assert!(!has_edge(&direction_banks(&vec![], &banks).unwrap()));
    }

    #[test]
    fn only_a_shared_crossing_on_the_fill_boundary_exposes_the_long_edge() {
        let a = [0, 0];
        let b = [201, 1000];
        let axis = |x, boundary| {
            let p = [x, 599];
            let body = vec![vec![a, p, [-400, 100], [-400, 0]]];
            let bank = vec![vec![
                a,
                b,
                [-1000, 1000],
                [-1000, 0],
                [-400, 0],
                [-400, 100],
                p,
            ]];
            let bank = exposed_crossings(&body, bank, &boundary).unwrap();
            direction(&body, &bank).unwrap().0
        };
        // At y=599 the edge crosses x=120.399. The projected bank
        // folds across it and hides the longer exposed edge.
        assert!(axis(120, BTreeSet::from([[a, b]])).0 > 70_000);
        assert_eq!(axis(119, BTreeSet::from([[a, b]])), BridgeDirection(0));
        assert_eq!(axis(120, BTreeSet::new()), BridgeDirection(0));
    }

    #[test]
    fn a_boundary_split_requires_contact_with_the_closed_rounding_cell() {
        // The contour x = y / 1001 passes through (0.5, 500.5).
        // Of three successive cells centred at x=0, it crosses the
        // first, just touches the second and misses the third.
        for (height, shared) in [(500, true), (501, true), (502, false)] {
            let a = [0, 0];
            let b = [1, 1001];
            let p = [0, height];
            let body = vec![a, p, [-400, 100], [-400, 0]];
            let bank = vec![a, b, [-1000, 1001], [-1000, 0], [-400, 0], [-400, 100], p];
            // Reflect and reverse winding to exercise cuts at both ends
            // of a contour segment away from the origin.
            for mirror in [false, true] {
                let sign = if mirror { -1 } else { 1 };
                let map = |[x, y]: Point| [sign * x - 3000, y + 2000];
                let shape = |ring: &Ring| {
                    let mut ring: Ring = ring.iter().copied().map(map).collect();
                    if mirror {
                        ring.reverse();
                    }
                    vec![ring]
                };
                let edge = if mirror { [b, a] } else { [a, b] }.map(map);
                let body = shape(&body);
                let bank = shape(&bank);
                assert_eq!(rounded_cut(edge[0], edge[1], map(p)), shared);
                let actual = exposed_crossings(&body, bank, &BTreeSet::from([edge])).unwrap();
                let expected = if shared { 90_000 } else { 0 };
                assert_eq!(
                    direction(&body, &actual).unwrap().0,
                    BridgeDirection(expected)
                );
            }
        }
    }

    #[test]
    fn adjacent_projected_banks_share_a_rounded_crossing() {
        let interior = vec![rect([-11000, -1000], [1000, 2700])];
        let body = vec![vec![
            [-10000, 0],
            [-1000, 0],
            [-1300, 850],
            [-1000, 1700],
            [-10000, 1700],
        ]];
        // At y=215 the sloping edge crosses x=-1075.882... . Both
        // projected zones have the same nearest micrometre vertex.
        let mut cut = body.clone();
        cut[0].insert(2, [-1076, 215]);
        let banks = geometry::difference(&interior, &cut).unwrap();
        let lower = vec![rect([-11000, -1000], [1000, 215])];
        let fill = FillAreas {
            sparse: Artifact::new(geometry::difference(&banks, &lower).unwrap()),
            top: Artifact::default(),
            bottom: Artifact::new(body.clone()),
            internal: Some(Artifact::new(
                geometry::intersection(&banks, &lower).unwrap(),
            )),
        };
        let finder = Expansion {
            solid: SolidPitch(38000),
            twice_shell: 200000,
            inner: SolidPitch(40000),
        };
        let surfaces = finder
            .air_surfaces(&body, &interior, &fill, &Through::default())
            .unwrap();
        // Both components receive seeds, so the complete bank selects
        // the minor axis. No exposed diagonal should override it.
        assert_eq!(surfaces.len(), 1);
        assert_eq!(surfaces[0].direction, BridgeDirection(90_000));
    }

    #[test]
    fn small_sparse_pocket_changes_the_exposed_bridge_direction_before_promotion() {
        // A 100 µm slot between the bridge arms cannot receive an 80 µm
        // seed offset from either side. Its unsupported flanks run along X.
        let interior = vec![rect([-1000, -1000], [10000, 3800])];
        let slot = vec![rect([7700, 1350], [9000, 1450])];
        let body = geometry::difference(&[rect([0, 0], [9000, 2800])], &slot).unwrap();
        let pocket = vec![rect([7700, 1350], [8500, 1450])];
        let banks = geometry::difference(&interior, &body).unwrap();
        let mut fill = FillAreas {
            sparse: Artifact::new(pocket.clone()),
            top: Artifact::default(),
            bottom: Artifact::new(body.clone()),
            internal: Some(Artifact::new(
                geometry::difference(&banks, &pocket).unwrap(),
            )),
        };
        let finder = Expansion {
            solid: SolidPitch(38000),
            twice_shell: 200000,
            inner: SolidPitch(40000),
        };
        let axis = |fill: &FillAreas| {
            let faces = finder
                .air_surfaces(&body, &interior, fill, &Through::default())
                .unwrap();
            assert_eq!(faces.len(), 1);
            faces[0].direction
        };
        assert_eq!(axis(&fill), BridgeDirection(0));
        // Once the pocket is promoted it shares a bank with the entire
        // perimeter. The principal axis of the symmetric body is now used.
        fill.sparse = Artifact::default();
        fill.internal = Some(Artifact::new(banks));
        assert_eq!(axis(&fill), BridgeDirection(90_000));
    }

    #[test]
    fn a_retreating_front_cannot_return_an_earlier_strip_as_residual() {
        let bank = |lo, hi| FinePolygons::new(&[rect([lo, 0], [hi, 1000])]);
        let claims = vec![
            vec![bank(0, 1000).grid()],
            vec![bank(1001, 1002).grid(), bank(1002, 2000).grid()],
        ];
        let areas = complete_claims(&bank(0, 2000), claims).unwrap();
        // The lower group takes the 1 µm leftover only. The first
        // narrow claim of the second group stays with its original owner.
        assert!(areas[0].intersection(&areas[1]).unwrap().is_empty());
        assert!(bank(0, 1001).difference(&areas[0]).unwrap().is_empty());
        assert!(bank(1001, 2000).difference(&areas[1]).unwrap().is_empty());
    }

    #[test]
    fn shared_bank_keeps_the_quarter_tick_and_the_group_priority() {
        // LayerRegion.cpp 432–564 with Clipper 6. Both bodies can reach
        // the entire rectangular bank. On step six the earlier group
        // wins the distance tie up to the other group's fifth front.
        for (pitch, left_first, right_first) in [
            (37707, 252866, 247134),
            (37686, 252893, 247108),
            (37700, 252875, 247125),
        ] {
            for gap in [999, 1000, 1001] {
                let bank = rect([0, 0], [4000 + gap, 6000]);
                let span = |x| {
                    let body = vec![rect([x, 0], [x + 2000, 6000])];
                    Span {
                        bounds: bounds(&body),
                        body,
                        area: FinePolygons::new(std::slice::from_ref(&bank)),
                        banks: vec![],
                        direction: BridgeDirection(0),
                        reverse_sweep: false,
                        root: 0,
                    }
                };
                for (first, cut) in [(0, left_first + (gap - 1000) * 100), (1, right_first)] {
                    let mut group = [span(0), span(2000 + gap)];
                    group.swap(0, first);
                    let envelope = FinePolygons::new(std::slice::from_ref(&bank));
                    partition(&mut group, &envelope, SolidPitch(pitch)).unwrap();
                    group.swap(0, first);
                    let [left, right] = group.map(|s| bounds(&s.area.into_working_rings()));
                    assert_eq!(
                        (left[1][0], right[0][0]),
                        (cut, cut),
                        "{pitch} {gap} {first}"
                    );
                }
            }
        }
    }

    #[test]
    fn different_directions_share_the_bank_but_never_each_others_body() {
        let left = vec![rect([0, 0], [2000, 6000])];
        let right = vec![rect([3000, 2000], [9000, 4000])];
        let air = geometry::normalize(&[left[0].clone(), right[0].clone()]).unwrap();
        let interior = vec![rect([-2000, -2000], [11000, 8000])];
        let fill = FillAreas {
            sparse: Artifact::default(),
            top: Artifact::default(),
            bottom: Artifact::new(air.clone()),
            internal: Some(Artifact::new(
                geometry::difference(&interior, &air).unwrap(),
            )),
        };
        let finder = Expansion {
            solid: SolidPitch(38000),
            twice_shell: 200000,
            inner: SolidPitch(41000),
        };
        let run = || {
            finder
                .air_surfaces(&air, &interior, &fill, &Through::default())
                .unwrap()
        };
        let result = run();
        assert_eq!(result.len(), 2);
        let at = |axis| {
            &*result
                .iter()
                .find(|f| f.direction == BridgeDirection(axis))
                .unwrap()
                .area
        };
        let (a, b) = (at(0), at(90_000));
        assert!(geometry::difference(&left, a).unwrap().is_empty());
        assert!(geometry::difference(&right, b).unwrap().is_empty());
        assert!(geometry::intersection(a, b).unwrap().is_empty());
        assert!(geometry::contains(&a[0], [2250, 3000]));
        assert!(geometry::contains(&b[0], [2750, 3000]));
        for (src, again) in result.iter().zip(run()) {
            assert_eq!(src.direction, again.direction);
            assert_eq!(src.area.fingerprint(), again.area.fingerprint());
        }
    }
}
