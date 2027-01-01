// SPDX-License-Identifier: AGPL-3.0-only
//! Studio's moves between the deposits of a plan, with the filament and accelerations of all.
use super::route::{Ordered, Strokes, find};
use super::{
    At, Collections, Drawing, Facts, Look, Object, Place, Results, Run, Show, StageResult, StageView,
    Surfaces,
};
use crate::commands::{Curve, Notation};
use crate::procedures::Layers as PlateLayers;
use crate::settings::on;
use crate::{
    AccelerationPlan, AccelerationSettings, DepositPlan, FilamentMove, Fingerprint, Gap, HopSettings,
    HopStrategy, Islands, LiftKind, OptionKey, Placement, Planning, Position, RetractionDecision,
    RetractionPlan, RetractionSettings, Speed, Switch, Transfer, TransferPlan, WipeMove, WipeSettings,
    machine::xy_um, reads::Reads, transfer::SPIRAL_LEGS,
};
use mesh::ObjectId;
use pipeline::{
    Artifact, Boundary, LayerId, LayerPort, LayerStack, Port, Result, Stage, Window,
};
use std::f64::consts::TAU;
use studio::extrusion::{Collection, Path};
use studio::labels::{self, Label, LayerObjects, Objects};
use studio::order::Part;
use studio::motion::{
    self, Accelerations, Axes, Command, Inside, Instance, Lift, Mark, Material, Overhangs, Printer,
    State,
};
use studio::surfaces::Surface;

/// `detect_overhangs_for_lift()`
#[derive(Hash)]
struct FindOverhangs {
    width_um: u32,
}

impl Stage for FindOverhangs {
    type Input = Window<Islands>;
    type Output = Overhangs;
    const NAME: &'static str = "Overhangs under travels";
    fn settings(&self) -> String {
        format!("Beyond 30% of a {} µm line over the layer below", self.width_um)
    }
    fn run(&self, near: &Self::Input) -> Result<Overhangs> {
        let islands = near.at(0).ok_or("Missing islands")?;
        let below = near.at(-1).map(|below| &below.0);
        Ok(Overhangs::new(&islands.0, below, super::mm(self.width_um)))
    }
    fn bytes(out: &Overhangs) -> usize {
        super::expolygons_bytes(&out.areas)
    }
}

/// The overhangs of each layer of an object, if they decide on how travels lift.
pub(super) fn overhangs(
    islands: &LayerPort<Islands>,
    planning: &Planning,
    reads: &mut Reads,
) -> Option<LayerPort<Overhangs>> {
    let hop = planning.hop.effective();
    let lifts = hop.height_um > 0 && planning.machine.retraction.distance_um > 0;
    if !lifts || hop.strategy != HopStrategy::Auto {
        return None;
    }
    let near = islands.window(-1..=0, Boundary::Empty).expect("fixed window");
    let overhangs = near.map(FindOverhangs { width_um: planning.widths.base_um });
    // The lift and the retraction decide whether the stage is there.
    reads.bind(&overhangs.node, [OptionKey::LineWidth, OptionKey::HopHeight, OptionKey::RetractDistance]);
    reads.switches(&overhangs.node, &[Switch::LiftStrategy]);
    Some(overhangs)
}

impl Show for Overhangs {
    fn facts(&self, out: &mut Facts) {
        out.some("Overhangs", self.areas.len());
    }
    fn draw(&self, out: &mut Drawing) {
        out.areas(Look::Overhang, &self.areas);
    }
}

/// What an object has where the nozzle may go to a fill without a retraction.
#[derive(Clone, Hash)]
pub(crate) struct Grounds {
    places: Artifact<LayerStack<Place>>,
    slices: Artifact<LayerStack<Surfaces>>,
    walls: Artifact<LayerStack<Collections>>,
    /// Without sparse infill all travels between fills retract.
    pub sparse: bool,
}

impl Grounds {
    /// The layer that is printed at a height.
    pub fn layer_at(&self, z_um: i64) -> Option<LayerId> {
        let near = |place: &Artifact<Place>| (micrometres(place.print_z) - z_um).abs() <= 1;
        let start = self.places.schedule().ids().start;
        self.places.iter().position(near).map(|i| LayerId(start + i))
    }

    /// Its typed areas before the fills, and its walls.
    pub fn at(&self, layer: LayerId) -> Option<(&[Surface], &[Collection])> {
        Some((&self.slices.at(layer)?.0, &self.walls.at(layer)?.0))
    }
}

/// What the moves of an object depend on besides its strokes.
#[derive(Hash)]
struct Layers {
    grounds: Grounds,
    /// None if nothing asks for them.
    overhangs: Option<Artifact<LayerStack<Overhangs>>>,
}

/// What moves over an object on one layer depend on.
#[derive(Hash)]
struct Contents {
    id: u32,
    /// The object itself, on a plate with labels.
    label: Option<Objects>,
    placement: Placement,
    strokes: Artifact<Strokes>,
    /// Its areas and walls, if travels to a fill may stay inside without a retraction.
    grounds: Option<(Artifact<Surfaces>, Artifact<Collections>)>,
}

impl Contents {
    fn inside(&self) -> Inside<'_> {
        let grounds = self.grounds.as_ref().map(|(slices, walls)| (&slices.0[..], &walls.0[..]));
        let (slices, walls) = grounds.unwrap_or_default();
        Inside::new(slices, walls)
    }
}

/// What may curl up near a layer, on each object where there is any.
type Curls = Vec<(Placement, Vec<Artifact<Overhangs>>)>;

/// What Studio does after a layer.
#[derive(Hash)]
enum Then {
    /// It goes on with the next.
    Layer,
    /// An object is finished that is printed by itself. Only those that are left can still be
    /// skipped, and the nozzle goes to the next of them.
    Object { left: Option<Objects>, next: Option<Placement> },
    /// The plate is finished.
    End,
}

/// A layer that Studio starts, before the moves between its strokes.
#[derive(Hash)]
struct Unlinked {
    /// Its place on the plate decides on accelerations and on what the printer does besides.
    on_bed: bool,
    then: Then,
    /// In millimetres, as bits.
    print_z: u64,
    labels: Option<LayerObjects>,
    /// In the order of printing.
    objects: Vec<Contents>,
    curls: Curls,
}

