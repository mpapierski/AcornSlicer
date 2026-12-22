// SPDX-License-Identifier: AGPL-3.0-only
//! Bridges of solid infill over sparse infill: Bambu Studio v02.09.02.62,
//! `PrintObject::bridge_over_infill()` (Prusa Research, Bambu Lab and contributors). For
//! rectilinear sparse infill, one material and one nozzle.
//!
//! The bridges are thicker than a layer, so those of a layer keep clear of the ones just
//! below. `clusters()` names the layers that have to be worked on in turn, and `depth()` those
//! below that they need.
use crate::aabb_lines::UnitLineTree;
use crate::expansion::sort_by;
use crate::fill::group::{Choice, Flows, groups};
use crate::fill::{Group, rectilinear};
use crate::surfaces::{self, Kind, Surface, of_kinds, polygons, remove_kinds};
use crate::{Flow, scale};
use clipper6::ex_polygon::to_polygons;
use clipper6::polygon::{area, get_extents, to_polylines};
use clipper6::sort::std_sort;
use clipper6::{
    ApplySafetyOffset::No,
    BoundingBox, EPSILON, ExPolygon, ExPolygons, Line, Point, Polygon, Polygons, Polyline,
    Polylines, SCALED_EPSILON, closing, closing_ex_expolygons, diff, diff_ex, expand, intersection,
    intersection_ex, intersection_pl, opening, shrink, union_ex, union_safety_offset,
    union_both, union_safety_offset_ex,
};
use std::f64::consts::PI;
use std::hash::{Hash, Hasher};

const TINY: f32 = SCALED_EPSILON as f32;
/// `target_flow_height_factor`: how much of a bridge has to fit into sparse infill.
const FITTING_HEIGHT: f32 = 0.9;

/// What the bridges of a layer depend on.
#[derive(Clone, Copy, Debug)]
pub struct Layer<'a> {
    pub surfaces: &'a [Surface],
    /// `fill_expolygons`: everything inside the walls.
    pub fill: &'a [ExPolygon],
    /// Height of its top, mm.
    pub print_z: f64,
    pub solid: Flow,
}

/// `CandidateSurface`: solid infill that becomes a bridge.
#[derive(Clone, Debug, PartialEq)]
pub struct Bridge {
    /// The surface of the layer that it is a part of.
    pub surface: usize,
    pub area: Polygons,
    /// Radians.
    pub angle: f64,
}

impl Hash for Bridge {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (self.surface, &self.area, self.angle.to_bits()).hash(h);
    }
}

/// The parts of the solid infill of `layer` that `lower` does not support.
pub fn candidates(layer: &Layer, lower: &Layer) -> Vec<Bridge> {
    let spacing = f64::from(layer.solid.scaled_spacing());
    let times = |factor: f64| (factor * spacing) as f32;
    let solid = lower.surfaces.iter().filter(|s| s.kind != Kind::Internal);
    let solid: Vec<_> = solid.map(|s| &s.expolygon).collect();
    let solid = expand(&shrink(&polygons(&solid), times(1.)), times(4.));
    let unsupported = shrink(&closing(&to_polygons(lower.fill), TINY, TINY), times(3.));
    let unsupported = diff(&unsupported, &solid, No);
    let mut out = Vec::new();
    for (surface, s) in layer.surfaces.iter().enumerate() {
        if s.kind != Kind::InternalSolid {
            continue;
        }
        let whole = polygons(&[&s.expolygon]);
        let part = intersection(&whole, &unsupported, No);
        let supported = area(&part) < area(&whole) - EPSILON;
        if part.is_empty() || supported && area(&part) <= 9. * spacing * spacing {
            continue;
        }
        let mut worth = intersection(&whole, &expand(&part, times(4.)), No);
        // Leftovers that are too small to be of use as they are.
        let small = spacing * spacing..spacing * scale(12.);
        let rest = diff(&whole, &expand(&worth, times(1.)), No).into_iter();
        worth.extend(rest.filter(|p| p.area() > small.start && p.area() < small.end));
        let area = intersection(&closing(&worth, TINY, TINY), &s.expolygon, No);
        out.push(Bridge { surface, area, angle: 0. });
    }
    out
}

