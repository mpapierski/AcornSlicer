//! Two acyclic passes. First compute uncooled kinematics. Then reduce
//! extrusion ceilings, re-solve junctions, and account for any residual wait.
use crate::{
    FanSettings, KinematicPlan, LayerRun, MotionLimits, RetractionPlan, SpeedPlan, kinematics::Kinematics,
};
use pipeline::{Artifact, Result, Stage};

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
    pub at_floor: CoolingAtFloor,
    pub min_layer_ms: u32,
    pub min_print_mm_s: u32,
}
impl Default for SlowdownSettings {
    fn default() -> Self {
        Self {
            at_floor: CoolingAtFloor::Dwell,
            min_layer_ms: 0,
            min_print_mm_s: 10,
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
            self.settings.min_print_mm_s,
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
        let floor = self.settings.min_print_mm_s as f64;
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
    pub nominal_ms: u64,
    pub duration_ms: u64,
    pub dwell_ms: u32,
}
#[derive(Hash)]
pub(crate) struct LayerTimes;
impl Stage for LayerTimes {
    type Input = (
        Artifact<LayerMotion>,
        Artifact<(Artifact<KinematicPlan>, Artifact<RetractionPlan>)>,
    );
    type Output = Vec<LayerTime>;
    const NAME: &'static str = "Layer times";
    fn settings(&self) -> String {
        "Before and after slowdown · includes retractions and cooling waits".into()
    }
    fn run(&self, input: &Self::Input) -> Result<Self::Output> {
        let (runs, nominal) = &*input.0;
        let (motion, ret) = &*input.1;
        let same = nominal.fingerprint() == motion.fingerprint();
        let mut waits = motion.waits.iter().peekable();
        Ok(runs
            .iter()
            .map(|run| {
                let dwell_ms = waits
                    .next_if(|(end, _)| *end == run.moves.end)
                    .map_or(0, |&(_, ms)| ms);
                let nominal_ms = (duration(run, nominal, ret) * 1000.).round() as u64;
                let moving_ms = if same {
                    nominal_ms
                } else {
                    (duration(run, motion, ret) * 1000.).round() as u64
                };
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

#[derive(Clone, Debug, Hash)]
pub struct LayerControl {
    pub run: LayerRun,
    pub fan_percent: u32,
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
        self.0.to_bits().hash(h);
    }
}

#[derive(Hash)]
pub(crate) struct Cooling {
    pub fan: FanSettings,
    pub auxiliary: Option<crate::AuxiliaryFanSettings>,
    pub full_fan_ms: u32,
}
impl Stage for Cooling {
    /// Studio's own durations, if there are any, decide on its fans.
    type Input = (Artifact<Vec<LayerTime>>, Artifact<Vec<Seconds>>);
    type Output = CoolingPlan;
    const NAME: &'static str = "Cooling";
    fn settings(&self) -> String {
        let f = self.fan;
        let mut settings = format!(
            "First {} layers {}% · regular {}–{}%",
            f.first_layers, f.first_percent, f.min_percent, f.max_percent
        );
        if let Some(aux) = self.auxiliary {
            settings.push_str(&format!(
                " · auxiliary {}% after {} layers",
                aux.percent, aux.off_layers
            ));
        }
        settings
    }
    fn run(&self, (input, studio): &Self::Input) -> Result<CoolingPlan> {
        let f = self.fan;
        let studio_fan = studio::cooling::Fan {
            slowest: f.min_percent.min(f.max_percent),
            fastest: f.max_percent,
            short: self.full_fan_ms as f32 / 1000.,
            long: f.threshold_ms as f32 / 1000.,
        };
        if f.first_percent > 100 || f.min_percent > 100 || f.max_percent > 100 {
            return Err("Part fan must be between 0 and 100%".into());
        }
        if self.auxiliary.is_some_and(|aux| aux.percent > 100) {
            return Err("Auxiliary fan must be between 0 and 100%".into());
        }
        let mut controls = Vec::with_capacity(input.len());
        // Drive the curve from the uncooled layer time. A wait or extra
        // acceleration after reducing feeds must not turn the fan back down.
        for (i, layer) in input.iter().enumerate() {
            let run = &layer.run;
            let ms = layer.nominal_ms;
            let fan_percent = if run.layer.0 < (f.first_layers as usize) {
                f.first_percent
            } else if let Some(Seconds(seconds)) = studio.get(i) {
                studio_fan.percent(*seconds)
            } else if f.threshold_ms == 0 || ms <= u64::from(self.full_fan_ms) {
                f.max_percent
            } else if ms >= u64::from(f.threshold_ms) {
                f.min_percent.min(f.max_percent)
            } else {
                let t = (ms as f64 - self.full_fan_ms as f64) / (f.threshold_ms - self.full_fan_ms) as f64;
                (f.max_percent as f64 - t * f.max_percent.saturating_sub(f.min_percent) as f64).round()
                    as u32
            };
            controls.push(LayerControl {
                run: run.clone(),
                fan_percent,
                auxiliary_percent: self.auxiliary.map(|aux| {
                    if run.layer.0 < (aux.off_layers as usize) {
                        0
                    } else {
                        aux.percent
                    }
                }),
                shortfall_ms: u64::from(self.full_fan_ms).saturating_sub(layer.duration_ms) as u32,
                dwell_ms: layer.dwell_ms,
            });
        }
        Ok(CoolingPlan { controls })
    }
    fn bytes(p: &CoolingPlan) -> usize {
        p.controls.capacity() * size_of::<LayerControl>()
    }
}