impl Unlinked {
    fn all(
        layers: &[Artifact<Ordered>],
        objects: &[Artifact<Layers>],
        placements: &[Placement],
        plate: &PlateLayers,
        reduces_retractions: bool,
    ) -> Vec<Artifact<Self>> {
        // `process_layer()` leaves out layers that have no paths.
        let steps: Vec<_> = started(layers).map(|(_, layer)| &**layer).collect();
        let count = objects.len() as u32;
        let all = Objects::all(count);
        // Studio says it on the next layer if an object is finished.
        let left = |layer: LayerId| {
            let lasts = |&slot: &u32| objects[slot as usize].grounds.places.schedule().ids().end > layer.0;
            all.map(|all| all.only((0..count).filter(lasts)))
        };
        let layer = |(ordinal, ordered): (usize, &&Ordered)| {
            let step = ordered.step;
            let has = "an object that prints has the layer";
            let of_object = |(slot, strokes): (usize, &Artifact<Strokes>)| {
                let Grounds { slices, walls, sparse, .. } = &objects[slot].grounds;
                let grounds = || {
                    (slices.at(step.layer).expect(has).clone(), walls.at(step.layer).expect(has).clone())
                };
                Contents {
                    id: labels::label(count, slot as u32),
                    label: all.map(|all| all.only([slot as u32])),
                    placement: placements[slot],
                    strokes: strokes.clone(),
                    grounds: (reduces_retractions && *sparse).then(grounds),
                }
            };
            let print_z = plate.print_z(step.object, step.layer).expect("a layer with paths has a height");
            let before = ordinal.checked_sub(1).map_or(all, |before| left(steps[before].step.layer));
            let remaining = left(step.layer).filter(|now| Some(*now) != before);
            let labels = all.map(|all| LayerObjects {
                number: ordinal as u32 + 1,
                printed: all.only(ordered.order.iter().map(|&slot| slot as u32)),
                // An object that is printed by itself says it when it is finished.
                remaining: remaining.filter(|_| step.object.is_none()),
            });
            let near = |object: &Artifact<Layers>| -> Vec<_> {
                let overhangs = object.overhangs.iter().flat_map(|layers| layers.iter());
                let layers = object.grounds.places.iter().zip(overhangs);
                let near = |(place, curls): &(&Artifact<Place>, &Artifact<Overhangs>)| {
                    motion::is_near(place.print_z, print_z) && !curls.areas.is_empty()
                };
                layers.filter(near).map(|(_, curls)| curls.clone()).collect()
            };
            let curls = placements.iter().copied().zip(objects.iter().map(near));
            let then = match steps.get(ordinal + 1) {
                Some(next) if next.step.object == step.object => Then::Layer,
                None if step.object.is_none() => Then::End,
                next => {
                    let printed = |slot: &u32| {
                        steps[..=ordinal].iter().any(|step| step.order.contains(&(*slot as usize)))
                    };
                    Then::Object {
                        left: all.map(|all| all.only((0..count).filter(|slot| !printed(slot)))),
                        next: next.and_then(|next| next.order.first()).map(|&slot| placements[slot]),
                    }
                }
            };
            Artifact::new(Self {
                on_bed: step.layer.0 == 0,
                then,
                print_z: print_z.to_bits(),
                labels,
                objects: ordered.printed().map(of_object).collect(),
                curls: curls.filter(|(_, curls)| !curls.is_empty()).collect(),
            })
        };
        steps.iter().enumerate().map(layer).collect()
    }
}

/// The layers that have paths, with their places among all.
fn started(layers: &[Artifact<Ordered>]) -> impl Iterator<Item = (usize, &Artifact<Ordered>)> {
    layers.iter().enumerate().filter(|(_, layer)| !layer.order.is_empty())
}

/// A layer with all its moves.
#[derive(Hash)]
struct Linked {
    commands: Artifact<Vec<Command>>,
    /// If it is the last of the plate, or of an object that is printed by itself.
    after: Artifact<Vec<Command>>,
    left: State,
}

/// A layer that Studio starts.
#[derive(Hash)]
pub(crate) struct ScriptLayer {
    /// Its place among all layers.
    pub ordered: usize,
    pub layer: LayerId,
    /// The object that is printed by itself.
    pub object: Option<ObjectId>,
    /// Its place in the first object of the plate that has it, which is what the fans go by.
    pub number: u32,
    /// Where the nozzle waits in millimetres, as bits, if this is the first layer of an object
    /// after another. Studio's cooling starts over there.
    pub restart: Option<[u64; 3]>,
    pub commands: Artifact<Vec<Command>>,
    /// After the layer, where Studio's cooling does not look: at the end of the plate, or on the
    /// way to the next object.
    pub after: Artifact<Vec<Command>>,
}

impl ScriptLayer {
    fn print_z(&self) -> f64 {
        let top = |command: &Command| match command {
            Command::Layer { z, .. } => Some(*z),
            _ => None,
        };
        self.commands.iter().find_map(top).unwrap_or(f64::INFINITY)
    }

    /// Which of these paths are as thick as everything up to the top of the layer.
    pub fn on_bed<'a>(&self, paths: impl Iterator<Item = &'a Path>) -> Vec<bool> {
        let print_z = self.print_z();
        paths.map(|path| path.touches_bed(print_z)).collect()
    }
}

/// Everything the printer does. Speeds are left open, and the filament of extrusions is in mm³.
#[derive(Hash)]
pub(crate) struct Script {
    /// Before the filament's procedure, on a plate with labels.
    pub start: Option<Label>,
    pub layers: Vec<ScriptLayer>,
}

impl Script {
    fn new(layers: &[Artifact<Ordered>], linked: &[Artifact<Linked>]) -> Self {
        let count = layers.first().map_or(0, |layer| layer.strokes.len());
        let lowest = |slot: usize| {
            let first = layers.iter().find(|layer| layer.strokes[slot].is_some());
            first.map_or(0, |layer| layer.step.layer.0)
        };
        let lowest: Vec<_> = (0..count).map(lowest).collect();
        let layer = |(i, (ordered, layer)): (usize, (usize, &Artifact<Ordered>))| {
            let step = layer.step;
            let slot = layer.strokes.iter().position(Option::is_some);
            let before = i.checked_sub(1).filter(|_| step.follows).map(|before| &linked[before]);
            ScriptLayer {
                ordered,
                layer: step.layer,
                object: step.object,
                number: (step.layer.0 - slot.map_or(0, |slot| lowest[slot])) as u32,
                restart: before.map(|before| before.left.position().map(f64::to_bits)),
                commands: linked[i].commands.clone(),
                after: linked[i].after.clone(),
            }
        };
        Self {
            start: Objects::all(count as u32).map(Label::Remaining),
            layers: started(layers).enumerate().map(layer).collect(),
        }
    }

