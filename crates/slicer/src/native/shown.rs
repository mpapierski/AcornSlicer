// SPDX-License-Identifier: AGPL-3.0-only
//! What a stage gave for a layer, for a view of the plan. A slice does none of this work: the
//! outputs are there already, and they turn into counts and lines only when somebody asks.
use super::{Collections, Surfaces};
use crate::{Fingerprint, Islands};
use clipper6::{ExPolygon, Point, Polygon};
use mesh::ObjectId;
use pipeline::{Address, Artifact, Data, Event, LayerId, LayerPort, Node};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Deref;
use std::sync::Arc;
use studio::extrusion::{Entity, Path, Role};
use studio::surfaces::Kind;
use studio::thick::ThickPolyline;

pub(crate) type Run = pipeline::Evaluation<crate::Estimate>;

/// What a part of a drawing is. The viewport has a colour for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Look {
    Area,
    Top,
    Bottom,
    AirBridge,
    InnerBridge,
    Solid,
    SubTop,
    Shell,
    Sparse,
    Void,
    OuterWall,
    InnerWall,
    Gap,
    /// Without enough below it.
    Overhang,
    Brim,
    Seam,
    Travel,
    Wipe,
    Retraction,
    /// From the least to the most of the layer.
    Share(u8),
}

/// Coordinates are millimetres.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// One of the outlines of an area.
    Ring(Vec<[f32; 2]>),
    Line { points: Vec<[f32; 2]>, width: f32 },
    Point([f32; 2]),
}

/// The result of a stage on one layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawing {
    /// The coordinates are those of the plate, else those of the object.
    pub on_plate: bool,
    pub shapes: Vec<(Look, Shape)>,
    /// Where the origin of the shapes is that come next.
    shift: Point,
}

/// Wide enough to see, for lines that put down nothing.
pub(super) const THIN: f32 = 0.13;

fn mm([x, y]: [f64; 2]) -> [f32; 2] {
    [x as f32, y as f32]
}

impl Drawing {
    fn at(&self, point: &Point) -> [f32; 2] {
        let unit = |v: i32, shift: i32| studio::unscale(f64::from(v) + f64::from(shift));
        mm([unit(point.x, self.shift.x), unit(point.y, self.shift.y)])
    }

    fn points(&self, points: &[Point]) -> Vec<[f32; 2]> {
        points.iter().map(|point| self.at(point)).collect()
    }

    /// What follows is on the plate, with its origin there.
    pub(super) fn shift(&mut self, to: Point) {
        self.on_plate = true;
        self.shift = to;
    }

    pub(super) fn ring(&mut self, look: Look, ring: &Polygon) {
        self.shapes.push((look, Shape::Ring(self.points(&ring.points))));
    }

    pub(crate) fn areas<'a>(&mut self, look: Look, areas: impl IntoIterator<Item = &'a ExPolygon>) {
        areas.into_iter().flat_map(|area| area.contours()).for_each(|ring| self.ring(look, ring));
    }

    pub(super) fn path(&mut self, look: Look, path: &Path) {
        let (look, width) = if path.no_extrusion { (Look::Travel, THIN) } else { (look, path.width) };
        self.line(look, &path.polyline.points, width);
    }

    pub(super) fn line(&mut self, look: Look, points: &[Point], width: f32) {
        self.shapes.push((look, Shape::Line { points: self.points(points), width }));
    }

    pub(super) fn thick(&mut self, look: Look, line: &ThickPolyline) {
        for (ends, widths) in line.line.points.windows(2).zip(line.width.chunks(2)) {
            let width = widths.iter().sum::<f64>() / widths.len() as f64;
            self.line(look, ends, studio::unscale(width) as f32);
        }
    }

    /// In millimetres already.
    pub(super) fn move_to(&mut self, look: Look, from: [f64; 2], to: [f64; 2]) {
        self.shapes.push((look, Shape::Line { points: [from, to].map(mm).into(), width: THIN }));
    }

    pub(super) fn mark(&mut self, look: Look, at: [f64; 2]) {
        self.shapes.push((look, Shape::Point(mm(at))));
    }

    pub(super) fn entities<'a>(&mut self, entities: impl IntoIterator<Item = &'a Entity>) {
        for entity in entities {
            for_each_path(entity, &mut |path| self.path(look_of(path), path));
        }
    }
}

