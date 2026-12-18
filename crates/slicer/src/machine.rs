//! FDM planning in execution order. All dense arrays share PrintPlan's move
//! indices. Retraction adds sparse E-only commands without renumbering moves.
use crate::{Fill, KinematicPlan, Motion, MotionLimits, Move, MoveKind, Position, PrintPlan, Validation};
use pipeline::{Artifact, Result, Stage};
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MachineSettings {
    pub extrusion: ExtrusionSettings,
    pub speed: SpeedSettings,
    pub retraction: RetractionSettings,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ExtrusionSettings {
    pub filament_diameter_um: u32,
    /// Effective bead area multiplier in thousandths (1000 means 1.0).
    pub multiplier_permille: u32,
}
impl Default for ExtrusionSettings {
    fn default() -> Self {
        Self {
            filament_diameter_um: 1750,
            multiplier_permille: 1000,
        }
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct SpeedSettings {
    pub wall_mm_s: u32,
    pub infill_mm_s: u32,
    pub skin_mm_s: u32,
    pub travel_mm_s: u32,
    /// Hundredths of a cubic millimetre per second.
    pub max_flow_hundredths: u32,
}
impl Default for SpeedSettings {
    fn default() -> Self {
        Self {
            wall_mm_s: 45,
            infill_mm_s: 80,
            skin_mm_s: 35,
            travel_mm_s: 150,
            max_flow_hundredths: 1200,
        }
    }
}
impl SpeedSettings {
    pub fn max_flow_mm3_s(self) -> f64 {
        self.max_flow_hundredths as f64 / 100.
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct RetractionSettings {
    /// Zero disables retraction.
    pub distance_um: u32,
    /// Inclusive threshold for the combined XY distance of a travel.
    pub min_travel_um: u32,
    pub speed_mm_s: u32,
}
impl Default for RetractionSettings {
    fn default() -> Self {
        Self {
            distance_um: 800,
            min_travel_um: 2000,
            speed_mm_s: 30,
        }
    }
}

/// Only the feature and deposited cross-section determine the speed limit.
/// Filament diameter and move length are deliberately absent from this key.
#[derive(Clone, Copy, Debug)]
pub struct FlowDemand {
    pub kind: MoveKind,
    pub area_mm2: f64,
}
impl Hash for FlowDemand {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.kind.hash(h);
        self.area_mm2.to_bits().hash(h);
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Deposit {
    /// XYZ distance, including travel. Travel has zero deposited volume.
    pub length_mm: f64,
    pub volume_mm3: f64,
}
impl Hash for Deposit {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.length_mm.to_bits().hash(h);
        self.volume_mm3.to_bits().hash(h);
    }
}

/// Sufficient for single-tool consumption and the extrusion color scale.
#[derive(Clone, Copy, Debug, Default)]
pub struct VolumeStats {
    pub total_mm3: f64,
    pub peak_mm3: f64,
}
impl Hash for VolumeStats {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.total_mm3.to_bits().hash(h);
        self.peak_mm3.to_bits().hash(h);
    }
}

#[derive(Hash)]
pub struct ExtrusionPlan {
    pub deposits: Vec<Deposit>,
    pub demand: Artifact<Vec<FlowDemand>>,
    pub volumes: Artifact<VolumeStats>,
}

#[derive(Hash)]
pub(crate) struct Deposition {
    pub multiplier_permille: u32,
}
impl Stage for Deposition {
    type Input = PrintPlan;
    type Output = ExtrusionPlan;
    const NAME: &'static str = "Extrusion";
    fn settings(&self) -> String {
        format!("Deposited volume · ×{}", self.multiplier_permille as f64 / 1000.)
    }
    fn run(&self, plan: &PrintPlan) -> Result<ExtrusionPlan> {
        if self.multiplier_permille == 0 {
            return Err("Extrusion multiplier must be positive".into());
        }
        let mut volumes = VolumeStats::default();
        let mut correction = 0.;
        let mut deposits = Vec::with_capacity(plan.moves.len());
        let mut demand = Vec::with_capacity(plan.moves.len());
        for (from, m) in plan.segments() {
            let length_mm = xy_um(from, m.to).hypot(from[2].abs_diff(m.to[2]) as f64) / 1000.;
            // Nominal rectangular bead, consistent with the preview's line pitch.
            let area_mm2 = if m.kind == MoveKind::Travel {
                0.
            } else {
                if m.width_um <= 0 || m.height_um == 0 {
                    return Err("Extruding moves require positive width and height".into());
                }
                m.width_um as f64 * m.height_um as f64 * self.multiplier_permille as f64 / 1e9
            };
            let volume_mm3 = area_mm2 * length_mm;
            // Compensate for lost low bits when summing in execution order.
            // Reordering the same deposits should preserve the usage key.
            let total = volumes.total_mm3;
            let sum = total + volume_mm3;
            correction += if total >= volume_mm3 {
                (total - sum) + volume_mm3
            } else {
                (volume_mm3 - sum) + total
            };
            volumes.total_mm3 = sum;
            volumes.peak_mm3 = volumes.peak_mm3.max(volume_mm3);
            deposits.push(Deposit {
                length_mm,
                volume_mm3,
            });
            demand.push(FlowDemand {
                kind: m.kind,
                area_mm2,
            });
        }
        volumes.total_mm3 += correction;
        Ok(ExtrusionPlan {
            deposits,
            demand: Artifact::new(demand),
            volumes: Artifact::new(volumes),
        })
    }
    fn bytes(p: &ExtrusionPlan) -> usize {
        p.deposits.capacity() * size_of::<Deposit>()
            + p.demand.capacity() * size_of::<FlowDemand>()
            + size_of::<VolumeStats>()
    }
}

/// Converts deposits and the startup purge volume into linear E.
/// A retraction and its recovery are already lengths of filament.
#[derive(Clone, Copy, Debug)]
pub struct FilamentMapping {
    area_mm2: f64,
}
impl FilamentMapping {
    pub fn new(diameter_um: u32) -> Result<Self> {
        if diameter_um == 0 {
            return Err("Filament diameter must be positive".into());
        }
        Ok(Self {
            area_mm2: std::f64::consts::PI * (diameter_um as f64 / 2000.).powi(2),
        })
    }

    pub fn length_mm(self, volume_mm3: f64) -> f64 {
        volume_mm3 / self.area_mm2
    }
}
impl Hash for FilamentMapping {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.area_mm2.to_bits().hash(h);
    }
}

#[derive(Hash)]
pub struct FilamentPlan {
    pub mapping: Artifact<FilamentMapping>,
    pub usage: Artifact<FilamentUsage>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FilamentUsage {
    pub volume_mm3: f64,
    pub filament_mm: f64,
    pub peak_filament_mm: f64,
}
impl Hash for FilamentUsage {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.volume_mm3.to_bits().hash(h);
        self.filament_mm.to_bits().hash(h);
        self.peak_filament_mm.to_bits().hash(h);
    }
}

#[derive(Hash)]
pub(crate) struct MapFilament {
    pub diameter_um: u32,
}
impl Stage for MapFilament {
    type Input = VolumeStats;
    type Output = FilamentPlan;
    const NAME: &'static str = "Filament";
    fn settings(&self) -> String {
        format!("Ø {} mm · volume to linear E", self.diameter_um as f64 / 1000.)
    }
    fn run(&self, volumes: &VolumeStats) -> Result<FilamentPlan> {
        let mapping = FilamentMapping::new(self.diameter_um)?;
        Ok(FilamentPlan {
            mapping: Artifact::new(mapping),
            usage: Artifact::new(FilamentUsage {
                volume_mm3: volumes.total_mm3,
                filament_mm: mapping.length_mm(volumes.total_mm3),
                peak_filament_mm: mapping.length_mm(volumes.peak_mm3),
            }),
        })
    }
    fn bytes(_: &FilamentPlan) -> usize {
        size_of::<FilamentPlan>() + size_of::<FilamentMapping>() + size_of::<FilamentUsage>()
    }
}

fn xy_um(from: Position, to: Position) -> f64 {
    (from[0].abs_diff(to[0]) as f64).hypot(from[1].abs_diff(to[1]) as f64)
}

#[derive(Clone, Copy, Debug)]
pub struct Rate {
    pub requested_mm_s: u32,
    /// After volumetric flow limiting. Motion::feed_mm_s also applies axis and cooling limits.
    pub actual_mm_s: f64,
    pub flow_mm3_s: f64,
}
impl Hash for Rate {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.requested_mm_s.hash(h);
        self.actual_mm_s.to_bits().hash(h);
        self.flow_mm3_s.to_bits().hash(h);
    }
}
pub type SpeedPlan = Vec<Rate>;

impl Stage for SpeedSettings {
    type Input = Vec<FlowDemand>;
    type Output = SpeedPlan;
    const NAME: &'static str = "Speed";
    fn settings(&self) -> String {
        format!(
            "Walls {} · infill {} · skins {} · travel {} mm/s · max {} mm³/s",
            self.wall_mm_s,
            self.infill_mm_s,
            self.skin_mm_s,
            self.travel_mm_s,
            self.max_flow_mm3_s()
        )
    }
    fn run(&self, demand: &Vec<FlowDemand>) -> Result<SpeedPlan> {
        if [
            self.wall_mm_s,
            self.infill_mm_s,
            self.skin_mm_s,
            self.travel_mm_s,
            self.max_flow_hundredths,
        ]
        .contains(&0)
        {
            return Err("Speeds and maximum volumetric flow must be positive".into());
        }
        let max_flow = self.max_flow_mm3_s();
        Ok(demand
            .iter()
            .map(|d| {
                let requested_mm_s = match d.kind {
                    MoveKind::Travel => self.travel_mm_s,
                    MoveKind::Wall { .. } => self.wall_mm_s,
                    MoveKind::Line(Fill::Sparse) => self.infill_mm_s,
                    MoveKind::Line(Fill::Bottom | Fill::Top) => self.skin_mm_s,
                };
                let requested = requested_mm_s as f64;
                let (actual_mm_s, flow_mm3_s) = if requested * d.area_mm2 > max_flow {
                    (max_flow / d.area_mm2, max_flow)
                } else {
                    (requested, requested * d.area_mm2)
                };
                Rate {
                    requested_mm_s,
                    actual_mm_s,
                    flow_mm3_s,
                }
            })
            .collect())
    }
    fn bytes(p: &SpeedPlan) -> usize {
        p.capacity() * size_of::<Rate>()
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct FilamentMove {
    pub before_move: usize,
    /// Negative retracts, positive restores the same length.
    pub delta_um: i64,
    pub speed_mm_s: u32,
}
#[derive(Hash)]
pub struct RetractionPlan {
    events: Vec<FilamentMove>,
    // Kinematics only needs the indices where XYZ motion must stop.
    pub(crate) stops: Artifact<Vec<usize>>,
}
impl RetractionPlan {
    fn new(events: Vec<FilamentMove>) -> Self {
        let stops = Artifact::new(events.iter().map(|e| e.before_move).collect());
        Self { events, stops }
    }

    /// There is at most one E-only event immediately before each XYZ move.
    pub(crate) fn interleave<'a, T: 'a>(
        &'a self,
        moves: impl Iterator<Item = T> + 'a,
        filament: fn(FilamentMove) -> T,
    ) -> impl Iterator<Item = T> + 'a {
        let mut events = self.iter().copied().peekable();
        moves.enumerate().flat_map(move |(i, movement)| {
            events
                .next_if(|e| e.before_move == i)
                .map(filament)
                .into_iter()
                .chain(std::iter::once(movement))
        })
    }
}
impl std::ops::Deref for RetractionPlan {
    type Target = [FilamentMove];
    fn deref(&self) -> &Self::Target {
        &self.events
    }
}

impl Stage for RetractionSettings {
    type Input = PrintPlan;
    type Output = RetractionPlan;
    const NAME: &'static str = "Retraction";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!(
            "{} mm at {} mm/s · min XY {} mm",
            self.distance_um as f64 / 1000.,
            self.speed_mm_s,
            self.min_travel_um as f64 / 1000.
        )
    }
    fn run(&self, plan: &PrintPlan) -> Result<RetractionPlan> {
        let mut events = Vec::new();
        if self.distance_um == 0 {
            return Ok(RetractionPlan::new(events));
        }
        if self.speed_mm_s == 0 {
            return Err("Retraction speed must be positive".into());
        }
        let mut first = 0;
        let mut distance = 0.;
        for (i, (from, m)) in plan.segments().enumerate() {
            if m.kind == MoveKind::Travel {
                distance += xy_um(from, m.to);
                continue;
            }
            // One pair around the whole transition, including any Z hop.
            if first > 0 && distance > 0. && distance >= self.min_travel_um as f64 {
                let delta_um = i64::from(self.distance_um);
                events.push(FilamentMove {
                    before_move: first,
                    delta_um: -delta_um,
                    speed_mm_s: self.speed_mm_s,
                });
                events.push(FilamentMove {
                    before_move: i,
                    delta_um,
                    speed_mm_s: self.speed_mm_s,
                });
            }
            first = i + 1;
            distance = 0.;
        }
        Ok(RetractionPlan::new(events))
    }
    fn bytes(p: &RetractionPlan) -> usize {
        p.events.capacity() * size_of::<FilamentMove>() + p.stops.capacity() * size_of::<usize>()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    pub motion_seconds: f64,
    pub retraction_seconds: f64,
    pub cooling_seconds: f64,
    pub peak_speed_mm_s: f64,
    pub max_average_mm_s: f64,
    pub peak_flow_mm3_s: f64,
    pub limited_moves: usize,
}
impl Timing {
    pub fn seconds(&self) -> f64 {
        self.motion_seconds + self.retraction_seconds + self.cooling_seconds
    }
}
impl Hash for Timing {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.motion_seconds.to_bits().hash(h);
        self.retraction_seconds.to_bits().hash(h);
        self.cooling_seconds.to_bits().hash(h);
        self.peak_speed_mm_s.to_bits().hash(h);
        self.max_average_mm_s.to_bits().hash(h);
        self.peak_flow_mm3_s.to_bits().hash(h);
        self.limited_moves.hash(h);
    }
}

#[derive(Hash)]
pub(crate) struct EstimateTime;
impl Stage for EstimateTime {
    type Input = (
        Artifact<(Artifact<ExtrusionPlan>, Artifact<KinematicPlan>)>,
        Artifact<RetractionPlan>,
    );
    type Output = Timing;
    const NAME: &'static str = "Timing";
    fn settings(&self) -> String {
        "XYZ · retract and prime · cooling waits".into()
    }
    fn run(&self, input: &Self::Input) -> Result<Timing> {
        let (extrusion, kinematics) = &*input.0;
        let mut result = Timing {
            motion_seconds: kinematics.totals.seconds,
            peak_speed_mm_s: kinematics.totals.peak_mm_s,
            limited_moves: kinematics.flow_limited,
            cooling_seconds: kinematics.waits.iter().map(|(_, ms)| *ms as f64 / 1000.).sum(),
            ..Default::default()
        };
        for (i, (d, motion)) in extrusion.deposits.iter().zip(&kinematics.moves).enumerate() {
            result.max_average_mm_s = result.max_average_mm_s.max(d.length_mm / motion.seconds);
            result.peak_flow_mm3_s = result
                .peak_flow_mm3_s
                .max(motion.peak_mm_s * extrusion.demand[i].area_mm2);
        }
        for e in input.1.iter() {
            result.retraction_seconds += e.delta_um.unsigned_abs() as f64 / 1000. / e.speed_mm_s as f64;
        }
        Ok(result)
    }
    fn bytes(_: &Timing) -> usize {
        size_of::<Timing>()
    }
}

/// Constant-size summary of the independent time and consumption branches.
#[derive(Debug, Default)]
pub struct Estimate {
    pub timing: Timing,
    pub volume_mm3: f64,
    pub filament_mm: f64,
    pub peak_filament_mm: f64,
}
impl std::ops::Deref for Estimate {
    type Target = Timing;
    fn deref(&self) -> &Timing {
        &self.timing
    }
}
impl Hash for Estimate {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.timing.hash(h);
        self.volume_mm3.to_bits().hash(h);
        self.filament_mm.to_bits().hash(h);
        self.peak_filament_mm.to_bits().hash(h);
    }
}

