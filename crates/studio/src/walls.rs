// SPDX-License-Identifier: AGPL-3.0-only
//! Classic walls, gap fill and the areas left for infill: Bambu Studio v02.09.02.62,
//! `PerimeterGenerator::process_classic()` with src/libslic3r/PerimeterGenerator.{hpp,cpp}
//! (Prusa Research, Bambu Lab, SuperSlicer, OrcaSlicer and contributors). Left out are the
//! options that no profile here can set: spiral vase, fuzzy skin, circle compensation,
//! counterbore bridging, other wall orders and extra walls.
use crate::aabb_lines::LineTree;
use crate::extrusion::{Collection, Entity, Loop, Path, Role, append_paths, chain_entities};
use crate::extrusion::{chain_paths, loop_role};
use crate::medial_axis::medial_axis;
use crate::thick::{ThickPolyline, variable_width};
use crate::{Flow, clip2, overhang, scale, unscale};
use clipper6::{
    ApplySafetyOffset, BoundingBox, EPSILON, ExPolygon, ExPolygons, Point, Polygon, Polygons,
    Polyline, SCALED_EPSILON, SCALING_FACTOR, diff_ex, intersection_ex, offset, offset2_ex,
    offset_ex, opening_ex, union_ex, union_ex_both,
};

use std::cell::OnceCell;

/// `INSET_OVERLAP_TOLERANCE`.
const OVERLAP: f64 = 0.4;
/// `SMALLER_EXT_INSET_OVERLAP_TOLERANCE`.
const SMALLER_OVERLAP: f64 = 0.22;
/// `narrow_loop_length_threshold`, mm.
const NARROW_LENGTH: f64 = 10.;
/// `ClipperSafetyOffset`.
const SAFETY: f32 = 10.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SingleTopWall {
    Off,
    /// Only on the last layer.
    Topmost,
    /// On every surface that nothing covers.
    AllTop,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub walls: u32,
    pub top_one_wall: SingleTopWall,
    /// Percent of half a line width below which a top surface keeps its walls.
    pub top_area_threshold: f64,
    pub only_one_wall_first_layer: bool,
    pub thin_walls: bool,
    pub detect_overhangs: bool,
    /// Grade walls that are partly over the layer below.
    pub overhang_speeds: bool,
    pub gap_fill: bool,
    /// Shortest gap fill, mm.
    pub shortest_gap: f64,
    pub sparse_infill: bool,
    pub sparse_width: f64,
    /// `infill_wall_overlap`, percent.
    pub infill_overlap: f64,
    /// Largest deviation of a path, mm.
    pub resolution: f64,
    pub arcs: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flows {
    pub external: Flow,
    pub inner: Flow,
    pub overhang: Flow,
    pub solid: Flow,
}

/// One layer and what is next to it. `None` is the bed or the air.
#[derive(Clone, Copy)]
pub struct Layer<'a> {
    pub slices: &'a [ExPolygon],
    pub lower: Option<&'a [ExPolygon]>,
    pub upper: Option<&'a [ExPolygon]>,
    pub flows: Flows,
}

#[derive(Clone, Debug, Default, PartialEq, Hash)]
pub struct Walls {
    /// One collection for each island.
    pub loops: Vec<Collection>,
    pub gap_fill: Vec<Entity>,
    pub fill: ExPolygons,
    /// The fill without its overlap with the walls.
    pub fill_no_overlap: ExPolygons,
}

/// `PerimeterGeneratorLoop`.
#[derive(Clone)]
struct Contour {
    polygon: Polygon,
    is_contour: bool,
    depth: usize,
    /// Narrow island with a thinner external wall.
    smaller: bool,
    children: Vec<Contour>,
}

impl Contour {
    fn new(polygon: &Polygon, depth: usize, is_contour: bool, smaller: bool) -> Self {
        Self { polygon: polygon.clone(), is_contour, depth, smaller, children: Vec::new() }
    }

    fn role(&self) -> u8 {
        let internal = self.is_contour && !self.children.iter().any(|c| c.is_contour);
        let role = match (internal, self.is_contour) {
            (true, _) => loop_role::CONTOUR_INTERNAL_PERIMETER,
            (_, true) => loop_role::DEFAULT,
            _ => loop_role::PERIMETER_HOLE,
        };
        match (self.depth, role) {
            (1, loop_role::DEFAULT) => loop_role::SECOND_PERIMETER,
            (1, _) => role | loop_role::SECOND_PERIMETER,
            _ => role,
        }
    }
}