/// A line of text about a result: what it is, and how much of it there is.
pub type Fact = (&'static str, String);

/// The facts about a result in their order.
#[derive(Default)]
pub(crate) struct Facts(Vec<Fact>);

impl Facts {
    pub fn say(&mut self, label: &'static str, value: impl Into<String>) {
        self.0.push((label, value.into()));
    }

    pub fn count(&mut self, label: &'static str, count: usize) {
        self.say(label, count.to_string());
    }

    /// Without those that there are none of.
    pub fn some(&mut self, label: &'static str, count: usize) {
        if count > 0 {
            self.count(label, count);
        }
    }
}

pub(crate) trait Show {
    /// Cheap enough for every frame of a view.
    fn facts(&self, out: &mut Facts);
    /// Not cheap: it goes over every point.
    fn draw(&self, _: &mut Drawing) {}
}

impl<T: Show + ?Sized> Show for &T {
    fn facts(&self, out: &mut Facts) {
        (**self).facts(out);
    }
    fn draw(&self, out: &mut Drawing) {
        (**self).draw(out);
    }
}

impl<T: Show> Show for Artifact<T> {
    fn facts(&self, out: &mut Facts) {
        (**self).facts(out);
    }
    fn draw(&self, out: &mut Drawing) {
        (**self).draw(out);
    }
}

fn nothing() -> Vec<Fact> {
    vec![("Result", "Nothing on this layer".into())]
}

/// What a stage gave for a layer.
pub struct StageResult<'a> {
    /// Of what the stage gave. Its drawing can show more, like the areas of a stage before it.
    pub digest: Fingerprint,
    shown: Box<dyn Show + 'a>,
}

impl<'a> StageResult<'a> {
    pub(crate) fn new(digest: Fingerprint, shown: impl Show + 'a) -> Self {
        Self { digest, shown: Box::new(shown) }
    }

    pub(crate) fn of<T: Show>(output: &'a Artifact<T>) -> Self {
        Self::new(output.fingerprint(), &**output)
    }

    #[must_use]
    pub fn facts(&self) -> Vec<Fact> {
        let mut out = Facts::default();
        self.shown.facts(&mut out);
        if out.0.is_empty() { nothing() } else { out.0 }
    }

    /// Lines and areas in millimetres. This takes time on a layer with many points.
    #[must_use]
    pub fn drawing(&self) -> Drawing {
        let mut out = Drawing::default();
        self.shown.draw(&mut out);
        out
    }
}

/// A layer of the plate or of an object. If each object is finished before the next begins, the
/// stages of the plate have layers for each of them.
#[derive(Clone, Copy)]
pub(crate) struct At {
    pub layer: LayerId,
    /// The one that is printed by itself.
    pub object: Option<ObjectId>,
}

/// Finds what a stage gave for a layer.
pub(crate) trait Results: Send + Sync {
    /// The number of the run that has the layer, for a stage that runs by something else.
    fn number(&self, _: &Run, at: At) -> Option<LayerId> {
        Some(at.layer)
    }

    fn at<'a>(&self, run: &'a Run, at: At) -> Option<StageResult<'a>>;

    /// What gives the result of one layer and nothing else.
    #[cfg(test)]
    fn alone(&self, _: LayerId) -> Option<pipeline::Port<()>> {
        None
    }
}

impl<T: Show + Data> Results for LayerPort<T> {
    fn at<'a>(&self, run: &'a Run, at: At) -> Option<StageResult<'a>> {
        run.layer_output(self, at.layer).map(StageResult::of)
    }

    #[cfg(test)]
    fn alone(&self, layer: LayerId) -> Option<pipeline::Port<()>> {
        Some(LayerPort::at(self, layer).derive("Layer alone", |_| ()))
    }
}

/// A stage of the plan and where to find its results.
#[derive(Clone)]
pub struct StageView {
    node: Arc<Node>,
    object: Option<ObjectId>,
    results: Arc<dyn Results>,
}

impl Deref for StageView {
    type Target = Node;
    fn deref(&self) -> &Node {
        &self.node
    }
}

impl StageView {
    pub(crate) fn new(node: &Arc<Node>, results: impl Results + 'static) -> Self {
        Self { node: node.clone(), object: None, results: Arc::new(results) }
    }

    /// A stage of the plate, for the layers of an object that is printed by itself.
    pub(crate) fn of(&self, object: ObjectId) -> Self {
        Self { object: Some(object), ..self.clone() }
    }

    /// The one whose layers these are, for a stage of the plate if each object is printed by itself.
    #[must_use]
    pub const fn object(&self) -> Option<ObjectId> {
        self.object
    }

    /// Whether both are the same stage for the same layers.
    #[must_use]
    pub fn is(&self, other: &Self) -> bool {
        (self.node.id, self.object) == (other.node.id, other.object)
    }

    /// Of a stage that runs for each layer.
    pub(crate) fn layers<T: Show + Data>(port: &LayerPort<T>) -> Self {
        Self::new(&port.node, port.clone())
    }

