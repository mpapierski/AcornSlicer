// SPDX-License-Identifier: AGPL-3.0-only
//! Infill: Bambu Studio v02.09.02.62, src/libslic3r/Fill (Prusa Research, Bambu Lab and
//! contributors).
mod concentric;
mod connect;
pub mod floating;
mod grid;
pub mod group;
mod gyroid;
pub mod monotonic;
pub mod rectilinear;
pub mod scan;
pub mod top;

pub use floating::Below;

use crate::flow::TooNarrow;
use crate::{Flow, scale};
use crate::extrusion::{Collection, Entity, Path, Role};
use crate::surfaces::Kind;
use clipper6::{ApplySafetyOffset, ExPolygon, ExPolygons, Point, Polyline, Polylines, intersection_ex, offset_ex};
use std::hash::{Hash, Hasher};

/// `InfillPattern`, in Studio's order: the ones that the profiles use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Pattern {
    Rectilinear,
    Grid,
    Gyroid,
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
        let Self {
            kind,
            areas,
            within_walls,
            pattern,
            flow,
            role,
            bridge_angle,
            bridge,
            spacing,
            density,
        } = self;
        (kind, areas, within_walls, pattern).hash(h);
        (flow, role, bridge, density.to_bits()).hash(h);
        (bridge_angle.to_bits(), spacing.to_bits()).hash(h);
    }
}

impl Group {
    fn density_of_one(&self) -> f32 {
        (0.01 * f64::from(self.density)) as f32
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

/// The place of a layer in the patterns, which go through all of them.
#[derive(Clone, Copy, Debug, Default)]
pub struct Phase {
    /// `infill_direction`, radians.
    pub angle: f32,
    /// Centre of the object.
    pub origin: Point,
    /// Whether the number of the layer is odd.
    pub odd: bool,
    /// Height of its top, mm. Only gyroids depend on it.
    pub print_z: f64,
}

impl Hash for Phase {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { angle, origin, odd, print_z } = self;
        (angle.to_bits(), origin, odd, print_z.to_bits()).hash(h);
    }
}

/// `Layer::make_fills()` for one group: a collection for each area that gets any line.
pub fn fill(group: &Group, below: &Below, phase: &Phase) -> Result<Vec<Entity>, TooNarrow> {
    let area = Area {
        flow: group.flow,
        role: group.role,
        angle: rectilinear::direction(phase.angle, group.bridge_angle, phase.odd),
        origin: phase.origin,
        spacing: group.spacing,
        density: group.density_of_one(),
    };
    let mut out = Vec::new();
    for expolygon in &group.areas {
        let one = std::slice::from_ref(expolygon);
        let islands = || intersection_ex(&group.within_walls, one, ApplySafetyOffset::Yes);
        let filled = match group.pattern {
            Pattern::Rectilinear | Pattern::Monotonic | Pattern::Grid | Pattern::Gyroid => {
                lines(expolygon, group, phase)?
            }
            Pattern::MonotonicLine => top::fill(&islands(), &area)?,
            Pattern::Concentric => concentric::fill(&islands(), &area)?,
            Pattern::FloatingConcentric => floating::fill(&islands(), &area, below)?,
        };
        out.extend(filled.map(Entity::Collection));
    }
    Ok(out)
}

/// `Fill::fill_surface_extrusion()` for lines of one width.
fn lines(expolygon: &ExPolygon, group: &Group, phase: &Phase) -> Result<Option<Collection>, TooNarrow> {
    let (polylines, spacing) = polylines(expolygon, group, phase);
    if polylines.is_empty() {
        return Ok(None);
    }
    let sparse = !group.kind.is_solid() && !group.bridge;
    let flow = if sparse { group.flow } else { group.flow.with_spacing(spacing as f32)? };
    let like = Path::new(
        group.role,
        Polyline::default(),
        flow.mm3_per_mm(),
        flow.width,
        group.flow.height,
    );
    let over_infill = group.bridge && group.kind == Kind::InternalBridge;
    let like = Path { can_reverse: group.pattern != Pattern::Grid, over_infill, ..like };
    let mut paths = Vec::new();
    crate::extrusion::append_paths(&mut paths, polylines, &like);
    let entities = paths.into_iter().map(Entity::Path).collect();
    Ok(Some(Collection { entities, no_sort: group.pattern == Pattern::Monotonic }))
}

/// `Fill::fill_surface()` for lines of one width, and their spacing.
pub(crate) fn polylines(area: &ExPolygon, group: &Group, phase: &Phase) -> (Polylines, f64) {
    let Group { pattern, bridge_angle, spacing, .. } = *group;
    let Phase { angle, origin, odd, print_z } = *phase;
    let density = group.density_of_one();
    let anchors = connect::Anchors::usual(spacing);
    match pattern {
        Pattern::Grid => {
            // Every layer has both directions.
            let angle = rectilinear::direction(angle, bridge_angle, false);
            let lines = grid::Lines { angle, origin, spacing, density, anchors };
            let mut out = grid::fill(area, &lines).unwrap_or_default();
            if odd {
                out.iter_mut().for_each(|line| line.points.reverse());
            }
            (out, spacing)
        }
        Pattern::Gyroid => {
            let waves = gyroid::Waves { angle, print_z, spacing, density, anchors };
            let inside = offset_ex(area, scale(-0.5 * spacing) as f32);
            (inside.iter().flat_map(|area| gyroid::fill(area, &waves)).collect(), spacing)
        }
        _ => {
            let angle = rectilinear::direction(angle, bridge_angle, odd);
            let monotonic = pattern == Pattern::Monotonic;
            let lines =
                rectilinear::Lines { angle, origin, spacing, density, connect: true, monotonic };
            rectilinear::fill(area, &lines).unwrap_or_default()
        }
    }
}
