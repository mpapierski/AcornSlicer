//! Two acyclic passes. First compute uncooled kinematics. Then reduce
//! extrusion ceilings, re-solve junctions, and account for any residual wait.
use crate::{
    FanSettings, KinematicPlan, LayerRun, MotionLimits, RetractionPlan, Speed, SpeedPlan,
    kinematics::Kinematics,
};
use pipeline::{Artifact, Result, Stage};
use std::fmt::Write;

/// What to do when a layer is still too short at minimum feed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CoolingAtFloor {
    /// Come to a real stop and dwell at the last path endpoint.
    #[default]
    Dwell,
    /// Keep moving and expose the remaining time deficit for inspection.
    Continue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SlowdownSettings {
    /// Whether layers slow down that take less than `min_layer_ms`.
    pub enabled: bool,
    pub at_floor: CoolingAtFloor,
    /// Shorter layers also get the fastest fan, whether they slow down or not.
    pub min_layer_ms: u32,
    /// How slow the paths may get. None has no limit.
    pub min_print_mm_s: Option<Speed>,
}
impl Default for SlowdownSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            at_floor: CoolingAtFloor::Dwell,
            min_layer_ms: 0,
            min_print_mm_s: Some(Speed::new(10)),
        }
    }
}

fn retraction_seconds(run: &LayerRun, ret: &RetractionPlan) -> f64 {
    let first = ret.partition_point(|e| e.before_move < run.moves.start);
    ret[first..]
        .iter()
        .take_while(|e| e.before_move < run.moves.end)
        .map(crate::FilamentMove::seconds)
        .sum()
}
fn duration(run: &LayerRun, plan: &KinematicPlan, ret: &RetractionPlan) -> f64 {
    retraction_seconds(run, ret)
        + plan.moves[run.moves.clone()]
            .iter()
            .map(|m| m.seconds)
            .sum::<f64>()
}

#[derive(Hash)]
pub(crate) struct Slowdown {
    pub settings: SlowdownSettings,
    pub junction_deviation_um: u32,
}
impl Slowdown {
    /// In mm/s. Without a limit of the settings, paths still have to end.
    fn floor(&self) -> f64 {
        self.settings.min_print_mm_s.unwrap_or(Speed::new(1)).mm_s()
    }
}
type LayerMotion = (Artifact<Vec<LayerRun>>, Artifact<KinematicPlan>);
impl Stage for Slowdown {
    type Input = (
        Artifact<LayerMotion>,
        Artifact<(
            Artifact<(Artifact<MotionLimits>, Artifact<SpeedPlan>)>,
            Artifact<RetractionPlan>,
        )>,
    );
    type Output = KinematicPlan;
    const NAME: &'static str = "Slowdown";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "Target {:.3} s · floor {} mm/s · {}",
            self.settings.min_layer_ms as f64 / 1000.,
            self.floor(),
            match self.settings.at_floor {
                CoolingAtFloor::Dwell => "wait at floor",
                CoolingAtFloor::Continue => "continue at floor",
            }
        )
    }
    fn run(&self, input: &Self::Input) -> Result<KinematicPlan> {
        let (runs, nominal) = &*input.0;
        let (limits_speed, ret) = &*input.1;
        let (limits, speed) = &**limits_speed;
        let target = self.settings.min_layer_ms as f64 / 1000.;
        let floor = self.floor();
        if floor == 0. {
            return Err("Minimum print speed must be positive".into());
        }
        let mut caps = nominal.feeds.0.clone();
        let mut stops = ret.stops.to_vec();
        let mut slowed = 0;
        let mut short = vec![];
        for run in runs.iter() {
            if duration(run, nominal, ret) >= target {
                continue;
            }
            let fixed = retraction_seconds(run, ret);
            let cap = |i: usize, scale: f64| {
                let v = nominal.moves[i].feed_mm_s;
                // A zero volumetric rate denotes travel. Never raise a
                // pre-existing flow or axis limit to the cooling floor.
                if speed[i].flow_mm3_s == 0. {
                    v
                } else {
                    (v * scale).max(floor).min(v)
                }
            };
            // Reducing a feed cannot increase any junction velocity. The
            // longer of nominal time and length/cap is a lower bound on
            // the new duration, without solving the entire plate per trial.
            let bound = |scale| {
                fixed
                    + run
                        .moves
                        .clone()
                        .map(|i| nominal.moves[i].seconds.max(limits[i].length_mm / cap(i, scale)))
                        .sum::<f64>()
            };
            let mut low = 0.;
            if bound(0.) < target {
                // A possible dwell requires a real XYZ stop. Recompute the
                // remaining delay after acceleration and braking are known.
                if self.settings.at_floor == CoolingAtFloor::Dwell {
                    stops.push(run.moves.end);
                    short.push(run);
                }
            } else {
                let mut high = 1.;
                for _ in 0..22 {
                    let mid = (low + high) * 0.5;
                    if bound(mid) >= target {
                        low = mid;
                    } else {
                        high = mid;
                    }
                }
            }
            for i in run.moves.clone() {
                let v = cap(i, low);
                slowed += usize::from(v < caps[i]);
                caps[i] = v;
            }
        }
        let mut plan = Kinematics {
            junction_deviation_um: self.junction_deviation_um,
        }
        .solve(limits, speed, &stops, Some(&caps))?;
        plan.slowed_moves = slowed;
        for run in short {
            let ms = ((target - duration(run, &plan, ret)) * 1000.).ceil() as u32;
            if ms > 0 {
                plan.waits.push((run.moves.end, ms));
            }
        }
        Ok(plan)
    }
    fn bytes(p: &KinematicPlan) -> usize {
        Kinematics::bytes(p)
    }
}

