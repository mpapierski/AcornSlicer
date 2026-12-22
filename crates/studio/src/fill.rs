// SPDX-License-Identifier: AGPL-3.0-only
//! Infill: Bambu Studio v02.09.02.62, src/libslic3r/Fill (Prusa Research, Bambu Lab and
//! contributors).
mod concentric;
pub mod floating;
pub mod group;
pub mod monotonic;
pub mod rectilinear;
pub mod scan;
pub mod top;

pub use floating::Below;

use crate::Flow;
use crate::extrusion::{Collection, Entity, Path, Role};
use crate::surfaces::Kind;
use clipper6::{ApplySafetyOffset, ExPolygons, Point, Polyline, intersection_ex};
use std::hash::{Hash, Hasher};

/// `InfillPattern`, in Studio's order: the ones that the profiles use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Pattern {
    Rectilinear,
    Monotonic,
    MonotonicLine,
    /// `ipConcentricInternal`: narrow solid areas.
    Concentric,
    /// `ipFloatingConcentric`: narrow solid areas without support.
    FloatingConcentric,
}

/// `SurfaceFill`: areas of one layer that are filled alike.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub kind: Kind,
    pub areas: ExPolygons,
    /// The insides of the walls, which top surfaces do not overlap.
    pub within_walls: ExPolygons,
    pub pattern: Pattern,
    pub flow: Flow,
    pub role: Role,
    /// Radians; negative unless the areas are bridges.
    pub bridge_angle: f64,
    /// Whether the lines are laid out as a bridge.
    pub bridge: bool,
    /// Millimetres between lines at full density.
    pub spacing: f64,
    /// Percent.
    pub density: f32,
}

impl Hash for Group {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (self.kind, &self.areas, &self.within_walls, self.pattern).hash(h);
        (self.flow, self.role, self.bridge, self.density.to_bits()).hash(h);
        [self.bridge_angle, self.spacing].map(f64::to_bits).hash(h);
    }
}

/// What the fillers need to know about an area.
#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub flow: Flow,
    pub role: Role,
    /// Direction of the lines and a point on one of them.
    pub angle: f32,
    pub origin: Point,
    pub spacing: f64,
    pub density: f32,
}

/// Settings of `Layer::make_fills()`.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// `infill_direction`, radians.
    pub angle: f32,
    /// Centre of the object.
    pub origin: Point,
}

/// `Layer::make_fills()` for one group: a collection for each area that gets any line.
pub fn fill(group: &Group, layer: usize, below: &Below, settings: &Settings) -> Vec<Entity> {
    let angle = rectilinear::direction(settings.angle, group.bridge_angle, layer);
    let area = Area {
        flow: group.flow,
        role: group.role,
        angle,
        origin: settings.origin,
        spacing: group.spacing,
        density: (0.01 * f64::from(group.density)) as f32,
    };
    let mut out = Vec::new();
    for expolygon in &group.areas {
        let one = std::slice::from_ref(expolygon);
        let islands = || intersection_ex(&group.within_walls, one, ApplySafetyOffset::Yes);
        let filled = match group.pattern {
            Pattern::Rectilinear | Pattern::Monotonic => lines(expolygon, group, &area),
            Pattern::MonotonicLine => top::fill(&islands(), &area),
            Pattern::Concentric => concentric::fill(&islands(), &area),
            Pattern::FloatingConcentric => floating::fill(&islands(), &area, below),
        };
        out.extend(filled.map(Entity::Collection));
    }
    out
}

/// `Fill::fill_surface_extrusion()` for lines of one width.
fn lines(expolygon: &clipper6::ExPolygon, group: &Group, area: &Area) -> Option<Collection> {
    let monotonic = group.pattern == Pattern::Monotonic;
    let lines = rectilinear::Lines {
        angle: area.angle,
        origin: area.origin,
        spacing: area.spacing,
        density: area.density,
        connect: true,
        monotonic,
    };
    let (polylines, spacing) = rectilinear::fill(expolygon, &lines).ok()?;
    if polylines.is_empty() {
        return None;
    }
    let sparse = !group.kind.is_solid() && !group.bridge;
    let flow = if sparse { area.flow } else { area.flow.with_spacing(spacing as f32) };
    let like = Path::new(
        area.role,
        Polyline::default(),
        flow.mm3_per_mm(),
        flow.width,
        area.flow.height,
    );
    let mut paths = Vec::new();
    crate::extrusion::append_paths(&mut paths, polylines, &like);
    let entities = paths.into_iter().map(Entity::Path).collect();
    Some(Collection { entities, no_sort: monotonic })
}
