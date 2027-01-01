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

use std::borrow::Cow;
use std::cell::OnceCell;
use std::hash::{Hash, Hasher};

/// `INSET_OVERLAP_TOLERANCE`.
const OVERLAP: f64 = 0.4;
/// `SMALLER_EXT_INSET_OVERLAP_TOLERANCE`.
const SMALLER_OVERLAP: f64 = 0.22;
/// `narrow_loop_length_threshold`, mm.
const NARROW_LENGTH: f64 = 10.;
/// `ClipperSafetyOffset`.
const SAFETY: f32 = 10.;

/// Where a layer has one wall in place of several.
#[derive(Clone, Copy, Debug)]
pub enum SingleWall<'a> {
    Nowhere,
    Everywhere,
    /// Where nothing covers it.
    Open(&'a OpenTops),
}

/// The areas inside the external walls of each island that nothing covers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenTops {
    areas: Vec<ExPolygons>,
    /// `min_width_top_surface`, by which they are smaller than they seem. Zero if there are none.
    min_width: f64,
}

impl Hash for OpenTops {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { areas, min_width } = self;
        (areas, min_width.to_bits()).hash(h);
    }
}

impl OpenTops {
    pub fn areas(&self) -> &[ExPolygons] {
        &self.areas
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// At least one. `open_islands()` does what is left to do without walls.
    pub walls: u32,
    pub detect_overhangs: bool,
    /// Grade walls that are partly over the layer below.
    pub overhang_speeds: bool,
    pub gap_fill: bool,
    pub sparse_infill: bool,
    /// Largest deviation of a path, mm.
    pub resolution: f64,
    pub arcs: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flows {
    pub external: Flow,
    pub inner: Flow,
}

#[derive(Clone, Copy)]
pub struct Layer<'a> {
    /// The islands of the layer below. `None` is the bed.
    pub lower: Option<&'a [ExPolygon]>,
    pub single: SingleWall<'a>,
    pub flows: Flows,
}

/// The external walls of an island.
#[derive(Clone, Debug, Default, PartialEq, Hash)]
pub struct External {
    /// Those of full width.
    full: ExPolygons,
    /// Those of parts too narrow for them.
    narrow: ExPolygons,
    /// Single lines where no loop fits.
    thin: Vec<ThickPolyline>,
}

impl External {
    pub fn loops(&self) -> [&ExPolygons; 2] {
        [&self.full, &self.narrow]
    }

    pub fn thin(&self) -> &[ThickPolyline] {
        &self.thin
    }
}

#[derive(Clone, Debug, Default, PartialEq, Hash)]
pub struct Walls {
    /// One collection for each island that has room for them.
    pub loops: Vec<Collection>,
    /// What they leave of each island.
    pub rooms: Vec<Room>,
}

/// What the walls of an island leave.
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Room {
    /// Middles of the gaps between them.
    gaps: Vec<ThickPolyline>,
    /// Number of walls that fit.
    walls: i32,
    last: ExPolygons,
    top_fills: ExPolygons,
    /// Everything inside the first wall, if there are top fills.
    opened: ExPolygons,
}

impl Room {
    /// Whether the walls leave nothing but gaps.
    pub fn is_full(&self) -> bool {
        self.last.is_empty() && self.top_fills.is_empty()
    }

    /// Whether there is infill that overlaps with walls.
    pub fn is_lined(&self) -> bool {
        self.walls > 0 && !self.is_full()
    }

    /// Whether some of it has a single wall because nothing covers it.
    pub fn is_open(&self) -> bool {
        !self.top_fills.is_empty()
    }

    pub fn gaps(&self) -> &[ThickPolyline] {
        &self.gaps
    }

    pub fn areas(&self) -> [&ExPolygons; 3] {
        [&self.last, &self.top_fills, &self.opened]
    }
}

/// The settings for what is inside the walls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InsideSettings {
    /// `infill_wall_overlap`, percent.
    pub infill_overlap: f64,
    /// mm.
    pub sparse_width: f64,
    /// Like that of the walls.
    pub resolution: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Hash)]
pub struct Inside {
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
    nozzle: f32,
    /// External walls of islands too narrow for full ones.
    smaller: Flow,
}