/// The layer below, seen from walls of one width.
struct Support {
    /// Grown by the least offset that counts as an overhang.
    near: Polygons,
    tree: LineTree,
    /// Grown by half a nozzle: beyond, a wall hangs free.
    far: Polygons,
    bounds: (f64, f64),
}

impl Support {
    /// `generate_lower_polygons_series()` and `dist_boundary()`.
    fn new(lower: &[ExPolygon], width: f32, nozzle: f32) -> Self {
        let start = (-0.5 * f64::from(width)) as f32;
        let end = (0.5 * f64::from(nozzle)) as f32;
        let samples = f64::from(overhang::SAMPLES - 1);
        let first = f64::from(start) + 0.5 * f64::from(end - start) / samples;
        let grown = |by: f32| offset(lower, scale(f64::from(by)) as f32);
        let near = grown(first as f32);
        let tree = LineTree::of_polygons(&near);
        Self { near, tree, far: grown(end), bounds: (0., scale(f64::from(end)) - scale(first)) }
    }
}

/// Walls of one width.
struct Class {
    like: Path,
    support: OnceCell<Support>,
}

impl Class {
    fn new(role: Role, flow: &Flow) -> Self {
        let like = Path::new(role, Polyline::default(), flow.mm3_per_mm(), flow.width, flow.height);
        Self { like, support: OnceCell::new() }
    }
}

struct Generator<'a> {
    settings: &'a Settings,
    layer: Layer<'a>,
    inner: Class,
    external: Class,
    /// For islands too narrow for a full external wall.
    smaller: Class,
    overhang: Path,
}

impl Generator<'_> {
    fn class(&self, wall: &Contour) -> &Class {
        match (wall.depth, wall.smaller) {
            (0, true) => &self.smaller,
            (0, false) => &self.external,
            _ => &self.inner,
        }
    }

    /// The paths of one wall, cut where the support from below changes.
    fn paths(&self, wall: &Contour) -> Vec<Path> {
        let Class { like, support } = self.class(wall);
        let outline = Polyline::from(&wall.polygon);
        let Some(lower) = self.layer.lower.filter(|_| self.settings.detect_overhangs) else {
            return vec![Path { polyline: outline, ..like.clone() }];
        };
        let nozzle = self.layer.flows.external.nozzle;
        let support = support.get_or_init(|| Support::new(lower, like.width, nozzle));
        let bounds = BoundingBox::from_points(&wall.polygon.points).inflated(SCALED_EPSILON);
        let clipped = |p: &Polygons| clipper6::clip_clipper_polygons_with_subject_bbox(p, &bounds, false);
        let mut paths = Vec::new();
        let far = clipped(&support.far);
        let outline = vec![outline];
        let supported = clip2::intersection_pl(&outline, &far);
        let free = clip2::diff_pl(&outline, &far);
        if self.settings.overhang_speeds {
            let near = clipped(&support.near);
            let partly = clip2::diff_pl(&supported, &near);
            append_paths(&mut paths, clip2::intersection_pl(&supported, &near), like);
            overhang::split_by_degree(&support.tree, partly, support.bounds, like, &mut paths);
        } else {
            append_paths(&mut paths, supported, like);
        }
        for line in free {
            let points = &line.points;
            let chord = (points[points.len() - 1] - points[0]).cast().norm();
            // A straight wall in the air is a bridge.
            let degree = overhang::SAMPLES - u8::from(chord < line.length());
            let like = Path { overhang_degree: f64::from(degree), ..self.overhang.clone() };
            append_paths(&mut paths, vec![line], &like);
        }
        if paths.is_empty() { paths } else { chain_paths(paths) }
    }

    /// `traverse_loops()`: orders the walls of one level, each with what it encloses.
    fn traverse(&self, walls: &[Contour], thin: &[ThickPolyline]) -> Vec<Entity> {
        let mut entities: Vec<Entity> = Vec::new();
        for wall in walls {
            let paths = self.paths(wall);
            if !paths.is_empty() {
                entities.push(Entity::Loop(Loop { paths, role: wall.role() }));
            }
        }
        let mut near = Point::default();
        if !thin.is_empty() {
            let mut bounds = BoundingBox::default();
            for entity in &entities {
                if let Entity::Loop(l) = entity {
                    bounds.merge(&l.polygon().bounding_box());
                }
            }
            for line in thin {
                let distance = |p: Point| (p.cast() - line.first_point().cast()).squared_norm();
                near = if distance(bounds.min) < distance(bounds.max) { bounds.max } else { bounds.min };
            }
            let flow = &self.layer.flows.external;
            entities.extend(variable_width(thin, Role::ExternalPerimeter, flow));
        }
        let chain = chain_entities(&entities, near);
        let mut entities: Vec<_> = entities.into_iter().map(Some).collect();
        let mut out = Vec::new();
        for (i, reverse) in chain {
            let entity = entities[i].take().expect("each entity is visited once");
            match (entity, walls.get(i)) {
                (Entity::Loop(mut l), Some(wall)) => {
                    let children = self.traverse(&wall.children, &[]);
                    l.orient(wall.is_contour);
                    if wall.is_contour {
                        out.extend(children);
                        out.push(Entity::Loop(l));
                    } else {
                        out.push(Entity::Loop(l));
                        out.extend(children);
                    }
                }
                (Entity::Path(path), _) => out.push(Entity::Path(path.reversed(reverse))),
                (entity, _) => out.push(entity),
            }
        }
        out
    }
}

