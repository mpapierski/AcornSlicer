// SPDX-License-Identifier: AGPL-3.0-only
//! Top, bottom and bridge surfaces that grow into the infill to rest on it: Bambu Studio
//! v02.09.02.62, `LayerRegion::process_external_surfaces()` of src/libslic3r/LayerRegion.cpp
//! (Prusa Research, Bambu Lab and contributors).
use crate::expansion::{self, Expansion, Parameters, Seed, sort_by};
use crate::surfaces::{Kind, Surface, append, of_kinds};
use crate::{Flow, bridge_direction, scale};
use clipper6::ApplySafetyOffset::No;
use clipper6::ex_polygon::{to_polygons, to_polylines};
use clipper6::{
    BoundingBox, ClipperOffset, EPSILON, EndType, ExPolygon, ExPolygons, JoinType, Paths, Point,
    Polygon, Polygons, SCALED_EPSILON, clip_clipper_polygons_with_subject_bbox, closing_ex,
    closing_ex_expolygons, diff, diff_ex, diff_pl, expand, intersection, intersection_ex, union_,
    union_ex,
};
use std::collections::BTreeMap;
use std::f64::consts::PI;

/// `ExpansionZone`: areas that others may grow into.
struct Zone {
    areas: ExPolygons,
    params: Parameters,
}

/// Bridges in clearly different directions are at least this far apart, degrees.
const SEPARATE_ANGLE: f64 = 10.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flows {
    pub external: Flow,
    pub inner: Flow,
    pub solid: Flow,
}

/// Lists of areas next to each other, numbered through all zones.
fn grown_areas(zones: &[Zone], index: usize) -> &ExPolygon {
    zones.iter().flat_map(|zone| &zone.areas).nth(index).expect("an area of a zone")
}

/// `get_grouped_bridges()`: the first bridge of those whose anchors overlap, for each one.
fn overlap_groups(count: usize, expansions: &[Expansion<ExPolygon>]) -> Vec<usize> {
    let mut groups: Vec<_> = (0..count).collect();
    let head = |groups: &[usize], mut i: usize| {
        while groups[i] != i {
            i = groups[i];
        }
        i
    };
    for same_boundary in expansions.chunk_by(|a, b| a.boundary == b.boundary) {
        let bounds: Vec<_> =
            same_boundary.iter().map(|e| e.area.contour.bounding_box()).collect();
        for (i, a) in same_boundary.iter().enumerate() {
            for (j, b) in same_boundary.iter().enumerate().skip(i + 1) {
                let meet = || !intersection(&a.area.contour, &b.area.contour, No).is_empty();
                if a.source != b.source && bounds[i].overlap(&bounds[j]) && meet() {
                    let [a, b] = [a.source, b.source].map(|source| head(&groups, source));
                    groups[a.max(b)] = a.min(b);
                }
            }
        }
    }
    (0..count).map(|i| head(&groups, i)).collect()
}

/// `detect_bridge_directions()`. The anchors are sorted by source.
fn directions(bridges: &[ExPolygon], anchors: &[Seed], zones: &[Zone]) -> Vec<f64> {
    let direction = |(i, bridge): (usize, &ExPolygon)| {
        let mut boundaries: Vec<_> =
            anchors.iter().filter(|a| a.source == i).map(|a| a.boundary).collect();
        boundaries.dedup();
        let areas: Polygons = boundaries
            .into_iter()
            .flat_map(|b| to_polygons(std::slice::from_ref(grown_areas(zones, b))))
            .collect();
        let bridge = std::slice::from_ref(bridge);
        let supported = expand(&areas, SCALED_EPSILON as f32);
        let floating = diff_pl(&to_polylines(bridge), &supported);
        let floating: Vec<_> = floating.iter().flat_map(|line| line.lines()).collect();
        let (direction, _) = bridge_direction::detect(&floating, &to_polygons(bridge));
        PI + direction.y.atan2(direction.x)
    };
    bridges.iter().enumerate().map(direction).collect()
}

/// `Geometry::directions_parallel()`.
fn are_parallel(a: f64, b: f64, max_difference: f64) -> bool {
    let difference = (a - b).abs();
    let max_difference = max_difference + EPSILON;
    difference < max_difference || (difference - PI).abs() < max_difference
}