    /// The top of the highest layer.
    pub(crate) fn top_um(&self) -> i64 {
        let tops = self.layers.iter().map(|layer| micrometres(layer.print_z()));
        tops.max().unwrap_or(0)
    }

    /// The place of a layer among those that Studio starts.
    pub fn number(&self, at: At) -> Option<usize> {
        find(&self.layers, at, |layer| (layer.object, layer.layer))
    }

    /// In mm/s, where only the filament moves.
    pub(crate) fn fastest_filament(&self) -> f64 {
        let commands = self.layers.iter().flat_map(|layer| layer.commands.iter().chain(&**layer.after));
        let speed = |command: &Command| match *command {
            Command::Filament { speed, .. } => speed / 60.,
            _ => 0.,
        };
        commands.map(speed).fold(0., f64::max)
    }
}

/// Finds the moves of a layer.
struct Ways {
    script: Port<Script>,
    /// From the coordinates of the machine to those of the plate, in micrometres.
    nozzle: [i64; 2],
}

/// The moves of a layer, from where the one before it ends. Those after it go to the next object.
struct Way<'a> {
    before: Option<&'a ScriptLayer>,
    commands: &'a [Command],
    after: &'a [Command],
    /// The top of the layer, in micrometres.
    top: i64,
    nozzle: [f64; 2],
}

enum Leg {
    Travel([[f64; 2]; 2]),
    Wipe([[f64; 2]; 2]),
    /// Where the filament goes back.
    Retraction([f64; 2]),
    Lift(LiftKind),
}

impl Results for Ways {
    fn number(&self, run: &Run, at: At) -> Option<LayerId> {
        run.output(&self.script)?.number(at).map(LayerId)
    }
    fn at<'a>(&self, run: &'a Run, at: At) -> Option<StageResult<'a>> {
        let layers = &run.output(&self.script)?.layers;
        let number = self.number(run, at)?.0;
        let ScriptLayer { commands, after, .. } = &layers[number];
        // The way away from the last path of the print is not in the plan.
        let after = (number + 1 < layers.len()).then_some(after);
        let before = number.checked_sub(1).map(|before| &layers[before]);
        let top = micrometres(layers[number].print_z());
        let nozzle = self.nozzle.map(|um| um as f64 / 1000.);
        let digest = Fingerprint::of(&[Some(commands), after].map(|own| own.map(Artifact::fingerprint)));
        let after = after.map_or(&[][..], |after| after);
        Some(StageResult::new(digest, Way { before, commands, after, top, nozzle }))
    }
}

impl Way<'_> {
    /// Without the way to the first path of the print, which starts wherever the printer's own
    /// lines end. The plan leaves it out as well.
    fn known(&self) -> impl Iterator<Item = &Command> {
        let is_path = |c: &Command| matches!(c, Command::Line { .. } | Command::Arc { .. });
        let start = if self.before.is_some() { Some(0) } else { self.commands.iter().position(is_path) };
        start.map_or(&[][..], |start| &self.commands[start..]).iter().chain(self.after)
    }

    fn legs(&self, mut act: impl FnMut(Leg)) {
        let to = |command: &Command| match *command {
            Command::Travel { to: [x, y, _], .. } => Some([x, y]),
            Command::Line { to, .. } | Command::Arc { to, .. } => Some(to),
            _ => None,
        };
        let height = |command: &Command| match *command {
            Command::Travel { to: [.., z], .. } | Command::Spiral { z, .. } => Some(z),
            _ => None,
        };
        let place = |[x, y]: [f64; 2]| [x + self.nozzle[0], y + self.nozzle[1]];
        let before = self.before.into_iter().flat_map(|own| own.commands.iter().chain(&**own.after));
        let mut at = before.rev().find_map(to).map(place);
        let (mut wipes, mut back, mut above) = (false, false, false);
        for command in self.known() {
            let next = to(command).map(place);
            let ends = at.zip(next).map(|(from, to)| [from, to]).filter(|[from, to]| from != to);
            // To go up to the layer itself is no lift.
            let was = above;
            above = height(command).map_or(was, |z| micrometres(z) > self.top);
            let up = above && !was;
            let filament = match *command {
                Command::Filament { amount, .. } => amount,
                Command::Line { filament: Some(Material::Filament(mm)), .. }
                | Command::Arc { filament: Some(Material::Filament(mm)), .. } => mm,
                _ => 0.,
            };
            if let Some(at) = at.filter(|_| filament < 0. && !back) {
                act(Leg::Retraction(at));
            }
            back = filament < 0. || back && filament == 0.;
            match command {
                Command::WipeStart | Command::WipeEnd => wipes = *command == Command::WipeStart,
                Command::Travel { .. } => {
                    if up {
                        act(Leg::Lift(if ends.is_some() { LiftKind::Slope } else { LiftKind::Normal }));
                    }
                    ends.into_iter().for_each(|ends| act(Leg::Travel(ends)));
                }
                Command::Spiral { .. } if up => act(Leg::Lift(LiftKind::Spiral)),
                Command::Line { .. } | Command::Arc { .. } if wipes => {
                    ends.into_iter().for_each(|ends| act(Leg::Wipe(ends)));
                }
                _ => {}
            }
            at = next.or(at);
        }
    }
}

impl Show for Way<'_> {
    fn facts(&self, out: &mut Facts) {
        let (mut travels, mut retractions, mut lifts) = (0, 0, [0; 3]);
        self.legs(|leg| match leg {
            Leg::Travel(_) => travels += 1,
            Leg::Retraction(_) => retractions += 1,
            Leg::Lift(LiftKind::Spiral) => lifts[0] += 1,
            Leg::Lift(LiftKind::Slope) => lifts[1] += 1,
            Leg::Lift(_) => lifts[2] += 1,
            Leg::Wipe(_) => {}
        });
        out.count("Travels", travels);
        out.count("Retractions", retractions);
        out.some("Wipes", self.commands.iter().filter(|c| **c == Command::WipeStart).count());
        for (label, count) in ["Spiral lifts", "Sloped lifts", "Straight lifts"].into_iter().zip(lifts) {
            out.some(label, count);
        }
    }
    fn draw(&self, out: &mut Drawing) {
        out.shift(Default::default());
        self.legs(|leg| match leg {
            Leg::Travel([from, to]) => out.move_to(Look::Travel, from, to),
            Leg::Wipe([from, to]) => out.move_to(Look::Wipe, from, to),
            Leg::Retraction(at) => out.mark(Look::Retraction, at),
            Leg::Lift(_) => {}
        });
    }
}

