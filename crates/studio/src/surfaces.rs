// SPDX-License-Identifier: AGPL-3.0-only
//! Top, bottom and internal surfaces and the solid layers behind them: Bambu Studio
//! v02.09.02.62, `PrintObject::detect_surfaces_type()`, `discover_vertical_shells()`,
//! `discover_sub_top_surfaces()` and `LayerRegion::prepare_fill_surfaces()` (Prusa Research,
//! Bambu Lab and contributors). For one material, without interface shells, spiral vase and
//! counterbore bridging.
use crate::{Flow, scale};
use clipper6::{
    ApplySafetyOffset::{No, Yes},
    BoundingBox, EPSILON, ExPolygon, ExPolygons, JoinType, Polygons, SCALED_EPSILON,
    clip_clipper_polygons_with_subject_bbox, closing, diff, diff_ex, expand, intersection,
    intersection_ex, offset, offset_ex, offset_ex_with, offset2_ex_with, opening_ex, union_,
    union_ex,
};
use std::hash::{Hash, Hasher};

/// `SurfaceType`, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Top,
    Bottom,
    BottomBridge,
    Internal,
    FloatingVerticalShell,
    InternalSolid,
    /// Solid right under a large top surface.
    SubTop,
    InternalBridge,
    InternalVoid,
    Perimeter,
}

impl Kind {
    pub fn is_solid(self) -> bool {
        use Kind::*;
        !matches!(self, Internal | InternalVoid | Perimeter)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    pub kind: Kind,
    pub expolygon: ExPolygon,
    /// Radians. Negative if the direction is not known.
    pub bridge_angle: f64,
}

impl Hash for Surface {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { kind, expolygon, bridge_angle } = self;
        (kind, expolygon, bridge_angle.to_bits()).hash(h);
    }
}

impl Surface {
    pub fn new(kind: Kind, expolygon: ExPolygon) -> Self {
        Self { kind, expolygon, bridge_angle: -1. }
    }
}

/// `surfaces_append()`.
pub fn append(surfaces: &mut Vec<Surface>, expolygons: ExPolygons, kind: Kind) {
    surfaces.extend(expolygons.into_iter().map(|ex| Surface::new(kind, ex)));
}

/// `SurfaceCollection::filter_by_types()`.
pub fn of_kinds<'a>(surfaces: &'a [Surface], kinds: &[Kind]) -> Vec<&'a ExPolygon> {
    let wanted = surfaces.iter().filter(|s| kinds.contains(&s.kind));
    wanted.map(|s| &s.expolygon).collect()
}

/// `SurfaceCollection::keep_types()`, which moves a dropped surface where a kept one was.
pub fn keep_kinds(surfaces: &mut Vec<Surface>, kinds: &[Kind]) {
    let mut kept = 0;
    for i in 0..surfaces.len() {
        if kinds.contains(&surfaces[i].kind) {
            surfaces.swap(i, kept);
            kept += 1;
        }
    }
    surfaces.truncate(kept);
}

/// `SurfaceCollection::remove_types()`, which moves surfaces like `keep_kinds()`.
pub fn remove_kinds(surfaces: &mut Vec<Surface>, kinds: &[Kind]) {
    let mut kept = 0;
    for i in 0..surfaces.len() {
        if !kinds.contains(&surfaces[i].kind) {
            surfaces.swap(i, kept);
            kept += 1;
        }
    }
    surfaces.truncate(kept);
}

pub fn polygons(expolygons: &[&ExPolygon]) -> Polygons {
    expolygons.iter().flat_map(|ex| ex.contours()).cloned().collect()
}