/// `separate_bridge_directions()`: the first bridge of the same group and direction.
fn direction_groups(overlaps: &[usize], angles: &[f64]) -> Vec<usize> {
    let mut groups: Vec<usize> = Vec::new();
    for (i, &overlap) in overlaps.iter().enumerate() {
        let fits = |&j: &usize| {
            overlaps[j] == overlap
                && groups[j] == j
                && are_parallel(angles[i] % PI, angles[j] % PI, PI * SEPARATE_ANGLE / 180.)
        };
        groups.push((overlap..i).find(fits).unwrap_or(i));
    }
    groups
}

/// `BridgeGroupArea`.
struct Group {
    overlap: usize,
    angle: f64,
    bodies: ExPolygons,
    area: ExPolygons,
}

/// `grow_bodies()`: a round offset that keeps every vertex.
fn grow_bodies(bodies: &[Polygon], distance: f32, arc_tolerance: f64) -> Polygons {
    let mut offset = ClipperOffset::new(2., arc_tolerance, 0.);
    let paths = bodies.iter().map(|p| p.points.as_slice());
    offset.add_paths(paths, JoinType::Round, EndType::ClosedPolygon);
    let mut out = Paths::new();
    offset.execute(&mut out, f64::from(distance));
    out.into_iter().map(Polygon::from).collect()
}

fn rectangle(b: &BoundingBox) -> Polygon {
    let point = |x, y| Point { x, y };
    vec![b.min, point(b.max.x, b.min.y), b.max, point(b.min.x, b.max.y)].into()
}

/// `partition_bridge_anchors()`: anchors that bridges of several directions share go to the
/// nearest bridge.
fn partition_anchors(groups: &mut [&mut Group], whole: &[ExPolygon], solid_spacing: f32) {
    for i in 0..groups.len() {
        let others = groups.iter().enumerate().filter(|&(j, _)| j != i);
        let others: Polygons = others.flat_map(|(_, g)| to_polygons(&g.bodies)).collect();
        groups[i].area = diff_ex(&groups[i].area, &others, No);
    }
    let covered: Polygons = groups.iter().flat_map(|g| to_polygons(&g.area)).collect();
    let gaps = diff(&to_polygons(whole), &covered, No);
    if !gaps.is_empty() {
        for group in groups.iter_mut() {
            let mut area = to_polygons(&group.area);
            area.extend_from_slice(&gaps);
            group.area = union_ex(&area);
        }
    }

    let (mut contested, mut covered) = (Polygons::new(), Polygons::new());
    for group in groups.iter() {
        let area = to_polygons(&group.area);
        if !covered.is_empty() {
            contested.extend(intersection(&area, &covered, No));
        }
        covered.extend(area);
    }
    let contested = union_(&contested);
    if contested.is_empty() {
        return;
    }
    let mut claimed = claim_contested(groups, &contested, solid_spacing);
    let all_claimed: Polygons = claimed.iter().flatten().cloned().collect();
    claimed[0].extend(diff(&contested, &all_claimed, No));
    for (group, claimed) in groups.iter_mut().zip(claimed) {
        let mut area = diff(&to_polygons(&group.area), &contested, No);
        area.extend(claimed);
        group.area = union_ex(&area);
    }
    reattach_orphans(groups);
}