impl Pitch {
    fn new(external: Flow, inner: Flow) -> Self {
        let first = 0.5_f32 * (external.spacing + inner.spacing);
        let [external_width, external_spacing] = [external.scaled_width(), external.scaled_spacing()];
        let narrower =
            (0.5 * SMALLER_OVERLAP).mul_add(-f64::from(external_spacing), f64::from(external_width));
        let smaller = Flow::new((SCALING_FACTOR * narrower) as f32, external.height, 0.);
        Self {
            width: inner.scaled_width(),
            spacing: inner.scaled_spacing(),
            external_width,
            external_spacing,
            first: (first / SCALING_FACTOR as f32) as i32,
            nozzle: external.nozzle,
            smaller: Flow { nozzle: external.nozzle, ..smaller },
        }
    }
}

/// `coord_t(spacing * (1 - tolerance))`.
fn overlapped(spacing: i32, tolerance: f64) -> i32 {
    (f64::from(spacing) * (1. - tolerance)) as i32
}

/// The island as its walls see it, after `resolution` in units.
fn outline(island: &ExPolygon, resolution: f64) -> ExPolygons {
    union_ex(&island.simplify_p(resolution))
}

impl External {
    fn new(island: &[ExPolygon], pitch: &Pitch, thin_walls: bool) -> Self {
        let mut out = Self::default();
        let width = f64::from(pitch.external_width);
        if thin_walls {
            let min_spacing = f64::from(overlapped(pitch.external_spacing, OVERLAP));
            let shrink = -((width / 2. + min_spacing / 2. - 1.) as f32);
            out.full = offset2_ex(island, shrink, (min_spacing / 2. - 1.) as f32);
            let min_width = scale(f64::from(pitch.nozzle / 3.)) as i32;
            let covered = offset(&out.full, (width / 2.) as f32 + SAFETY);
            let rest = diff_ex(island, &covered, ApplySafetyOffset::No);
            for area in opening_ex(&rest, (f64::from(min_width) / 2.) as f32) {
                let max_width = f64::from(pitch.external_width + pitch.first);
                medial_axis(&area, f64::from(min_width), max_width, &mut out.thin);
            }
            return out;
        }
        let smaller = scale(f64::from(pitch.smaller.width)) as i32;
        for part in island {
            if is_narrow(part, pitch) {
                out.narrow.extend(offset_ex(part, -((f64::from(smaller) / 2.) as f32)));
            } else {
                out.full.extend(offset_ex(part, -((width / 2.) as f32)));
            }
        }
        out
    }
}

/// Whether a small island has no room for full external walls.
fn is_narrow(island: &ExPolygon, pitch: &Pitch) -> bool {
    let width = f64::from(pitch.external_width);
    let min_spacing = f64::from(overlapped(pitch.external_spacing, SMALLER_OVERLAP));
    let shrink = -((width / 2. + min_spacing / 2.) as f32);
    let island = std::slice::from_ref(island);
    offset2_ex(island, shrink, (min_spacing / 2.) as f32).is_empty()
        && island[0].area() < (width + min_spacing) * scale(NARROW_LENGTH)
}

/// The walls of one island and what they leave.
struct Onion {
    contours: Vec<Vec<Contour>>,
    holes: Vec<Vec<Contour>>,
    /// Number of walls that fit.
    walls: i32,
    last: ExPolygons,
    gaps: ExPolygons,
    top_fills: ExPolygons,
    opened: ExPolygons,
}

/// `min_width_top_surface` for `top_area_threshold` in percent.
fn min_width(threshold: f64, pitch: &Pitch) -> f64 {
    threshold / 100. * f64::max(f64::from(pitch.external_spacing) / 2., f64::from(pitch.width) / 2.)
}

/// `clip_clipper_polygons_with_subject_bbox()` for what is around the external walls.
fn near(walls: &ExPolygons, areas: &[ExPolygon]) -> Polygons {
    let bounds = clipper6::ex_polygon::get_extents(walls).inflated(SCALED_EPSILON);
    clipper6::clip_clipper_polygons_with_subject_bbox(areas, &bounds, false)
}