/// The slices of a layer by what lies above and below: `PrintObject::detect_surfaces_type()`.
/// `lower` and `upper` are the islands of the next layers, None at the end of the object.
/// `detect` tells whether there are top and bottom shells at all.
pub fn classify(
    slices: &[ExPolygon],
    lower: Option<&[ExPolygon]>,
    upper: Option<&[ExPolygon]>,
    external: Flow,
    detect: [bool; 2],
) -> Vec<Surface> {
    let width = external.scaled_width() as f32 / 10.;
    let exposed = |other: Option<&[ExPolygon]>, detect: bool| match other {
        _ if !detect => Vec::new(),
        Some(other) => opening_ex(&diff_ex(slices, other, Yes), width),
        None => slices.to_vec(),
    };
    let mut top = exposed(upper, detect[0]);
    let bottom = exposed(lower, detect[1]);
    if !top.is_empty() && !bottom.is_empty() {
        top = diff_ex(&top, &bottom, No);
    }
    let covered: Vec<_> = top.iter().chain(&bottom).collect();
    let mut out = Vec::new();
    append(&mut out, diff_ex(slices, &covered, No), Kind::Internal);
    append(&mut out, top, Kind::Top);
    append(&mut out, bottom, if lower.is_some() { Kind::BottomBridge } else { Kind::Bottom });
    out
}

/// The part of typed slices inside the walls: `LayerRegion::slices_to_fill_surfaces_clipped()`.
pub fn clip(typed: &[Surface], fill: &[ExPolygon]) -> Vec<Surface> {
    let mut out = Vec::new();
    for kind in [Kind::Top, Kind::Bottom, Kind::BottomBridge, Kind::Internal] {
        let of_kind = of_kinds(typed, &[kind]);
        if !of_kind.is_empty() {
            append(&mut out, intersection_ex(&of_kind, fill, No), kind);
        }
    }
    out
}

/// Which surfaces are sparse areas of up to `min_area` mm². They become solid, if there is any
/// sparse infill.
pub fn small_areas(surfaces: &[Surface], min_area: f64) -> Vec<usize> {
    let min_area = scale(scale(min_area));
    let small = |s: &Surface| s.kind == Kind::Internal && s.expolygon.area() <= min_area;
    (0..surfaces.len()).filter(|&i| small(&surfaces[i])).collect()
}

/// `LayerRegion::prepare_fill_surfaces()` for the `small_areas()`.
pub fn fill_small_areas(surfaces: &mut [Surface], small: &[usize]) {
    small.iter().for_each(|&i| surfaces[i].kind = Kind::InternalSolid);
}

/// What a layer contributes to the solid layers near it.
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Shell {
    pub top: Polygons,
    pub bottom: Polygons,
    /// Everything inside the walls. None if other layers do not need to know, see `partial()`.
    pub inside: Option<Polygons>,
}

impl Shell {
    pub fn new(typed: &[Surface], fill: &[ExPolygon], solid: Flow) -> Self {
        let expansion = solid.scaled_spacing() as f32 * 0.05;
        let grown = |kinds: &[Kind]| offset(&of_kinds(typed, kinds), expansion);
        Self {
            top: grown(&[Kind::Top]),
            bottom: grown(&[Kind::Bottom, Kind::BottomBridge]),
            inside: Some(clipper6::ex_polygon::to_polygons(fill)),
        }
    }

    /// What layers near it read if the shells are only ensured below and above surfaces
    /// (`evtPartial`), but not next to walls that others do not cover.
    pub fn partial(&self) -> Self {
        Self { top: self.top.clone(), bottom: self.bottom.clone(), inside: None }
    }
}

/// `top_shell_layers` and `top_shell_thickness`, or those at the bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShellSettings {
    pub layers: usize,
    /// mm.
    pub thickness: f64,
}

impl ShellSettings {
    /// How many layers count for the shell of one, None without shells. `distances` are those
    /// to the next layers, in mm: from its top to theirs for a shell at the top, and from its
    /// bottom to theirs for one at the bottom.
    pub fn reach(&self, distances: impl Iterator<Item = f64>) -> Option<usize> {
        let counts = |&(i, distance): &(usize, f64)| {
            i + 1 < self.layers || distance < self.thickness - EPSILON
        };
        (self.layers > 0).then(|| distances.enumerate().take_while(counts).count())
    }
}

