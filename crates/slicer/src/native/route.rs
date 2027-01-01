// SPDX-License-Identifier: AGPL-3.0-only
use super::seams::Starts;
use super::{
    At, Brims, Collections, Drawing, Facts, Look, Object, Place, Results, Run, Show, StageResult,
    StageView, Told, path_bytes,
};
use crate::kinematics::Feeds;
use crate::settings::on;
use crate::{
    Islands, LoopDirection, OptionKey, Placement, Planning, Sequence, Speed, SpeedSettings, Switch,
};
use clipper6::Point;
use clipper6::shortest_path::chain_points;
use mesh::ObjectId;
use pipeline::{Artifact, LayerId, LayerPort, LayerStack, Port, Result, Stage};
use std::hash::{Hash, Hasher};
use studio::extrusion::Role;
use studio::order::{self, Head, Loops, Part, Stroke};
use studio::speed::{Easing, Speeds, WallSpeeds};
use studio::walls;

/// The strokes of an object on one layer, in the order and direction of printing. They are
/// in the object's coordinates, and those of its brim in the coordinates of the plate.
#[derive(Clone, Default, Hash)]
pub(crate) struct Strokes {
    pub strokes: Vec<Stroke>,
}

impl Strokes {
    pub(super) fn bytes(&self) -> usize {
        let one = |s: &Stroke| size_of::<Stroke>() + s.paths.iter().map(path_bytes).sum::<usize>();
        self.strokes.iter().map(one).sum()
    }
}

/// How the nozzle gets to where a strand starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Start {
    /// It is there already.
    On,
    /// Without extruding, to another path of the stroke, or to one without length and back.
    Jump,
    /// The strand is the first of a stroke.
    Stroke,
}

/// What Studio extrudes on the way to one point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Strand {
    pub start: Start,
    pub role: Role,
    /// Of the line, not of its rounded end points.
    pub volume_mm3: f64,
    pub mm3_per_mm: f64,
    pub overhang_degree: f64,
    /// Zero unless a jump in the speed was eased.
    pub smooth_speed: f64,
}

impl Hash for Strand {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { start, role, volume_mm3, mm3_per_mm, overhang_degree, smooth_speed } = *self;
        (start, role).hash(h);
        [volume_mm3, mm3_per_mm, overhang_degree, smooth_speed].map(f64::to_bits).hash(h);
    }
}

impl Strand {
    /// Whether it is a wall with less than all of its width on the layer below.
    pub fn is_overhang(&self) -> bool {
        self.role == Role::OverhangPerimeter || self.role.is_perimeter() && self.overhang_degree > 0.
    }
}

/// Studio's names for the speeds of walls.
fn wall_speeds(s: &SpeedSettings) -> WallSpeeds {
    let [a, b, c, d] = s.overhang_bands_mm_s.map(Speed::mm_s);
    WallSpeeds {
        inner_wall: s.inner_wall_mm_s.or(s.wall_mm_s),
        outer_wall: s.wall_mm_s.mm_s(),
        overhangs: s.overhang_wall_mm_s.map(|open| [a, b, c, d, open.mm_s()]),
        bridge: s.bridge_mm_s.mm_s(),
        first_layer: s.first_layer_mm_s.map(Speed::mm_s),
        flow: s.max_flow_mm3_s(),
    }
}

/// How loops speed up. None does it in steps.
fn easing(s: &SpeedSettings) -> Option<Easing> {
    let rate = s.smooth_coefficient_milli as f32 / 1000.;
    (rate > 0.).then(|| Easing { speeds: wall_speeds(s), rate })
}

/// Studio's names for the speeds of a print. An object above the bed may have a gap below it.
pub(crate) fn speeds(s: &SpeedSettings, gap: bool) -> Speeds {
    let walls = wall_speeds(s);
    let solid = s.skin_mm_s.mm_s();
    Speeds {
        sparse: s.infill_mm_s.mm_s(),
        solid,
        vertical_shell: s.vertical_shell.resolve(s.skin_mm_s),
        top: s.top_mm_s.or(s.skin_mm_s),
        gap: s.gap_mm_s.mm_s(),
        first_layer_infill: s.first_fill_mm_s.map(Speed::mm_s).or(walls.first_layer).unwrap_or(solid),
        small_loop: s.small_loop.resolve(s.wall_mm_s),
        small_radius: f64::from(s.small_loop_um) / 1000.,
        base: if gap { walls.bridge } else { solid },
        walls,
    }
}