/// `generate_sparse_infill_polylines_for_anchoring()`: the sparse infill of a layer.
pub fn sparse_lines(
    surfaces: &[Surface],
    lower: Option<&[Surface]>,
    index: usize,
    flows: &Flows,
    choice: &Choice,
    settings: &crate::fill::Settings,
) -> Polylines {
    lines_of_groups(&groups(surfaces, lower, &[], flows, choice), index, settings)
}

/// The same for a layer whose fills are already grouped.
pub fn lines_of_groups(
    groups: &[Group],
    index: usize,
    settings: &crate::fill::Settings,
) -> Polylines {
    let mut out = Polylines::new();
    for group in groups.iter().filter(|group| group.kind == Kind::Internal) {
        let lines = rectilinear::Lines {
            angle: rectilinear::direction(settings.angle, group.bridge_angle, index),
            origin: settings.origin,
            spacing: group.spacing,
            density: (0.01 * f64::from(group.density)) as f32,
            connect: true,
            monotonic: false,
        };
        let filled = group.areas.iter().filter_map(|area| rectilinear::fill(area, &lines).ok());
        out.extend(filled.flat_map(|(polylines, _)| polylines));
    }
    out
}

/// Layers whose bridges may meet, in the order in which they have to be expanded. `layers`
/// are those with candidates, from the bottom: index, height of the top and candidates.
pub fn clusters(layers: &[(usize, f64, &[Bridge])], thick: Flow) -> Vec<Vec<usize>> {
    let covered = |bridges: &[Bridge]| {
        bridges.iter().fold(Polygons::new(), |covered, bridge| {
            let BoundingBox { min, max, .. } = get_extents(&bridge.area).inflated(scale(7.));
            let corners = [(min.x, min.y), (max.x, min.y), (max.x, max.y), (min.x, max.y)];
            let corners = corners.map(|(x, y)| Point { x, y }).to_vec();
            union_both(&covered, &[Polygon::from(corners)])
        })
    };
    let covered: Vec<_> = layers.iter().map(|l| covered(l.2)).collect();
    let mut out: Vec<Vec<usize>> = Vec::new();
    for (i, &(index, print_z, _)) in layers.iter().enumerate() {
        let far = |j: usize| {
            layers[j].1 < print_z - f64::from(thick.height * FITTING_HEIGHT) - EPSILON
        };
        match out.last_mut() {
            Some(cluster)
                if !far(i - 1) && !intersection(&covered[i - 1], &covered[i], No).is_empty() =>
            {
                cluster.push(index);
            }
            _ => out.push(vec![index]),
        }
    }
    out
}

/// How many layers right below one at `print_z` have the infill that its bridges have to fit
/// into. `below` are their heights, starting with the layer under it.
pub fn depth(print_z: f64, below: impl Iterator<Item = f64>, thick: Flow) -> usize {
    // `gather_areas_w_depth()` takes the factor once more.
    let height = thick.height * FITTING_HEIGHT * FITTING_HEIGHT;
    let bottom = print_z - f64::from(height) - EPSILON;
    below.enumerate().take_while(|&(i, z)| i == 0 || z >= bottom).count()
}

/// `gather_areas_w_depth()`: what is sparse in all of the layers.
fn deep_infill<'a>(layers: impl Iterator<Item = &'a Layer<'a>>) -> Polygons {
    let (mut sparse, mut solid) = (ExPolygons::new(), ExPolygons::new());
    for layer in layers {
        for s in layer.surfaces {
            let hollow = matches!(s.kind, Kind::Internal | Kind::InternalVoid);
            if hollow { &mut sparse } else { &mut solid }.push(s.expolygon.clone());
        }
    }
    let joined = |areas: &ExPolygons| closing_ex_expolygons(&union_ex(areas), TINY);
    diff(&joined(&sparse), &joined(&solid), No)
}