/// What a layer has on one side.
#[derive(Clone, Debug)]
pub struct Near<'a> {
    /// `lslices` of the next layer.
    pub next: Option<&'a [ExPolygon]>,
    /// Of the layers that count, the nearest first. None without shells on this side.
    pub shells: Option<Vec<&'a Shell>>,
}

/// Collects the shells that a layer needs from those near it.
struct Projection {
    inside: Polygons,
    shell: Polygons,
}

impl Projection {
    fn add(&mut self, inside: Option<&Polygons>, shell: &Polygons) {
        match inside {
            None => {}
            Some(inside) if self.inside.is_empty() || inside.is_empty() => self.inside.clear(),
            Some(inside) => self.inside = intersection(&self.inside, inside, No),
        }
        self.add_shell(shell);
    }

    fn add_shell(&mut self, shell: &Polygons) {
        if self.shell.is_empty() {
            self.shell.clone_from(shell);
        } else if !shell.is_empty() {
            self.shell.extend_from_slice(shell);
            self.shell = union_(&self.shell);
        }
    }

    /// Without a second solid layer nothing ties the surface to the walls next to it.
    fn anchor(&mut self, surface: &Polygons, external: Flow, islands: &[ExPolygon]) {
        let grown = expand(surface, external.scaled_spacing() as f32);
        self.add_shell(&intersection(&grown, islands, No));
    }
}

/// `PrintObject::discover_vertical_shells()` for one layer, whose `own` shell has an inside.
pub fn vertical_shells(
    surfaces: &mut Vec<Surface>,
    own: &Shell,
    above: &Near,
    below: &Near,
    [solid, external]: [Flow; 2],
) {
    let mut near = Projection { inside: own.inside.clone().unwrap_or_default(), shell: Vec::new() };
    let mut collect = |side: &Near, surface: fn(&Shell) -> &Polygons| {
        let Some(shells) = &side.shells else { return };
        for other in shells {
            near.add(other.inside.as_ref(), surface(other));
        }
        if let (true, Some(next)) = (shells.is_empty(), side.next) {
            near.anchor(surface(own), external, next);
        }
    };
    collect(above, |shell| &shell.top);
    collect(below, |shell| &shell.bottom);

    let internal = [Kind::Internal, Kind::InternalVoid, Kind::InternalSolid];
    let internal = polygons(&of_kinds(surfaces, &internal));
    let mut shell = intersection(&near.shell, &internal, Yes);
    shell.extend(diff(&internal, &near.inside, No));
    if shell.is_empty() {
        return;
    }
    shell.extend(polygons(&of_kinds(surfaces, &[Kind::InternalSolid])));
    let next = |side: &Near| side.next.map_or(vec![], clipper6::ex_polygon::to_polygons);
    let shell = regularize(&shell, &internal, &next(below), &next(above), solid);
    if shell.is_empty() {
        return;
    }
    let new_solid = intersection_ex(&internal, &shell, No);
    let new_sparse = diff_ex(&of_kinds(surfaces, &[Kind::Internal]), &shell, No);
    let new_void = diff_ex(&of_kinds(surfaces, &[Kind::InternalVoid]), &shell, No);
    keep_kinds(surfaces, &[Kind::Top, Kind::Bottom, Kind::BottomBridge]);
    append(surfaces, new_sparse, Kind::Internal);
    append(surfaces, new_void, Kind::InternalVoid);
    append(surfaces, new_solid, Kind::InternalSolid);
}