/// What an object has on a layer.
#[derive(Hash)]
struct Contents {
    placement: Placement,
    islands: Artifact<Islands>,
    walls: Artifact<Collections>,
    fills: Artifact<Collections>,
    starts: Artifact<Starts>,
    /// How its loops speed up gradually, if it has any on this layer that change their speed.
    easing: Option<Easing>,
    /// Whether some of the walls over air touch the bed, from a layer above the first.
    bridges_on_bed: bool,
}

impl Contents {
    /// `has_extrusions()`
    fn prints(&self) -> bool {
        let filled = |paths: &Collections| paths.0.iter().any(|c| !c.entities.is_empty());
        filled(&self.walls) || filled(&self.fills)
    }
}

/// What is printed before the nozzle goes up: a layer of the plate, or of one of its objects if
/// they are printed one after another. Then the first object has all its layers before the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Step {
    pub layer: LayerId,
    pub object: Option<ObjectId>,
    /// This is the first layer of the object with paths, and others are finished. The nozzle
    /// waits above its origin.
    pub follows: bool,
}

/// The objects of a step are in the order of the plate, if they have the layer.
#[derive(Hash)]
struct Unordered {
    step: Step,
    /// On the bed, of each object.
    brims: Option<Artifact<Brims>>,
    objects: Vec<Option<Contents>>,
}

type Places = (Artifact<LayerStack<Place>>, Artifact<LayerStack<Islands>>);
type Shapes = (Artifact<Places>, Artifact<LayerStack<Collections>>);
type Walls = (Artifact<LayerStack<Collections>>, Artifact<LayerStack<Starts>>);
type Paths = (Artifact<Shapes>, Artifact<Walls>);

/// What decides the speeds of an object's walls.
struct OfObject {
    /// If they change gradually where the support from below does.
    easing: Option<Easing>,
    /// Those over air can be higher than their layer.
    thick: bool,
}

impl Unordered {
    fn all(
        objects: &[Artifact<Paths>],
        of_objects: &[OfObject],
        placements: &[Placement],
        brims: &Artifact<Brims>,
        one_by_one: bool,
    ) -> Vec<Artifact<Self>> {
        let contents = |slot: usize, layer: LayerId| {
            let ((shapes, fills), (walls, starts)) = (&*objects[slot].0, &*objects[slot].1);
            let ((places, islands), of) = (&**shapes, &of_objects[slot]);
            let (print_z, walls) = (places.at(layer)?.print_z, walls.at(layer)?.clone());
            let parted = || walls.0.iter().any(|c| walls::has_parts(&c.entities));
            let easing = of.easing.clone().filter(|_| parted());
            let mut overhangs = walls.0.iter().map(|c| walls::overhangs_touch_bed(&c.entities, print_z));
            Some(Contents {
                placement: placements[slot],
                islands: islands.at(layer)?.clone(),
                bridges_on_bed: of.thick && layer.0 > 0 && overhangs.any(|touch| touch),
                walls,
                fills: fills.at(layer)?.clone(),
                starts: starts.at(layer)?.clone(),
                easing,
            })
        };
        let step = |step: Step, objects| {
            let brims = (step.layer.0 == 0).then(|| brims.clone());
            Artifact::new(Self { step, brims, objects })
        };
        let slots = 0..objects.len();
        let layers = |slot: usize| (0..objects[slot].0.1.schedule().ids().end).map(LayerId);
        if !one_by_one {
            let all = slots.clone().map(layers).max_by_key(ExactSizeIterator::len);
            let of_plate = |layer| {
                let objects = slots.clone().map(|slot| contents(slot, layer)).collect();
                step(Step { layer, object: None, follows: false }, objects)
            };
            return all.into_iter().flatten().map(of_plate).collect();
        }
        let mut steps = Vec::new();
        let mut others = false;
        for slot in slots.clone() {
            let mut prints = false;
            for layer in layers(slot) {
                let own = contents(slot, layer);
                let starts = !prints && own.as_ref().is_some_and(Contents::prints);
                prints |= starts;
                let mut objects: Vec<_> = slots.clone().map(|_| None).collect();
                objects[slot] = own;
                let object = Some(placements[slot].id);
                steps.push(step(Step { layer, object, follows: starts && others }, objects));
            }
            others |= prints;
        }
        steps
    }
}