/// Extends the candidates of a layer to where they can hold on to something. `below` are
/// the `depth()` layers from the one under this one down. `done` are those of its cluster, the
/// nearest first: height of the top and bridges. `lines` are the sparse infill below.
pub fn expand_bridges<'a>(
    layer: &Layer,
    mut bridges: Vec<Bridge>,
    below: impl Iterator<Item = &'a Layer<'a>>,
    done: &[(f64, &[Bridge])],
    lines: &Polylines,
    thick: Flow,
) -> Vec<Bridge> {
    arrange(&mut bridges);
    let spacing = f64::from(thick.scaled_spacing());
    let height = thick.height * FITTING_HEIGHT;
    let bottom = layer.print_z - f64::from(height) - EPSILON;
    let filled = done.iter().take_while(|(print_z, _)| *print_z >= bottom);
    let filled: Polygons = filled.flat_map(|l| l.1).flat_map(|b| &b.area).cloned().collect();
    let deep = diff(&deep_infill(below), &filled, No);
    let deep = expand(&deep, (spacing * 1.5) as f32);

    let of = |kinds: &[Kind]| polygons(&of_kinds(layer.surfaces, kinds));
    let everything = closing(&to_polygons(layer.fill), TINY, TINY);
    let around = closing(&of(&[Kind::Internal, Kind::InternalSolid]), TINY, TINY);
    let mut around = intersection(&around, &deep, No);
    let anchors = intersection_pl(lines, &shrink(&around, spacing as f32));
    let unsupported = shrink(&deep, (spacing * 4.5) as f32);
    let top = of(&[Kind::Top]);
    let mut out: Vec<Bridge> = Vec::new();
    for bridge in bridges {
        let area = intersection(&expand(&bridge.area, spacing as f32), &deep, No);
        let mut area = union_ex(&area);
        area.retain(|ex| !intersection(ex, &unsupported, No).is_empty());
        let area = to_polygons(&area);
        if area.is_empty() {
            continue;
        }
        let limit = union_both(&area, &around);
        let mut outlines = to_polylines(&expand(&everything, (1.3 * spacing) as f32));
        // Studio means millimetres here, but gives a third of a unit.
        let margin = (0.3 * f64::from(thick.spacing)) as f32;
        outlines.extend(to_polylines(&expand(&limit, margin)));
        let hold = if anchors.is_empty() { &outlines } else { &anchors };
        let mut angle = direction(&area, lines_of(hold));
        outlines.extend_from_slice(&anchors);
        let outlines = lines_of(&outlines);
        let mut expanded = anchored(&area, &outlines, thick, angle);
        // Neighbours have one direction.
        let near = expand(&expanded, (3. * spacing) as f32);
        if let Some(other) = out.iter().find(|b| !intersection(&b.area, &near, No).is_empty()) {
            angle = other.angle;
            expanded = anchored(&area, &outlines, thick, angle);
        }
        let smooth = |area: &Polygons| {
            let d = spacing as f32;
            closing(&opening(area, d, d), d, d)
        };
        let expanded = intersection(&smooth(&expanded), &limit, No);
        let expanded = intersection(&expanded, &everything, No);
        let expanded = smooth(&diff(&expanded, &top, No));
        around = diff(&around, &expanded, No);
        out.push(Bridge { area: expanded, angle, ..bridge });
    }
    out
}

/// Neighbours follow each other, so that they get the same direction.
fn arrange(bridges: &mut Vec<Bridge>) {
    let min = |b: &Bridge| get_extents(&b.area).min;
    sort_by(bridges, |a, b| {
        let (a, b) = (min(a), min(b));
        (a.x, a.y) < (b.x, b.y)
    });
    if bridges.len() > 2 {
        let origin = get_extents(&bridges[0].area).max.cast();
        let distance = |b: &Bridge| (origin - min(b).cast()).squared_norm();
        bridges[1..].sort_by(|a, b| distance(a).total_cmp(&distance(b)));
    }
}

fn lines_of(polylines: &Polylines) -> Vec<Line> {
    polylines.iter().flat_map(Polyline::lines).collect()
}

