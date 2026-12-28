// SPDX-License-Identifier: AGPL-3.0-only
//! Which areas of a layer are filled alike: Bambu Studio v02.09.02.62, `group_fills()` of
//! src/libslic3r/Fill/Fill.cpp (Prusa Research, Bambu Lab and contributors). For one
//! material and nozzle and infill that is not combined over layers.
use super::{Group, Pattern};
use crate::extrusion::Role;
use crate::surfaces::{Kind, Surface, of_kinds};
use crate::{Flow, scale};
use clipper6::ex_polygon::to_polygons;
use clipper6::{
    ApplySafetyOffset::{No, Yes},
    ExPolygon, ExPolygons, Polygons, SCALED_EPSILON, clip_clipper_polygons_with_subject_bbox,
    diff_ex, intersection_ex, offset_ex, polygon, union_safety_offset_ex,
};
use std::cmp::Ordering;

/// `NARROW_INFILL_AREA_THRESHOLD`: half the width of a narrow area, mm.
const NARROW: f64 = 3.;

/// The print settings that choose between fills.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choice {
    pub sparse: Pattern,
    /// `sparse_infill_density`, percent.
    pub density: f32,
    pub solid: Pattern,
    pub sub_top: Pattern,
    pub top: Pattern,
    pub bottom: Pattern,
    /// `detect_narrow_internal_solid_infill`.
    pub narrow: bool,
}

/// Lines of one layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flows {
    pub sparse: Flow,
    pub solid: Flow,
    pub top: Flow,
    /// Bridges over air.
    pub bridge: Flow,
    /// Bridges over sparse infill.
    pub internal_bridge: Flow,
    /// That of sparse infill on a usual layer, so that its lines meet on all layers.
    pub sparse_spacing: f32,
}

impl Group {
    /// The parameters of a surface; None if it stays empty.
    fn of(surface: &Surface, first: bool, flows: &Flows, choice: &Choice) -> Option<Self> {
        use Kind::*;
        let kind = surface.kind;
        let bridge = !first && matches!(kind, BottomBridge | InternalBridge);
        let pattern = match kind {
            InternalVoid => return None,
            FloatingVerticalShell => Pattern::FloatingConcentric,
            SubTop => choice.sub_top,
            InternalSolid => choice.solid,
            Top => choice.top,
            Bottom | BottomBridge if !bridge => choice.bottom,
            Bottom | BottomBridge | InternalBridge if choice.top == Pattern::Monotonic => {
                Pattern::Monotonic
            }
            Bottom | BottomBridge | InternalBridge => Pattern::Rectilinear,
            Internal | Perimeter => choice.sparse,
        };
        let solid = kind.is_solid();
        if !solid && choice.density <= 0. {
            return None;
        }
        let role = match kind {
            _ if bridge => Role::BridgeInfill,
            Top => Role::TopSolidInfill,
            Bottom | BottomBridge => Role::BottomSurface,
            FloatingVerticalShell => Role::FloatingVerticalShell,
            _ if solid => Role::SolidInfill,
            _ => Role::InternalInfill,
        };
        let flow = match kind {
            InternalBridge if bridge => flows.internal_bridge,
            BottomBridge if bridge => flows.bridge,
            Top => flows.top,
            _ if solid => flows.solid,
            _ => flows.sparse,
        };
        Some(Self {
            kind,
            areas: Vec::new(),
            within_walls: Vec::new(),
            pattern,
            flow,
            role,
            bridge_angle: surface.bridge_angle,
            bridge,
            spacing: if solid { flow.spacing } else { flows.sparse_spacing }.into(),
            density: if solid { 100. } else { choice.density },
        })
    }

    /// `SurfaceFillParams::operator<()`: bridges come first.
    fn order(&self, other: &Self) -> Ordering {
        let compare = |a: f64, b: f64| a.partial_cmp(&b).expect("no setting is NaN");
        let angle = |g: &Self| f64::from(g.bridge_angle as f32);
        let sizes = |g: &Self| [g.density, g.flow.width, g.flow.height].map(f64::from);
        let [own, others] = [self, other].map(sizes);
        let by_size = own.into_iter().zip(others).map(|(a, b)| compare(a, b));
        compare(angle(other), angle(self))
            .then(self.pattern.cmp(&other.pattern))
            .then(compare(self.spacing, other.spacing))
            .then(by_size.fold(Ordering::Equal, Ordering::then))
            .then(self.bridge.cmp(&other.bridge))
            .then(self.role.cmp(&other.role))
    }
}

/// `group_fills()`: the fills of a layer in their order. `lower` are the surfaces of the
/// layer below.
pub fn groups(
    surfaces: &[Surface],
    lower: Option<&[Surface]>,
    within_walls: &[ExPolygon],
    flows: &Flows,
    choice: &Choice,
) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for surface in surfaces {
        let Some(group) = Group::of(surface, lower.is_none(), flows, choice) else { continue };
        let place = groups.binary_search_by(|g| g.order(&group));
        let i = place.unwrap_or_else(|i| {
            groups.insert(i, Group { within_walls: within_walls.to_vec(), ..group });
            i
        });
        groups[i].areas.push(surface.expolygon.clone());
    }
    separate(&mut groups);
    if choice.narrow {
        split_narrow(&mut groups, lower.unwrap_or_default());
    }
    groups
}