/// `is_sequential_print()`: a single object is printed by layer.
pub(crate) fn one_by_one(sequence: Sequence, objects: usize) -> bool {
    sequence == Sequence::ByObject && objects > 1
}

/// Where a layer leaves the nozzle.
#[derive(Clone, Hash)]
struct Left {
    /// In the coordinates of the object there.
    head: Head,
    origin: Point,
    /// Whether anything has been printed.
    started: bool,
    /// `m_second_layer_things_done`: whether a layer above the bed has begun.
    above_bed: bool,
}

/// The paths of a step.
#[derive(Hash)]
pub(crate) struct Ordered {
    pub step: Step,
    /// Of each object that has the layer.
    pub strokes: Vec<Option<Artifact<Strokes>>>,
    /// `has_extrusions()`: places on the plate of the objects that print here, in the order of
    /// printing. Studio also goes to those whose paths the seam gap uses up.
    pub order: Vec<usize>,
    left: Left,
}

impl Ordered {
    /// In the order of printing.
    pub fn printed(&self) -> impl Iterator<Item = (usize, &Artifact<Strokes>)> {
        self.order.iter().filter_map(|&slot| Some((slot, self.strokes[slot].as_ref()?)))
    }
}

/// The strokes of a layer where they are on the plate.
struct Placed<'a> {
    layer: &'a Ordered,
    placements: &'a [Placement],
    /// Of brims, which have the coordinates of the machine.
    from_machine: Point,
}

impl<'a> Placed<'a> {
    /// In the order of printing.
    fn strokes(&self) -> impl Iterator<Item = (Point, &'a Stroke)> {
        let Self { layer, placements, from_machine } = *self;
        layer.printed().flat_map(move |(slot, strokes)| {
            let shift = placements[slot].shift().unwrap_or_default();
            let place = move |s: &'a Stroke| (if s.part == Part::Brim { from_machine } else { shift }, s);
            strokes.strokes.iter().map(place)
        })
    }

    /// Draws all paths by their part of something.
    pub fn draw(&self, out: &mut Drawing, mut look: impl FnMut(usize) -> Look) {
        let mut number = 0;
        out.shift(Point::default());
        for (shift, stroke) in self.strokes() {
            out.shift(shift);
            for path in &stroke.paths {
                out.path(look(number), path);
                number += 1;
            }
        }
    }
}

/// `value` of `most` as a colour.
fn share(value: f64, most: f64) -> Look {
    Look::Share(if most > 0. { (255. * value / most).round() as u8 } else { 0 })
}

/// The place of a layer among those of all objects. Each object has its layers in their order,
/// and all before the next object.
pub(super) fn find<T>(
    layers: &[T],
    at: At,
    of: impl Fn(&T) -> (Option<ObjectId>, LayerId),
) -> Option<usize> {
    let start = layers.iter().position(|layer| of(layer).0 == at.object)?;
    let below = |layer: &T| of(layer).0 == at.object && of(layer).1 < at.layer;
    let place = start + layers[start..].partition_point(below);
    layers.get(place).filter(|layer| of(layer) == (at.object, at.layer)).map(|_| place)
}

/// The layers of the plate with what the nozzle does there.
#[derive(Clone)]
pub(crate) struct OnPlate {
    pub layers: Port<Vec<Artifact<Ordered>>>,
    pub placements: Port<Vec<Placement>>,
    from_machine: Point,
}

impl OnPlate {
    fn at<'a>(&self, run: &'a Run, at: At) -> Option<(&'a Artifact<Ordered>, Placed<'a>)> {
        let own = run.output(&self.layers)?.get(self.number(run, at)?.0)?;
        let placements = run.output(&self.placements)?;
        Some((own, Placed { layer: own, placements, from_machine: self.from_machine }))
    }
}