/// `determine_bridging_angle()`: across the lines that are closest to the outline.
fn direction(area: &Polygons, anchors: Vec<Line>) -> f64 {
    let step = scale(2.).trunc();
    let tree = UnitLineTree::new(anchors);
    // By direction, sorted.
    let mut counts: Vec<(f64, i32)> = Vec::new();
    for polygon in area {
        let mut distance = 0.;
        for ends in polygon.points.windows(2) {
            let [start, next] = [ends[0], ends[1]].map(Point::cast);
            let v = next - start;
            let length = v.norm();
            distance += length;
            if distance <= step {
                continue;
            }
            distance = 0.;
            let v = v.normalized();
            let count = (length / step).ceil() as i32;
            let part = (length / f64::from(count)) as f32;
            for i in 0..count {
                let point = (start + v * f64::from(i as f32 * part)).trunc();
                let line = tree.line(tree.closest(point).expect("there are anchors"));
                let v = line.b - line.a;
                let mut angle = f64::from(v.y).atan2(v.x.into());
                if angle < 0. {
                    angle += 2. * PI;
                }
                if angle > PI {
                    angle -= PI;
                }
                angle += PI * 0.5;
                match counts.binary_search_by(|c| c.0.total_cmp(&angle)) {
                    Ok(i) => counts[i].1 += 1,
                    Err(i) => counts.insert(i, (angle, 1)),
                }
            }
        }
    }
    let mut best = (0., 0);
    for &(angle, _) in &counts {
        let (from, to) = (angle - PI * 0.1, angle + PI * 0.1);
        let at_least = |angle: f64| counts.partition_point(|c| c.0 < angle);
        let above = |angle: f64| counts.partition_point(|c| c.0 <= angle);
        let mut found = Vec::with_capacity(2);
        found.push(at_least(from)..above(to));
        // Directions go from 90 to 270 degrees, where they meet again.
        if from < 0.5 * PI {
            found.push(at_least(1.5 * PI - (0.5 * PI - from))..counts.len());
        }
        if from > 1.5 * PI {
            found.push(0..above(from - 1.5 * PI));
        }
        let (mut sum, mut score) = (0., 0);
        for &(angle, count) in found.into_iter().flat_map(|range| &counts[range]) {
            sum = angle.mul_add(count.into(), sum);
            score += count;
        }
        if score > best.1 {
            best = (sum / f64::from(score), score);
        }
    }
    if best.0 == 0. { 0.001 } else { best.0 }
}

/// A traced area: the lower and the upper ends of its lines.
struct Traced {
    lows: Vec<Point>,
    highs: Vec<Point>,
}

impl Traced {
    fn close(self) -> Polygon {
        let mut points = self.lows;
        points.extend(self.highs.into_iter().rev());
        points.into()
    }
}

/// `construct_anchored_polygon()`: the area covered by bridging lines that reach from
/// anchor to anchor.
fn anchored(area: &Polygons, anchors: &[Line], flow: Flow, angle: f64) -> Polygons {
    let spacing = flow.scaled_spacing();
    let half = Point { x: spacing / 2, y: 0 };
    let turn = -angle + PI * 0.5;
    let rotate = |polygons: &mut Polygons, angle: f64| {
        polygons.iter_mut().for_each(|p| clipper6::multi_point::rotate(&mut p.points, angle));
    };
    let mut area = area.clone();
    rotate(&mut area, turn);
    let (cos, sin) = (turn.cos(), turn.sin());
    let turned = |l: &Line| Line::new(l.a.rotated(cos, sin), l.b.rotated(cos, sin));
    let anchors: Vec<_> = anchors.iter().map(turned).collect();
    let bounds = get_extents(&area);
    let ys = || anchors.iter().flat_map(|l| [l.a.y, l.b.y]);
    let (y_min, y_max) = (ys().min().unwrap_or(0) - spacing, ys().max().unwrap_or(0) + spacing);
    let count = (bounds.max.x - bounds.min.x + spacing - 1) / spacing;
    let anchors = UnitLineTree::new(anchors);
    let outline = UnitLineTree::new(area.iter().flat_map(Polygon::lines).collect());

    let mut out = Polygons::new();
    let mut open: Vec<Traced> = Vec::new();
    for i in 0..count {
        let x = bounds.min.x + i * spacing;
        let line = Line::new(Point { x, y: y_min }, Point { x, y: y_max });
        let sections = sections(&line, &outline, &anchors, flow);
        let mut used = vec![false; sections.len()];
        let mut still_open = Vec::new();
        for mut traced in open {
            let (low, high) = (*traced.lows.last().unwrap(), *traced.highs.last().unwrap());
            let from = sections.partition_point(|s| s.b.y <= low.y);
            let to = sections.partition_point(|s| s.a.y <= high.y);
            if let Some(i) = (from..to).find(|&i| !used[i]) {
                used[i] = true;
                let Line { a, b } = sections[i];
                let s = f64::from(spacing);
                let limit = 36. * s * s;
                for (ends, last, next) in [(&mut traced.lows, low, a), (&mut traced.highs, high, b)]
                {
                    if (last - next).cast().squared_norm() >= limit {
                        ends.extend([last + half, next - half]);
                    }
                    ends.push(next);
                }
                still_open.push(traced);
            } else {
                traced.lows.push(low + half);
                traced.highs.push(high + half);
                out.push(traced.close());
            }
        }
        open = still_open;
        let new = sections.iter().zip(used).filter(|(_, used)| !used);
        open.extend(new.map(|(s, _)| {
            let [lows, highs] = [s.a, s.b].map(|end| vec![end - half, end]);
            Traced { lows, highs }
        }));
    }
    out.extend(open.into_iter().map(Traced::close));
    let mut out = union_safety_offset(&out);
    rotate(&mut out, -turn);
    out
}