impl Generator<'_> {
    /// Leaves one wall where nothing covers the layer, which is `top`: the rest of it becomes
    /// top fill. Without such a place this is still not without effect, since a loop can come
    /// back with another first point.
    fn open_top(&self, top: &ExPolygons, min_width: f64, pitch: &Pitch, onion: &mut Onion) {
        let last = std::mem::take(&mut onion.last);
        let walls = self.settings.walls as i32;
        let inner_walls = f64::from(pitch.spacing * (walls - 1));
        let covered = unscale(f64::from(pitch.external_width + pitch.spacing * (walls - 1)));
        let mut anchor = scale(1.5 * covered) as i32;
        let within = 0.9 * if walls <= 1 { 0. } else { inner_walls };
        anchor = if f64::from(anchor) > within { anchor - within as i32 } else { 0 };
        let spacing = f64::from(pitch.external_spacing);
        let half_spacing = f64::from(pitch.external_spacing / 2);
        let second_wall = offset_ex(&last, -spacing as f32);
        let gap = diff_ex(top, &second_wall, ApplySafetyOffset::No);
        let margin = f64::from(anchor) + min_width - half_spacing;
        let mut inner = diff_ex(&last, &offset_ex(top, margin as f32), ApplySafetyOffset::Yes);
        if let Some(lower) = self.layer.lower {
            let by = 1.5 * f64::max(spacing, f64::from(pitch.width));
            let bridges = diff_ex(&last, &near(&last, lower), ApplySafetyOffset::Yes);
            let bridges = offset_ex(&bridges, by as f32);
            if !bridges.is_empty()
                && !intersection_ex(&bridges, &inner, ApplySafetyOffset::No).is_empty()
            {
                inner = union_ex_both(&inner, &bridges);
            }
        }
        let top = diff_ex(&second_wall, &inner, ApplySafetyOffset::Yes);
        onion.top_fills = union_ex_both(&onion.top_fills, &top);
        onion.last = intersection_ex(&inner, &last, ApplySafetyOffset::No);
        if self.settings.gap_fill {
            onion.last = union_ex_both(&onion.last, &gap);
        }
        if !onion.top_fills.is_empty() {
            onion.opened = last;
        }
    }

    /// The walls of an island by its number.
    fn onion(&self, island: usize, external: &External, pitch: &Pitch) -> Onion {
        let Settings { gap_fill, .. } = *self.settings;
        let mut walls = self.settings.walls as i32;
        if matches!(self.layer.single, SingleWall::Everywhere) {
            walls = walls.min(1);
        }
        let mut onion = Onion {
            contours: vec![Vec::new(); walls as usize],
            holes: vec![Vec::new(); walls as usize],
            walls,
            last: Vec::new(),
            gaps: Vec::new(),
            top_fills: Vec::new(),
            opened: Vec::new(),
        };
        // One round more than there are walls finds the gaps after the last.
        for i in 0.. {
            let offsets = if i == 0 {
                [external.full.clone(), external.narrow.clone()]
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
            if let SingleWall::Open(tops) = self.layer.single
                && i == 0
                && walls > 1
            {
                self.open_top(&tops.areas[island], tops.min_width, pitch, &mut onion);
            }
            if i + 1 == walls && !(gap_fill && self.settings.sparse_infill) {
                break;
            }
        }
        onion
    }

    /// The middles of the gaps between walls.
    fn gap_lines(&self, gaps: &ExPolygons, pitch: &Pitch) -> Vec<ThickPolyline> {
        let mut lines = Vec::new();
        if gaps.is_empty() {
            return lines;
        }
        let min = 0.2 * f64::from(pitch.width) * (1. - OVERLAP);
        let max = 2. * f64::from(pitch.spacing);
        let wide = offset2_ex(gaps, -((max / 2.) as f32), (max / 2. + f64::from(SAFETY)) as f32);
        let narrow = opening_ex(gaps, (min / 2.) as f32);
        for mut gap in diff_ex(&narrow, &wide, ApplySafetyOffset::No) {
            gap.douglas_peucker(path_resolution(self.settings.resolution, self.settings.arcs));
            medial_axis(&gap, min, max, &mut lines);
        }
        lines
    }
}