type SpeedPair = (Artifact<SpeedPlan>, Artifact<SpeedPlan>);
/// The motion of paths whose speeds were reduced for cooling before this point.
#[derive(Hash)]
pub(crate) struct Reduced {
    pub junction_deviation_um: u32,
}
impl Stage for Reduced {
    /// The speeds before and after the reduction.
    type Input = (
        Artifact<(Artifact<MotionLimits>, Artifact<SpeedPair>)>,
        Artifact<Vec<usize>>,
    );
    type Output = KinematicPlan;
    const NAME: &'static str = "Cooled motion";
    fn settings(&self) -> String {
        Kinematics { junction_deviation_um: self.junction_deviation_um }.settings()
    }
    fn run(&self, (input, stops): &Self::Input) -> Result<KinematicPlan> {
        let (limits, speeds) = &**input;
        let (printed, cooled) = &**speeds;
        let mut plan = Kinematics { junction_deviation_um: self.junction_deviation_um }
            .solve(limits, cooled, stops, None)?;
        let slower = printed.iter().zip(cooled.iter()).filter(|(printed, cooled)| {
            cooled.flow_mm3_s > 0. && cooled.actual_mm_s < printed.actual_mm_s
        });
        plan.slowed_moves = slower.count();
        Ok(plan)
    }
    fn bytes(p: &KinematicPlan) -> usize {
        Kinematics::bytes(p)
    }
}

/// Keep the timing reduction separate so fan edits never scan the motion body.
#[derive(Clone, Debug, Hash)]
pub struct LayerTime {
    pub run: LayerRun,
    /// Before the slowdown. None if Studio's algorithms decided on it by durations of their own.
    pub nominal_ms: Option<u64>,
    pub duration_ms: u64,
    pub dwell_ms: u32,
}
#[derive(Hash)]
pub(crate) struct LayerTimes;
impl Stage for LayerTimes {
    /// The motion before the slowdown comes only with an order that has one of its own.
    type Input = (
        Artifact<(Artifact<Vec<LayerRun>>, Artifact<Vec<Artifact<KinematicPlan>>>)>,
        Artifact<(Artifact<KinematicPlan>, Artifact<RetractionPlan>)>,
    );
    type Output = Vec<LayerTime>;
    const NAME: &'static str = "Layer times";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "After slowdown · includes retractions and cooling waits".into()
    }
    fn run(&self, input: &Self::Input) -> Result<Self::Output> {
        let (runs, nominal) = &*input.0;
        let (motion, ret) = &*input.1;
        let nominal = nominal.first();
        let same = nominal.is_some_and(|nominal| nominal.fingerprint() == motion.fingerprint());
        let mut waits = motion.waits.iter().peekable();
        Ok(runs
            .iter()
            .map(|run| {
                let dwell_ms = waits
                    .next_if(|(end, _)| *end == run.moves.end)
                    .map_or(0, |&(_, ms)| ms);
                let ms = |motion| (duration(run, motion, ret) * 1000.).round() as u64;
                let nominal_ms = nominal.map(|nominal| ms(nominal));
                let moving_ms = nominal_ms.filter(|_| same).unwrap_or_else(|| ms(motion));
                LayerTime {
                    run: run.clone(),
                    nominal_ms,
                    duration_ms: moving_ms + u64::from(dwell_ms),
                    dwell_ms,
                }
            })
            .collect())
    }
    fn bytes(p: &Self::Output) -> usize {
        p.capacity() * size_of::<LayerTime>()
    }
}

