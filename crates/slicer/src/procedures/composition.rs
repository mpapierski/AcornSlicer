//! Single-filament vendor listing. A schedule addresses XYZ boundaries in
//! execution order. Composition keeps the motion body and event IDs intact.
use super::{Expansion, Invocation, Plan, ProcedurePorts, Report};
use crate::native::LayerMarks;
use crate::gcode::{self, Place, PrinterCommands, PrinterLine};
use crate::{JobAction, JobEvent, JobPhase, LayerId, LayerRun, MoveKind, OptionKey, Switch, machine};
use crate::settings::on;
use mesh::ObjectId;
use pipeline::{Artifact, Port, Result, Stage};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FirmwarePolicy {
    #[default]
    Generic,
    X1Carbon,
}

/// The complete set of calls the single-filament policy can schedule.
/// A pause or a reload example has no representation here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HookKind {
    MachineStart,
    FilamentStart,
    BeforeLayerChange,
    LayerChange,
    TimeLapse,
    FilamentEnd,
    MachineEnd,
}
use HookKind::*;

impl HookKind {
    pub fn name(self) -> &'static str {
        match self {
            MachineStart => "machine_start_gcode",
            FilamentStart => "filament_start_gcode",
            BeforeLayerChange => "before_layer_change_gcode",
            LayerChange => "layer_change_gcode",
            TimeLapse => "time_lapse_gcode",
            FilamentEnd => "filament_end_gcode",
            MachineEnd => "machine_end_gcode",
        }
    }

    pub(crate) fn is_of_layer(self) -> bool {
        matches!(self, BeforeLayerChange | LayerChange | TimeLapse)
    }

    fn accepts(self, h: &ProcedurePorts) -> bool {
        if self.is_of_layer() {
            matches!(h.hook.invocation, Invocation::EachLayer)
        } else {
            matches!(h.hook.invocation, Invocation::Job)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScheduledCall {
    pub kind: HookKind,
    /// Zero for a job hook, otherwise the nonempty print run ordinal.
    pub occurrence: usize,
    pub before_move: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcedureSource {
    pub hook: usize,
    pub call: ScheduledCall,
    pub line: usize,
}

impl Report {
    /// The layer that a call is written for, and what the nozzle prints there next, or last if the
    /// print ends. Studio takes the picture of a layer before its paths, like the change to it.
    /// A layer without any paths of a plate has no object.
    pub fn place_of(&self, call: ScheduledCall) -> Option<(LayerId, Option<ObjectId>)> {
        let controls = &self.cooling.controls;
        let control = match call.kind {
            MachineStart | FilamentStart => controls.first(),
            BeforeLayerChange | LayerChange | TimeLapse => controls.get(call.occurrence),
            FilamentEnd | MachineEnd => controls.last(),
        };
        let run = &control?.run;
        let moves = self.machine.print.moves.get(run.moves.clone())?;
        let mut printed = moves.iter().filter(|m| m.kind != MoveKind::Travel).map(|m| m.object);
        let ends = matches!(call.kind, FilamentEnd | MachineEnd);
        let object = if ends { printed.next_back() } else { printed.next() };
        Some((run.layer, object.or(run.object)))
    }

    /// Resolve against this publication, so reordering unscheduled previews
    /// never changes the composed artifact or leaves a stale picker index.
    pub fn procedure_source(&self, line: usize) -> Option<ProcedureSource> {
        let mapped = self.gcode.procedure_for_line(line)?;
        let call = mapped.call;
        let (hook, h) = self
            .plan
            .procedures
            .as_ref()?
            .hooks
            .iter()
            .enumerate()
            .find(|(_, h)| h.hook.name.as_ref() == call.kind.name() && call.kind.accepts(h))?;
        let Expansion::Rendered(e) = h.expansion(self, call.occurrence)? else {
            return None;
        };
        // The line end that a procedure of a layer gets belongs to its last line.
        let byte = mapped.output_byte.min(e.output.len().checked_sub(1)?);
        Some(ProcedureSource {
            hook,
            call,
            line: e.source_line(&h.hook.source, byte)?,
        })
    }
}

#[derive(Hash)]
struct ScheduleCalls {
    /// Most printers have no procedure for the end of a layer.
    before: bool,
    time_lapse: bool,
}
impl Stage for ScheduleCalls {
    /// The second are the places in each layer.
    type Input = (Artifact<Vec<LayerRun>>, Artifact<Vec<LayerMarks>>);
    type Output = Vec<ScheduledCall>;
    const NAME: &'static str = "Hook schedule";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!("X1 Carbon · single filament · time-lapse {}", on(self.time_lapse))
    }
    fn run(&self, (runs, marks): &Self::Input) -> Result<Self::Output> {
        let Some(last) = runs.last() else {
            return Ok(vec![]);
        };
        let of_layer = 1 + usize::from(self.before) + usize::from(self.time_lapse);
        let mut calls = Vec::with_capacity(4 + runs.len() * of_layer);
        let mut add = |kind, occurrence, before_move| {
            calls.push(ScheduledCall {
                kind,
                occurrence,
                before_move,
            });
        };
        add(MachineStart, 0, 0);
        add(FilamentStart, 0, 0);
        if runs.len() != marks.len() {
            return Err("Layers without the places of their procedures".into());
        }
        for (i, marks) in marks.iter().enumerate() {
            if self.before {
                add(BeforeLayerChange, i, marks.before);
            }
            add(LayerChange, i, marks.change);
            if self.time_lapse {
                add(TimeLapse, i, marks.picture);
            }
        }
        add(FilamentEnd, 0, last.moves.end);
        add(MachineEnd, 0, last.moves.end);
        Ok(calls)
    }
    fn bytes(out: &Self::Output) -> usize {
        out.capacity() * size_of::<ScheduledCall>()
    }
}

#[derive(Clone, Hash)]
pub(crate) enum Part {
    Event(usize),
    Procedure(ScheduledCall, Artifact<Expansion>),
    /// The printer's own line, before a move.
    Printer(PrinterLine, usize),
    /// The startup is over.
    Body,
}

impl Part {
    pub(crate) fn before_move(&self, events: &[JobEvent]) -> usize {
        match self {
            Self::Event(i) => events[*i].before_move,
            Self::Procedure(call, _) => call.before_move,
            Self::Printer(_, before_move) => *before_move,
            Self::Body => 0,
        }
    }

    /// At a shared boundary finish the previous layer before changing
    /// targets and announcing the next one. Stable order preserves job events.
    /// Studio takes its picture before the layer, which can print nothing.
    fn order(&self, events: &[JobEvent]) -> (usize, u8, usize) {
        let before_move = self.before_move(events);
        // At a layer change, one after the other.
        let change = |layer: usize, place| (before_move, 13, 4 * layer + place);
        let priority = match self {
            Self::Procedure(call, _) => match call.kind {
                MachineStart => 6,
                FilamentStart => 8,
                BeforeLayerChange => return change(call.occurrence, 0),
                LayerChange => return change(call.occurrence, 1),
                TimeLapse => return change(call.occurrence, 3),
                // After the paths, also of layers that print nothing.
                FilamentEnd => 17,
                MachineEnd => 18,
            },
            Self::Printer(line, _) => match line.place {
                Place::After(MachineStart, _) => 7,
                Place::After(FilamentStart, _) => 9,
                Place::After(_, layer) => return change(layer, 2),
                Place::Paths(_) => 15,
                Place::Departure => 16,
            },
            Self::Body => 10,
            Self::Event(_) => 12,
        };
        (before_move, priority, 0)
    }
}

/// Sparse additions to a shared PrintJob. The event index also lets the UI
/// navigate retained controls without scanning every hook on each frame.
#[derive(Default, Hash)]
pub struct ComposedJob {
    pub(crate) parts: Vec<Part>,
    pub retained_events: Vec<usize>,
    pub diagnostics: Vec<String>,
}

type Expansions = Vec<Artifact<Expansion>>;
#[derive(Hash)]
struct Compose {
    /// Parallel to the gathered expansion ports, independent of picker order.
    kinds: Vec<HookKind>,
}
impl Compose {
    fn resolve(&self, call: ScheduledCall, expansions: &[Artifact<Expansions>]) -> Result<Part> {
        let name = call.kind.name();
        let ordinal = call.occurrence + 1;
        let mut candidates = self
            .kinds
            .iter()
            .zip(expansions)
            .filter(|(k, _)| **k == call.kind);
        let Some((_, batch)) = candidates.next() else {
            return Err(format!(
                "Missing required {name}. Check the selected presets or choose generic output."
            ));
        };
        if candidates.next().is_some() {
            return Err(format!(
                "Multiple definitions of {name}. Choose a single provider."
            ));
        }
        let e = batch
            .get(call.occurrence)
            .ok_or_else(|| format!("{name} has no expansion for occurrence {ordinal}"))?;
        let Expansion::Rendered(rendered) = &**e else {
            let reason = e.errors().first().map(ToString::to_string).unwrap_or_default();
            return Err(format!(
                "{name} · occurrence {ordinal} · {reason}. Check template Issues."
            ));
        };
        // Filament scripts can be entirely conditional, for example when
        // filtration is disabled. A successful no-op there is intentional.
        if matches!(call.kind, MachineStart | MachineEnd | LayerChange) && rendered.output.trim().is_empty()
        {
            return Err(format!("{name} produced empty output at occurrence {ordinal}"));
        }
        Ok(Part::Procedure(call, e.clone()))
    }
}

impl Stage for Compose {
    type Input = (
        Artifact<(Artifact<Vec<JobEvent>>, Artifact<Vec<ScheduledCall>>)>,
        Artifact<(Artifact<Vec<PrinterLine>>, Artifact<Vec<Artifact<Expansions>>>)>,
    );
    type Output = ComposedJob;
    const NAME: &'static str = "Compose";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        let time_lapse = on(self.kinds.contains(&TimeLapse));
        format!("X1 Carbon · procedures and events around the layers · time-lapse {time_lapse}")
    }
    fn run(&self, (pair, texts): &Self::Input) -> Result<ComposedJob> {
        let ((events, calls), (lines, expansions)) = (&**pair, &**texts);
        let mut composed = ComposedJob::default();
        if calls.is_empty() {
            return Ok(composed);
        }
        // One diagnostic per failed hook, with the first affected occurrence.
        let mut failed = BTreeSet::new();
        for &call in calls.iter() {
            if !failed.contains(&call.kind) {
                match self.resolve(call, expansions) {
                    Ok(part) => composed.parts.push(part),
                    Err(issue) => {
                        failed.insert(call.kind);
                        composed.diagnostics.push(issue);
                    }
                }
            }
        }
        if !failed.is_empty() {
            composed.parts.clear();
            return Ok(composed);
        }
        let changes = calls.iter().filter(|call| call.kind == LayerChange);
        let changes: Vec<_> = changes.map(|call| call.before_move).collect();
        let end = calls.last().map_or(0, |call| call.before_move);
        composed.parts.extend(lines.iter().map(|line| {
            let before_move = match line.place {
                Place::After(MachineStart | FilamentStart, _) => 0,
                Place::After(_, layer) | Place::Paths(layer) => changes.get(layer).copied().unwrap_or(end),
                Place::Departure => end,
            };
            Part::Printer(line.clone(), before_move)
        }));
        composed.parts.push(Part::Body);
        for (i, event) in events.iter().enumerate() {
            // Vendor scripts own startup heating, homing, purge and all of
            // shutdown. The body still needs its exact origin and fan target.
            let keep = match event.phase {
                JobPhase::Startup => {
                    matches!(
                        event.action,
                        JobAction::Position { .. } | JobAction::Fan { .. } | JobAction::AuxiliaryFan { .. }
                    )
                }
                JobPhase::Layer => true,
                JobPhase::Shutdown => false,
            };
            if keep {
                composed.retained_events.push(i);
                composed.parts.push(Part::Event(i));
            }
        }
        composed.parts.sort_by_key(|part| part.order(events));
        Ok(composed)
    }
    fn bytes(out: &ComposedJob) -> usize {
        out.parts.capacity() * size_of::<Part>()
            + out.retained_events.capacity() * size_of::<usize>()
            + out.diagnostics.iter().map(String::capacity).sum::<usize>()
            + out
                .parts
                .iter()
                .map(|p| match p {
                    Part::Procedure(_, e) => super::Expand::bytes(e),
                    Part::Printer(line, _) => line.text.capacity(),
                    _ => 0,
                })
                .sum::<usize>()
    }
}

pub struct CompositionPlan {
    pub schedule: Port<Vec<ScheduledCall>>,
    /// What the printer needs around the layers.
    pub commands: Port<Vec<PrinterLine>>,
    pub compose: Port<ComposedJob>,
    pub progress: Port<Vec<gcode::ProgressUpdate>>,
    /// What Studio reads for its estimate: the lines without the times.
    pub listing: Option<Port<gcode::Gcode>>,
    /// Studio's estimate for the whole listing, with all that the printer does before.
    pub time: Option<Port<gcode::PrintTime>>,
    pub viewer: Option<Port<gcode::ViewerTags>>,
    pub layout: Option<Port<crate::PlateLayout>>,
}

/// The limits of the printer's axes.
const LIMITS: [OptionKey; 6] = [
    OptionKey::MaxX, OptionKey::MaxY, OptionKey::MaxZ,
    OptionKey::AccelX, OptionKey::AccelY, OptionKey::AccelZ,
];

/// What a listing with the printer's procedures reads: the lines before them set the fan and,
/// with limits for the controller, those of the axes.
fn listing_keys(controller: bool) -> Vec<OptionKey> {
    let mut keys = vec![OptionKey::FirstFanLayers, OptionKey::FirstFan];
    if controller {
        keys.extend(LIMITS);
    }
    keys
}

impl Plan {
    pub(super) fn with_composition(mut self, policy: FirmwarePolicy) -> Self {
        let emit = self.emit;
        let mapping = self.filament.select("Linear E", |f| &f.mapping);
        if policy == FirmwarePolicy::Generic {
            if self.composition.take().is_some() {
                self.validation = self.validating.checks(true, &mut self.reads);
                self.gcode = emit.plain(&self.job, &mapping, &mut self.reads);
                self.estimate = machine::own_estimate(&self.timing, &self.filament);
            }
            return self;
        }
        // Only these ports feed composition. Other previews are evaluated
        // independently for inspection and cannot invalidate the listing.
        let mut kinds = vec![];
        let mut ports = vec![];
        // Without a procedure for pictures the setting changes nothing.
        let mut can_take_pictures = false;
        for kind in [
            MachineStart,
            FilamentStart,
            BeforeLayerChange,
            LayerChange,
            TimeLapse,
            FilamentEnd,
            MachineEnd,
        ] {
            for h in self.procedures.iter().flat_map(|p| &p.hooks) {
                if h.hook.name.as_ref() == kind.name() && kind.accepts(h) {
                    can_take_pictures |= kind == TimeLapse;
                    if kind == TimeLapse && !self.planning.job.time_lapse {
                        continue;
                    }
                    kinds.push(kind);
                    ports.push(h.expand.clone());
                }
            }
        }
        // The last script lifts the nozzle as it needs to, in place of the plan. Its replay checks
        // how high that is, if it knows the printer.
        let known = self.procedures.as_ref().is_some_and(|p| p.x1c.is_some());
        let lifts = !(known && kinds.contains(&MachineEnd));
        self.validation = self.validating.checks(lifts, &mut self.reads);
        // Those that a printer can go without. Studio writes nothing for them then.
        let [before, time_lapse] = [BeforeLayerChange, TimeLapse].map(|kind| kinds.contains(&kind));
        let schedule = self.runs.zip(&self.written.marks).then(ScheduleCalls { before, time_lapse });
        let commands = PrinterCommands::new(&self.planning);
        let layers = |runs: &Vec<LayerRun>| runs.iter().map(|run| (run.object, run.layer)).collect::<Vec<_>>();
        let commands = self.runs.derive("Layers of the runs", layers).then(commands);
        if self.planning.profile.controller.is_some() {
            self.reads.switches(&commands.node, &[Switch::FirstLayerScan]);
        }
        // The sparse overlay only needs boundary events. Keep the much
        // larger motion body out of every cached policy or template variant.
        let events = self.job.derive("Job events", |job| job.events.clone());
        let compose = events.zip(&schedule).zip(&commands.zip(&Port::gather(ports))).then(Compose { kinds });
        if can_take_pictures {
            self.reads.switches(&schedule.node, &[Switch::TimeLapse]);
            self.reads.switches(&compose.node, &[Switch::TimeLapse]);
        }
        let rates = self
            .acceleration
            .clone()
            .unwrap_or_else(|| Port::source("Firmware acceleration", Artifact::default()));
        let profile = self.planning.profile;
        let controller = profile.controller.map(|c| (c, profile.axes));
        let first_fan = self.planning.job.fan.at_start();
        let firmware = emit.firmware;
        let listing = events
            .zip(&compose)
            .zip(&self.written.lines.zip(&rates))
            .then(gcode::Listing { firmware, first_fan, controller });
        self.reads.bind(&listing.node, listing_keys(controller.is_some()));
        // Without an acceleration for the moves the listing stays empty.
        let accelerated = self.acceleration.is_some() && controller.is_some();
        let viewer = accelerated.then(|| listing.then(gcode::ReadTags));
        // Studio reads the finished listing, with all of its procedures.
        let (mut untimed, mut time) = (None, None);
        let progress = if let Some((controller, axes)) = controller {
            let read = listing.then(gcode::EstimateTime {
                controller,
                axes,
                procedures: profile.procedures,
                first_layer_um: self.written.first_layer_um,
                tool_offset_um: firmware.tool_offset_um,
            });
            self.reads.bind(&read.node, LIMITS);
            self.reads.also(&read.node, &[OptionKey::FirstLayerHeight]);
            self.gcode = listing.zip(&read).then(gcode::MarkTime);
            untimed = Some(listing);
            // The print has one time: the one that the marks in the listing count down.
            let seconds = read.derive("Listing time", |t| machine::Seconds(t.seconds()[1]));
            let peaks = self.extrusion.zip(&self.kinematics).then(machine::FindPeaks);
            self.estimate = machine::estimate(&seconds, &peaks, &self.filament);
            time.insert(read).select("Progress", |time| &time.updates)
        } else {
            self.gcode = listing;
            Port::source("No machine limits", Artifact::default())
        };
        let layout = viewer.as_ref().map(|_| crate::layout::attach(&self));
        self.composition = Some(CompositionPlan {
            layout,
            schedule,
            commands,
            compose,
            progress,
            listing: untimed,
            time,
            viewer,
        });
        self
    }
}