impl Results for OnPlate {
    fn number(&self, run: &Run, at: At) -> Option<LayerId> {
        find(run.output(&self.layers)?, at, |layer| (layer.step.object, layer.step.layer)).map(LayerId)
    }
    fn at<'a>(&self, run: &'a Run, at: At) -> Option<StageResult<'a>> {
        self.at(run, at).map(|(own, placed)| StageResult::new(own.fingerprint(), placed))
    }
}

/// From the first path to the last.
impl Show for Placed<'_> {
    fn facts(&self, out: &mut Facts) {
        out.some("Objects", self.layer.order.len());
        out.some("Strokes", self.strokes().count());
        out.some("Loops", self.strokes().filter(|(_, stroke)| stroke.is_loop()).count());
        out.some("Paths", self.strokes().map(|(_, stroke)| stroke.paths.len()).sum());
    }
    fn draw(&self, out: &mut Drawing) {
        let count: usize = self.strokes().map(|(_, stroke)| stroke.paths.len()).sum();
        self.draw(out, |number| share(number as f64, count.saturating_sub(1) as f64));
    }
}

/// The speeds of the paths of a layer, in the order of printing.
struct Moving<'a> {
    placed: Placed<'a>,
    speeds: &'a [f64],
}

impl OnPlate {
    /// The result of a stage that finds the speeds.
    pub fn with_speeds<'a>(
        &self,
        run: &'a Run,
        at: At,
        speeds: &'a Artifact<Feeds>,
    ) -> Option<StageResult<'a>> {
        let (_, placed) = self.at(run, at)?;
        Some(StageResult::new(speeds.fingerprint(), Moving { placed, speeds: &speeds.0 }))
    }
}

impl Show for Moving<'_> {
    fn facts(&self, out: &mut Facts) {
        out.count("Paths", self.speeds.len());
        let [slowest, fastest] = [f64::min, f64::max].map(|of| self.speeds.iter().copied().reduce(of));
        for (label, speed) in [("Slowest", slowest), ("Fastest", fastest)] {
            speed.into_iter().for_each(|speed| out.say(label, format!("{speed:.1} mm/s")));
        }
    }
    fn draw(&self, out: &mut Drawing) {
        let fastest = self.speeds.iter().copied().fold(0., f64::max);
        self.placed.draw(out, |number| share(self.speeds.get(number).copied().unwrap_or(0.), fastest));
    }
}

/// `wipe_tower_x` and `wipe_tower_y`. Studio looks for the objects from there, also without a
/// tower, and takes the millimetres for its own units.
const WIPE_TOWER: Point = Point { x: 15, y: 220 };

/// `GCode::process_layer()`, for all objects.
#[derive(Hash)]
struct Print {
    seam_gap_um: u32,
    /// Studio has the gap as a part of it, which decides how the gap is rounded.
    nozzle_um: u32,
    clockwise: bool,
    /// Distance of the wipe where the nozzle leaves the paths of the layer below.
    wipe_um: Option<u32>,
    /// It retracts, and so wipes, for each new layer. Else only for the scan of the first layer.
    each_layer: bool,
    /// Where the bed starts for the machine, from whose zero the nozzle comes. In micrometres.
    bed_um: crate::Point,
    /// Loops are cut where they speed up gradually, if their object wants that. A wipe goes back
    /// over the cuts, and what comes next starts from its end. The layers that do it get the speeds
    /// with their paths.
    eased: Told,
    /// The steps that it gets are layers of one object each.
    one_by_one: bool,
}

