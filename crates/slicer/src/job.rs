//! Sparse, firmware-independent job events around an immutable motion body.
//! All indices refer to XYZ moves, including travel into the next layer.
use crate::cooling::Moment;
use crate::{CommandStream, LayerId, Position};
use mesh::ObjectId;
use pipeline::{Artifact, Result, Stage};
use std::ops::Range;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct LayerRun {
    pub layer: LayerId,
    /// If each object has layers of its own.
    pub object: Option<ObjectId>,
    pub moves: Range<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct JobSettings {
    pub thermal: ThermalSettings,
    pub fan: FanSettings,
    pub auxiliary_fan: Option<AuxiliaryFanSettings>,
    pub slowdown: crate::SlowdownSettings,
    pub lifecycle: LifecycleSettings,
    pub approach: ApproachSettings,
    pub firmware: crate::Firmware,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ThermalSettings {
    pub first_nozzle_c: u32,
    pub nozzle_c: u32,
    pub first_bed_c: u32,
    pub bed_c: u32,
}
impl Default for ThermalSettings {
    fn default() -> Self {
        Self {
            first_nozzle_c: 210,
            nozzle_c: 210,
            first_bed_c: 55,
            bed_c: 55,
        }
    }
}
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct Targets {
    pub nozzle_c: u32,
    pub bed_c: u32,
}
pub type ThermalPlan = Vec<Targets>;

impl Stage for ThermalSettings {
    type Input = Vec<bool>;
    type Output = ThermalPlan;
    const NAME: &'static str = "Thermal";
    fn settings(&self) -> String {
        format!(
            "First → regular · nozzle {} → {} °C · bed {} → {} °C",
            self.first_nozzle_c, self.nozzle_c, self.first_bed_c, self.bed_c
        )
    }
    fn run(&self, layers: &Self::Input) -> Result<ThermalPlan> {
        Ok(layers
            .iter()
            .map(|&first| {
                if first {
                    Targets {
                        nozzle_c: self.first_nozzle_c,
                        bed_c: self.first_bed_c,
                    }
                } else {
                    Targets {
                        nozzle_c: self.nozzle_c,
                        bed_c: self.bed_c,
                    }
                }
            })
            .collect())
    }
    fn bytes(p: &ThermalPlan) -> usize {
        p.capacity() * size_of::<Targets>()
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct FanSettings {
    pub first_layers: u32,
    pub first_percent: u32,
    pub min_percent: u32,
    pub max_percent: u32,
    /// Below this duration, interpolate toward the maximum fan speed.
    /// With zero, Studio's algorithms always have the minimum after the initial layers, and our
    /// older ones the maximum.
    pub threshold_ms: u32,
    /// Whether the fan runs at its minimum on slower layers. Otherwise it rests.
    pub keeps_running: bool,
    /// The fan speeds up from the first layers to this one, counted from one, if there are any
    /// between them. Only Studio's order knows this and the next.
    pub full_layer: u32,
    pub overhang: Option<OverhangFan>,
}

/// The part fan may turn up for overhangs and bridges.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct OverhangFan {
    /// From this degree of Studio's, 1 to 5, or 0 for all outer walls. Without one it does not
    /// turn up, but Studio still goes by the rest where it repeats the fan for each object.
    pub degree: Option<u8>,
    pub percent: u32,
    /// How much earlier it starts to.
    pub lead_ms: u32,
}
impl OverhangFan {
    pub(crate) fn describe(self) -> String {
        let Self { degree, percent, lead_ms } = self;
        let from = match degree {
            Some(0) => "on outer walls".into(),
            Some(degree) => format!("from degree {degree}"),
            None => "only between objects".into(),
        };
        format!("{percent}% {from} · {} s ahead", f64::from(lead_ms) / 1000.)
    }
}

/// A separate air stream across the plate. The X1C controller maps this
/// to P2. The layer count resets for each object in sequential printing.
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub struct AuxiliaryFanSettings {
    pub off_layers: u32,
    pub percent: u32,
    /// How fast it is on those layers after all.
    pub first_percent: u32,
    /// The fan speeds up from them to this one, counted from one, if there are any between.
    pub full_layer: u32,
}

impl FanSettings {
    /// How fast the fan is while the printer prepares, if the settings tell.
    pub(crate) fn at_start(&self) -> Option<u32> {
        (self.first_layers > 0).then_some(self.first_percent)
    }

    /// Without what only Studio's order knows.
    pub(crate) fn of_any_order(self) -> Self {
        Self { full_layer: 0, overhang: None, ..self }
    }
}

impl Default for FanSettings {
    fn default() -> Self {
        Self {
            first_layers: 1,
            first_percent: 0,
            min_percent: 0,
            max_percent: 100,
            threshold_ms: 0,
            keeps_running: true,
            full_layer: 0,
            overhang: None,
        }
    }
}

/// Vertical clearance above the first path when leaving a vendor purge line.
/// Independent of the generic lifecycle and of hops within the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ApproachSettings {
    pub lift_um: u32,
}
impl Default for ApproachSettings {
    fn default() -> Self {
        Self { lift_um: 200 }
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct LifecycleSettings {
    /// Startup purge volume in hundredths of a cubic millimetre.
    pub prime_hundredths: u32,
    /// Vertical park above the last position, no unplanned XY traverse.
    pub park_lift_um: u32,
}
impl Default for LifecycleSettings {
    fn default() -> Self {
        Self {
            prime_hundredths: 100,
            park_lift_um: 2000,
        }
    }
}
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Heater {
    Bed,
    Nozzle,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum JobAction {
    Home,
    Temperature {
        heater: Heater,
        celsius: u32,
        wait: bool,
    },
    Fan {
        percent: u32,
    },
    AuxiliaryFan {
        percent: u32,
    },
    Position {
        to: Position,
    },
    Prime {
        hundredths_mm3: u32,
    },
    Dwell {
        ms: u32,
    },
    Park {
        to: Position,
    },
    FinishMoves,
    HeatersOff,
    MotorsOff,
}
impl JobAction {
    pub fn description(self) -> String {
        match self {
            Self::Home => "Home axes".into(),
            Self::Temperature {
                heater,
                celsius,
                wait,
            } => format!("{heater:?} · {celsius} °C{}", if wait { " · wait" } else { "" }),
            Self::Fan { percent } => format!("Part fan · {percent}%"),
            Self::AuxiliaryFan { percent } => format!("Auxiliary fan · {percent}%"),
            Self::Position { .. } => "Position at first path".into(),
            Self::Prime { hundredths_mm3 } => {
                format!("Prime · {:.2} mm³", hundredths_mm3 as f64 / 100.)
            }
            Self::Dwell { ms } => format!("Cooling wait · {:.3} s", ms as f64 / 1000.),
            Self::Park { to } => format!("Park · Z {:.3} mm", to[2] as f64 / 1000.),
            Self::FinishMoves => "Finish moves".into(),
            Self::HeatersOff => "Heaters off".into(),
            Self::MotorsOff => "Motors off".into(),
        }
    }
}

#[derive(Default, Hash)]
pub struct Lifecycle {
    pub startup: Vec<JobAction>,
    pub shutdown: Vec<JobAction>,
}
impl Stage for LifecycleSettings {
    type Input = Option<(Position, Position)>;
    type Output = Lifecycle;
    const NAME: &'static str = "Lifecycle";
    fn settings(&self) -> String {
        format!(
            "Home · prime {:.2} mm³ · park +{:.2} mm · power down",
            self.prime_hundredths as f64 / 100.,
            self.park_lift_um as f64 / 1000.
        )
    }
    fn run(&self, ends: &Self::Input) -> Result<Lifecycle> {
        let Some((start, mut last)) = *ends else {
            return Ok(Lifecycle::default());
        };
        use JobAction::*;
        let mut startup = vec![Home, Position { to: start }];
        if self.prime_hundredths > 0 {
            startup.push(Prime {
                hundredths_mm3: self.prime_hundredths,
            });
        }
        let mut shutdown = vec![];
        if self.park_lift_um > 0 {
            last[2] = last[2]
                .checked_add(self.park_lift_um.into())
                .ok_or("Park coordinate overflow")?;
            shutdown.push(Park { to: last });
        }
        shutdown.extend([FinishMoves, Fan { percent: 0 }, HeatersOff, MotorsOff]);
        Ok(Lifecycle { startup, shutdown })
    }
    fn bytes(p: &Lifecycle) -> usize {
        (p.startup.capacity() + p.shutdown.capacity()) * size_of::<JobAction>()
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum JobPhase {
    Startup,
    Layer,
    Shutdown,
}
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct JobEvent {
    pub phase: JobPhase,
    /// Insert before any filament-only command belonging to this move.
    /// The one-past-last boundary is used for final waits and shutdown.
    pub before_move: usize,
    pub action: JobAction,
}

#[derive(Hash)]
pub struct PrintJob {
    pub body: Artifact<CommandStream>,
    pub events: Vec<JobEvent>,
}

/// Studio changes fans before temperatures, and both after the wipe that ends a layer.
type CoolingAndMarks = (Artifact<crate::CoolingPlan>, Artifact<Vec<crate::native::LayerMarks>>);

#[derive(Hash)]
pub(crate) struct AssembleJob {
    /// Studio heats for the first layer, also if nothing is on the bed. Without this, the job
    /// begins with the temperatures of the first path.
    pub start: Option<Targets>,
}
impl Stage for AssembleJob {
    type Input = (
        Artifact<(Artifact<CommandStream>, Artifact<Lifecycle>)>,
        Artifact<(Artifact<ThermalPlan>, Artifact<CoolingAndMarks>)>,
    );
    type Output = PrintJob;
    const NAME: &'static str = "Print job";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        "Single active tool · indexed machine events + motion body".into()
    }
    fn run(&self, input: &Self::Input) -> Result<PrintJob> {
        let (body, life) = &*input.0;
        let (targets, cooling) = &*input.1;
        let (cooling, marks) = &**cooling;
        let controls = &cooling.controls;
        if targets.len() != controls.len() || !(marks.is_empty() || marks.len() == controls.len()) {
            return Err("Job layer plans disagree".into());
        }
        let mut events = vec![];
        let mut add = |phase, before_move, action| {
            events.push(JobEvent {
                phase,
                before_move,
                action,
            })
        };
        // Heaters with other targets than before, if any.
        let changes = |old: Option<Targets>, new: Targets| {
            let all = [
                (Heater::Bed, new.bed_c, old.map(|t| t.bed_c)),
                (Heater::Nozzle, new.nozzle_c, old.map(|t| t.nozzle_c)),
            ];
            // Preserve missing nozzle targets for capability diagnostics.
            let differs = |&(heater, celsius, old): &(Heater, u32, Option<u32>)| {
                old != Some(celsius) && (heater == Heater::Nozzle || old.is_some() || celsius > 0)
            };
            // Wait at startup. Later setpoint changes are non-blocking.
            let wait = old.is_none();
            all.into_iter().filter(differs).map(move |(heater, celsius, _)| {
                JobAction::Temperature { heater, celsius, wait: wait && celsius > 0 }
            })
        };
        let mut previous = self.start.filter(|_| !targets.is_empty());
        let mut auxiliary = None;
        use JobPhase::*;
        previous.into_iter().flat_map(|start| changes(None, start)).for_each(|action| add(Startup, 0, action));
        for (i, (&target, control)) in targets.iter().zip(controls.iter()).enumerate() {
            let studio = marks.get(i);
            if let Some((at, first)) = studio.and_then(|marks| marks.restart).zip(self.start) {
                // Studio leaves out only a temperature of the bed that is set already.
                let bed = (previous.map(|old| old.bed_c) != Some(first.bed_c))
                    .then_some((Heater::Bed, first.bed_c));
                let nozzle = (first.nozzle_c > 0).then_some((Heater::Nozzle, first.nozzle_c));
                for (heater, celsius) in bed.into_iter().chain(nozzle) {
                    add(Layer, at, JobAction::Temperature { heater, celsius, wait: false });
                }
                previous = Some(first);
                auxiliary = None;
            }
            let start = control.run.moves.start;
            let [at, heats] = studio.map_or([start; 2], |marks| [marks.change, marks.temperatures]);
            let phase_at = |at| if at == 0 { Startup } else { Layer };
            let phase = if previous.is_some() { Layer } else { Startup };
            let heat: Vec<_> =
                changes(previous, target).map(|action| (phase, heats, action)).collect();
            let fan = |moment| {
                let turns = control.fan_turns.iter().filter(move |turn| turn.moment == moment);
                turns.map(move |turn| {
                    let at = turn.before_move;
                    (phase_at(at), at, JobAction::Fan { percent: turn.percent })
                })
            };
            let mut air: Vec<_> = fan(Moment::Start).collect();
            if let Some(percent) = control.auxiliary_percent
                && auxiliary.replace(percent) != Some(percent)
            {
                air.push((phase_at(at), at, JobAction::AuxiliaryFan { percent }));
            }
            air.extend(fan(Moment::BeforeTemperatures));
            let order = if studio.is_some() { [air, heat] } else { [heat, air] };
            order.into_iter().flatten().for_each(|(phase, at, action)| add(phase, at, action));
            if at == 0 {
                for &action in &life.startup {
                    add(Startup, 0, action);
                }
            }
            fan(Moment::Layer).for_each(|(phase, at, action)| add(phase, at, action));
            if control.dwell_ms > 0 {
                add(
                    Layer,
                    control.run.moves.end,
                    JobAction::Dwell { ms: control.dwell_ms },
                );
            }
            previous = Some(target);
        }
        if let Some(last) = controls.last() {
            for &action in &life.shutdown {
                add(Shutdown, last.run.moves.end, action);
                if matches!(action, JobAction::Fan { .. }) && auxiliary.is_some() {
                    add(
                        Shutdown,
                        last.run.moves.end,
                        JobAction::AuxiliaryFan { percent: 0 },
                    );
                }
            }
        }
        Ok(PrintJob {
            body: body.clone(),
            events,
        })
    }
    fn bytes(p: &PrintJob) -> usize {
        // Keep the referenced body within the cache's memory budget.
        p.events.capacity() * size_of::<JobEvent>() + p.body.steps.capacity() * size_of::<crate::Command>()
    }
}