/// When the part fan changes, next to what else the printer does as a layer starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Moment {
    /// Before the auxiliary fan and the temperatures.
    Start,
    BeforeTemperatures,
    /// Anywhere later.
    Layer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FanTurn {
    pub before_move: usize,
    pub percent: u32,
    pub moment: Moment,
}

/// The part fan of a layer that Studio wrote.
#[derive(Hash)]
pub(crate) struct LayerFan {
    /// Studio's number of the layer.
    pub number: u32,
    pub percent: u32,
    pub turns: Vec<FanTurn>,
}

#[derive(Clone, Debug, Hash)]
pub struct LayerControl {
    pub run: LayerRun,
    /// Apart from overhangs, where the fan may be faster.
    pub fan_percent: u32,
    /// Every change of the part fan, in order.
    pub fan_turns: Vec<FanTurn>,
    pub auxiliary_percent: Option<u32>,
    /// Unmet target after slowdown and any dwell. This is diagnostic only.
    pub shortfall_ms: u32,
    pub dwell_ms: u32,
}

#[derive(Hash)]
pub struct CoolingPlan {
    pub controls: Vec<LayerControl>,
}
impl CoolingPlan {
    pub fn index_at(&self, movement: usize) -> Option<usize> {
        let i = self.controls.partition_point(|c| c.run.moves.end <= movement);
        (i < self.controls.len()).then_some(i)
    }
}

/// As Studio's cooling expects it, without accelerations.
#[derive(Clone, Copy)]
pub(crate) struct Seconds(pub f32);
impl std::hash::Hash for Seconds {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        let Self(seconds) = self;
        seconds.to_bits().hash(h);
    }
}

impl FanSettings {
    pub(crate) fn description(&self) -> String {
        let mut settings = format!(
            "First {} layers {}% · regular {}–{}%",
            self.first_layers, self.first_percent, self.min_percent, self.max_percent
        );
        if self.full_layer > self.first_layers + 1 {
            write!(settings, " from layer {}", self.full_layer).expect("text");
        }
        if !self.keeps_running {
            settings.push_str(" · off on slow layers");
        }
        settings
    }

    pub(crate) fn checked(self) -> Result<Self> {
        let overhang = self.overhang.map_or(0, |overhang| overhang.percent);
        let speeds = [self.first_percent, self.min_percent, self.max_percent, overhang];
        if speeds.iter().any(|&percent| percent > 100) {
            return Err("Part fan must be between 0 and 100%".into());
        }
        Ok(self)
    }

    /// `full_fan_ms` is for the shortest layers.
    pub(crate) fn of_studio(&self, full_fan_ms: u32) -> studio::cooling::Fan {
        let seconds = |ms: u32| (f64::from(ms) / 1000.) as f32;
        studio::cooling::Fan {
            first_layers: self.first_layers,
            first: self.first_percent,
            full_layer: self.full_layer,
            slowest: self.min_percent,
            fastest: self.max_percent,
            keeps_running: self.keeps_running,
            short: seconds(full_fan_ms),
            long: seconds(self.threshold_ms),
            overhang: self.overhang.map_or(0, |overhang| overhang.percent),
            lead: self.overhang.map_or(0., |overhang| seconds(overhang.lead_ms)),
        }
    }

