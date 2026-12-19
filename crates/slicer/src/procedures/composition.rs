//! Single-filament vendor listing. A schedule addresses XYZ boundaries in
//! execution order. Composition keeps the motion body and event IDs intact.
use super::{Expansion, Invocation, Plan, ProcedurePorts, Report};
use crate::{JobAction, JobEvent, JobPhase, LayerRun, gcode};
use pipeline::{Artifact, Port, Result, Stage};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FirmwarePolicy {
    #[default]
    Generic,
    X1Carbon {
        time_lapse: bool,
    },
}

/// The complete set of calls the single-filament policy can schedule.
/// A pause or a reload example has no representation here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HookKind {
    MachineStart,
    FilamentStart,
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
            LayerChange => "layer_change_gcode",
            TimeLapse => "time_lapse_gcode",
            FilamentEnd => "filament_end_gcode",
            MachineEnd => "machine_end_gcode",
        }
    }

    fn accepts(self, h: &ProcedurePorts) -> bool {
        match self {
            LayerChange | TimeLapse => matches!(h.hook.invocation, Invocation::EachLayer),
            _ => matches!(h.hook.invocation, Invocation::Job),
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
impl ScheduledCall {
    /// A snapshot or ending belongs to the run that just completed.
    pub fn anchor_move(self) -> usize {
        match self.kind {
            TimeLapse | FilamentEnd | MachineEnd => self.before_move.saturating_sub(1),
            _ => self.before_move,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcedureSource {
    pub hook: usize,
    pub call: ScheduledCall,
    pub line: usize,
}

impl Report {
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
        Some(ProcedureSource {
            hook,
            call,
            line: e.source_line(&h.hook.source, mapped.output_byte)?,
        })
    }
}

#[derive(Hash)]
struct ScheduleCalls {
    time_lapse: bool,
}
impl Stage for ScheduleCalls {
    type Input = Vec<LayerRun>;
    type Output = Vec<ScheduledCall>;
    const NAME: &'static str = "Hook schedule";
    fn settings(&self) -> String {
        format!(
            "X1 Carbon · single filament · time-lapse {}",
            if self.time_lapse { "on" } else { "off" }
        )
    }
    fn run(&self, runs: &Self::Input) -> Result<Self::Output> {
        let Some(last) = runs.last() else {
            return Ok(vec![]);
        };
        let mut calls = Vec::with_capacity(4 + runs.len() * (1 + usize::from(self.time_lapse)));
        let mut add = |kind, occurrence, before_move| {
            calls.push(ScheduledCall {
                kind,
                occurrence,
                before_move,
            });
        };
        add(MachineStart, 0, 0);
        add(FilamentStart, 0, 0);
        for (i, run) in runs.iter().enumerate() {
            add(LayerChange, i, run.moves.start);
            if self.time_lapse {
                add(TimeLapse, i, run.moves.end);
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
    /// Restore the motion formatter's contract after the startup scripts.
    BodyModes,
}

impl Part {
    pub(crate) fn before_move(&self, events: &[JobEvent]) -> usize {
        match self {
            Self::Event(i) => events[*i].before_move,
            Self::Procedure(call, _) => call.before_move,
            Self::BodyModes => 0,
        }
    }

    /// At a shared boundary finish the previous layer before changing
    /// targets and announcing the next one. Stable order preserves job events.
    fn order(&self, events: &[JobEvent]) -> (usize, u8) {
        let priority = match self {
            Self::Event(i) if matches!(events[*i].action, JobAction::Dwell { .. }) => 0,
            Self::Procedure(call, _) => match call.kind {
                TimeLapse => 1,
                FilamentEnd => 2,
                MachineEnd => 3,
                MachineStart => 4,
                FilamentStart => 5,
                LayerChange => 8,
            },
            Self::BodyModes => 6,
            Self::Event(_) => 7,
        };
        (self.before_move(events), priority)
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
        Artifact<Vec<Artifact<Expansions>>>,
    );
    type Output = ComposedJob;
    const NAME: &'static str = "Compose";
    fn settings(&self) -> String {
        "X1 Carbon · vendor startup and shutdown · retain positioning and layer controls".into()
    }
    fn run(&self, (pair, expansions): &Self::Input) -> Result<ComposedJob> {
        let (events, calls) = &**pair;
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
        composed.parts.push(Part::BodyModes);
        for (i, event) in events.iter().enumerate() {
            // Vendor scripts own startup heating, homing, purge and all of
            // shutdown. The body still needs its exact origin and fan target.
            let keep = match event.phase {
                JobPhase::Startup => {
                    matches!(event.action, JobAction::Position { .. } | JobAction::Fan { .. })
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
                    _ => 0,
                })
                .sum::<usize>()
    }
}

pub struct CompositionPlan {
    pub policy: FirmwarePolicy,
    pub schedule: Port<Vec<ScheduledCall>>,
    pub compose: Port<ComposedJob>,
}

impl Plan {
    pub(super) fn with_composition(mut self, policy: FirmwarePolicy) -> Self {
        let emit = gcode::Emit {
            style: self.planning.gcode,
            firmware: self.planning.job.firmware,
        };
        let mapping = self.filament.select("Linear E", |f| &f.mapping);
        let FirmwarePolicy::X1Carbon { time_lapse } = policy else {
            if self.composition.take().is_some() {
                self.gcode = self.job.zip(&mapping).then(emit);
            }
            return self;
        };
        let schedule = self.runs.then(ScheduleCalls { time_lapse });
        // Only these ports feed composition. Other previews are evaluated
        // independently for inspection and cannot invalidate the listing.
        let mut kinds = vec![];
        let mut ports = vec![];
        for kind in [
            MachineStart,
            FilamentStart,
            LayerChange,
            TimeLapse,
            FilamentEnd,
            MachineEnd,
        ] {
            if kind == TimeLapse && !time_lapse {
                continue;
            }
            for h in self.procedures.iter().flat_map(|p| &p.hooks) {
                if h.hook.name.as_ref() == kind.name() && kind.accepts(h) {
                    kinds.push(kind);
                    ports.push(h.expand.clone());
                }
            }
        }
        // The sparse overlay only needs boundary events. Keep the much
        // larger motion body out of every cached policy or template variant.
        let events = self.job.derive("Job events", |job| job.events.clone());
        let compose = events
            .zip(&schedule)
            .zip(&Port::gather(ports))
            .then(Compose { kinds });
        self.gcode = self
            .job
            .zip(&compose)
            .zip(&mapping)
            .then(gcode::EmitComposed(emit));
        self.composition = Some(CompositionPlan {
            policy,
            schedule,
            compose,
        });
        self
    }
}