/// The contested area that the growing bridges of each group reach first.
fn claim_contested(
    groups: &[&mut Group],
    contested: &Polygons,
    solid_spacing: f32,
) -> Vec<Polygons> {
    let step = 0.25 * solid_spacing;
    let arc_tolerance = scale(0.01);
    let min_area = 0.01 * f64::from(step) * f64::from(step);
    let drop_noise = |mut areas: ExPolygons| {
        areas.retain(|ex| ex.area() >= min_area);
        to_polygons(&areas)
    };
    let contested_bounds = clipper6::polygon::get_extents(contested);
    let mut bounds = contested_bounds;
    let mut candidates = Vec::new();
    let mut bodies = Vec::new();
    for group in groups {
        candidates.push(drop_noise(intersection_ex(&to_polygons(&group.area), contested, No)));
        let body = to_polygons(&group.bodies);
        bounds.merge(&clipper6::polygon::get_extents(&body));
        bodies.push(body);
    }
    let reachable = union_(&candidates.concat());

    let mut claimed = vec![Polygons::new(); groups.len()];
    let max_steps = (bounds.size().cast().norm() / f64::from(step)).ceil() as usize + 1;
    let mut reached_before = Polygons::new();
    for i in 1..=max_steps {
        let distance = step * i as f32;
        let clip = rectangle(&contested_bounds.inflated(f64::from(distance + step)));
        let mut taken = reached_before;
        let mut reached = Polygons::new();
        for ((candidates, bodies), claimed) in candidates.iter().zip(&bodies).zip(&mut claimed) {
            if candidates.is_empty() {
                continue;
            }
            let body = intersection(bodies, &clip, No);
            if body.is_empty() {
                continue;
            }
            let reach = intersection(candidates, &grow_bodies(&body, distance, arc_tolerance), No);
            if reach.is_empty() {
                continue;
            }
            if taken.is_empty() {
                claimed.extend_from_slice(&reach);
            } else {
                claimed.extend(diff(&reach, &taken, No));
            }
            taken.extend_from_slice(&reach);
            reached.extend(reach);
        }
        reached_before = union_(&reached);
        if drop_noise(diff_ex(&reachable, &reached_before, No)).is_empty() {
            break;
        }
    }
    claimed
}

/// Pieces cut off from their bridge go to a group that touches them.
fn reattach_orphans(groups: &mut [&mut Group]) {
    let touch = scale(0.01) as f32;
    let meets = |piece: &ExPolygon, areas: &Polygons| {
        let bounds = piece.contour.bounding_box().inflated(SCALED_EPSILON);
        let near = clip_clipper_polygons_with_subject_bbox(areas, &bounds, false);
        !intersection_ex(piece, &near, No).is_empty()
    };
    let mut orphans = Vec::new();
    for group in groups.iter_mut() {
        let bodies = expand(&to_polygons(&group.bodies), touch);
        let area = std::mem::take(&mut group.area).into_iter();
        let (kept, cut_off): (Vec<_>, Vec<_>) = area.partition(|piece| meets(piece, &bodies));
        group.area = kept;
        orphans.push(cut_off);
    }
    let grown = |group: &&mut Group| expand(&to_polygons(&group.area), touch);
    let areas: Vec<_> = groups.iter().map(grown).collect();
    let had_orphans: Vec<_> = orphans.iter().map(|o| !o.is_empty()).collect();
    for (i, orphans) in orphans.into_iter().enumerate() {
        for orphan in orphans {
            let owner = (0..areas.len()).find(|&j| j != i && meets(&orphan, &areas[j]));
            groups[owner.unwrap_or(i)].area.push(orphan);
        }
    }
    for (group, had_orphans) in groups.iter_mut().zip(had_orphans) {
        if had_orphans || group.area.len() > 1 {
            group.area = union_ex(&group.area);
        }
    }
}