    /// The curve is driven by the uncooled layer time. A wait or extra acceleration after
    /// reducing feeds must not turn the fan back down.
    fn percent(&self, layer: usize, layer_ms: u64, full_fan_ms: u32) -> u32 {
        let min = if self.keeps_running { self.min_percent.min(self.max_percent) } else { 0 };
        if layer < self.first_layers as usize {
            self.first_percent
        } else if self.threshold_ms == 0 || layer_ms <= u64::from(full_fan_ms) {
            self.max_percent
        } else if layer_ms >= u64::from(self.threshold_ms) {
            min
        } else {
            let t = (layer_ms as f64 - full_fan_ms as f64) / (self.threshold_ms - full_fan_ms) as f64;
            (self.max_percent as f64 - t * self.max_percent.saturating_sub(self.min_percent) as f64).round()
                as u32
        }
    }
}

/// What the fans do on each layer.
#[derive(Hash)]
pub(crate) struct Cooling {
    /// None if Studio's own durations decide on the part fan.
    pub fan: Option<FanSettings>,
    pub auxiliary: Option<crate::AuxiliaryFanSettings>,
    /// Shorter layers have the fastest fan.
    pub full_fan_ms: u32,
    /// Whether they also slow down to take as long.
    pub slows: bool,
}
impl Stage for Cooling {
    type Input = (Artifact<Vec<LayerTime>>, Artifact<Vec<LayerFan>>);
    type Output = CoolingPlan;
    const NAME: &'static str = "Cooling";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        let fan = self.fan.map(|fan| fan.description());
        let auxiliary = self.auxiliary.map(|aux| {
            format!("Auxiliary {}% after {} layers", aux.percent, aux.off_layers)
        });
        let settings: Vec<_> = fan.into_iter().chain(auxiliary).collect();
        settings.join(" · ")
    }
    fn run(&self, (input, studio): &Self::Input) -> Result<CoolingPlan> {
        let fan = self.fan.map(FanSettings::checked).transpose()?;
        if fan.is_none() && studio.len() != input.len() {
            return Err("The fan does not know every layer".into());
        }
        if self.auxiliary.is_some_and(|aux| aux.percent.max(aux.first_percent) > 100) {
            return Err("Auxiliary fan must be between 0 and 100%".into());
        }
        let mut controls = Vec::with_capacity(input.len());
        let mut before = None;
        for (i, layer) in input.iter().enumerate() {
            let run = &layer.run;
            let (fan_percent, fan_turns) = match fan {
                Some(fan) => {
                    let ms = layer.nominal_ms.ok_or("The fan needs the time before the slowdown")?;
                    let percent = fan.percent(run.layer.0, ms, self.full_fan_ms);
                    let turn = FanTurn { before_move: run.moves.start, percent, moment: Moment::Start };
                    let changes = before.replace(percent) != Some(percent);
                    (percent, changes.then_some(turn).into_iter().collect())
                }
                None => (studio[i].percent, studio[i].turns.clone()),
            };
            controls.push(LayerControl {
                run: run.clone(),
                fan_percent,
                fan_turns,
                auxiliary_percent: self.auxiliary.map(|aux| {
                    let fan = studio::cooling::AuxiliaryFan {
                        first_layers: aux.off_layers,
                        first: aux.first_percent,
                        full_layer: aux.full_layer,
                        percent: aux.percent,
                    };
                    fan.percent(studio.get(i).map_or(run.layer.0 as u32, |fan| fan.number))
                }),
                shortfall_ms: if self.slows {
                    u64::from(self.full_fan_ms).saturating_sub(layer.duration_ms) as u32
                } else {
                    0
                },
                dwell_ms: layer.dwell_ms,
            });
        }
        Ok(CoolingPlan { controls })
    }
    fn bytes(p: &CoolingPlan) -> usize {
        let turns = |c: &LayerControl| c.fan_turns.capacity() * size_of::<FanTurn>();
        p.controls.capacity() * size_of::<LayerControl>() + p.controls.iter().map(turns).sum::<usize>()
    }
}
