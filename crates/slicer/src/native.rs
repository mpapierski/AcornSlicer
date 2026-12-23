// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio's own path planning as stages of the graph, from islands to the order of
//! printing. The algorithms are in the `studio` crate; each stage passes on what Studio has
//! at that point, in its units and order. `project` turns the result into the paths that the
//! rest of the plan reads.
mod brim;
mod fan;
mod fills;
mod motion;
mod pace;
mod project;
mod route;
mod seams;
mod surfaces;
mod walls;

pub use brim::Settings as BrimSettings;
pub(crate) use brim::{BrimAreas, BrimBranch, Brims, Standing};
pub(crate) use fan::{Blown, Fan};
pub(crate) use fills::FillBranch;
pub(crate) use motion::{LayerMarks, MotionSource, Moves, Script, Travels};
pub(crate) use pace::{MoveRates, Pace, Paced};
pub(crate) use project::{Source, branch};
pub(crate) use route::{RouteBranch, Strand};
pub(crate) use seams::SeamBranch;
pub(crate) use surfaces::SurfaceBranch;
pub(crate) use walls::WallBranch;

use crate::{Density, Heights, Islands, OptionKey, Planning, Strength};

/// The islands of a layer, or none above the top of the object.
type Present = Option<pipeline::Artifact<Islands>>;
use clipper6::{ExPolygons, Polygon};
use pipeline::{LayerId, LayerPort, LayerSchedule, Node, Port, Result};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use studio::Flow;
use studio::extrusion::{Collection, Entity, Path};
use studio::surfaces::Surface;

/// Whether an object can go through Studio's algorithms: they cover the settings of its
/// standard profiles. Everything else keeps the paths of the µm grid.
pub(crate) fn supports(planning: &Planning, strength: &Strength) -> bool {
    let p = planning;
    let bridges = p.bridges;
    p.slice_closing_radius_um > 0
        && p.wall_resolution.max_deviation_um > 1
        && p.section_xy == crate::SectionXY::Centered
        && p.bead_shape == crate::BeadShape::Rounded
        && p.classic.is_some_and(|c| c.detect_overhang_wall)
        && p.surfaces.is_some()
        && p.vertical_shell == crate::VerticalShell::Enabled
        && p.detect_floating_vertical_shell
        && bridges.enabled
        && !bridges.thick_external
        && (bridges.flow_permille, bridges.angle_degrees) == (1000, 0)
        && p.seam == crate::Seam::Aligned
        && !p.seam_placement_away_from_overhangs
        && p.routing == crate::Routing::Studio
        && p.sequence == crate::Sequence::ByLayer
        && p.travel == crate::Travel::Direct
        && strength.walls > 0
        && strength.infill_connections == crate::InfillConnections::Studio
}

/// Millimetres in the single precision of Studio's flows.
fn mm(um: u32) -> f32 {
    (f64::from(um) / 1000.) as f32
}

/// `FlowRole`
#[derive(Clone, Copy, PartialEq, Eq)]
enum LineRole {
    Outer,
    Inner,
    Solid,
    Top,
    Sparse,
}

/// Line widths and the nozzle, in micrometres. They are not part of any key: a stage gets the
/// flows that it reads.
#[derive(Clone, Copy)]
pub(crate) struct Widths {
    lines: crate::LineWidths,
    nozzle: u32,
}

impl Widths {
    fn new(planning: &Planning) -> Self {
        Self { lines: planning.widths, nozzle: planning.bridges.nozzle_um }
    }

    /// The width on usual layers.
    fn usual(&self, role: LineRole) -> (OptionKey, u32) {
        match role {
            LineRole::Outer => (OptionKey::OuterWidth, self.lines.outer_um),
            LineRole::Inner => (OptionKey::InnerWidth, self.lines.inner_um),
            LineRole::Solid => (OptionKey::SolidWidth, self.lines.solid_um),
            LineRole::Top => (OptionKey::TopWidth, self.lines.top_um),
            LineRole::Sparse => (OptionKey::SparseWidth, self.lines.sparse_um),
        }
    }

    /// `PrintRegion::flow()`: which setting decides, and its value.
    fn width(&self, role: LineRole, first: bool) -> (OptionKey, u32) {
        let walls = self.lines.first_um.map(|um| (OptionKey::FirstWidth, um));
        let fills = self.lines.first_fill_um.map(|um| (OptionKey::FirstFillWidth, um));
        let on_bed = match role {
            LineRole::Outer | LineRole::Inner => walls,
            _ => fills.or(walls),
        };
        on_bed.filter(|_| first).unwrap_or_else(|| self.usual(role))
    }

    fn key(&self, role: LineRole, first: bool) -> OptionKey {
        self.width(role, first).0
    }

    fn flow(&self, role: LineRole, layer: &Line) -> Flow {
        Flow::new(mm(self.width(role, layer.first).1), layer.height, mm(self.nozzle))
    }

    /// The flows of each layer for some of the lines.
    fn flows<const N: usize>(self, lines: &LayerPort<Line>, of: [LineRole; N]) -> LayerPort<[Flow; N]> {
        lines.derive("Flows", move |line| of.map(|role| self.flow(role, line)))
    }
}

