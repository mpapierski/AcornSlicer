// SPDX-License-Identifier: AGPL-3.0-only
//! Solid layers below top surfaces and above bottom ones, for vertical shells that are not
//! ensured: Bambu Studio v02.09.02.62, `PrintObject::discover_horizontal_shells()` of
//! src/libslic3r/PrintObject.cpp (Prusa Research, Bambu Lab and contributors). For one material
//! and one nozzle.
//!
//! Studio goes from surface to surface, through the layers from the bottom to the top, and spreads
//! each over the layers near it. The surfaces of a layer are thus changed first by the bottoms of
//! the layers below it, from the lowest to the nearest one, and then by the tops of the layers
//! above it, from the nearest to the highest one. What a bottom changes is above it, and what a
//! top changes is below. So going through the layers from the bottom to the top for all bottoms,
//! and then from the top to the bottom for all tops, gives the same.
use crate::Flow;
use crate::surfaces::{Kind, Surface, append, keep_kinds, of_kinds, polygons};
use clipper6::ApplySafetyOffset::{No, Yes};
use clipper6::ex_polygon::to_polygons;
use clipper6::{
    CLIPPER_SAFETY_OFFSET, JoinType, Polygons, diff, diff_ex, expand, intersection, opening_with, union_ex,
};
use std::hash::{Hash, Hasher};

/// A surface on its way through the layers near it.
#[derive(Clone, Debug, PartialEq)]
pub struct Spread {
    /// What has to be solid.
    pub areas: Polygons,
    /// Narrower areas grow: three lines of solid infill, of the layer with the surface.
    margin: f32,
    /// Whether there is no sparse infill.
    hollow: bool,
}

impl Hash for Spread {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (&self.areas, self.margin.to_bits(), self.hollow).hash(h);
    }
}

/// How a surface goes on from a layer.
pub enum Crossing {
    /// It ended before this layer.
    Ended,
    Same,
    /// The rest was too narrow.
    Less(Spread),
}

impl Spread {
    /// Of the surfaces of one kind on a layer, None if there are none. `slices` has them with the
    /// room that walls take, and `fill` grown into the infill. `solid` is the flow of the layer.
    pub fn new(kind: Kind, slices: &[Surface], fill: &[Surface], solid: Flow, hollow: bool) -> Option<Self> {
        let mut areas = polygons(&of_kinds(slices, &[kind]));
        areas.extend(polygons(&of_kinds(fill, &[kind])));
        let margin = 3. * solid.scaled_width() as f32;
        (!areas.is_empty()).then_some(Self { areas, margin, hollow })
    }

    /// Makes the infill of the next layer solid where the surface needs it. `external` is the flow
    /// of the layer's outer walls.
    pub fn cross(&self, surfaces: &mut Vec<Surface>, external: Flow) -> Crossing {
        use Kind::{Bottom, BottomBridge, Internal, InternalSolid, InternalVoid, Top};
        let internal = polygons(&of_kinds(surfaces, &[Internal, InternalSolid]));
        let mut solid = intersection(&self.areas, &internal, Yes);
        if solid.is_empty() {
            return Crossing::Ended;
        }
        let mut next = Crossing::Same;
        if self.hollow {
            // It probably only crosses a sloping wall.
            let too_narrow = narrower(&solid, external.scaled_width() as f32);
            if !too_narrow.is_empty() {
                solid = diff(&solid, &too_narrow, No);
                next = Crossing::Less(Self { areas: solid.clone(), ..*self });
            }
        }
        let too_narrow = narrower(&solid, self.margin);
        if !too_narrow.is_empty() {
            let internal = polygons(&of_kinds(surfaces, &[Internal, InternalSolid, InternalVoid]));
            solid.extend(intersection(&expand(&too_narrow, self.margin), &internal, No));
        }

        solid.extend(polygons(&of_kinds(surfaces, &[InternalSolid])));
        let solid = union_ex(&solid);
        let mut taken = to_polygons(&solid);
        let sparse = diff_ex(&of_kinds(surfaces, &[Internal]), &taken, Yes);
        taken.extend(to_polygons(&sparse));
        let mut out = Vec::new();
        append(&mut out, solid, InternalSolid);
        append(&mut out, sparse, Internal);
        let mut rest = std::mem::replace(surfaces, out);
        keep_kinds(&mut rest, &[Top, Bottom, BottomBridge]);
        for group in groups(&rest) {
            let first = group[0];
            let areas: Vec<_> = group.iter().map(|surface| &surface.expolygon).collect();
            let like = |expolygon| Surface { expolygon, ..first.clone() };
            surfaces.extend(diff_ex(&areas, &taken, No).into_iter().map(like));
        }
        next
    }
}