/// How many moves of the plan come before what a layer adds.
#[derive(Clone, Copy, Debug, Hash)]
pub(crate) struct LayerMarks {
    pub layer: LayerId,
    pub object: Option<ObjectId>,
    /// The heaters go back to the temperatures of the first layer, if the layer is the first of
    /// an object after another.
    pub restart: Option<usize>,
    /// The profile's lines at the end of the last layer.
    pub before: usize,
    /// Those for a new layer, then the fans.
    pub change: usize,
    /// The nozzle can go up and down in between, for the scan of the first layer.
    pub temperatures: usize,
    /// The picture for a time lapse.
    pub picture: usize,
}

/// All that happens between deposits. Indices are those of the moves of the plan.
#[derive(Hash)]
pub(crate) struct Moves {
    pub decisions: Artifact<Vec<RetractionDecision>>,
    pub routes: Artifact<TransferPlan>,
    pub retraction: Artifact<RetractionPlan>,
    pub acceleration: Artifact<AccelerationPlan>,
    pub notation: Artifact<Notation>,
    /// How many moves are complete after each command of each layer, also of those after it.
    pub done: Artifact<Vec<Vec<u32>>>,
    pub marks: Artifact<Vec<LayerMarks>>,
    /// Which of the script's speeds each move has. Travels have their own.
    pub paces: Artifact<Vec<Option<u32>>>,
}

/// `GCode::travel_to()`, `retract()` and the accelerations of `_extrude()`.
#[derive(Hash)]
struct Travel {
    retraction: RetractionSettings,
    wipe: WipeSettings,
    hop: HopSettings,
    acceleration: AccelerationSettings,
    /// Largest acceleration of the machine.
    ceiling: u32,
    speed_mm_s: Speed,
    /// Offset of the nozzle and where the bed starts for the machine, in micrometres.
    nozzle: [i64; 2],
    origin_um: [i64; 2],
    /// Corners of the bed for the machine, if the nozzle hops.
    bed_um: Option<[[i64; 2]; 2]>,
    /// Travels between fills stay this far from walls or retract.
    wall_distance_um: Option<u32>,
    /// The printer looks at the first layer before it starts the second.
    scan: bool,
}

impl Travel {
    fn settings(&self) -> motion::Settings {
        let mm = |um: u32| f64::from(um) / 1000.;
        let bed = self.bed_um.map(|bed| bed.map(|corner| corner.map(|um| um as f64 / 1000.)));
        let a = self.acceleration;
        motion::Settings {
            nozzle: self.nozzle.map(|um| um as f64 / 1000.),
            retraction: mm(self.retraction.distance_um),
            retract_speed: self.retraction.speed_mm_s.into(),
            unretract_speed: self.retraction.deretract_speed().into(),
            min_travel: mm(self.retraction.min_travel_um),
            on_layer_change: self.retraction.on_layer_change,
            wipe: self.wipe.enabled.then(|| mm(self.wipe.distance_um)),
            before_wipe: f64::from(self.wipe.before_percent) * 0.01,
            hop: mm(self.hop.height_um),
            hop_above: mm(self.hop.above_um),
            hop_below: self.hop.below_um.map_or(f64::INFINITY, mm),
            lift: match self.hop.strategy {
                HopStrategy::Auto => None,
                HopStrategy::Normal => Some(Lift::Normal),
                HopStrategy::Slope => Some(Lift::Slope),
                HopStrategy::Spiral => Some(Lift::Spiral),
            },
            bed,
            wall_distance: self.wall_distance_um.map(mm),
            travel_speed: self.speed_mm_s.mm_s(),
            accelerations: Accelerations {
                default: a.default,
                first_layer: a.first,
                outer_wall: a.outer,
                inner_wall: a.inner,
                sparse: a.sparse,
                top: a.top,
                travel: a.travel,
                first_layer_travel: a.first_travel,
                short_travel: a.short_travel,
                limit: self.ceiling,
            },
        }
    }
}

impl Stage for Travel {
    type Input = (Artifact<Unlinked>, Artifact<State>);
    type Output = Linked;
    const NAME: &'static str = "Travel moves";
    const VERSION: u32 = 9;
    fn settings(&self) -> String {
        let mm = |um: u32| f64::from(um) / 1000.;
        let Self { retraction, wipe, hop, .. } = self;
        let wipe = match wipe.enabled {
            true => format!("{} mm after {}%", mm(wipe.distance_um), wipe.before_percent),
            false => on(false).into(),
        };
        let inside = match self.wall_distance_um {
            Some(um) => format!("not over infill {} mm from walls", mm(um)),
            None => "also over infill".into(),
        };
        format!(
            "Retract {} mm from {} mm, {inside} · layer retraction {} · first layer scan {} · wipe {wipe} · lift {} mm ({:?}) · {} mm/s² ({} on layer 1)",
            mm(retraction.distance_um),
            mm(retraction.min_travel_um),
            on(retraction.on_layer_change),
            on(self.scan),
            mm(hop.height_um),
            hop.strategy,
            self.acceleration.travel,
            self.acceleration.first_travel,
        )
    }
    fn run(&self, (layer, left): &Self::Input) -> Result<Linked> {
        let mut instances = Vec::with_capacity(layer.curls.len());
        for (placement, curls) in &layer.curls {
            let overhangs = curls.iter().map(|curls| &**curls).collect();
            instances.push(Instance { shift: placement.shift_on(self.origin_um)?, overhangs });
        }
        let settings = self.settings();
        let mut printer = Printer::new(&settings, &instances, State::clone(left));
        let print_z = f64::from_bits(layer.print_z);
        printer.change_layer(print_z, layer.on_bed, self.scan, layer.labels);
        for object in &layer.objects {
            let shift = object.placement.shift_on(self.origin_um)?;
            let inside = object.inside();
            printer.object(object.id, object.label, shift, |printer| {
                for stroke in &object.strokes.strokes {
                    // Brims have the coordinates of the machine.
                    let brim = stroke.part == Part::Brim;
                    printer.set_origin(if brim { Default::default() } else { shift });
                    // Neither how much material nor how fast matters here.
                    printer.stroke(stroke, &inside, |_| 1.);
                }
                printer.set_origin(shift);
            });
        }
        let commands = std::mem::take(&mut printer.commands);
        let end = |printer: &mut Printer| printer.finish(layer.labels.map(|labels| labels.printed));
        match layer.then {
            Then::Layer => {}
            Then::Object { left, next } => {
                printer.finish_object(left);
                match (next, layer.objects.last()) {
                    (Some(next), Some(last)) => {
                        printer.next_object(next.shift_on(self.origin_um)?, &last.inside());
                    }
                    _ => end(&mut printer),
                }
            }
            Then::End => {
                printer.close_recovery();
                end(&mut printer);
            }
        }
        let after = Artifact::new(printer.commands);
        Ok(Linked { commands: Artifact::new(commands), after, left: printer.now })
    }
    fn bytes(out: &Linked) -> usize {
        size_of::<Linked>() + (out.commands.capacity() + out.after.capacity()) * size_of::<Command>()
    }
}