/// Drops solid areas too narrow for a line, closes the gaps that sparse infill cannot fill
/// and removes tiny drops.
fn regularize(
    shell: &Polygons,
    internal: &Polygons,
    lower: &Polygons,
    upper: &Polygons,
    solid: Flow,
) -> ExPolygons {
    let spacing = solid.scaled_spacing() as f32 * 1.05;
    let narrow_shell = 0.5_f32 * 0.65 * spacing;
    let narrow_sparse = 0.5_f32 * 1.2 * spacing;
    let overlap = 0.2 * spacing;
    let square = |ex: &ExPolygons, d1, d2| offset2_ex_with(ex, d1, d2, JoinType::Square, 3.);
    let shell = square(&union_ex(shell), -narrow_shell, narrow_shell + narrow_sparse);
    let mut shell = offset_ex_with(&shell, -(narrow_sparse - overlap), JoinType::Square, 3.);
    let object = intersection(lower, upper, No);
    let internal = closing(internal, SCALED_EPSILON as f32, SCALED_EPSILON as f32);
    let area = |mm: f64| f64::from(spacing * scale(mm) as i32 as f32);
    shell.retain(|ex| {
        let small = ex.area() < area(1.5)
            || ex.area() < area(8.) && diff(ex, &object, No).is_empty();
        let covers_one = || {
            let grown = expand(&polygons(&[ex]), spacing);
            diff(&internal, &grown, No).len() < internal.len()
        };
        !small || covers_one()
    });
    shell
}

/// `SUB_TOP_MIN_TOP_EROSION_MM`.
const SUB_TOP_EROSION: f64 = 1.5;

/// `PrintObject::discover_sub_top_surfaces()`: solid infill below a wide top surface of the
/// layer above, whose surfaces are `upper`.
pub fn sub_tops(surfaces: &mut [Surface], upper: &[Surface], solid: Flow) {
    let erosion = scale(SUB_TOP_EROSION) as f32;
    let min_extent = scale(2. * SUB_TOP_EROSION) as i32;
    let extents = |ex: &ExPolygon| ex.contour.bounding_box();
    let tops = of_kinds(upper, &[Kind::Top]);
    if tops.is_empty() {
        return;
    }
    let wide = |top: &ExPolygon| {
        let size = extents(top).size();
        size.x >= min_extent && size.y >= min_extent && !offset_ex(top, -erosion).is_empty()
    };
    let tops = union_ex(&tops).into_iter().filter(wide);
    let tops: Vec<(BoundingBox, ExPolygon)> = tops.map(|top| (extents(&top), top)).collect();
    if tops.is_empty() {
        return;
    }
    let min_width = solid.scaled_spacing() as f32;
    for surface in surfaces.iter_mut().filter(|s| s.kind == Kind::InternalSolid) {
        let island = extents(&surface.expolygon).inflated(SCALED_EPSILON);
        let near = tops.iter().filter(|(bounds, _)| bounds.overlap(&island));
        let mask: Polygons = near
            .flat_map(|(_, top)| clip_clipper_polygons_with_subject_bbox(top, &island, false))
            .collect();
        if !mask.is_empty() {
            let common = intersection_ex(&surface.expolygon, &mask, Yes);
            if !opening_ex(&common, 0.5 * min_width).is_empty() {
                surface.kind = Kind::SubTop;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipper6::Point;

    /// The infill of a layer whose walls lean to one side. No layer near it has a surface.
    #[test]
    fn partial_shells_do_not_look_at_the_walls_of_other_layers() {
        let flow = Flow::new(0.42, 0.2, 0.4);
        let square = |x: f64| {
            let corners = [[x, 0.], [x + 20., 0.], [x + 20., 20.], [x, 20.]];
            let corners = corners.map(|p| Point { x: scale(p[0]) as i32, y: scale(p[1]) as i32 });
            ExPolygon { contour: corners.to_vec().into(), holes: Vec::new() }
        };
        let [own, upper] = [0., 3.].map(|x| Shell::new(&[], &[square(x)], flow));
        let islands = [square(0.)];
        let solid = |upper: &Shell| {
            let mut surfaces = vec![Surface::new(Kind::Internal, square(0.))];
            let next = Some(islands.as_slice());
            let above = Near { next, shells: Some(vec![upper]) };
            vertical_shells(&mut surfaces, &own, &above, &Near { next, shells: None }, [flow; 2]);
            of_kinds(&surfaces, &[Kind::InternalSolid]).len()
        };
        assert_eq!([solid(&upper), solid(&upper.partial())], [1, 0]);
    }
}