/// The parts of areas where a circle with this radius has no room.
fn narrower(areas: &Polygons, radius: f32) -> Polygons {
    let wide = opening_with(areas, radius, radius + CLIPPER_SAFETY_OFFSET, JoinType::Miter, 5.);
    diff(areas, &wide, No)
}

/// `SurfaceCollection::group()`: surfaces of one kind and direction.
fn groups(surfaces: &[Surface]) -> Vec<Vec<&Surface>> {
    let mut out: Vec<Vec<&Surface>> = Vec::new();
    for surface in surfaces {
        let alike = |group: &&mut Vec<&Surface>| {
            (group[0].kind, group[0].bridge_angle) == (surface.kind, surface.bridge_angle)
        };
        match out.iter_mut().find(alike) {
            Some(group) => group.push(surface),
            None => out.push(vec![surface]),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scale;
    use clipper6::{ExPolygon, Point};

    /// In millimetres.
    fn rectangle(kind: Kind, [x, y]: [f64; 2], [width, depth]: [f64; 2]) -> Surface {
        let corners = [[x, y], [x + width, y], [x + width, y + depth], [x, y + depth]];
        let corners = corners.map(|p| Point { x: scale(p[0]) as i32, y: scale(p[1]) as i32 });
        Surface::new(kind, ExPolygon { contour: corners.to_vec().into(), holes: Vec::new() })
    }

    /// In square millimetres.
    fn area(surfaces: &[Surface], kind: Kind) -> f64 {
        let areas = of_kinds(surfaces, &[kind]);
        (areas.iter().map(|area| area.area()).sum::<f64>() / scale(scale(1.)) * 10.).round() / 10.
    }

    fn flow() -> Flow {
        Flow::new(0.42, 0.2, 0.4)
    }

    fn top(surfaces: &[Surface], hollow: bool) -> Spread {
        Spread::new(Kind::Top, surfaces, &[], flow(), hollow).unwrap()
    }

    #[test]
    fn a_surface_reaches_through_infill_until_there_is_none() {
        let surface = [rectangle(Kind::Top, [0., 0.], [10., 10.])];
        assert!(Spread::new(Kind::Bottom, &surface, &surface, flow(), false).is_none());
        let spread = top(&surface, false);
        let mut below = vec![
            rectangle(Kind::Internal, [-5., -5.], [20., 15.]),
            rectangle(Kind::Bottom, [-5., 5.], [20., 10.]),
        ];
        assert!(matches!(spread.cross(&mut below, flow()), Crossing::Same));
        // The bottom loses the half that it shares with the infill.
        let kinds = [Kind::InternalSolid, Kind::Internal, Kind::Bottom];
        assert_eq!(kinds.map(|kind| area(&below, kind)), [100., 200., 100.]);
        let bottom = vec![rectangle(Kind::BottomBridge, [-5., -5.], [20., 20.])];
        let mut below = bottom.clone();
        assert!(matches!(spread.cross(&mut below, flow()), Crossing::Ended));
        assert_eq!(below, bottom);
    }

    #[test]
    fn a_narrow_surface_grows_on_each_layer_from_its_own_size() {
        let spread = top(&[rectangle(Kind::Top, [0., 0.], [1., 10.])], false);
        for _ in 0..2 {
            let mut below = vec![rectangle(Kind::Internal, [-5., -5.], [20., 20.])];
            assert!(matches!(spread.cross(&mut below, flow()), Crossing::Same));
            // Three lines on each side.
            assert_eq!(area(&below, Kind::InternalSolid), 44.1);
        }
    }

    /// As in a vase whose walls lean out.
    #[test]
    fn without_sparse_infill_a_strip_along_a_wall_goes_no_further() {
        let surfaces =
            [rectangle(Kind::Top, [0., 0.], [10., 10.]), rectangle(Kind::Top, [20., 0.], [0.8, 10.])];
        let below = vec![rectangle(Kind::Internal, [-5., -5.], [40., 20.])];
        let mut dense = below.clone();
        assert!(matches!(top(&surfaces, false).cross(&mut dense, flow()), Crossing::Same));
        assert!(area(&dense, Kind::InternalSolid) > 140.);
        let mut hollow = below;
        let Crossing::Less(rest) = top(&surfaces, true).cross(&mut hollow, flow()) else { panic!() };
        assert_eq!(area(&hollow, Kind::InternalSolid), 100.);
        assert_eq!(rest.areas.len(), 1);
    }
}