impl Stage for Print {
    type Input = (Artifact<Unordered>, Artifact<Left>);
    type Output = Ordered;
    const NAME: &'static str = "Print order";
    const VERSION: u32 = 8;
    fn settings(&self) -> String {
        let turned = if self.clockwise { "clockwise" } else { "counterclockwise" };
        let wipe = match self.wipe_um {
            Some(um) if self.each_layer => format!("{um} µm for each layer"),
            Some(um) => format!("{um} µm for the first scan"),
            None => "none between layers".into(),
        };
        let sequence = if self.one_by_one { "One object after another" } else { "Layers of the plate" };
        format!(
            "{sequence} · walls, then fills of each island · nearest first · {} µm seam gap · loops {turned} · wipe {wipe} · smooth speeds {}",
            self.seam_gap_um, self.eased.0
        )
    }
    fn run(&self, (layer, left): &Self::Input) -> Result<Ordered> {
        let units = |um: u32| studio::scale(f64::from(um) / 1000.);
        let gap = units(self.nozzle_um) * (f64::from(self.seam_gap_um) / f64::from(self.nozzle_um));
        let on_bed = layer.brims.is_some();
        let loops =
            Loops { clockwise: self.clockwise, gap, smooth: None, on_bed, bridges_on_bed: false };
        let mut left = Left::clone(left);
        if layer.step.follows {
            // The nozzle has wiped already, and gone to the origin of the object.
            let slot = layer.objects.iter().flatten().next().ok_or("An object without a layer")?;
            let origin = slot.placement.shift_on(self.bed_um)?;
            left = Left { head: Head::new(Point::default()), origin, above_bed: false, ..left };
        }
        let Left { mut head, mut origin, mut started, mut above_bed } = left;
        let mut printed = Vec::with_capacity(layer.objects.len());
        for (slot, object) in layer.objects.iter().enumerate() {
            if let Some(object) = object.as_ref().filter(|object| object.prints()) {
                printed.push((slot, object, object.placement.shift_on(self.bed_um)?));
            }
        }
        // Studio leaves out a layer that has no paths.
        if !printed.is_empty() {
            let second = !on_bed && !std::mem::replace(&mut above_bed, true);
            if let Some(um) = self.wipe_um.filter(|_| started && (self.each_layer || second)) {
                head.wipe(units(um));
            }
            started = true;
        }
        let none = |object: &Option<Contents>| object.as_ref().map(|_| Artifact::default());
        let mut strokes: Vec<_> = layer.objects.iter().map(none).collect();
        let mut order = Vec::with_capacity(printed.len());
        // `chain_print_object_instances()`, which starts at the tower. Studio ends there.
        let shifts: Vec<_> = printed.iter().map(|&(.., shift)| shift).collect();
        for i in chain_points(&shifts, Some(WIPE_TOWER)).into_iter().rev() {
            let (slot, object, shift) = printed[i];
            order.push(slot);
            let mut own = Vec::new();
            if let Some(brim) = layer.brims.as_ref().and_then(|brims| brims.loops.get(slot)) {
                if !brim.is_empty() {
                    head = head.moved_to(Point::default() - origin);
                    origin = Point::default();
                }
                own = order::brim(&mut head, brim.clone(), loops);
            }
            head = head.moved_to(shift - origin);
            origin = shift;
            let input = order::Layer {
                islands: &object.islands.0,
                walls: &object.walls.0,
                fills: &object.fills.0,
            };
            let walls = Loops {
                smooth: object.easing.as_ref(),
                bridges_on_bed: object.bridges_on_bed,
                ..loops
            };
            for island in order::islands(&input) {
                own.extend(order::island(&mut head, island, walls, |l, at| object.starts.place(l, at)));
            }
            strokes[slot] = Some(Artifact::new(Strokes { strokes: own }));
        }
        let left = Left { head, origin, started, above_bed };
        Ok(Ordered { step: layer.step, strokes, order, left })
    }
    fn bytes(out: &Ordered) -> usize {
        out.order.capacity() * size_of::<usize>()
            + out.strokes.iter().flatten().map(|layer| layer.bytes()).sum::<usize>()
    }
}

/// The strokes of the plate.
pub(crate) struct RouteBranch {
    pub stage: StageView,
    pub on_plate: OnPlate,
    /// Those of each step, also of steps that print nothing.
    pub layers: Port<Vec<Artifact<Ordered>>>,
    /// Of each object.
    pub objects: Vec<LayerPort<Strokes>>,
}