/// `m_scaled_resolution`.
fn scaled_resolution(mm: f64) -> f64 {
    scale(if mm > EPSILON { mm } else { EPSILON })
}

/// Finer for paths that arcs are fitted to.
fn path_resolution(mm: f64, arcs: bool) -> f64 {
    scaled_resolution(mm) * if arcs { 0.2 } else { 1. }
}

/// `PerimeterGenerator::process_classic()`: the external walls of each island, in the order of
/// printing. For `detect_thin_wall` it takes the flow of inner walls. `resolution` is that of
/// the settings.
pub fn external(
    slices: &[ExPolygon],
    flow: Flow,
    thin_walls: Option<Flow>,
    resolution: f64,
    arcs: bool,
) -> Vec<External> {
    let pitch = Pitch::new(flow, thin_walls.unwrap_or(flow));
    let resolution = path_resolution(resolution, arcs);
    let walls = |i: usize| {
        External::new(&outline(&slices[i], resolution), &pitch, thin_walls.is_some())
    };
    crate::slices::chain_order(slices).into_iter().map(walls).collect()
}

/// The first step of `process_classic()` with a single wall on top: what the islands of the layer
/// above leave open, with the flows of external and inner walls. `threshold` is
/// `top_area_threshold`, in percent.
pub fn open_tops(external: &[External], upper: &[ExPolygon], flows: [Flow; 2], threshold: f64) -> OpenTops {
    let min_width = min_width(threshold, &Pitch::new(flows[0], flows[1]));
    let top = |walls: &External| {
        let upper = offset(&near(&walls.full, upper), min_width as f32);
        diff_ex(&walls.full, &upper, ApplySafetyOffset::Yes)
    };
    let areas: Vec<_> = external.iter().map(top).collect();
    let min_width = if areas.iter().all(Vec::is_empty) { 0. } else { min_width };
    OpenTops { areas, min_width }
}

/// Whether some parts of walls hang free, of which the test holds.
fn any_overhang(entities: &[Entity], test: &dyn Fn(&Path) -> bool) -> bool {
    let free = |path: &Path| path.role == Role::OverhangPerimeter && test(path);
    entities.iter().any(|entity| match entity {
        Entity::Path(path) => free(path),
        Entity::Multi(paths) => paths.iter().any(free),
        Entity::Loop(l) => l.paths.iter().any(free),
        Entity::Collection(c) => any_overhang(&c.entities, test),
    })
}

/// Whether some parts of walls hang free.
pub fn has_overhangs(entities: &[Entity]) -> bool {
    any_overhang(entities, &|_| true)
}

/// Whether a loop has several parts, between which `smooth_speed_discontinuity_area()` can change
/// its speed. To cut a loop open at its seam makes no more of one.
pub fn has_parts(entities: &[Entity]) -> bool {
    entities.iter().any(|entity| match entity {
        Entity::Path(_) | Entity::Multi(_) => false,
        Entity::Loop(l) => l.paths.len() > 1,
        Entity::Collection(c) => has_parts(&c.entities),
    })
}

/// Whether some of them are as thick as everything up to the top of their layer.
pub fn overhangs_touch_bed(entities: &[Entity], print_z: f64) -> bool {
    any_overhang(entities, &|path| path.touches_bed(print_z))
}

/// `overhang_flow`: gives the parts of walls that hang free the lines of a bridge. Where they are
/// does not depend on it.
pub fn bridge_overhangs(entities: &mut [Entity], flow: &Flow) {
    let like = Class::new(Role::OverhangPerimeter, flow).like;
    for entity in entities {
        let paths = match entity {
            Entity::Path(path) => std::slice::from_mut(path),
            Entity::Multi(paths) => paths,
            Entity::Loop(l) => &mut l.paths,
            Entity::Collection(c) => {
                bridge_overhangs(&mut c.entities, flow);
                continue;
            }
        };
        for path in paths.iter_mut().filter(|path| path.role == Role::OverhangPerimeter) {
            (path.mm3_per_mm, path.width, path.height) = (like.mm3_per_mm, like.width, like.height);
        }
    }
}