/// Gives the moves of the script to the plan, whose deposits are in micrometres.
#[derive(Hash)]
struct Bind {
    nozzle: [i64; 2],
    retraction: RetractionSettings,
}

impl Stage for Bind {
    type Input = (Artifact<Script>, Artifact<DepositPlan>);
    type Output = Moves;
    const NAME: &'static str = "Moves of the plan";
    const VERSION: u32 = 7;
    fn settings(&self) -> String {
        "Between deposits, in micrometres".into()
    }
    fn run(&self, (script, deposits): &Self::Input) -> Result<Moves> {
        let mut binder = Binder::new(deposits, self.nozzle, self.retraction);
        for layer in &script.layers {
            binder.layer((layer.layer, layer.object), layer.commands.iter().chain(&**layer.after))?;
        }
        binder.finish()
    }
    fn bytes(out: &Moves) -> usize {
        let points = |t: &Transfer| size_of::<Transfer>() + t.points.capacity() * size_of::<Position>();
        size_of::<Moves>()
            + out.decisions.capacity() * size_of::<RetractionDecision>()
            + out.routes.iter().map(points).sum::<usize>()
            + out.retraction.bytes()
            + out.acceleration.mm_s2.capacity() * size_of::<u32>()
            + out.notation.bytes()
            + out.done.iter().map(|l| l.capacity() * size_of::<u32>()).sum::<usize>()
            + out.marks.capacity() * size_of::<LayerMarks>()
            + out.paces.capacity() * size_of::<Option<u32>>()
    }
}

/// Moves since the last deposit.
#[derive(Default)]
struct Transition {
    legs: Vec<Position>,
    axes: Vec<Axes>,
    rates: Vec<u32>,
    paces: Vec<Option<u32>>,
    /// How many legs come before each, and nanometres of filament.
    filament: Vec<(usize, i64)>,
    wipes: Vec<WipeMove>,
    /// More than one, if a path between them is too short to be a deposit.
    spirals: Vec<Curve>,
    slope: bool,
}

/// Finds the deposits of the plan in Studio's commands and gives the moves between them to
/// its gaps.
struct Binder<'a> {
    plan: &'a DepositPlan,
    nozzle: [i64; 2],
    settings: RetractionSettings,
    /// The next deposit and gap, and the number of moves so far.
    deposit: usize,
    gap: usize,
    moves: usize,
    at: Option<Position>,
    rate: u32,
    /// How many speeds were set.
    speeds: u32,
    now: Transition,
    wiping: bool,
    /// Filament pulled during wipes too short to be moves.
    carried_nm: i64,
    approach: u32,
    decisions: Vec<RetractionDecision>,
    routes: Vec<Transfer>,
    events: Vec<FilamentMove>,
    wipes: Vec<WipeMove>,
    skipped: Vec<usize>,
    rates: Vec<u32>,
    paces: Vec<Option<u32>>,
    axes: Vec<Axes>,
    curves: Vec<Curve>,
    done: Vec<Vec<u32>>,
    marks: Vec<LayerMarks>,
    /// Where the heaters go back for the next layer.
    restart: Option<usize>,
}

/// As the G-code writer rounds it, to the fifth decimal.
fn filament_nm(mm: f64) -> i64 {
    (mm * 1e5).round() as i64 * 10
}

fn micrometres(mm: f64) -> i64 {
    (mm * 1000.).round() as i64
}

impl<'a> Binder<'a> {
    fn new(plan: &'a DepositPlan, nozzle: [i64; 2], settings: RetractionSettings) -> Self {
        Self {
            plan,
            nozzle,
            settings,
            deposit: 0,
            gap: 0,
            moves: 0,
            at: None,
            rate: 0,
            speeds: 0,
            now: Transition::default(),
            wiping: false,
            carried_nm: 0,
            approach: 0,
            decisions: Vec::new(),
            routes: Vec::new(),
            events: Vec::new(),
            wipes: Vec::new(),
            skipped: Vec::new(),
            rates: Vec::new(),
            paces: Vec::new(),
            axes: Vec::new(),
            curves: Vec::new(),
            done: Vec::new(),
            marks: Vec::new(),
            restart: None,
        }
    }