/// `Flow::rounded_rectangle_extrusion_spacing()` refuses lines that have no distance left.
fn printable(flows: impl IntoIterator<Item = Flow>) -> Result<()> {
    match flows.into_iter().find(|flow| flow.spacing <= 0.) {
        Some(Flow { width, height, .. }) => {
            Err(format!("Lines of {width} mm are too narrow for layers of {height} mm"))
        }
        None => Ok(()),
    }
}

/// What the lines of a layer depend on.
#[derive(Clone, Copy)]
pub(crate) struct Line {
    pub first: bool,
    /// Millimetres.
    pub height: f32,
}

impl Hash for Line {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (self.first, self.height.to_bits()).hash(h);
    }
}

/// A layer as Studio adds up its height, in millimetres.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    pub index: usize,
    pub bottom: f64,
    pub print_z: f64,
}

impl Hash for Place {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (self.index, self.bottom.to_bits(), self.print_z.to_bits()).hash(h);
    }
}

impl Place {
    /// `generate_object_layers()`
    fn new(schedule: &LayerSchedule, id: LayerId) -> Self {
        let mut out = Self { index: id.0, bottom: 0., print_z: 0. };
        for i in 0..=id.0 {
            let span = schedule.span_um(LayerId(i)).unwrap_or_default();
            out.bottom = out.print_z;
            out.print_z += (span.end - span.start) as f64 / 1000.;
        }
        out
    }

    pub fn height(&self) -> f64 {
        self.print_z - self.bottom
    }

    /// `slice_z`: the height at which the mesh was cut.
    pub fn middle(&self) -> f64 {
        0.5 * (self.bottom + self.print_z)
    }

    pub fn line(&self) -> Line {
        Line { first: self.index == 0, height: self.height() as f32 }
    }
}

/// Collections of paths, one for each island or filled area.
#[derive(Clone, Default, Hash)]
pub struct Collections(pub Vec<Collection>);

/// Typed areas in Studio's order.
#[derive(Clone, Default, Hash)]
pub struct Surfaces(pub Vec<Surface>);

fn polygon_bytes(polygon: &Polygon) -> usize {
    size_of::<Polygon>() + polygon.points.capacity() * size_of::<clipper6::Point>()
}

fn expolygons_bytes(areas: &ExPolygons) -> usize {
    areas.iter().flat_map(|area| area.contours()).map(polygon_bytes).sum()
}

impl Surfaces {
    fn bytes(&self) -> usize {
        let one = |s: &Surface| {
            let rings = s.expolygon.contours().map(polygon_bytes).sum::<usize>();
            size_of::<Surface>() + rings
        };
        self.0.iter().map(one).sum()
    }
}

fn path_bytes(path: &Path) -> usize {
    size_of::<Path>()
        + path.polyline.points.capacity() * size_of::<clipper6::Point>()
        + path.fitting.capacity() * size_of::<studio::arcs::Fit>()
}

fn entity_bytes(entity: &Entity) -> usize {
    size_of::<Entity>()
        + match entity {
            Entity::Path(path) => path_bytes(path),
            Entity::Multi(paths) => paths.iter().map(path_bytes).sum(),
            Entity::Loop(l) => l.paths.iter().map(path_bytes).sum(),
            Entity::Collection(c) => c.entities.iter().map(entity_bytes).sum(),
        }
}

impl Collections {
    fn bytes(&self) -> usize {
        let one = |c: &Collection| c.entities.iter().map(entity_bytes).sum::<usize>();
        self.0.iter().map(|c| size_of::<Collection>() + one(c)).sum()
    }
}

/// Everything about one object that does not depend on where the nozzle comes from.
pub(crate) struct Object {
    pub places: LayerPort<Place>,
    pub islands: LayerPort<Islands>,
    pub walls: WallBranch,
    pub surfaces: SurfaceBranch,
    pub fills: FillBranch,
    pub seams: SeamBranch,
    pub standing: Port<Standing>,
    /// Whether there is sparse infill, on any layer that has room for it.
    pub sparse: bool,
}

impl Object {
    /// The stages in the order of their work, for inspection.
    fn stages(&self) -> Vec<Arc<Node>> {
        let Self { walls, surfaces, fills, seams, .. } = self;
        let all = [&walls.stages, &surfaces.stages, &fills.stages, &seams.stages];
        all.into_iter().flatten().cloned().collect()
    }
}

impl Object {
    pub(crate) fn build(
        mesh: &pipeline::Port<crate::stages::Source>,
        slices: &crate::slices::SliceBranch,
        planning: &Planning,
        strength: Strength,
        heights: Heights,
        reads: &mut crate::reads::Reads,
    ) -> Self {
        let widths = Widths::new(planning);
        let places = slices.outlines.context("Layer heights", Place::new);
        let lines = places.derive("Line heights", Place::line);
        let walls = WallBranch::build(slices, &lines, widths, planning, strength, reads);
        let surfaces = SurfaceBranch::build(
            slices, &walls, &places, &lines, widths, planning, strength, heights, reads,
        );
        let fills = FillBranch::build(
            &surfaces, &walls, &places, &lines, widths, planning, strength, heights, reads,
        );
        let seams = SeamBranch::build(mesh, slices, &walls, &places, &lines, widths, reads);
        let standing = brim::standing(mesh, slices);
        let sparse = strength.density > Density::NONE;
        Self { places, islands: slices.outlines.clone(), walls, surfaces, fills, seams, standing, sparse }
    }
}