    pub(crate) fn node(&self) -> &Arc<Node> {
        &self.node
    }

    /// The run that gave the result of a layer: one for the layer, or one for all of them.
    #[must_use]
    pub fn address(&self, run: &Run, layer: LayerId) -> Option<Address> {
        let own = self.results.number(run, At { layer, object: self.object }).map(|number| self.node.address(Some(number)));
        own.into_iter().chain([self.node.address(None)]).find(|at| run.events.contains_key(at))
    }

    #[must_use]
    pub fn event<'a>(&self, run: &'a Run, layer: LayerId) -> Option<&'a Event> {
        self.address(run, layer).map(|at| &run.events[&at])
    }

    /// None if the stage has nothing to do with the layer.
    #[must_use]
    pub fn result<'a>(&self, run: &'a Run, layer: LayerId) -> Option<StageResult<'a>> {
        self.results.at(run, At { layer, object: self.object })
    }

    /// About the result, also if there is none.
    #[must_use]
    pub fn facts(&self, run: &Run, layer: LayerId) -> Vec<Fact> {
        self.result(run, layer).map_or_else(nothing, |result| result.facts())
    }

    /// Of the result, to compare it with that of another preview.
    #[must_use]
    pub fn digest(&self, run: &Run, layer: LayerId) -> Option<Fingerprint> {
        self.result(run, layer).map(|result| result.digest)
    }
}

pub(super) const fn name_of_kind(kind: Kind) -> &'static str {
    match kind {
        Kind::Top => "Top",
        Kind::Bottom => "Bottom",
        Kind::BottomBridge => "Over air",
        Kind::Internal => "Internal",
        Kind::FloatingVerticalShell => "Floating shell",
        Kind::InternalSolid => "Internal solid",
        Kind::SubTop => "Below top",
        Kind::InternalBridge => "Bridge over infill",
        Kind::InternalVoid => "Void",
        Kind::Perimeter => "Walls",
    }
}

pub(super) const fn look_of_kind(kind: Kind) -> Look {
    match kind {
        Kind::Top => Look::Top,
        Kind::Bottom => Look::Bottom,
        Kind::BottomBridge => Look::AirBridge,
        Kind::Internal => Look::Sparse,
        Kind::FloatingVerticalShell => Look::Overhang,
        Kind::InternalSolid => Look::Solid,
        Kind::SubTop => Look::SubTop,
        Kind::InternalBridge => Look::InnerBridge,
        Kind::InternalVoid => Look::Void,
        Kind::Perimeter => Look::OuterWall,
    }
}

/// Areas of each kind.
pub(super) fn count_kinds(kinds: impl Iterator<Item = Kind>, out: &mut Facts) {
    let mut counts: BTreeMap<Kind, usize> = BTreeMap::new();
    kinds.for_each(|kind| *counts.entry(kind).or_default() += 1);
    counts.into_iter().for_each(|(kind, count)| out.count(name_of_kind(kind), count));
}

/// Of bridges, in radians. Others have none.
pub(super) fn say_directions(angles: impl Iterator<Item = f64>, out: &mut Facts) {
    let turned = angles.filter(|&angle| angle >= 0.).map(|angle| angle.to_degrees().round() as i64 % 180);
    let turned: Vec<_> = turned.collect::<BTreeSet<_>>().into_iter().map(|a| format!("{a}°")).collect();
    match turned.len() {
        0 => {}
        1..=4 => out.say("Bridge directions", turned.join(", ")),
        n => out.count("Bridge directions", n),
    }
}

impl Show for Surfaces {
    fn facts(&self, out: &mut Facts) {
        count_kinds(self.0.iter().map(|surface| surface.kind), out);
        say_directions(self.0.iter().map(|surface| surface.bridge_angle), out);
    }
    fn draw(&self, out: &mut Drawing) {
        for surface in &self.0 {
            out.areas(look_of_kind(surface.kind), [&surface.expolygon]);
        }
    }
}

pub(super) fn for_each_path<'a>(entity: &'a Entity, act: &mut impl FnMut(&'a Path)) {
    match entity {
        Entity::Path(path) => act(path),
        Entity::Multi(paths) => paths.iter().for_each(act),
        Entity::Loop(l) => l.paths.iter().for_each(act),
        Entity::Collection(c) => c.entities.iter().for_each(|entity| for_each_path(entity, act)),
    }
}