    fn layer<'c>(
        &mut self,
        (layer, object): (LayerId, Option<ObjectId>),
        commands: impl Iterator<Item = &'c Command>,
    ) -> Result<()> {
        let restart = self.restart.take();
        let marks = LayerMarks { layer, object, restart, before: 0, change: 0, temperatures: 0, picture: 0 };
        self.marks.push(marks);
        let after = |&command: &Command| {
            self.command(command)?;
            u32::try_from(self.complete()).map_err(|_| "Too many moves".to_owned())
        };
        let done = commands.map(after).collect::<Result<_>>()?;
        self.done.push(done);
        Ok(())
    }

    /// Moves so far. The one to the first deposit is not in the plan.
    fn complete(&self) -> usize {
        if self.deposit == 0 { 0 } else { self.moves + self.now.legs.len() }
    }

    fn xy(&self, to: [f64; 2]) -> [i64; 2] {
        std::array::from_fn(|i| micrometres(to[i]) + self.nozzle[i])
    }

    /// Where the nozzle is: on the way to the first deposit it is only known at the end.
    fn here(&self) -> Position {
        let start = self.plan.start.unwrap_or_default();
        self.now.legs.last().copied().or(self.at).unwrap_or(start)
    }

    /// The speed that was set last.
    fn pace(&self) -> Option<u32> {
        self.speeds.checked_sub(1)
    }

    fn leg(&mut self, to: Position, axes: Axes, pace: Option<u32>) -> bool {
        let moves = to != self.here();
        if moves {
            self.now.paces.push(pace);
            self.now.legs.push(to);
            self.now.axes.push(axes);
            self.now.rates.push(self.rate);
        }
        moves
    }

    fn command(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Acceleration(rate) => self.rate = rate,
            Command::Speed { .. } => self.speeds += 1,
            Command::Mark(mark) => {
                let at = self.complete();
                let layer = self.marks.last_mut().ok_or("A mark before the first layer")?;
                match mark {
                    Mark::BeforeLayerChange => layer.before = at,
                    Mark::LayerChange => (layer.change, layer.temperatures) = (at, at),
                    Mark::Temperatures => layer.temperatures = at,
                    Mark::Picture => layer.picture = at,
                    Mark::Restart => self.restart = Some(at),
                    Mark::Fans | Mark::Recovery | Mark::Closed | Mark::Scan => {}
                }
            }
            Command::Layer { .. }
            | Command::Object(_)
            | Command::Label(_)
            | Command::Role(_)
            | Command::Width(_)
            | Command::Height(_)
            | Command::SlowStart
            | Command::SlowEnd => {}
            Command::WipeStart => self.wiping = true,
            Command::WipeEnd => self.wiping = false,
            Command::Filament { amount, .. } => {
                let amount = filament_nm(amount) + std::mem::take(&mut self.carried_nm);
                self.now.filament.push((self.now.legs.len(), amount));
            }
            Command::Travel { to: [x, y, z], axes, .. } => {
                let [x, y] = self.xy([x, y]);
                let to = [x, y, micrometres(z)];
                let from = self.here();
                self.now.slope |= from[..2] != to[..2] && to[2] > from[2] && self.at.is_some();
                self.leg(to, axes, None);
            }
            Command::Spiral { z, center, .. } => self.spiral(micrometres(z), center),
            Command::Line { to, filament: Some(Material::Deposit { .. }) } => {
                let to = self.xy(to);
                if !self.is_at(to) {
                    self.arrive()?;
                    if !self.extrude(to)? {
                        return Err("A line ends away from its deposit".into());
                    }
                }
            }
            Command::Line { to, filament } => {
                self.slide(to, filament.map_or(0, |pulled| filament_nm(pulled.amount())));
            }
            Command::Arc { to, center, ccw, .. } => {
                let to = self.xy(to);
                if !self.is_at(to) {
                    self.arrive()?;
                    let start = self.moves;
                    while !self.extrude(to)? {}
                    self.curves.push(Curve {
                        moves: start..self.moves,
                        center_um: center.map(micrometres),
                        counterclockwise: ccw,
                    });
                }
            }
        }
        Ok(())
    }

    fn is_at(&self, [x, y]: [i64; 2]) -> bool {
        let [u, v, _] = self.here();
        [u, v] == [x, y]
    }

    /// Wipes, and links between rows, which are not filled.
    fn slide(&mut self, to: [f64; 2], amount_nm: i64) {
        let from = self.here();
        let [x, y] = self.xy(to);
        let to = [x, y, from[2]];
        self.carried_nm += amount_nm;
        // With all of the filament pulled before, a wipe has none left to pull.
        if self.leg(to, Axes::Xy, self.pace()) && self.wiping {
            self.now.wipes.push(WipeMove {
                index: self.now.legs.len() - 1,
                distance_nm: std::mem::take(&mut self.carried_nm).unsigned_abs(),
                length_nm: (xy_um(from, to) * 1000.) as u64,
            });
        }
    }

    /// One turn in as many legs as the other spirals have.
    fn spiral(&mut self, top: i64, center: [f64; 2]) {
        let start = self.here();
        let first = self.now.legs.len();
        let [i, j] = center.map(|mm| mm * 1000.);
        for leg in 1..=SPIRAL_LEGS {
            let turn = leg as f64 / SPIRAL_LEGS as f64;
            let (sin, cos) = (TAU * turn).sin_cos();
            let to = [
                start[0] + (i * (1. - cos) + j * sin).round() as i64,
                start[1] + (j * (1. - cos) - i * sin).round() as i64,
                start[2] + ((top - start[2]) as f64 * turn).round() as i64,
            ];
            self.leg(to, Axes::Xyz, None);
        }
        self.now.spirals.push(Curve {
            moves: first..self.now.legs.len(),
            center_um: center.map(micrometres),
            counterclockwise: true,
        });
    }

    /// The next deposit; whether it ends at the point.
    fn extrude(&mut self, [x, y]: [i64; 2]) -> Result<bool> {
        let deposit = self.plan.deposits.get(self.deposit).ok_or("Fewer deposits than strokes")?;
        self.deposit += 1;
        self.moves += 1;
        self.at = Some(deposit.to);
        self.rates.push(self.rate);
        self.paces.push(self.pace());
        self.axes.push(Axes::Xy);
        Ok(deposit.to[..2] == [x, y])
    }

    /// The nozzle is at the start of the next deposit.
    fn arrive(&mut self) -> Result<()> {
        let now = std::mem::take(&mut self.now);
        if self.deposit == 0 {
            // The job moves to the first deposit.
            self.approach = now.rates.last().copied().unwrap_or(self.rate);
            return Ok(());
        }
        let start = self.moves;
        let events = now.filament.iter().map(|&(legs, delta_nm)| FilamentMove {
            before_move: start + legs,
            delta_nm,
            speed_mm_s: if delta_nm < 0 {
                self.settings.speed_mm_s
            } else {
                self.settings.deretract_speed()
            },
        });
        self.events.extend(events);
        let Some(gap) = self.fill(&now)? else { return Ok(()) };
        self.decisions.push(self.decide(&gap, &now));
        if self.decisions.last() == Some(&RetractionDecision::Infill) {
            self.skipped.push(start);
        }
        let shifted = |w: &WipeMove| WipeMove { index: start + w.index, ..*w };
        self.wipes.extend(now.wipes.iter().map(shifted));
        let base = gap.from[2].max(gap.to[2]);
        let top = now.legs.iter().map(|to| to[2]).max().unwrap_or(base);
        self.moves += now.legs.len();
        self.rates.extend(now.rates);
        self.paces.extend(now.paces);
        self.axes.extend(now.axes);
        let kind = if top <= base {
            LiftKind::Direct
        } else if !now.spirals.is_empty() {
            LiftKind::Spiral
        } else if now.slope {
            LiftKind::Slope
        } else {
            LiftKind::Normal
        };
        self.curves.extend(now.spirals.into_iter().map(|curve| Curve {
            moves: start + curve.moves.start..start + curve.moves.end,
            ..curve
        }));
        self.routes.push(Transfer {
            gap,
            lift_um: top - base,
            moves: start..self.moves,
            kind,
            wipe_count: now.wipes.last().map_or(0, |w| w.index + 1),
            points: now.legs,
        });
        Ok(())
    }

    /// The gap that these moves fill, if there is one.
    fn fill(&mut self, now: &Transition) -> Result<Option<Gap>> {
        let next = self.plan.gaps.get(self.gap).filter(|gap| gap.before_deposit == self.deposit);
        let to = now.legs.last().copied().or(self.at);
        let gap = match next {
            Some(gap) => {
                self.gap += 1;
                Some(*gap)
            }
            None if now.legs.is_empty() && now.filament.is_empty() => None,
            // The next path can start in the micrometre where the last one ended. For Studio
            // these are two points, and on the way it may wipe, retract and lift.
            None => {
                let near = [self.deposit.checked_sub(1), Some(self.deposit)];
                let near = near.map(|i| self.plan.deposits.get(i?));
                let [Some(last), Some(next)] = near else { return Err("No deposit after moves".into()) };
                Some(Gap::new(self.deposit, [last, next], last.to))
            }
        };
        if gap.is_some_and(|gap| (Some(gap.from), Some(gap.to)) != (self.at, to)) {
            return Err("Moves between strokes do not fill the gaps of the plan".into());
        }
        Ok(gap)
    }

    fn decide(&self, gap: &Gap, now: &Transition) -> RetractionDecision {
        let changed = gap.from[2] != gap.to[2] && self.settings.on_layer_change;
        let long = xy_um(gap.from, gap.to) >= f64::from(self.settings.min_travel_um);
        if !now.filament.is_empty() || !now.wipes.is_empty() {
            RetractionDecision::Retract
        } else if self.settings.distance_um == 0 || !(changed || long) {
            RetractionDecision::Direct
        } else if gap.top_link {
            RetractionDecision::TopLink
        } else {
            RetractionDecision::Infill
        }
    }

    fn finish(mut self) -> Result<Moves> {
        if self.deposit != self.plan.deposits.len() || self.gap != self.plan.gaps.len() {
            return Err("Strokes do not reach every deposit of the plan".into());
        }
        // The plan ends with its last deposit, but layers can follow that print nothing.
        let end = self.moves;
        for layer in &mut self.marks {
            let LayerMarks { restart, before, change, temperatures, picture, .. } = layer;
            for at in [before, change, temperatures, picture].into_iter().chain(restart) {
                *at = end.min(*at);
            }
        }
        let last = u32::try_from(end).map_err(|_| "Too many moves")?;
        self.done.iter_mut().flatten().for_each(|done| *done = last.min(*done));
        let retraction = RetractionPlan::new(self.events, self.skipped, self.wipes);
        Ok(Moves {
            decisions: Artifact::new(self.decisions),
            routes: Artifact::new(self.routes),
            retraction: Artifact::new(retraction),
            acceleration: Artifact::new(AccelerationPlan {
                approach_mm_s2: self.approach,
                mm_s2: self.rates,
            }),
            notation: Artifact::new(Notation { axes: self.axes, curves: self.curves }),
            done: Artifact::new(self.done),
            marks: Artifact::new(self.marks),
            paces: Artifact::new(self.paces),
        })
    }
}