#[derive(Hash)]
pub(crate) struct EstimatePrint;
impl Stage for EstimatePrint {
    type Input = (Artifact<Timing>, Artifact<FilamentUsage>);
    type Output = Estimate;
    const NAME: &'static str = "Estimate";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        "Combine time and material totals".into()
    }
    fn run(&self, (timing, usage): &Self::Input) -> Result<Estimate> {
        Ok(Estimate {
            timing: **timing,
            volume_mm3: usage.volume_mm3,
            filament_mm: usage.filament_mm,
            peak_filament_mm: usage.peak_filament_mm,
        })
    }
    fn bytes(_: &Estimate) -> usize {
        size_of::<Estimate>()
    }
}

/// Resolved plate motion for preview and analysis.
/// The original geometric plan stays independently addressable and cacheable.
pub struct MachinePlan {
    pub print: Artifact<PrintPlan>,
    pub extrusion: Artifact<ExtrusionPlan>,
    pub filament: Artifact<FilamentPlan>,
    pub speed: Artifact<SpeedPlan>,
    pub retraction: Artifact<RetractionPlan>,
    pub limits: Artifact<MotionLimits>,
    pub kinematics: Artifact<KinematicPlan>,
    pub validation: Artifact<Validation>,
}
pub enum MachineStep<'a> {
    Filament(FilamentMove),
    Motion {
        from: Position,
        movement: &'a Move,
        deposit: Deposit,
        /// Linear feed for inspection, resolved from the volumetric deposit.
        filament_mm: f64,
        /// Feature request after flow limiting, before axis constraints.
        rate: Rate,
        /// Use motion.feed_mm_s as the commanded feed ceiling.
        motion: Motion,
    },
}
impl MachinePlan {
    pub fn filament_mm(&self, index: usize) -> f64 {
        self.filament
            .mapping
            .length_mm(self.extrusion.deposits[index].volume_mm3)
    }

    /// Interleave each optional filament command immediately before its
    /// geometric move without allocating a second copy of the toolpath.
    pub fn steps(&self) -> impl Iterator<Item = MachineStep<'_>> {
        let moves = self
            .print
            .segments()
            .enumerate()
            .map(move |(i, (from, movement))| MachineStep::Motion {
                from,
                movement,
                deposit: self.extrusion.deposits[i],
                filament_mm: self.filament_mm(i),
                rate: self.speed[i],
                motion: self.kinematics.moves[i],
            });
        self.retraction.interleave(moves, MachineStep::Filament)
    }
}