/// `expand_bridges_detect_orientations()`.
fn expand_bridges(
    surfaces: &[Surface],
    zones: &mut [Zone],
    closing_radius: f32,
    solid_spacing: f32,
) -> Vec<Surface> {
    let bridges: ExPolygons =
        of_kinds(surfaces, &[Kind::BottomBridge]).into_iter().cloned().collect();
    if bridges.is_empty() {
        return Vec::new();
    }
    let (mut anchors, mut expansions) = (Vec::new(), Vec::new());
    let mut first = 0;
    let mut expanded = Vec::new();
    for zone in zones.iter() {
        let mut seeds = expansion::seeds(&bridges, &zone.areas, &zone.params);
        let mut grown = expansion::propagate_ex(&seeds, &zone.areas, &zone.params);
        seeds.iter_mut().for_each(|seed| seed.boundary += first);
        grown.iter_mut().for_each(|expansion| expansion.boundary += first);
        first += zone.areas.len();
        expanded.push(!grown.is_empty());
        anchors.append(&mut seeds);
        expansions.append(&mut grown);
    }
    let overlaps = overlap_groups(bridges.len(), &expansions);
    sort_by(&mut anchors, |a, b| (a.source, a.boundary) < (b.source, b.boundary));
    let angles = directions(&bridges, &anchors, zones);
    let groups = direction_groups(&overlaps, &angles);
    let is_split = |overlap| {
        (0..groups.len()).any(|i| overlaps[i] == overlap && groups[i] != overlap)
    };
    sort_by(&mut expansions, |a, b| (a.source, a.boundary) < (b.source, b.boundary));

    let mut areas = Vec::new();
    let mut overlap_areas = BTreeMap::<_, Polygons>::new();
    for i in (0..groups.len()).filter(|&i| groups[i] == i) {
        let overlap = overlaps[i];
        let mut parts = Polygons::new();
        let mut bodies = ExPolygons::new();
        for j in (i..groups.len()).filter(|&j| groups[j] == i) {
            bodies.push(bridges[j].clone());
            parts.extend(to_polygons(&bridges[j..=j]));
            for expansion in expansions.iter().filter(|e| e.source == j) {
                parts.extend(to_polygons(std::slice::from_ref(&expansion.area)));
            }
        }
        let area = closing_ex(&parts, closing_radius, closing_radius);
        if is_split(overlap) {
            overlap_areas.entry(overlap).or_default().extend(parts);
        }
        areas.push(Group { overlap, angle: angles[i], bodies, area });
    }
    for (overlap, parts) in overlap_areas {
        let mut members: Vec<_> = areas.iter_mut().filter(|g| g.overlap == overlap).collect();
        let whole = closing_ex(&parts, closing_radius, closing_radius);
        partition_anchors(&mut members, &whole, solid_spacing);
    }
    let surface = |angle, expolygon| Surface {
        bridge_angle: angle,
        ..Surface::new(Kind::BottomBridge, expolygon)
    };
    let out: Vec<_> = areas
        .into_iter()
        .flat_map(|g| g.area.into_iter().map(move |ex| surface(g.angle, ex)))
        .collect();
    let taken: Vec<_> = out.iter().map(|s| &s.expolygon).collect();
    for (zone, expanded) in zones.iter_mut().zip(expanded) {
        if expanded {
            zone.areas = diff_ex(&zone.areas, &taken, No);
        }
    }
    out
}

/// `expand_merge_surfaces()`.
fn expand_merge(sources: ExPolygons, zones: &mut [Zone], closing_radius: f32) -> ExPolygons {
    if sources.is_empty() {
        return sources;
    }
    let mut expansions = Vec::new();
    let mut expanded = Vec::new();
    for zone in zones.iter() {
        let seeds = expansion::seeds(&sources, &zone.areas, &zone.params);
        let grown = expansion::propagate(&seeds, &zone.areas, &zone.params);
        expanded.push(!grown.is_empty());
        for Expansion { area, source, boundary } in grown {
            let part = |area| Expansion { area, source, boundary };
            expansions.extend(area.into_iter().map(part));
        }
    }
    let areas = expansion::merge(sources, expansions);
    let areas = closing_ex_expolygons(&areas, closing_radius);
    for (zone, expanded) in zones.iter_mut().zip(expanded) {
        if expanded {
            zone.areas = diff_ex(&zone.areas, &areas, No);
        }
    }
    areas
}

/// `expand_merge_surfaces()` for bridges whose direction is a setting.
fn turn_bridges(
    surfaces: &[Surface],
    zones: &mut [Zone],
    closing_radius: f32,
    angle: f64,
) -> Vec<Surface> {
    let bridges = of_kinds(surfaces, &[Kind::BottomBridge]).into_iter().cloned().collect();
    let bridges = expand_merge(bridges, zones, closing_radius).into_iter();
    let bridge = |area| Surface { bridge_angle: angle, ..Surface::new(Kind::BottomBridge, area) };
    bridges.map(bridge).collect()
}