/// The objects' part of the input, taken before the rest of the plan consumes them.
pub(crate) struct MotionSource {
    layers: Port<Vec<Artifact<Layers>>>,
    grounds: Port<Vec<Artifact<Grounds>>>,
    /// Of each object, if they matter.
    pub overhangs: Vec<Option<StageView>>,
}

impl MotionSource {
    pub(crate) fn new(objects: &[Object]) -> Self {
        let grounds = |object: &Object| {
            let sparse = object.sparse;
            let paths = object.surfaces.typed.all().zip(&object.walls.fitted.all());
            object.places.all().zip(&paths).derive("Areas under travels", move |(places, paths)| Grounds {
                places: places.clone(),
                slices: paths.0.clone(),
                walls: paths.1.clone(),
                sparse,
            })
        };
        let grounds: Vec<_> = objects.iter().map(grounds).collect();
        let layers = |(object, grounds): (&Object, &Port<Grounds>)| {
            let none = grounds.derive("Layers under travels", |grounds| Layers {
                grounds: grounds.clone(),
                overhangs: None,
            });
            object.overhangs.as_ref().map_or(none, |overhangs| {
                grounds.zip(&overhangs.all()).derive("Layers under travels", |(grounds, overhangs)| Layers {
                    grounds: Grounds::clone(grounds),
                    overhangs: Some(overhangs.clone()),
                })
            })
        };
        let layers = Port::gather(objects.iter().zip(&grounds).map(layers).collect());
        let overhangs = |object: &Object| object.overhangs.as_ref().map(StageView::layers);
        let overhangs = objects.iter().map(overhangs).collect();
        Self { layers, grounds: Port::gather(grounds), overhangs }
    }

