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
mod shells;
mod shown;
mod surfaces;
mod walls;

pub use brim::Settings as BrimSettings;
pub(crate) use brim::{BrimAreas, BrimBranch, Brims, Standing};
pub(crate) use fan::{Blown, Fan};
pub(crate) use fills::FillBranch;
pub(crate) use motion::{Grounds, LayerMarks, MotionSource, Moves, Script, Travels};
pub(crate) use pace::{MoveRates, Pace, Paced};
pub(crate) use project::{Source, branch};
pub(crate) use route::{Ordered, RouteBranch, Start, Strand, Strokes, one_by_one};
pub(crate) use seams::SeamBranch;
pub use shown::{Drawing, Fact, Look, Shape, StageResult, StageView};
pub(crate) use shown::{At, Facts, Results, Run, Show};
pub(crate) use surfaces::SurfaceBranch;
pub(crate) use walls::WallBranch;

use crate::{Density, Heights, Islands, OptionKey, Planning, Strength};

/// The islands of a layer, or none past the ends of the object.
type Present = Option<pipeline::Artifact<Islands>>;
use clipper6::{ExPolygons, Polygon};
use crate::stages::Tops;
use pipeline::{LayerPort, Port, Result};
use std::hash::{Hash, Hasher};
use studio::Flow;
use studio::extrusion::{Collection, Entity, Path};
use studio::motion::Overhangs;
use studio::surfaces::Surface;

/// Why a plate keeps the paths of the µm grid: the first object that Studio's algorithms do
/// not cover, and the first of its settings that they do not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Obstacle {
    pub object: mesh::ObjectId,
    /// In plain words, by the names that the app gives to the settings.
    pub reason: &'static str,
}

impl Obstacle {
    /// The first one in the settings of the visible objects. The arguments are those of a plan.
    #[must_use]
    pub fn in_settings(
        plate: &mesh::Plate,
        defaults: Strength,
        overrides: &std::collections::HashMap<mesh::ObjectId, crate::Overrides>,
        planning: Planning,
    ) -> Option<Self> {
        plate.objects().iter().filter(|o| o.visible).find_map(|o| {
            let overrides = overrides.get(&o.id).copied().unwrap_or_default();
            let mut planning = planning;
            overrides.apply_shells(&mut planning);
            let reason = unsupported(&planning, &overrides.resolve(defaults))?;
            Some(Self { object: o.id, reason })
        })
    }
}

/// The first setting that keeps an object from Studio's algorithms, because Studio has nothing like
/// it. See "Options of our own" in `docs/studio-ledger.md`.
fn unsupported(p: &Planning, strength: &Strength) -> Option<&'static str> {
    [
        (p.routing != crate::Routing::Studio, "Path order is not Studio"),
        (p.travel != crate::Travel::Direct, "Travel always lifts"),
        (p.seam == crate::Seam::Front, "Wall seam is Front"),
        (p.bead_shape != crate::BeadShape::Rounded, "Bead shape is not Rounded"),
        (
            strength.infill_connections != crate::InfillConnections::Studio,
            "Max infill turn is not Auto",
        ),
        (!p.bridges.enabled, "Bridge detection is off"),
        (p.surfaces.is_none(), "The process has no skin patterns"),
        (p.classic.is_none(), "The process has no Classic walls"),
        (p.section_xy != crate::SectionXY::Centered, "The process cuts from the mesh origin"),
    ]
    .into_iter()
    .find_map(|(rules_out, reason)| rules_out.then_some(reason))
}

/// What a stage says about settings that reach it with its input. They are part of the key there,
/// for the layers that need them.
struct Told(String);

impl Hash for Told {
    /// Words change nothing that a stage gives.
    fn hash<H: Hasher>(&self, _: &mut H) {}
}

/// `resolution` in micrometres. `normalize_fdm_1()` has none below 1 µm, also not zero.
fn resolution_um(planning: &Planning) -> u32 {
    planning.wall_resolution.max_deviation_um.max(1)
}

/// What decides which points paths keep.
#[derive(Clone, Copy, Hash)]
struct Detail {
    resolution_um: u32,
    /// Walls that become arcs keep more points.
    arcs: bool,
}

impl Detail {
    fn new(planning: &Planning) -> Self {
        let arcs = planning.curves == crate::Curves::Arcs;
        Self { resolution_um: resolution_um(planning), arcs }
    }

    fn mm(self) -> f64 {
        f64::from(self.resolution_um) / 1000.
    }
}

impl std::fmt::Display for Detail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let lines = if self.arcs { "" } else { " for lines only" };
        write!(f, "{} µm resolution{lines}", self.resolution_um)
    }
}