const fn look_of(path: &Path) -> Look {
    match path.role {
        _ if path.floating => Look::Overhang,
        Role::ExternalPerimeter => Look::OuterWall,
        Role::Perimeter => Look::InnerWall,
        Role::OverhangPerimeter | Role::FloatingVerticalShell => Look::Overhang,
        Role::InternalInfill => Look::Sparse,
        Role::SolidInfill | Role::None => Look::Solid,
        Role::TopSolidInfill | Role::Ironing => Look::Top,
        Role::BottomSurface => Look::Bottom,
        Role::BridgeInfill => Look::AirBridge,
        Role::GapFill => Look::Gap,
        Role::Skirt | Role::Brim => Look::Brim,
    }
}

const ROLES: [(&str, &[Role]); 12] = [
    ("Outer walls", &[Role::ExternalPerimeter]),
    ("Inner walls", &[Role::Perimeter]),
    ("Overhanging walls", &[Role::OverhangPerimeter]),
    ("Sparse lines", &[Role::InternalInfill]),
    ("Solid lines", &[Role::SolidInfill, Role::None]),
    ("Floating lines", &[Role::FloatingVerticalShell]),
    ("Top lines", &[Role::TopSolidInfill]),
    ("Bottom lines", &[Role::BottomSurface]),
    ("Ironing", &[Role::Ironing]),
    ("Bridge lines", &[Role::BridgeInfill]),
    ("Gap fill", &[Role::GapFill]),
    ("Brim and skirt", &[Role::Skirt, Role::Brim]),
];

/// Paths of each role.
pub(super) fn count_roles<'a>(paths: impl Iterator<Item = &'a Path>, out: &mut Facts) {
    let mut counts = [0; ROLES.len()];
    for path in paths.filter(|path| !path.no_extrusion) {
        let of = ROLES.iter().position(|(_, roles)| roles.contains(&path.role));
        counts[of.expect("every role has a name")] += 1;
    }
    ROLES.iter().zip(counts).for_each(|((label, _), count)| out.some(label, count));
}

impl Show for Collections {
    fn facts(&self, out: &mut Facts) {
        let mut paths = Vec::new();
        for entity in self.0.iter().flat_map(|collection| &collection.entities) {
            for_each_path(entity, &mut |path| paths.push(path));
        }
        count_roles(paths.iter().copied(), out);
        out.some("Arcs", paths.iter().flat_map(|path| &path.fitting).filter(|f| f.arc.is_some()).count());
    }
    fn draw(&self, out: &mut Drawing) {
        self.0.iter().for_each(|collection| out.entities(&collection.entities));
    }
}

impl Show for Islands {
    fn facts(&self, out: &mut Facts) {
        out.count("Islands", self.0.len());
        out.some("Holes", self.0.iter().map(|island| island.contours().count() - 1).sum());
    }
    fn draw(&self, out: &mut Drawing) {
        out.areas(Look::Area, &self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Slicer};
    use mesh::{Mesh, Plate};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_request_for_one_layer_skips_unrelated_layers_objects_and_assembly() {
        let (mut plate, never) = (Plate::default(), AtomicBool::new(false));
        for (name, width) in [("first", 20.), ("second", 10.)] {
            plate.add(name, Mesh::cuboid([0.; 3], [width, 20., 2.])).unwrap();
        }
        let s = Slicer::default();
        let plan = s.plan_with(&plate, Default::default(), Default::default(), &Default::default(), Default::default());
        let (b, id) = (&plan.branches[0], LayerId(7));
        let inside = b.studio_stages.iter().find(|stage| stage.name == "Inside walls").unwrap();
        let result = s.engine.evaluate(&inside.results.alone(id).unwrap(), &never).unwrap();
        assert_eq!(result.output(&b.cut).unwrap().layers.len(), 10);
        assert!(result.output(&plan.branches[1].cut).is_none());
        assert!(result.output(&plan.plate).is_none());
        assert!(result.layer_output(&b.walls, id).is_none());
        assert!(result.events.contains_key(&inside.node.address(Some(id))));
        for (run, event) in &result.events {
            let read = match (event.node.name, run.layer) {
                // Of the whole object, and the repair near the bed reads all closed sections.
                (_, None) | ("Slice closing", _) => continue,
                // Walls depend on what is below, and can leave out some where nothing is above.
                ("Islands", Some(layer)) => (6..=8).contains(&layer.0),
                (_, layer) => layer == Some(id),
            };
            assert!(read, "{} on {:?}", event.node.name, run.layer);
        }
        let r = s.slice(plan, &never).unwrap();
        for (run, event) in &result.events {
            let again = &r.run.events[run];
            assert_eq!(again.output, event.output, "{} on {:?}", event.node.name, run.layer);
            assert_eq!(again.action, Action::Reused, "{} on {:?}", event.node.name, run.layer);
        }
    }
}