impl RouteBranch {
    pub(crate) fn build(
        objects: &[Object],
        placements: &Port<Vec<Placement>>,
        brims: &Port<Brims>,
        planning: &Planning,
        reads: &mut crate::reads::Reads,
    ) -> Self {
        use OptionKey::*;
        let contents = |o: &Object| {
            let shapes = o.places.all().zip(&o.islands.all()).zip(&o.fills.paths.all());
            shapes.zip(&o.walls.loops.all().zip(&o.seams.starts.all()))
        };
        let each_layer = planning.machine.retraction.on_layer_change;
        let wipes = planning.wipe.enabled && (each_layer || planning.scans_first_layer());
        let easing = easing(&planning.machine.speed);
        let smooth = easing.is_some();
        let of_object = |object: &Object| {
            let easing = easing.clone().filter(|_| object.walls.eased);
            OfObject { thick: easing.is_some() && object.walls.thick_overhangs, easing }
        };
        let of_objects: Vec<_> = objects.iter().map(of_object).collect();
        let eased = of_objects.iter().any(|object| object.easing.is_some());
        let reaches = of_objects.iter().any(|object| object.thick);
        let start = Left {
            head: Head::new(Point::default()),
            origin: Point::default(),
            started: false,
            above_bed: false,
        };
        let one_by_one = one_by_one(planning.sequence, objects.len());
        let layers = Port::gather(objects.iter().map(contents).collect())
            .zip(&placements.zip(brims))
            .derive("Paths of each layer", move |(objects, on_plate)| {
                Unordered::all(objects, &of_objects, &on_plate.0, &on_plate.1, one_by_one)
            })
            .scan_items(
                start,
                Print {
                    seam_gap_um: planning.seam_gap_um,
                    nozzle_um: planning.bridges.nozzle_um,
                    clockwise: planning.loop_direction == LoopDirection::Clockwise,
                    wipe_um: wipes.then_some(planning.wipe.distance_um),
                    each_layer: wipes && each_layer,
                    bed_um: planning.job.firmware.origin_um,
                    eased: Told(on(eased).into()),
                    one_by_one,
                },
                |layer| layer.left.clone(),
            );
        let mut keys = vec![SeamGap];
        if wipes {
            keys.push(WipeDistance);
        }
        if objects.iter().any(|object| object.seams.nearest) {
            keys.push(WallSeam);
        }
        if smooth {
            keys.extend([Walls, OverhangWalls]);
        }
        if eased {
            keys.extend([
                WallSpeed, InnerWallSpeed, FirstLayerSpeed, BridgeSpeed, OverhangWallSpeed,
                OverhangQuarter, OverhangHalf, OverhangThreeQuarters, OverhangFull, MaxFlow,
            ]);
        }
        if reaches {
            keys.extend([LayerHeight, FirstLayerHeight]);
        }
        reads.bind(&layers.node, keys);
        let mut switches = vec![Switch::LoopDirection, Switch::SmoothSpeeds, Switch::Wipe];
        // Alone, an object has the same steps either way.
        if objects.len() > 1 {
            switches.push(Switch::PrintSequence);
        }
        if planning.wipe.enabled {
            switches.push(Switch::LayerRetraction);
            // Between all layers the nozzle wipes anyway.
            if !each_layer && planning.profile.controller.is_some() {
                switches.push(Switch::FirstLayerScan);
            }
        }
        reads.switches(&layers.node, &switches);
        let of_object = |(slot, object): (usize, &Object)| {
            let strokes = layers.zip(&object.islands.all()).derive(
                "Printed strokes",
                move |(layers, islands): &(Artifact<Vec<Artifact<Ordered>>>, Artifact<LayerStack<Islands>>)| {
                    let own = layers.iter().filter_map(|layer| layer.strokes[slot].clone());
                    LayerStack::new(islands.schedule().clone(), own.collect())
                        .expect("one stroke list for each layer")
                },
            );
            strokes.layers()
        };
        let objects = objects.iter().enumerate().map(of_object).collect();
        let on_plate = OnPlate {
            layers: layers.clone(),
            placements: placements.clone(),
            from_machine: super::from_machine(planning.job.firmware.origin_um),
        };
        Self { stage: StageView::new(&layers.node, on_plate.clone()), on_plate, layers, objects }
    }
}