/// Takes from each group what the ones before it cover.
fn separate(groups: &mut [Group]) {
    let mut covered = Polygons::new();
    let count = groups.len();
    for (i, group) in groups.iter_mut().enumerate() {
        if group.areas.len() > 1 || !covered.is_empty() {
            let areas = to_polygons(&group.areas);
            group.areas = if covered.is_empty() {
                union_safety_offset_ex(&areas)
            } else {
                diff_ex(&areas, &covered, Yes)
            };
            covered.extend(areas);
        } else if i + 1 < count {
            covered.extend(to_polygons(&group.areas));
        }
    }
}

/// Narrow solid areas get lines along their outline, in one of two ways: those above sparse
/// infill have to hold on to it.
fn split_narrow(groups: &mut Vec<Group>, lower: &[Surface]) {
    let sparse: ExPolygons =
        of_kinds(lower, &[Kind::Internal, Kind::InternalVoid]).into_iter().cloned().collect();
    let floats = |area: &ExPolygon| {
        let bounds = area.contour.bounding_box();
        let near = clip_clipper_polygons_with_subject_bbox(
            &sparse,
            &bounds.inflated(scale(2.)),
            false,
        );
        !near.is_empty()
            && bounds.overlap(&polygon::get_extents(&near))
            && !intersection_ex(&offset_ex(area, SCALED_EPSILON as f32), &near, No).is_empty()
    };
    for i in 0..groups.len() {
        if !matches!(groups[i].kind, Kind::InternalSolid | Kind::SubTop) {
            continue;
        }
        let areas = std::mem::take(&mut groups[i].areas);
        let count = areas.len();
        let (narrow, wide): (Vec<_>, Vec<_>) =
            areas.into_iter().partition(|a| offset_ex(a, -scale(NARROW) as f32).is_empty());
        let (floating, narrow): (Vec<_>, Vec<_>) = narrow.into_iter().partition(floats);
        let floating_group = |like: &Group| Group {
            kind: Kind::FloatingVerticalShell,
            pattern: Pattern::FloatingConcentric,
            role: Role::FloatingVerticalShell,
            ..like.clone()
        };
        if !floating.is_empty() && floating.len() == count {
            groups[i] = Group { areas: floating, ..floating_group(&groups[i]) };
        } else if !narrow.is_empty() && narrow.len() == count {
            groups[i].pattern = Pattern::Concentric;
            groups[i].areas = narrow;
        } else {
            groups[i].areas = wide;
            // Studio does not keep the direction, which these patterns do not use.
            let like = Group { areas: Vec::new(), bridge_angle: -1., ..groups[i].clone() };
            if !narrow.is_empty() {
                let pattern = Pattern::Concentric;
                groups.push(Group { areas: narrow, pattern, ..like.clone() });
            }
            if !floating.is_empty() {
                groups.push(Group { areas: floating, ..floating_group(&like) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipper6::Point;

    /// Bridges over air and over infill, both in the same direction.
    fn bridges() -> Vec<Surface> {
        let area = |kind, left: i32| {
            let corners = [[left, 0], [left + 500_000, 0], [left + 500_000, 500_000], [left, 500_000]];
            let points = corners.map(|[x, y]| Point { x, y }).to_vec();
            let area = ExPolygon { contour: points.into(), holes: Vec::new() };
            Surface { bridge_angle: 1., ..Surface::new(kind, area) }
        };
        vec![area(Kind::BottomBridge, 0), area(Kind::InternalBridge, 1_000_000)]
    }

    #[test]
    fn bridges_have_flows_of_their_own() {
        let solid = Flow::new(0.42, 0.2, 0.4);
        let thick = Flow::bridging(0.4, 0.4);
        let choice = Choice {
            sparse: Pattern::Grid,
            density: 15.,
            solid: Pattern::Rectilinear,
            sub_top: Pattern::Monotonic,
            top: Pattern::MonotonicLine,
            bottom: Pattern::Monotonic,
            narrow: true,
        };
        let groups = |bridge, lower| {
            let flows = Flows {
                sparse: solid,
                solid,
                top: solid,
                bridge,
                internal_bridge: thick,
                sparse_spacing: solid.spacing,
            };
            let groups = groups(&bridges(), lower, &[], &flows, &choice);
            groups.iter().map(|g| (g.kind, g.flow, g.spacing, g.areas.len())).collect::<Vec<_>>()
        };
        let one = |kind, flow: Flow, count| (kind, flow, f64::from(flow.spacing), count);
        let thin = solid.with_ratio(0.8);
        let apart = [one(Kind::BottomBridge, thin, 1), one(Kind::InternalBridge, thick, 1)];
        assert_eq!(groups(thin, Some(&[][..])), apart);
        // Studio fills them as one if their lines are the same.
        assert_eq!(groups(thick, Some(&[][..])), [one(Kind::BottomBridge, thick, 2)]);
        // On the bed nothing is a bridge. The two have other patterns there.
        let bed = [one(Kind::InternalBridge, solid, 1), one(Kind::BottomBridge, solid, 1)];
        assert_eq!(groups(thin, None), bed);
    }
}
