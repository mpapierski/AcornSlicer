//! How long layers take after Studio's slowdown for cooling, and what the fans do then.
use crate::{
    FanSettings, KinematicPlan, LayerRun, MotionLimits, RetractionPlan, Speed, SpeedPlan,
    kinematics::Kinematics,
};
use pipeline::{Artifact, Result, Stage};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SlowdownSettings {
    /// Whether layers slow down that take less than `min_layer_ms`.
    pub enabled: bool,
    /// Shorter layers also get the fastest fan, whether they slow down or not.
    pub min_layer_ms: u32,
    /// How slow the paths may get. None has no limit.
    pub min_print_mm_s: Option<Speed>,
}
impl Default for SlowdownSettings {
    fn default() -> Self {
        Self {
            enabled: true,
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
            .solve(limits, cooled, stops)?;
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

/// Apart from the fans, so that an edit to them does not go through the moves.
#[derive(Clone, Debug, Hash)]
pub struct LayerTime {
    pub run: LayerRun,
    /// After the slowdown, with accelerations. Studio decides on it by a time without them.
    pub duration_ms: u64,
}
#[derive(Hash)]
pub(crate) struct LayerTimes;
impl Stage for LayerTimes {
    type Input = (Artifact<Vec<LayerRun>>, Artifact<(Artifact<KinematicPlan>, Artifact<RetractionPlan>)>);
    type Output = Vec<LayerTime>;
    const NAME: &'static str = "Layer times";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        "After slowdown · includes retractions".into()
    }
    fn run(&self, (runs, input): &Self::Input) -> Result<Self::Output> {
        let (motion, retractions) = &**input;
        let time = |run: &LayerRun| LayerTime {
            run: run.clone(),
            duration_ms: (duration(run, motion, retractions) * 1000.).round() as u64,
        };
        Ok(runs.iter().map(time).collect())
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
    /// What is still missing after the slowdown. Nothing waits for it.
    pub shortfall_ms: u32,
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
}

/// What the fans do on each layer.
#[derive(Hash)]
pub(crate) struct Cooling {
    pub auxiliary: Option<crate::AuxiliaryFanSettings>,
    /// Shorter layers are too short.
    pub min_layer_ms: u32,
    /// Whether they slow down to take as long.
    pub slows: bool,
}
impl Stage for Cooling {
    type Input = (Artifact<Vec<LayerTime>>, Artifact<Vec<LayerFan>>);
    type Output = CoolingPlan;
    const NAME: &'static str = "Cooling";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        let auxiliary = self.auxiliary.map(|aux| {
            format!("Auxiliary {}% after {} layers", aux.percent, aux.off_layers)
        });
        auxiliary.unwrap_or_default()
    }
    fn run(&self, (layers, fans): &Self::Input) -> Result<CoolingPlan> {
        if fans.len() != layers.len() {
            return Err("The fan does not know every layer".into());
        }
        if self.auxiliary.is_some_and(|aux| aux.percent.max(aux.first_percent) > 100) {
            return Err("Auxiliary fan must be between 0 and 100%".into());
        }
        let control = |(layer, fan): (&LayerTime, &LayerFan)| LayerControl {
            run: layer.run.clone(),
            fan_percent: fan.percent,
            fan_turns: fan.turns.clone(),
            auxiliary_percent: self.auxiliary.map(|aux| {
                let auxiliary = studio::cooling::AuxiliaryFan {
                    first_layers: aux.off_layers,
                    first: aux.first_percent,
                    full_layer: aux.full_layer,
                    percent: aux.percent,
                };
                auxiliary.percent(fan.number)
            }),
            shortfall_ms: if self.slows {
                u64::from(self.min_layer_ms).saturating_sub(layer.duration_ms) as u32
            } else {
                0
            },
        };
        Ok(CoolingPlan { controls: layers.iter().zip(fans.iter()).map(control).collect() })
    }
    fn bytes(p: &CoolingPlan) -> usize {
        let turns = |c: &LayerControl| c.fan_turns.capacity() * size_of::<FanTurn>();
        p.controls.capacity() * size_of::<LayerControl>() + p.controls.iter().map(turns).sum::<usize>()
    }
}