/// Where the bed starts for the machine, in Studio's units, which start at zero for the machine.
/// Brims have it in place of the shift of an object, since they are on the plate already.
fn on_bed(origin_um: crate::Point) -> clipper6::Point {
    let [x, y] = origin_um.map(|um| studio::scale(um as f64 / 1000.) as i32);
    clipper6::Point { x, y }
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

/// Line widths in micrometres, the nozzle and what bridges are made of. They are not part of any
/// key: a stage gets the flows that it reads.
#[derive(Clone, Copy)]
pub(crate) struct Widths {
    lines: crate::LineWidths,
    bridges: crate::BridgeSettings,
}

impl Widths {
    fn new(planning: &Planning) -> Self {
        Self { lines: planning.widths, bridges: planning.bridges }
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
        Flow::new(mm(self.width(role, layer.first).1), layer.height, mm(self.bridges.nozzle_um))
    }

    /// `LayerRegion::bridging_flow()` of thick bridges: threads as wide as the nozzle.
    fn thick(&self) -> Flow {
        let nozzle = mm(self.bridges.nozzle_um);
        Flow::bridging(self.bridge_ratio().sqrt() as f32 * nozzle, nozzle)
    }

    /// `LayerRegion::bridging_flow()` over air, where usual lines would be of this kind.
    fn bridge(&self, role: LineRole, layer: &Line) -> Flow {
        if self.bridges.thick_external {
            self.thick()
        } else {
            self.flow(role, layer).with_ratio(self.bridge_ratio())
        }
    }

    fn bridge_ratio(&self) -> f64 {
        f64::from(self.bridges.flow_permille) / 1000.
    }

    /// Whether bridges over air can be higher than their layer.
    fn thick_bridges(&self) -> bool {
        self.bridges.thick_external || self.bridges.flow_permille > 1000
    }

    /// Bridges in plain words, for inspection.
    fn describe_bridges(&self) -> String {
        let thick = if self.bridges.thick_external { "thick bridges" } else { "bridges as high as a layer" };
        format!("{thick} · flow {}", self.bridge_ratio())
    }

    /// The flows of each layer for some of the lines.
    fn flows<const N: usize>(self, lines: &LayerPort<Line>, of: [LineRole; N]) -> LayerPort<[Flow; N]> {
        lines.derive("Flows", move |line| of.map(|role| self.flow(role, line)))
    }
}

/// `Flow::rounded_rectangle_extrusion_spacing()` refuses lines that have no distance left, and
/// the settings bridges without any material.
fn printable(flows: impl IntoIterator<Item = Flow>) -> Result<()> {
    match flows.into_iter().find(|flow| flow.spacing <= 0. || flow.width <= 0.) {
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
        let Self { first, height } = self;
        (first, height.to_bits()).hash(h);
    }
}

/// Where a layer is, in millimetres.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    /// Studio counts from the first layer of the object, even if that is not on the bed.
    pub index: usize,
    pub bottom: f64,
    pub print_z: f64,
}

impl Hash for Place {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { index, bottom, print_z } = self;
        (index, bottom.to_bits(), print_z.to_bits()).hash(h);
    }
}

impl Place {
    /// The number counts from the first layer of the object, `layer` from the bed.
    fn new(tops: &Tops, [index, layer]: [usize; 2]) -> Self {
        let [bottom, print_z] = tops.span(layer).unwrap_or_default();
        Self { index, bottom, print_z }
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
    /// What may curl up under travels.
    pub overhangs: LayerPort<Overhangs>,
    pub standing: Port<Standing>,
    /// Whether there is sparse infill, on any layer that has room for it.
    pub sparse: bool,
}

impl Object {
    /// The stages in the order of their work, for inspection.
    fn stages(&self) -> Vec<StageView> {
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
        let slices = &slices.of_object();
        let numbers = slices.outlines.context("Layer number", |schedule, layer| {
            [layer.0 - schedule.ids().start, layer.0]
        });
        let places = numbers
            .zip_shared(&slices.tops)
            .derive("Place of the layer", |(number, tops)| Place::new(tops, **number));
        let lines = places.derive("Line heights", Place::line);
        let walls = WallBranch::build(slices, &lines, widths, planning, strength, reads);
        let surfaces = SurfaceBranch::build(
            slices, &walls, &places, &lines, widths, planning, strength, heights, reads,
        );
        let fills = FillBranch::build(
            &surfaces, &walls, &places, &lines, widths, planning, strength, heights, reads,
        );
        let seams = if strength.walls > 0 {
            SeamBranch::build(mesh, slices, &walls, &places, &lines, widths, planning, reads)
        } else {
            SeamBranch::none(slices)
        };
        let standing = brim::standing(mesh, slices);
        let sparse = strength.density > Density::NONE;
        let islands = slices.outlines.clone();
        let overhangs = motion::overhangs(&islands, planning.widths.base_um, reads);
        let object =
            Self { places, islands, walls, surfaces, fills, seams, overhangs, standing, sparse };
        let nodes: Vec<_> = object.stages().iter().map(|stage| stage.node().clone()).collect();
        reads.within(&slices.kept, &nodes);
        object
    }
}