/// `LayerRegion::process_external_surfaces()` for `walls` walls, before `fill_small_areas()`.
/// `bridge_angle` is that of the settings, in degrees. Without it each bridge gets the best one.
pub fn process(
    surfaces: &[Surface],
    flows: &Flows,
    walls: u32,
    bridge_angle: Option<f64>,
) -> Vec<Surface> {
    let [outer, inner, solid] =
        [flows.external, flows.inner, flows.solid].map(|flow| flow.scaled_spacing());
    let (shell, inside) = if walls > 0 {
        let first = 0.5_f32.mul_add(flows.external.scaled_width() as f32, outer as f32);
        (first + (inner * (walls as i32 - 1)) as f32, inner as f32)
    } else {
        (SCALED_EPSILON as f32, SCALED_EPSILON as f32)
    };
    let step = scale(0.1) as f32;
    let into_solid = Parameters::new((f64::from(shell) * 2_f64.sqrt()) as f32, step, 5);
    let into_sparse = Parameters::new(inside, step, 5);
    let closing_radius = 0.55_f32 * 0.65 * 1.05 * solid as f32;
    let zone = |kind, params| Zone { areas: union_ex(&of_kinds(surfaces, &[kind])), params };
    let mut zones = vec![
        zone(Kind::InternalSolid, into_solid),
        zone(Kind::Internal, into_sparse),
        zone(Kind::Top, into_solid),
    ];
    let bridges = match bridge_angle {
        Some(degrees) => turn_bridges(surfaces, &mut zones, closing_radius, PI * degrees / 180.),
        None => expand_bridges(surfaces, &mut zones, closing_radius, solid as f32),
    };
    let tops = zones.pop().map_or(vec![], |zone| zone.areas);
    let bottoms = of_kinds(surfaces, &[Kind::Bottom]).into_iter().cloned().collect();
    let bottoms = expand_merge(bottoms, &mut zones, closing_radius);
    let tops = expand_merge(tops, &mut zones, closing_radius);

    let [shells, sparse] = [0, 1].map(|i| std::mem::take(&mut zones[i].areas));
    let mut out = Vec::new();
    append(&mut out, shells, Kind::InternalSolid);
    append(&mut out, sparse, Kind::Internal);
    out.extend(bridges);
    append(&mut out, bottoms, Kind::Bottom);
    append(&mut out, tops, Kind::Top);
    out
}

/// The end of `process_external_surfaces()`: the `small_areas()` join the solid ones, which come
/// first.
pub fn fill_small_areas(surfaces: &[Surface], small: &[usize]) -> Vec<Surface> {
    if small.is_empty() {
        return surfaces.to_vec();
    }
    let mut shells = of_kinds(surfaces, &[Kind::InternalSolid]);
    shells.extend(small.iter().map(|&i| &surfaces[i].expolygon));
    let mut out = Vec::new();
    append(&mut out, union_ex(&shells), Kind::InternalSolid);
    let rest = surfaces.iter().enumerate().filter(|(i, _)| !small.contains(i));
    out.extend(rest.map(|(_, s)| s).filter(|s| s.kind != Kind::InternalSolid).cloned());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gap between two solid areas.
    fn gap() -> Vec<Surface> {
        let area = |kind, [left, right]: [f64; 2]| {
            let corners = [[left, 0.], [right, 0.], [right, 5.], [left, 5.]];
            let points = corners.map(|[x, y]| Point { x: scale(x) as i32, y: scale(y) as i32 });
            Surface::new(kind, ExPolygon { contour: points.to_vec().into(), holes: Vec::new() })
        };
        vec![
            area(Kind::InternalSolid, [0., 5.]),
            area(Kind::BottomBridge, [5., 15.]),
            area(Kind::InternalSolid, [15., 20.]),
        ]
    }

    #[test]
    fn a_bridge_can_have_the_direction_of_the_settings() {
        let flow = |width| Flow::new(width, 0.2, 0.4);
        let flows = Flows { external: flow(0.42), inner: flow(0.45), solid: flow(0.42) };
        let bridge = |angle| {
            let mut out = process(&gap(), &flows, 2, angle);
            out.retain(|surface| surface.kind == Kind::BottomBridge);
            assert_eq!(out.len(), 1);
            out.remove(0)
        };
        let across = bridge(None);
        assert!((across.bridge_angle % PI).sin().abs() < 1e-6, "{}", across.bridge_angle);
        for degrees in [45., 180., 200.] {
            let turned = bridge(Some(degrees));
            assert_eq!(turned.bridge_angle, PI * degrees / 180.);
            // It rests on both sides as before, but for the offsets of a tenth of a micrometre.
            let [new, old] = [&turned, &across].map(|s| s.expolygon.contour.bounding_box());
            for (a, b) in [(new.min, old.min), (new.max, old.max)] {
                assert!(a.x.abs_diff(b.x) <= 10 && a.y.abs_diff(b.y) <= 10, "{new:?} and {old:?}");
            }
        }
        let [wide, open] = [&across.expolygon, &gap()[1].expolygon].map(|e| e.contour.bounding_box().size().x);
        assert!(f64::from(wide) > f64::from(open) + scale(1.), "{wide} of {open}");
    }
}