/// `PerimeterGenerator::process_classic()`: all walls. Those that hang free are as thick as inner
/// ones until `bridge_overhangs()`. `inside()` does the rest.
pub fn classic(external: &[External], layer: Layer, settings: &Settings) -> Walls {
    let Flows { external: outer, inner } = layer.flows;
    let pitch = Pitch::new(outer, inner);
    let generator = Generator {
        settings,
        layer,
        inner: Class::new(Role::Perimeter, &inner),
        external: Class::new(Role::ExternalPerimeter, &outer),
        smaller: Class::new(Role::ExternalPerimeter, &pitch.smaller),
        overhang: Class::new(Role::OverhangPerimeter, &inner).like,
    };
    let mut out = Walls::default();
    for (island, external) in external.iter().enumerate() {
        let Onion { contours, holes, walls, last, gaps, top_fills, opened } =
            generator.onion(island, external, &pitch);
        let entities = generator.traverse(&nest(contours, holes), &external.thin);
        if !entities.is_empty() {
            out.loops.push(Collection { entities, no_sort: false });
        }
        let gaps = generator.gap_lines(&gaps, &pitch);
        out.rooms.push(Room { gaps, walls, last, top_fills, opened });
    }
    out
}

/// `PerimeterGenerator::process_classic()` for `wall_loops` 0: each island is a room without walls,
/// in the order of printing. There are no thin walls or gaps either.
pub fn open_islands(slices: &[ExPolygon], resolution: f64, arcs: bool) -> Vec<Room> {
    let resolution = path_resolution(resolution, arcs);
    let room = |i: usize| Room {
        gaps: Vec::new(),
        walls: 0,
        last: outline(&slices[i], resolution),
        top_fills: Vec::new(),
        opened: Vec::new(),
    };
    crate::slices::chain_order(slices).into_iter().map(room).collect()
}

/// The gaps shorter than `shortest` mm, numbered through all rooms.
pub fn short_gaps(rooms: &[Room], shortest: f64) -> Vec<usize> {
    let gaps = rooms.iter().flat_map(|room| &room.gaps).enumerate();
    gaps.filter(|(_, gap)| gap.line.length() < scale(shortest)).map(|(i, _)| i).collect()
}

/// The rest of `process_classic()`: fills the gaps except for those in `skipped`, and finds the
/// area for infill. The flows are those of external and inner walls and solid infill.
pub fn inside(rooms: &[Room], skipped: &[usize], flows: [Flow; 3], settings: &InsideSettings) -> Inside {
    let mut out = Inside::default();
    let mut numbers = 0..;
    for room in rooms {
        let gaps = room.gaps.iter().zip(&mut numbers).filter(|(_, i)| !skipped.contains(i));
        let gaps: Vec<_> = gaps.map(|(gap, _)| gap).collect();
        let mut last = Cow::Borrowed(&room.last);
        if !gaps.is_empty() {
            let fill = variable_width(gaps, Role::GapFill, &flows[2]);
            let mut covered = Vec::new();
            fill.iter().for_each(|e| e.covered_by_width(&mut covered, 10.));
            last = Cow::Owned(diff_ex(&room.last, &covered, ApplySafetyOffset::No));
            out.gap_fill.extend(fill);
        }
        let [fill, no_overlap] = fill_areas(room, &last, flows, settings);
        out.fill.extend(fill);
        out.fill_no_overlap.extend(no_overlap);
    }
    out
}