/// The parts of a vertical line inside of the area, extended to the next anchors.
fn sections(line: &Line, outline: &UnitLineTree, anchors: &UnitLineTree, flow: Flow) -> Vec<Line> {
    let crossings = outline.crossings(line);
    let mut out = Vec::new();
    for ends in crossings.windows(2) {
        let sum = ends[0] + ends[1];
        if outline.is_outside(Point { x: sum.x / 2, y: sum.y / 2 }) == Some(false) {
            out.push(Line::new(ends[0], ends[1]));
        }
    }
    let width = flow.scaled_width();
    let anchors = anchors.crossings(line);
    for section in &mut out {
        if let Some(below) = anchors.iter().rev().find(|p| section.a.y > p.y) {
            section.a = Point { y: below.y - width, ..*below };
        }
        if let Some(above) = anchors.iter().find(|p| section.b.y < p.y) {
            section.b = Point { y: above.y + width, ..*above };
        }
    }
    for i in 1..out.len() {
        let (a, b) = (out[i - 1], out[i]);
        if a.a.y <= b.b.y && b.a.y <= a.b.y {
            let low = if a.a.y < b.a.y { a.a } else { b.a };
            let high = if a.b.y < b.b.y { b.b } else { a.b };
            out[i] = Line::new(low, high);
            out[i - 1].a = a.b;
        }
    }
    out.retain(|s| s.a != s.b);
    std_sort(&mut out, |a, b| a.a.y < b.b.y);
    out
}

/// Puts the bridges into the surfaces of their layer. Below bridges of the next layer,
/// solid infill along the walls gives them support. None are given for a layer that had no
/// candidates.
pub fn apply(
    layer: &Layer,
    bridges: Option<&[Bridge]>,
    above: Option<(&[Bridge], Flow)>,
) -> Vec<Surface> {
    let mut out = layer.surfaces.to_vec();
    if bridges.is_none() && above.is_none() {
        return out;
    }
    let bridges = bridges.unwrap_or_default();
    let cut: Polygons = bridges.iter().flat_map(|b| &b.area).cloned().collect();
    let rim = |area: &Polygons, flow: Flow| {
        diff(area, &shrink(area, flow.scaled_spacing() as f32), No)
    };
    let (above, flow) = above.unwrap_or((&[], layer.solid));
    let support: Polygons = above.iter().flat_map(|b| rim(&b.area, flow)).collect();
    let all: Vec<_> = layer.surfaces.iter().map(|s| &s.expolygon).collect();
    let near_walls = rim(&to_polygons(&union_safety_offset_ex(&polygons(&all))), layer.solid);
    let support = intersection_ex(&support, &near_walls, No);

    remove_kinds(&mut out, &[Kind::InternalSolid, Kind::Internal]);
    let sparse = diff_ex(&of_kinds(layer.surfaces, &[Kind::Internal]), &cut, No);
    surfaces::append(&mut out, diff_ex(&sparse, &support, No), Kind::Internal);
    for bridge in bridges {
        let area = intersection_ex(&union_ex(&bridge.area), layer.fill, No);
        let kind = Kind::InternalBridge;
        let bridge_angle = bridge.angle;
        out.extend(area.into_iter().map(|expolygon| Surface { kind, expolygon, bridge_angle }));
    }
    let solid = of_kinds(layer.surfaces, &[Kind::InternalSolid]);
    let solid: Vec<_> = solid.into_iter().chain(&support).collect();
    let solid = union_safety_offset_ex(&diff_ex(&solid, &cut, No));
    surfaces::append(&mut out, solid, Kind::InternalSolid);
    out
}