/// Puts every contour into the innermost one of the next levels that contains it.
fn nest(mut contours: Vec<Vec<Contour>>, mut holes: Vec<Vec<Contour>>) -> Vec<Contour> {
    fn adopt(parents: &mut [Contour], child: &Contour) -> bool {
        let at = child.polygon.points[0];
        let parent = parents.iter_mut().find(|p| p.polygon.contains(at, true));
        parent.is_some_and(|parent| {
            parent.children.push(child.clone());
            true
        })
    }
    for d in 0..holes.len() {
        let mut level = std::mem::take(&mut holes[d]);
        level.retain(|hole| {
            !(holes[d + 1..].iter_mut().any(|deeper| adopt(deeper, hole))
                || contours.iter_mut().rev().any(|level| adopt(level, hole)))
        });
        holes[d] = level;
    }
    for d in (1..contours.len()).rev() {
        let mut level = std::mem::take(&mut contours[d]);
        level.retain(|c| !contours[..d].iter_mut().rev().any(|outer| adopt(outer, c)));
        contours[d] = level;
    }
    contours.swap_remove(0)
}

/// Line widths and distances in units, as `process_classic()` derives them.
struct Pitch {
    width: i32,
    spacing: i32,
    external_width: i32,
    external_spacing: i32,
    /// Between the external wall and the next.
    first: i32,
    solid: i32,
}

impl Pitch {
    fn new(flows: &Flows) -> Self {
        let first = 0.5_f32 * (flows.external.spacing + flows.inner.spacing);
        Self {
            width: flows.inner.scaled_width(),
            spacing: flows.inner.scaled_spacing(),
            external_width: flows.external.scaled_width(),
            external_spacing: flows.external.scaled_spacing(),
            first: (first / SCALING_FACTOR as f32) as i32,
            solid: flows.solid.scaled_spacing(),
        }
    }
}

/// `coord_t(spacing * (1 - tolerance))`.
fn overlapped(spacing: i32, tolerance: f64) -> i32 {
    (f64::from(spacing) * (1. - tolerance)) as i32
}

/// What the walls of one island leave.
struct Onion {
    contours: Vec<Vec<Contour>>,
    holes: Vec<Vec<Contour>>,
    thin: Vec<ThickPolyline>,
    /// Number of walls that fit.
    walls: i32,
    last: ExPolygons,
    gaps: ExPolygons,
    top_fills: ExPolygons,
    fill_clip: ExPolygons,
}