    pub(crate) fn travels(
        &self,
        layers: &Port<Vec<Artifact<Ordered>>>,
        placements: &Port<Vec<Placement>>,
        plate: &Port<PlateLayers>,
        deposits: &Port<DepositPlan>,
        planning: &Planning,
        bed_um: [i64; 2],
    ) -> Travels {
        let controller = planning.profile.controller;
        let firmware = planning.job.firmware;
        let origin_um = firmware.origin_um;
        // From the coordinates of the machine to those of the plate.
        let nozzle = std::array::from_fn(|i| firmware.tool_offset_um[i] - origin_um[i]);
        let retraction = planning.machine.retraction;
        let reduces_retractions = planning.reduce_infill_retraction;
        let linked = layers
            .zip(&self.layers.zip(&placements.zip(plate)))
            .derive("Strokes of each layer", move |(layers, own)| {
                let (objects, plate) = &**own;
                Unlinked::all(layers, objects, &plate.0, &plate.1, reduces_retractions)
            })
            .scan_items(
                State::default(),
                Travel {
                    retraction,
                    wipe: planning.wipe.effective(),
                    hop: planning.hop.effective(),
                    acceleration: planning.acceleration.effective(),
                    ceiling: controller.map_or(0, |c| c.print_mm_s2),
                    speed_mm_s: planning.machine.speed.travel_mm_s,
                    nozzle: firmware.tool_offset_um,
                    origin_um,
                    bed_um: (planning.hop.height_um > 0)
                        .then(|| [origin_um, std::array::from_fn(|i| origin_um[i] + bed_um[i])]),
                    wall_distance_um: planning.reduce_infill_retraction.then(|| planning.wall_proximity_um()),
                    scan: planning.scans_first_layer(),
                },
                |layer| layer.left.clone(),
            );
        let script = layers.zip(&linked).derive("Script", |(layers, linked)| Script::new(layers, linked));
        let moves = script.zip(deposits).then(Bind { nozzle, retraction });
        let stage = StageView::new(&linked.node, Ways { script: script.clone(), nozzle });
        Travels { stage, script, moves, grounds: self.grounds.clone() }
    }
}

/// The moves between the strokes.
pub(crate) struct Travels {
    /// Of each layer.
    pub stage: StageView,
    pub script: Port<Script>,
    pub moves: Port<Moves>,
    /// Of each object.
    pub grounds: Port<Vec<Artifact<Grounds>>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Move, MoveKind};
    use studio::motion::Pace;

    /// Two strokes, the second from where the first ends or from another point.
    fn plan(from: Position) -> DepositPlan {
        let deposit = |to| Move {
            to,
            kind: MoveKind::Wall { depth: 0 },
            width_um: 420,
            height_um: 200,
            object: mesh::ObjectId(1),
            layer: LayerId(0),
        };
        let deposits = [[5000, 0, 200], [5000, 5000, 200]].map(deposit);
        let last = deposits[0].to;
        let gap = Gap::new(1, [&deposits[0], &deposits[1]], from);
        let gaps = if last == from { vec![] } else { vec![gap] };
        DepositPlan {
            start: Some([0, 0, 200]),
            deposits: deposits.to_vec(),
            gaps: Artifact::new(gaps),
            extrusion_starts: vec![0, 1],
            ..Default::default()
        }
    }

    fn bind(plan: &DepositPlan, between: &[Command]) -> Result<Moves> {
        let settings = RetractionSettings {
            distance_um: 800,
            min_travel_um: 0,
            on_layer_change: true,
            speed_mm_s: 30,
            deretract_mm_s: None,
        };
        let deposit = Material::Deposit { mm3_per_mm: 0.1, length: 1. };
        let line = |to| Command::Line { to, filament: Some(deposit) };
        let speed = Command::Speed { speed: 600., pace: Pace::Adjustable, overhang: 0, outer: true };
        let mut commands = vec![Command::Acceleration(5000), speed, line([5., 0.])];
        commands.extend(between);
        commands.push(line([5., 5.]));
        let mut binder = Binder::new(plan, [0, 0], settings);
        binder.layer((LayerId(0), None), commands.iter())?;
        binder.finish()
    }

    #[test]
    fn a_path_can_start_in_the_micrometre_where_the_last_one_ended() {
        let plan = plan([5000, 0, 200]);
        let filament = |amount| Command::Filament { amount, speed: 1800. };
        let travel = |to, axes| Command::Travel { to, axes, speed: 30000. };
        let wipe = [
            Command::WipeStart,
            Command::Line { to: [3., 0.], filament: Some(Material::Filament(-0.7)) },
            Command::WipeEnd,
        ];
        let lifted = [travel([3., 0., 0.6], Axes::Z), travel([5.0004, 0., 0.6], Axes::Xy)];
        let down = [travel([5.0004, 0., 0.2], Axes::Z), filament(0.7)];
        let moves = bind(&plan, &[&wipe[..], &lifted, &down].concat()).unwrap();
        let [route] = moves.routes.as_slice() else { panic!("{:?}", *moves.routes) };
        assert_eq!((route.gap.before_deposit, route.gap.from), (1, route.gap.to));
        assert_eq!(route.points, [[3000, 0, 200], [3000, 0, 600], [5000, 0, 600], [5000, 0, 200]]);
        assert_eq!((route.moves.clone(), route.wipe_count, route.lift_um), (1..5, 1, 400));
        assert_eq!(*moves.decisions, [RetractionDecision::Retract]);

        // Without a wipe and a lift only the filament moves.
        let still = [filament(-0.8), travel([5.0004, 0., 0.2], Axes::Xy), filament(0.8)];
        let moves = bind(&plan, &still).unwrap();
        let [route] = moves.routes.as_slice() else { panic!("{:?}", *moves.routes) };
        assert_eq!((route.moves.clone(), route.points.len()), (1..1, 0));
        assert_eq!(*moves.decisions, [RetractionDecision::Retract]);

        assert!(bind(&plan, &[]).unwrap().routes.is_empty());
    }

    #[test]
    fn moves_have_to_fill_the_gaps_of_the_plan() {
        let away = Command::Travel { to: [7., 0., 0.2], axes: Axes::Xy, speed: 30000. };
        let refused = |from, between: &[Command]| {
            bind(&plan(from), between).err().expect("no error")
        };
        let message = "Moves between strokes do not fill the gaps of the plan";
        assert_eq!(refused([5000, 0, 200], &[away]), message);
        assert_eq!(refused([5001, 0, 200], &[away]), message);
        assert_eq!(refused([5001, 0, 200], &[]), message);
        assert_eq!(bind(&plan([7000, 0, 200]), &[away]).unwrap().routes.len(), 1);
    }
}
