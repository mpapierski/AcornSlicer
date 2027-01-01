// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio's path planning as stages of the graph, from islands to the text of the layers.
//! The algorithms are in the `studio` crate; each stage passes on what Studio has at that point,
//! in its units and order. `project` turns the strokes of an object into whole micrometres for the
//! moves, the checks and the views.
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
pub(crate) use motion::{Grounds, LayerMarks, MotionSource, Script, Travels};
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

/// The shift from the coordinates of the machine, which brims have, to those of the plate, in
/// Studio's units.
pub(crate) fn from_machine(origin_um: crate::Point) -> clipper6::Point {
    let [x, y] = origin_um.map(|um| -studio::scale(um as f64 / 1000.) as i32);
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

    /// `PrintRegion::flow()`: the settings for a width, in the order that it asks for them. One
    /// without a value leads to the next.
    fn asked(&self, role: LineRole, first: bool) -> impl Iterator<Item = (OptionKey, Option<u32>)> {
        let walls = (OptionKey::FirstWidth, self.lines.first_um);
        let fills = (OptionKey::FirstFillWidth, self.lines.first_fill_um);
        let fills = (!matches!(role, LineRole::Outer | LineRole::Inner)).then_some(fills);
        let on_bed = fills.into_iter().chain([walls]).filter(move |_| first);
        let (key, um) = self.usual(role);
        on_bed.chain([(key, Some(um))])
    }

    fn width(&self, role: LineRole, first: bool) -> u32 {
        self.asked(role, first).find_map(|(_, um)| um).expect("a usual width")
    }

    /// The settings that the widths of these lines depend on, each once.
    fn keys(&self, roles: &[LineRole], first: bool) -> Vec<OptionKey> {
        let mut keys = Vec::new();
        for &role in roles {
            for (key, um) in self.asked(role, first) {
                if !keys.contains(&key) {
                    keys.push(key);
                }
                if um.is_some() {
                    break;
                }
            }
        }
        keys
    }

    fn flow(&self, role: LineRole, layer: &Line) -> Flow {
        Flow::new(mm(self.width(role, layer.first)), layer.height, mm(self.bridges.nozzle_um))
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
    /// What may curl up under travels, if that decides on how they lift.
    pub overhangs: Option<LayerPort<Overhangs>>,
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
        cut: &pipeline::Port<crate::stages::Cuts>,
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
        let standing = brim::standing(mesh, cut, slices);
        let sparse = strength.density > Density::NONE;
        let islands = slices.outlines.clone();
        let overhangs = motion::overhangs(&islands, planning, reads);
        let object =
            Self { places, islands, walls, surfaces, fills, seams, overhangs, standing, sparse };
        let nodes: Vec<_> = object.stages().iter().map(|stage| stage.node().clone()).collect();
        reads.within(&slices.kept, &nodes);
        object
    }
}