impl Generator<'_> {
    /// External walls of an island: those of full width and those of narrow islands.
    fn external_walls(&self, last: &[ExPolygon], pitch: &Pitch, onion: &mut Onion) -> [ExPolygons; 2] {
        let width = f64::from(pitch.external_width);
        if self.settings.thin_walls {
            let min_spacing = f64::from(overlapped(pitch.external_spacing, OVERLAP));
            let shrink = -((width / 2. + min_spacing / 2. - 1.) as f32);
            let offsets = offset2_ex(last, shrink, (min_spacing / 2. - 1.) as f32);
            let nozzle = f64::from(self.layer.flows.external.nozzle / 3.);
            let min_width = scale(nozzle) as i32;
            let covered = offset(&offsets, (width / 2.) as f32 + SAFETY);
            let rest = diff_ex(last, &covered, ApplySafetyOffset::No);
            for area in opening_ex(&rest, (f64::from(min_width) / 2.) as f32) {
                let max_width = f64::from(pitch.external_width + pitch.first);
                medial_axis(&area, f64::from(min_width), max_width, &mut onion.thin);
            }
            return [offsets, Vec::new()];
        }
        let min_spacing = f64::from(overlapped(pitch.external_spacing, SMALLER_OVERLAP));
        let smaller = scale(f64::from(self.smaller.like.width)) as i32;
        let (mut offsets, mut narrow) = (Vec::new(), Vec::new());
        for island in last {
            let shrink = -((width / 2. + min_spacing / 2.) as f32);
            let island = std::slice::from_ref(island);
            let collapses = offset2_ex(island, shrink, (min_spacing / 2.) as f32).is_empty();
            if collapses && island[0].area() < (width + min_spacing) * scale(NARROW_LENGTH) {
                narrow.extend(offset_ex(&island[0], -((f64::from(smaller) / 2.) as f32)));
            } else {
                offsets.extend(offset_ex(&island[0], -((width / 2.) as f32)));
            }
        }
        [offsets, narrow]
    }

    /// Leaves one wall where nothing covers the layer: the rest of it becomes top fill.
    fn open_top(&self, upper: &[ExPolygon], pitch: &Pitch, onion: &mut Onion) {
        let last = std::mem::take(&mut onion.last);
        let walls = self.settings.walls as i32;
        let inner_walls = f64::from(pitch.spacing * (walls - 1));
        let covered = unscale(f64::from(pitch.external_width + pitch.spacing * (walls - 1)));
        let mut anchor = scale(1.5 * covered) as i32;
        let within = 0.9 * if walls <= 1 { 0. } else { inner_walls };
        anchor = if f64::from(anchor) > within { anchor - within as i32 } else { 0 };
        let spacing = f64::from(pitch.external_spacing);
        let half_spacing = f64::from(pitch.external_spacing / 2);
        let min_width =
            self.settings.top_area_threshold / 100. * f64::max(spacing / 2., f64::from(pitch.width) / 2.);
        let bounds = clipper6::ex_polygon::get_extents(&last).inflated(SCALED_EPSILON);
        let near = |areas: &[ExPolygon]| {
            clipper6::clip_clipper_polygons_with_subject_bbox(areas, &bounds, false)
        };
        let upper = offset(&near(upper), min_width as f32);
        let second_wall = offset_ex(&last, -spacing as f32);
        let top = diff_ex(&last, &upper, ApplySafetyOffset::Yes);
        let gap = diff_ex(&top, &second_wall, ApplySafetyOffset::No);
        let margin = f64::from(anchor) + min_width - half_spacing;
        let mut inner = diff_ex(&last, &offset_ex(&top, margin as f32), ApplySafetyOffset::Yes);
        if let Some(lower) = self.layer.lower {
            let by = 1.5 * f64::max(spacing, f64::from(pitch.width));
            let bridges = diff_ex(&last, &near(lower), ApplySafetyOffset::Yes);
            let bridges = offset_ex(&bridges, by as f32);
            if !bridges.is_empty()
                && !intersection_ex(&bridges, &inner, ApplySafetyOffset::No).is_empty()
            {
                inner = union_ex_both(&inner, &bridges);
            }
        }
        let top = diff_ex(&second_wall, &inner, ApplySafetyOffset::Yes);
        onion.top_fills = union_ex_both(&onion.top_fills, &top);
        let clip = half_spacing - scale(self.settings.sparse_width / 2.);
        onion.fill_clip = offset_ex(&last, clip as f32);
        onion.last = intersection_ex(&inner, &last, ApplySafetyOffset::No);
        if self.settings.gap_fill {
            onion.last = union_ex_both(&onion.last, &gap);
        }
    }

    fn onion(&self, island: &ExPolygon, pitch: &Pitch) -> Onion {
        let Settings { gap_fill, .. } = *self.settings;
        let one = self.settings.top_one_wall != SingleTopWall::Off && self.layer.upper.is_none()
            || self.settings.only_one_wall_first_layer && self.layer.lower.is_none();
        let mut walls = self.settings.walls as i32;
        if one {
            walls = walls.min(1);
        }
        let resolution = self.resolution() * if self.settings.arcs { 0.2 } else { 1. };
        let mut onion = Onion {
            contours: vec![Vec::new(); walls as usize],
            holes: vec![Vec::new(); walls as usize],
            thin: Vec::new(),
            walls,
            last: union_ex(&island.simplify_p(resolution)),
            gaps: Vec::new(),
            top_fills: Vec::new(),
            fill_clip: Vec::new(),
        };
        // One round more than there are walls finds the gaps after the last.
        for i in (0..).take_while(|_| walls > 0) {
            let offsets = if i == 0 {
                let last = std::mem::take(&mut onion.last);
                self.external_walls(&last, pitch, &mut onion)
            } else {
                let distance = f64::from(if i == 1 { pitch.first } else { pitch.spacing });
                let half = f64::from(overlapped(pitch.spacing, OVERLAP)) / 2.;
                let shrink = -((distance + half - 1.) as f32);
                let offsets = offset2_ex(&onion.last, shrink, (half - 1.) as f32);
                if gap_fill {
                    let from = offset(&onion.last, -((0.5 * distance) as f32));
                    let to = offset(&offsets, 0.5_f64.mul_add(distance, 10.) as f32);
                    onion.gaps.extend(diff_ex(&from, &to, ApplySafetyOffset::No));
                }
                [offsets, Vec::new()]
            };
            if offsets.iter().all(Vec::is_empty) {
                onion.walls = i;
                onion.last = Vec::new();
                break;
            }
            if i >= walls {
                break;
            }
            for (areas, smaller) in offsets.iter().zip([false, true]) {
                for ExPolygon { contour, holes } in areas {
                    let depth = i as usize;
                    onion.contours[depth].push(Contour::new(contour, depth, true, smaller));
                    let holes = holes.iter().map(|hole| Contour::new(hole, depth, false, smaller));
                    onion.holes[depth].extend(holes);
                }
            }
            [onion.last, _] = offsets;
            if let Some(upper) = self.layer.upper
                && i == 0
                && walls > 1
                && self.settings.top_one_wall == SingleTopWall::AllTop
            {
                self.open_top(upper, pitch, &mut onion);
            }
            if i + 1 == walls && !(gap_fill && self.settings.sparse_infill) {
                break;
            }
        }
        onion
    }

    /// `m_scaled_resolution`.
    fn resolution(&self) -> f64 {
        let resolution = self.settings.resolution;
        scale(if resolution > EPSILON { resolution } else { EPSILON })
    }

    /// Fills the gaps between walls, and takes them from the area left.
    fn fill_gaps(&self, onion: &mut Onion, pitch: &Pitch) -> Vec<Entity> {
        let min = 0.2 * f64::from(pitch.width) * (1. - OVERLAP);
        let max = 2. * f64::from(pitch.spacing);
        let wide =
            offset2_ex(&onion.gaps, -((max / 2.) as f32), (max / 2. + f64::from(SAFETY)) as f32);
        let narrow = opening_ex(&onion.gaps, (min / 2.) as f32);
        let mut lines = Vec::new();
        for mut gap in diff_ex(&narrow, &wide, ApplySafetyOffset::No) {
            gap.douglas_peucker(self.resolution() * if self.settings.arcs { 0.2 } else { 1. });
            medial_axis(&gap, min, max, &mut lines);
        }
        lines.retain(|l| l.line.length() >= scale(self.settings.shortest_gap));
        let fill = variable_width(&lines, Role::GapFill, &self.layer.flows.solid);
        if !lines.is_empty() {
            let mut covered = Vec::new();
            fill.iter().for_each(|e| e.covered_by_width(&mut covered, 10.));
            onion.last = diff_ex(&onion.last, &covered, ApplySafetyOffset::No);
        }
        fill
    }

    /// The area for infill, with and without its overlap with the walls.
    fn fill_areas(&self, onion: &Onion, pitch: &Pitch) -> [ExPolygons; 2] {
        let mut inset = match onion.walls {
            0 => 0,
            1 => pitch.external_spacing / 2,
            _ => pitch.spacing / 2,
        };
        let mut overlap = 0;
        if inset > 0 {
            let over = unscale(f64::from(inset + pitch.solid / 2));
            overlap = scale(over * self.settings.infill_overlap / 100.) as i32;
            inset -= overlap;
        }
        let rings = |a: &ExPolygon| a.simplify_p(self.resolution());
        let left = union_ex(&onion.last.iter().flat_map(rings).collect::<Polygons>());
        let min_spacing = overlapped(pitch.solid, OVERLAP);
        let half = f64::from(min_spacing) / 2.;
        let shrink = (f64::from(-inset) - half) as f32;
        let mut fill = offset2_ex(&left, shrink, half as f32);
        let mut no_overlap = if min_spacing / 2 > overlap {
            offset2_ex(&left, shrink, (min_spacing / 2 - overlap) as f32)
        } else {
            offset_ex(&left, (-inset - overlap) as f32)
        };
        if !onion.top_fills.is_empty() {
            let grown = offset_ex(&onion.top_fills, (pitch.external_spacing / 2) as f32);
            let top = intersection_ex(&onion.fill_clip, &grown, ApplySafetyOffset::No);
            fill = union_ex_both(&fill, &offset_ex(&top, overlap as f32));
            no_overlap = union_ex_both(&no_overlap, &top);
        }
        [fill, no_overlap]
    }
}