/// The area for infill, with and without its overlap with the walls. `last` is what the walls
/// and the gap fill of the room leave.
fn fill_areas(
    room: &Room,
    last: &ExPolygons,
    flows: [Flow; 3],
    settings: &InsideSettings,
) -> [ExPolygons; 2] {
    let [external, inner, solid] = flows.map(|flow| flow.scaled_spacing());
    let mut inset = match room.walls {
        0 => 0,
        1 => external / 2,
        _ => inner / 2,
    };
    let mut overlap = 0;
    if inset > 0 {
        let over = unscale(f64::from(inset + solid / 2));
        overlap = scale(over * settings.infill_overlap / 100.) as i32;
        inset -= overlap;
    }
    let resolution = scaled_resolution(settings.resolution);
    let rings = |a: &ExPolygon| a.simplify_p(resolution);
    let left = union_ex(&last.iter().flat_map(rings).collect::<Polygons>());
    let min_spacing = overlapped(solid, OVERLAP);
    let half = f64::from(min_spacing) / 2.;
    let shrink = (f64::from(-inset) - half) as f32;
    let mut fill = offset2_ex(&left, shrink, half as f32);
    let mut no_overlap = if min_spacing / 2 > overlap {
        offset2_ex(&left, shrink, (min_spacing / 2 - overlap) as f32)
    } else {
        offset_ex(&left, (-inset - overlap) as f32)
    };
    if !room.top_fills.is_empty() {
        let clip = f64::from(external / 2) - scale(settings.sparse_width / 2.);
        let clip = offset_ex(&room.opened, clip as f32);
        let grown = offset_ex(&room.top_fills, (external / 2) as f32);
        let top = intersection_ex(&clip, &grown, ApplySafetyOffset::No);
        fill = union_ex_both(&fill, &offset_ex(&top, overlap as f32));
        no_overlap = union_ex_both(&no_overlap, &top);
    }
    [fill, no_overlap]
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: Settings = Settings {
        walls: 2,
        detect_overhangs: false,
        overhang_speeds: false,
        gap_fill: true,
        sparse_infill: true,
        resolution: 0.012,
        arcs: true,
    };

    /// An island without room for any loop still gets its thin wall, as wide as it is.
    #[test]
    fn island_of_one_thin_wall() {
        let flow = |width| Flow::new(width, 0.2, 0.4);
        let flows = Flows { external: flow(0.42), inner: flow(0.45) };
        let corners = [[0., 0.], [0.29, 0.], [0.29, 20.], [0., 20.]];
        let points: Vec<_> = corners.map(|[x, y]| Point { x: scale(x) as i32, y: scale(y) as i32 }).into();
        let slices = [ExPolygon { contour: points.into(), holes: Vec::new() }];
        let layer = Layer { lower: None, single: SingleWall::Nowhere, flows };
        let walls = |thin| classic(&external(&slices, flow(0.42), thin, 0.012, true), layer, &SETTINGS);
        let thin = walls(Some(flows.inner));
        let [Collection { entities, .. }] = &thin.loops[..] else { panic!("{:?}", thin.loops) };
        let [Entity::Path(path)] = &entities[..] else { panic!("{entities:?}") };
        assert_eq!(path.role, Role::ExternalPerimeter);
        assert!((path.polyline.length() - scale(20.)).abs() < scale(0.01));
        assert!((0.29..0.34).contains(&path.width), "{}", path.width);
        assert!(thin.rooms.iter().all(Room::is_full));
        // Loops do not get that narrow.
        assert!(walls(None).loops.is_empty());
    }

    /// Without walls the infill reaches the edge of the island, whatever its overlap with walls is.
    #[test]
    fn infill_without_walls_fills_the_island() {
        let square = |x: f64, size: f64| {
            area(&[[x, 0.], [x + size, 0.], [x + size, size], [x, size]])
        };
        let slices = [square(0., 10.), square(20., 0.2)];
        let rooms = open_islands(&slices, 0.012, true);
        assert!(rooms.iter().all(|room| !room.is_lined() && room.gaps().is_empty()));
        let flows = [0.42, 0.45, 0.42].map(|width| Flow::new(width, 0.2, 0.4));
        let settings = |infill_overlap| InsideSettings { infill_overlap, sparse_width: 0.45, resolution: 0.012 };
        let out = inside(&rooms, &[], flows, &settings(15.));
        assert_eq!(out, inside(&rooms, &[], flows, &settings(50.)));
        assert!(out.gap_fill.is_empty());
        // There is no room for a line in the small one.
        for fill in [&out.fill, &out.fill_no_overlap] {
            assert_eq!(fill.iter().map(ExPolygon::area).sum::<f64>(), slices[0].area());
        }
    }

    /// Half of the island is over air. What a bridge is made of does not move any wall.
    #[test]
    fn only_free_parts_of_walls_become_bridges() {
        let block = |x| [area(&[[0., 0.], [x, 0.], [x, 10.], [0., 10.]])];
        let (slices, lower) = (block(10.), block(5.));
        let flow = |width| Flow::new(width, 0.2, 0.4);
        let flows = Flows { external: flow(0.42), inner: flow(0.45) };
        let layer = Layer { lower: Some(&lower), single: SingleWall::Nowhere, flows };
        let settings = Settings { detect_overhangs: true, overhang_speeds: true, ..SETTINGS };
        let before = classic(&external(&slices, flow(0.42), None, 0.012, true), layer, &settings).loops;
        let mut after = before.clone();
        let thick = Flow::bridging(0.4, 0.4);
        after.iter_mut().for_each(|island| bridge_overhangs(&mut island.entities, &thick));
        let paths = |islands: &[Collection]| -> Vec<Path> {
            let loops = islands.iter().flat_map(|island| &island.entities);
            loops.flat_map(|entity| if let Entity::Loop(l) = entity { l.paths.clone() } else { vec![] }).collect()
        };
        let (before, after) = (paths(&before), paths(&after));
        assert_eq!(before.len(), after.len());
        for (old, new) in before.iter().zip(&after) {
            if old.role == Role::OverhangPerimeter {
                assert_eq!((old.width, old.height), (0.45, 0.2));
                assert_eq!((new.width, new.height, new.mm3_per_mm), (0.4, 0.4, thick.mm3_per_mm()));
                assert_eq!((&old.polyline, old.overhang_degree), (&new.polyline, new.overhang_degree));
            } else {
                assert_eq!(old, new);
            }
        }
        let free = after.iter().filter(|path| path.role == Role::OverhangPerimeter).count();
        assert!(free >= 2 && free < after.len(), "{free} of {}", after.len());
    }

    fn area(corners: &[[f64; 2]]) -> ExPolygon {
        let points: Vec<_> =
            corners.iter().map(|&[x, y]| Point { x: scale(x) as i32, y: scale(y) as i32 }).collect();
        ExPolygon { contour: points.into(), holes: Vec::new() }
    }

    #[test]
    fn covered_walls_have_no_open_areas() {
        let square = |size: f64| [area(&[[0., 0.], [size, 0.], [size, size], [0., size]])];
        let flows = [0.42, 0.45].map(|width| Flow::new(width, 0.2, 0.4));
        let walls = external(&square(10.), flows[0], None, 0.012, true);
        // The external wall itself may lie open, and with 200% the width of a line inside of it.
        for (size, narrow, wide) in
            [(12., false, false), (9.9, false, false), (9.5, true, false), (9., true, true), (0., true, true)]
        {
            for (threshold, open) in [(0., narrow), (200., wide)] {
                let tops = open_tops(&walls, &square(size), flows, threshold);
                assert_eq!(!tops.areas()[0].is_empty(), open, "{size} {threshold}");
                assert_eq!(tops.min_width > 0., open && threshold > 0., "{size} {threshold}");
            }
        }
    }

    /// Clipping leaves out corners of a cover that goes around the island far away. What is
    /// left of it can turn the other way and then covers less.
    #[test]
    fn a_bent_cover_can_leave_a_covered_area_open() {
        let island = area(&[
            [0., 0.], [5., 0.], [5., 2.85], [5.4, 2.85], [5.4, 0.], [10.4, 0.], [10.4, 6.], [5.4, 6.],
            [5.4, 3.15], [5., 3.15], [5., 6.], [0., 6.],
        ]);
        let bent = area(&[
            [5.05, -60.], [5.05, 7.], [-1.5, 7.], [-1.5, -0.8], [0.5, -70.], [23., -70.], [25., -0.8],
            [23., 5.5], [20., 5.5], [20., -60.],
        ]);
        let cover = [bent, area(&[[5.36, -0.5], [11., -0.5], [11., 6.5], [5.36, 6.5]])];
        let flows = [0.42, 0.45].map(|width| Flow::new(width, 0.2, 0.4));
        let walls = external(&[island], flows[0], None, 0.012, true);
        assert!(diff_ex(&walls[0].full, &near(&walls[0].full, &cover), ApplySafetyOffset::No).is_empty());
        for threshold in [50., 200.] {
            assert!(!open_tops(&walls, &cover, flows, threshold).areas()[0].is_empty(), "{threshold}");
        }
    }
}