/// `PerimeterGenerator::process_classic()`.
pub fn classic(layer: Layer, settings: &Settings) -> Walls {
    let Flows { external, inner, overhang, .. } = layer.flows;
    let pitch = Pitch::new(&layer.flows);
    let narrower = (0.5 * SMALLER_OVERLAP)
        .mul_add(-f64::from(pitch.external_spacing), f64::from(pitch.external_width));
    let smaller = Flow {
        nozzle: external.nozzle,
        ..Flow::new((SCALING_FACTOR * narrower) as f32, external.height, 0.)
    };
    let generator = Generator {
        settings,
        layer,
        inner: Class::new(Role::Perimeter, &inner),
        external: Class::new(Role::ExternalPerimeter, &external),
        smaller: Class::new(Role::ExternalPerimeter, &smaller),
        overhang: Class::new(Role::OverhangPerimeter, &overhang).like,
    };
    let mut out = Walls::default();
    for i in crate::slices::chain_order(layer.slices) {
        let mut onion = generator.onion(&layer.slices[i], &pitch);
        // Where no loop fits there may still be thin walls.
        if !onion.contours.is_empty() {
            let contours = std::mem::take(&mut onion.contours);
            let walls = nest(contours, std::mem::take(&mut onion.holes));
            let entities = generator.traverse(&walls, &onion.thin);
            if !entities.is_empty() {
                out.loops.push(Collection { entities, no_sort: false });
            }
        }
        if !onion.gaps.is_empty() {
            out.gap_fill.extend(generator.fill_gaps(&mut onion, &pitch));
        }
        let [fill, no_overlap] = generator.fill_areas(&onion, &pitch);
        out.fill.extend(fill);
        out.fill_no_overlap.extend(no_overlap);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: Settings = Settings {
        walls: 2,
        top_one_wall: SingleTopWall::Off,
        top_area_threshold: 200.,
        only_one_wall_first_layer: false,
        thin_walls: true,
        detect_overhangs: false,
        overhang_speeds: false,
        gap_fill: true,
        shortest_gap: 0.,
        sparse_infill: true,
        sparse_width: 0.45,
        infill_overlap: 15.,
        resolution: 0.012,
        arcs: true,
    };

    /// An island without room for any loop still gets its thin wall, as wide as it is.
    #[test]
    fn island_of_one_thin_wall() {
        let flow = |width| Flow::new(width, 0.2, 0.4);
        let flows = Flows { external: flow(0.42), inner: flow(0.45), overhang: flow(0.45), solid: flow(0.42) };
        let corners = [[0., 0.], [0.29, 0.], [0.29, 20.], [0., 20.]];
        let points: Vec<_> = corners.map(|[x, y]| Point { x: scale(x) as i32, y: scale(y) as i32 }).into();
        let slices = [ExPolygon { contour: points.into(), holes: Vec::new() }];
        let layer = Layer { slices: &slices, lower: None, upper: None, flows };
        let walls = |thin_walls| classic(layer, &Settings { thin_walls, ..SETTINGS });
        let thin = walls(true);
        let [Collection { entities, .. }] = &thin.loops[..] else { panic!("{:?}", thin.loops) };
        let [Entity::Path(path)] = &entities[..] else { panic!("{entities:?}") };
        assert_eq!(path.role, Role::ExternalPerimeter);
        assert!((path.polyline.length() - scale(20.)).abs() < scale(0.01));
        assert!((0.29..0.34).contains(&path.width), "{}", path.width);
        assert!(thin.fill.is_empty());
        // Loops do not get that narrow.
        assert!(walls(false).loops.is_empty());
    }
}
