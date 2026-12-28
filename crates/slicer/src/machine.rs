//! FDM planning in execution order. All dense arrays share PrintPlan's move
//! indices. Retraction adds sparse E-only commands without renumbering moves.
use crate::{
    BeadShape, Fill, KinematicPlan, Motion, MotionLimits, Move, MoveKind, Position, PrintPlan,
    Validation,
};
use pipeline::{Artifact, Port, Result, Stage};
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MachineSettings {
    pub extrusion: ExtrusionSettings,
    pub speed: SpeedSettings,
    pub retraction: RetractionSettings,
}

/// A speed in thousandths of mm/s. Presets have no finer ones, so `mm_s()` is exactly the number
/// that Studio reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Speed(u32);

impl Speed {
    pub const ZERO: Self = Self(0);

    pub const fn new(mm_s: u32) -> Self {
        Self(mm_s * 1000)
    }
    pub const fn from_thousandths(thousandths: u32) -> Self {
        Self(thousandths)
    }
    pub fn mm_s(self) -> f64 {
        f64::from(self.0) / 1000.
    }
}
impl std::fmt::Display for Speed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.mm_s().fmt(f)
    }
}

/// The speed of paths that may print like others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OwnSpeed {
    /// Outer walls for the other walls, and solid infill for top surfaces.
    #[default]
    Shared,
    At(Speed),
    /// As fast as the filament flows.
    FlowLimit,
}
impl OwnSpeed {
    /// In mm/s. Zero stands for the limit of the flow, as in Studio.
    pub(crate) fn or(self, shared: Speed) -> f64 {
        match self {
            Self::Shared => shared.mm_s(),
            Self::At(speed) => speed.mm_s(),
            Self::FlowLimit => 0.,
        }
    }
    pub(crate) fn set(self) -> Option<Speed> {
        if let Self::At(speed) = self { Some(speed) } else { None }
    }
    fn describe(self, shared: Speed) -> String {
        match self {
            Self::FlowLimit => "as the filament flows".into(),
            _ => self.or(shared).to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ExtrusionSettings {
    pub filament_diameter_nm: u32,
    /// How much more filament than the paths hold, in ten-thousandths.
    pub multiplier_bp: u32,
}
impl ExtrusionSettings {
    pub(crate) fn multiplier(&self) -> f64 {
        f64::from(self.multiplier_bp) / 10_000.
    }
}
impl Default for ExtrusionSettings {
    fn default() -> Self {
        Self {
            filament_diameter_nm: 1_750_000,
            multiplier_bp: 10_000,
        }
    }
}

/// `FloatOrPercent`: a speed that can follow another one.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum SpeedOrPercent {
    /// In hundredths of a percent.
    Percent(u32),
    Absolute(Speed),
}
impl SpeedOrPercent {
    pub const fn percent(whole: u32) -> Self {
        Self::Percent(whole * 100)
    }
    /// `get_abs_value()`, in mm/s.
    pub fn resolve(self, of: Speed) -> f64 {
        match self {
            Self::Percent(n) => of.mm_s() * (f64::from(n) / 100.) / 100.,
            Self::Absolute(speed) => speed.mm_s(),
        }
    }
}
impl std::fmt::Display for SpeedOrPercent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Percent(n) => write!(f, "{}%", f64::from(*n) / 100.),
            Self::Absolute(speed) => write!(f, "{speed}"),
        }
    }
}
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct SpeedSettings {
    /// Of narrow solid infill that thickens walls. A percentage is of the solid infill.
    pub vertical_shell: SpeedOrPercent,
    pub wall_mm_s: Speed,
    pub inner_wall_mm_s: OwnSpeed,
    /// Walls of small loops are not faster. A percentage is of the outer walls, and zero is no
    /// limit.
    pub small_loop: SpeedOrPercent,
    /// Loops as long as a circle with this radius are small, and shorter ones.
    pub small_loop_um: u32,
    pub first_layer_mm_s: Option<Speed>,
    pub first_fill_mm_s: Option<Speed>,
    pub infill_mm_s: Speed,
    /// Zero disables Classic gap fill.
    pub gap_mm_s: Speed,
    /// Solid infill, and bottoms above the bed.
    pub skin_mm_s: Speed,
    pub top_mm_s: OwnSpeed,
    pub bridge_mm_s: Speed,
    /// Process speed controls for the four partial overhang bands.
    /// A zero entry inherits the ordinary wall speed.
    pub overhang_bands_mm_s: [Speed; 4],
    /// No-contact speed. None disables wall slowdown and splitting.
    pub overhang_wall_mm_s: Option<Speed>,
    pub travel_mm_s: Speed,
    /// Thousandths of a cubic millimetre per second.
    pub max_flow_milli: u32,
    /// How fast a wall may speed up after an overhang: thousandths of mm/s for each square
    /// millimetre behind it. Zero changes the speed at once.
    pub smooth_coefficient_milli: u32,
}
impl Default for SpeedSettings {
    fn default() -> Self {
        Self {
            wall_mm_s: Speed::new(45),
            inner_wall_mm_s: OwnSpeed::Shared,
            small_loop: SpeedOrPercent::Absolute(Speed::new(23)),
            small_loop_um: 0,
            first_layer_mm_s: None,
            first_fill_mm_s: None,
            infill_mm_s: Speed::new(80),
            gap_mm_s: Speed::new(80),
            skin_mm_s: Speed::new(35),
            top_mm_s: OwnSpeed::Shared,
            vertical_shell: SpeedOrPercent::Absolute(Speed::new(28)),
            bridge_mm_s: Speed::new(25),
            overhang_wall_mm_s: None,
            overhang_bands_mm_s: [Speed::ZERO; 4],
            travel_mm_s: Speed::new(150),
            max_flow_milli: 12_000,
            smooth_coefficient_milli: 0,
        }
    }
}
impl SpeedSettings {
    /// In mm/s.
    pub(crate) fn requested(self, d: &FlowDemand) -> f64 {
        let mut regular = match d.kind {
            MoveKind::Travel => return self.travel_mm_s.mm_s(),
            MoveKind::Wall { depth: 0 } | MoveKind::OverhangWall { depth: 0, .. } => {
                self.wall_mm_s.mm_s()
            }
            MoveKind::Wall { .. } | MoveKind::OverhangWall { .. } => {
                self.inner_wall_mm_s.or(self.wall_mm_s)
            }
            MoveKind::Line(Fill::Bridge | Fill::InternalBridge) => self.bridge_mm_s.mm_s(),
            // Only used where the first layer has no speed of its own.
            MoveKind::Line(Fill::Brim) => self.wall_mm_s.mm_s(),
            MoveKind::Line(Fill::Gap) => self.gap_mm_s.mm_s(),
            MoveKind::Line(Fill::ThinWall) => self.wall_mm_s.mm_s(),
            MoveKind::Line(Fill::Sparse) => self.infill_mm_s.mm_s(),
            MoveKind::Line(Fill::Top) => self.top_mm_s.or(self.skin_mm_s),
            MoveKind::Line(Fill::Bottom | Fill::Solid) => self.skin_mm_s.mm_s(),
            MoveKind::Line(Fill::VerticalShell) => self.vertical_shell.resolve(self.skin_mm_s),
            MoveKind::Line(Fill::FloatingShell) => self.bridge_mm_s.mm_s(),
        };
        if regular == 0. {
            regular = self.max_flow_mm3_s() / d.area_mm2;
        }
        // Only bottom surfaces touching the bed get the faster fill setting.
        let first = match d.kind {
            _ if !d.first_layer => None,
            MoveKind::Line(Fill::Bottom) => self.first_fill_mm_s.or(self.first_layer_mm_s),
            _ => self.first_layer_mm_s,
        };
        first.map_or(regular, Speed::mm_s)
    }

    pub fn max_flow_mm3_s(self) -> f64 {
        f64::from(self.max_flow_milli) / 1000.
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct RetractionSettings {
    /// Zero disables retraction.
    pub distance_um: u32,
    /// Inclusive threshold for the combined XY distance of a travel.
    pub min_travel_um: u32,
    /// Retract across a change in print Z even for a short or pure Z move.
    pub on_layer_change: bool,
    pub speed_mm_s: u32,
    /// How fast the filament comes back. None is as fast as it was pulled.
    pub deretract_mm_s: Option<u32>,
}
impl RetractionSettings {
    /// `deretract_speed()`
    pub fn deretract_speed(&self) -> u32 {
        self.deretract_mm_s.unwrap_or(self.speed_mm_s)
    }
}
impl Default for RetractionSettings {
    fn default() -> Self {
        Self {
            distance_um: 800,
            min_travel_um: 2000,
            on_layer_change: false,
            speed_mm_s: 30,
            deretract_mm_s: None,
        }
    }
}

/// Requested speed depends on the feature and contact layer. Flow depends on bead area.
/// Filament diameter and move length are deliberately absent from this key.
#[derive(Clone, Copy, Debug)]
pub struct FlowDemand {
    pub kind: MoveKind,
    pub area_mm2: f64,
    pub first_layer: bool,
}
impl Hash for FlowDemand {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { kind, area_mm2, first_layer } = *self;
        (kind, area_mm2.to_bits(), first_layer).hash(h);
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
        let Self { length_mm, volume_mm3 } = *self;
        [length_mm, volume_mm3].map(f64::to_bits).hash(h);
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
        let Self { total_mm3, peak_mm3 } = *self;
        [total_mm3, peak_mm3].map(f64::to_bits).hash(h);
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
    pub external: crate::bridge::ExternalFlow,
    pub shape: BeadShape,
    pub multiplier_bp: u32,
}
impl Stage for Deposition {
    type Input = crate::fitted::FlowGeometry;
    type Output = ExtrusionPlan;
    const NAME: &'static str = "Extrusion";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        format!(
            "{:?} bead · ×{}",
            self.shape,
            f64::from(self.multiplier_bp) / 10_000.
        )
    }
    fn run(&self, (plan, fits): &Self::Input) -> Result<ExtrusionPlan> {
        let mut sections = crate::fitted::Sections::new(fits);
        if self.multiplier_bp == 0 {
            return Err("Extrusion multiplier must be positive".into());
        }
        let mut volumes = VolumeStats::default();
        let mut correction = 0.;
        let mut deposits = Vec::with_capacity(plan.moves.len());
        let mut demand = Vec::with_capacity(plan.moves.len());
        for (from, m) in plan.segments() {
            let length_mm = xy_um(from, m.to).hypot(from[2].abs_diff(m.to[2]) as f64) / 1000.;
            use crate::bridge::ExternalFlow;
            let multiplier = f64::from(self.multiplier_bp) / 10_000.;
            let section = sections.next(m, self.shape, self.external)?;
            let (fitted, exact) = match section {
                crate::fitted::Section::Bead(fitted) => (fitted, None),
                crate::fitted::Section::Exact(strand) => (None, Some(strand)),
            };
            let strand = match m.kind {
                MoveKind::Line(Fill::InternalBridge) => ExternalFlow::Round,
                MoveKind::Line(Fill::Bridge) | MoveKind::OverhangWall { .. } => self.external,
                _ => ExternalFlow::Thin(1000),
            };
            let area_mm2 = if m.kind == MoveKind::Travel {
                0.
            } else if let Some(strand) = exact {
                strand.mm3_per_mm * multiplier
            } else if matches!(m.kind, MoveKind::Line(Fill::Brim | Fill::Gap | Fill::ThinWall)) {
                // Studio Flow::mm3_per_mm uses height × centre spacing.
                // A medial-axis taper can be narrower than the layer. The
                // minimum nominal line width still applies to fixed tracks.
                let pitch = self.shape.spacing_um(m.width_um, m.height_um);
                if pitch <= 0. || m.height_um == 0 {
                    return Err(
                        "Variable-width extrusion requires positive spacing and height".into(),
                    );
                }
                pitch * f64::from(m.height_um) / 1e6 * multiplier
            } else {
                let area = match strand {
                    ExternalFlow::Round => {
                        let diameter = fitted.map_or(m.width_um as f64 / 1000., |d| d.width);
                        std::f64::consts::FRAC_PI_4 * diameter.powi(2)
                    }
                    ExternalFlow::Thin(ratio) => {
                        let width = match m.kind {
                            MoveKind::OverhangWall { nominal_um, .. } => i64::from(nominal_um),
                            _ => m.width_um,
                        };
                        let supported = match (self.shape, fitted) {
                            (_, None) => self.shape.area_mm2(width, m.height_um)?,
                            (BeadShape::Rectangular, Some(d)) => d.width * d.height,
                            (BeadShape::Rounded, Some(d)) => {
                                let area = d.height
                                    * (d.width - d.height * (1. - std::f64::consts::FRAC_PI_4));
                                f64::from(area as f32)
                            }
                        };
                        supported * (f64::from(ratio) / 1000.)
                    }
                };
                area * multiplier
            };
            let volume_mm3 =
                exact.map_or(area_mm2 * length_mm, |strand| strand.volume_mm3 * multiplier);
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
                first_layer: m.layer.0 == 0,
                area_mm2,
            });
        }
        if !sections.is_finished() {
            return Err("Extra extrusion fit".into());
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
    pub fn new(diameter_nm: u32) -> Result<Self> {
        if diameter_nm == 0 {
            return Err("Filament diameter must be positive".into());
        }
        // `Extruder::filament_crossection()`
        let diameter = f64::from(diameter_nm) / 1e6;
        Ok(Self { area_mm2: diameter * diameter * 0.25 * std::f64::consts::PI })
    }

    pub fn length_mm(self, volume_mm3: f64) -> f64 {
        volume_mm3 / self.area_mm2
    }
}
impl Hash for FilamentMapping {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { area_mm2 } = self;
        area_mm2.to_bits().hash(h);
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
        let Self { volume_mm3, filament_mm, peak_filament_mm } = *self;
        [volume_mm3, filament_mm, peak_filament_mm].map(f64::to_bits).hash(h);
    }
}

#[derive(Hash)]
pub(crate) struct MapFilament {
    pub diameter_nm: u32,
}
impl Stage for MapFilament {
    type Input = VolumeStats;
    type Output = FilamentPlan;
    const NAME: &'static str = "Filament";
    fn settings(&self) -> String {
        format!("Ø {} mm · volume to linear E", f64::from(self.diameter_nm) / 1e6)
    }
    fn run(&self, volumes: &VolumeStats) -> Result<FilamentPlan> {
        let mapping = FilamentMapping::new(self.diameter_nm)?;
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

pub(crate) fn xy_um(from: Position, to: Position) -> f64 {
    (from[0].abs_diff(to[0]) as f64).hypot(from[1].abs_diff(to[1]) as f64)
}

#[derive(Clone, Copy, Debug)]
pub struct Rate {
    pub requested_mm_s: f64,
    /// After volumetric flow or coordinated wipe limiting. Motion::feed_mm_s also applies axis and cooling limits.
    pub actual_mm_s: f64,
    pub flow_mm3_s: f64,
}
impl Hash for Rate {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { requested_mm_s, actual_mm_s, flow_mm3_s } = *self;
        [requested_mm_s, actual_mm_s, flow_mm3_s].map(f64::to_bits).hash(h);
    }
}
pub type SpeedPlan = Vec<Rate>;

impl Stage for SpeedSettings {
    type Input = Vec<FlowDemand>;
    type Output = SpeedPlan;
    const NAME: &'static str = "Speed";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        let auto = |speed: Option<Speed>| speed.map_or_else(|| "auto".to_owned(), |v| v.to_string());
        format!(
            "First layer {} · first bottom {} · outer {} · inner {} · infill {} · gaps {} · skins {} · top {} · vertical shells {} · bridges {} · wall bands {} · unsupported walls {} · travel {} mm/s · max {} mm³/s",
            auto(self.first_layer_mm_s),
            auto(self.first_fill_mm_s),
            self.wall_mm_s,
            self.inner_wall_mm_s.describe(self.wall_mm_s),
            self.infill_mm_s,
            self.gap_mm_s,
            self.skin_mm_s,
            self.top_mm_s.describe(self.skin_mm_s),
            self.vertical_shell,
            self.bridge_mm_s,
            self.overhang_bands_mm_s.map(|speed| speed.to_string()).join("/"),
            self.overhang_wall_mm_s
                .map_or_else(|| "off".to_owned(), |v| v.to_string()),
            self.travel_mm_s,
            self.max_flow_mm3_s()
        )
    }
    fn run(&self, demand: &Self::Input) -> Result<SpeedPlan> {
        if self.overhang_wall_mm_s.is_some() {
            return Err("Wall slowdown requires contact indices".into());
        }
        self.rates(demand, &[])
    }
    fn bytes(p: &SpeedPlan) -> usize {
        p.capacity() * size_of::<Rate>()
    }
}

#[derive(Hash)]
pub(crate) struct FeatureRates(pub SpeedSettings);
impl Stage for FeatureRates {
    type Input = (
        Artifact<(Artifact<Vec<FlowDemand>>, Artifact<Vec<crate::WallChange>>)>,
        Artifact<Vec<usize>>,
    );
    type Output = SpeedPlan;
    const NAME: &'static str = SpeedSettings::NAME;
    const VERSION: u32 = SpeedSettings::VERSION;
    fn settings(&self) -> String {
        self.0.settings()
    }
    fn run(&self, (features, links): &Self::Input) -> Result<SpeedPlan> {
        let (demand, overhangs) = &**features;
        let mut rates = self.0.rates(demand, overhangs)?;
        slow_links(&mut rates, demand, links)?;
        Ok(rates)
    }
    fn bytes(p: &SpeedPlan) -> usize {
        SpeedSettings::bytes(p)
    }
}

/// GCode::extrude_multi_path keeps the top feed on zero-flow
/// legs. Honor both neighbouring flow caps and the travel limit.
fn slow_links(rates: &mut SpeedPlan, demand: &[FlowDemand], links: &[usize]) -> Result<()> {
    for &i in links {
        let Some([a, leg, b]) = i
            .checked_sub(1)
            .and_then(|j| demand.get(j..))
            .and_then(|slice| slice.first_chunk::<3>())
        else {
            return Err("Missing row around top link".into());
        };
        if a.kind != MoveKind::Line(Fill::Top)
            || b.kind != a.kind
            || leg.kind != MoveKind::Travel
            || leg.area_mm2 != 0.
        {
            return Err("Invalid zero-flow top link".into());
        }
        let (before, after) = (rates[i - 1], rates[i + 1]);
        let link = &mut rates[i];
        link.requested_mm_s = link
            .requested_mm_s
            .min(before.requested_mm_s)
            .min(after.requested_mm_s);
        link.actual_mm_s = link
            .actual_mm_s
            .min(before.actual_mm_s)
            .min(after.actual_mm_s);
    }
    Ok(())
}

impl SpeedSettings {
    fn rates(&self, demand: &[FlowDemand], overhangs: &[crate::WallChange]) -> Result<SpeedPlan> {
        let speeds = [
            self.wall_mm_s,
            self.first_layer_mm_s.unwrap_or(self.wall_mm_s),
            self.first_fill_mm_s.unwrap_or(self.skin_mm_s),
            self.infill_mm_s,
            self.skin_mm_s,
            self.bridge_mm_s,
            self.overhang_wall_mm_s.unwrap_or(self.wall_mm_s),
            self.travel_mm_s,
        ];
        let shell = self.vertical_shell.resolve(self.skin_mm_s);
        if speeds.contains(&Speed::ZERO) || shell == 0. || self.max_flow_milli == 0 {
            return Err("Speeds and maximum volumetric flow must be positive".into());
        }
        let max_flow = self.max_flow_mm3_s();
        let mut walls = overhangs.iter().copied().peekable();
        Ok(demand
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let mut requested = self.requested(d);
                if let Some(cap) = self.overhang_wall_mm_s
                    && let Some(wall) = walls.next_if(|w| w.index == i)
                {
                    requested =
                        wall.band.request(requested, self.overhang_bands_mm_s, cap, self.bridge_mm_s);
                }
                let (actual_mm_s, flow_mm3_s) = if requested * d.area_mm2 > max_flow {
                    (max_flow / d.area_mm2, max_flow)
                } else {
                    (requested, requested * d.area_mm2)
                };
                Rate {
                    requested_mm_s: requested,
                    actual_mm_s,
                    flow_mm3_s,
                }
            })
            .collect())
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct FilamentMove {
    pub before_move: usize,
    /// Negative retracts, positive restores the same length.
    pub delta_nm: i64,
    pub speed_mm_s: u32,
}
impl FilamentMove {
    pub(crate) fn seconds(&self) -> f64 {
        self.delta_nm.unsigned_abs() as f64 / 1e6 / self.speed_mm_s as f64
    }
}
#[derive(Hash)]
pub struct RetractionPlan {
    events: Vec<FilamentMove>,
    pub wipes: Artifact<Vec<crate::WipeMove>>,
    /// Indices of internal fill travels that would otherwise retract.
    pub skipped: Vec<usize>,
    // Kinematics only needs the indices where XYZ motion must stop.
    pub(crate) stops: Artifact<Vec<usize>>,
}
impl RetractionPlan {
    pub fn wipe_at(&self, index: usize) -> Option<&crate::WipeMove> {
        self.wipes
            .binary_search_by_key(&index, |w| w.index)
            .ok()
            .map(|i| &self.wipes[i])
    }
    /// How long the filament moves alone.
    pub fn seconds(&self) -> f64 {
        self.events.iter().map(FilamentMove::seconds).sum()
    }
    pub fn pairs(&self) -> usize {
        self.events.iter().filter(|e| e.delta_nm > 0).count()
    }
    pub(crate) fn new(events: Vec<FilamentMove>, skipped: Vec<usize>, wipes: Vec<crate::WipeMove>) -> Self {
        let mut stops: Vec<_> = events.iter().map(|e| e.before_move).collect();
        stops.dedup();
        Self {
            events,
            wipes: Artifact::new(wipes),
            stops: Artifact::new(stops),
            skipped,
        }
    }

    /// E-only events come immediately before their XYZ move.
    pub(crate) fn interleave<'a, T: 'a>(
        &'a self,
        moves: impl Iterator<Item = T> + 'a,
        filament: fn(FilamentMove) -> T,
    ) -> impl Iterator<Item = T> + 'a {
        let mut events = self.iter().copied().peekable();
        moves.enumerate().flat_map(move |(i, movement)| {
            let mut steps = Vec::new();
            while let Some(event) = events.next_if(|e| e.before_move == i) {
                steps.push(filament(event));
            }
            steps.into_iter().chain(std::iter::once(movement))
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
    type Input = crate::TransferPlan;
    type Output = RetractionPlan;
    const NAME: &'static str = "Retraction";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        format!(
            "{} mm at {} mm/s · back at {} mm/s · min XY {} mm{}",
            self.distance_um as f64 / 1000.,
            self.speed_mm_s,
            self.deretract_speed(),
            self.min_travel_um as f64 / 1000.,
            if self.on_layer_change {
                " · every layer"
            } else {
                ""
            },
        )
    }
    fn run(&self, plan: &crate::TransferPlan) -> Result<RetractionPlan> {
        self.plan(plan, |_| Ok(false))
    }
    fn bytes(p: &RetractionPlan) -> usize {
        p.wipes.capacity() * size_of::<crate::WipeMove>()
            + p.events.capacity() * size_of::<FilamentMove>()
            + (p.stops.capacity() + p.skipped.capacity()) * size_of::<usize>()
    }
}

impl RetractionSettings {
    pub(crate) fn plan(
        &self,
        plan: &crate::TransferPlan,
        skip: impl Fn(&crate::Transfer) -> Result<bool>,
    ) -> Result<RetractionPlan> {
        let speeds = [self.speed_mm_s, self.deretract_speed()];
        if self.distance_um > 0 && speeds.contains(&0) {
            return Err("Retraction speed must be positive".into());
        }
        if plan.iter().any(|t| t.wipe_count != 0) {
            return Err("Wipes require a coordinated retraction plan".into());
        }
        let rules = crate::transfer::Rules::from(*self);
        let choices = plan
            .iter()
            .map(|t| rules.decide(&t.gap, t.is_top_link(), || skip(t)))
            .collect::<Result<Vec<_>>>()?;
        crate::transfer::materialize(plan, &choices, self.distance_um, speeds, 0, 0)
    }
}

/// The greatest values of the moves that deposit.
#[derive(Clone, Copy, Debug, Default)]
pub struct Peaks {
    /// Of the average speeds of moves.
    pub average_mm_s: f64,
    pub flow_mm3_s: f64,
}
impl Peaks {
    fn of(extrusion: &ExtrusionPlan, kinematics: &KinematicPlan) -> Self {
        let mut out = Self::default();
        for (i, (d, motion)) in extrusion.deposits.iter().zip(&kinematics.moves).enumerate() {
            out.average_mm_s = out.average_mm_s.max(d.length_mm / motion.seconds);
            out.flow_mm3_s = out.flow_mm3_s.max(motion.peak_mm_s * extrusion.demand[i].area_mm2);
        }
        out
    }
}
impl Hash for Peaks {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { average_mm_s, flow_mm3_s } = *self;
        [average_mm_s, flow_mm3_s].map(f64::to_bits).hash(h);
    }
}

/// How long a listing of the plan alone takes. With the printer's procedures it is Studio's
/// estimate that counts, which reads the whole listing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    pub motion_seconds: f64,
    pub retraction_seconds: f64,
    pub cooling_seconds: f64,
    pub peaks: Peaks,
}
impl Timing {
    pub(crate) fn from_motion(kinematics: &KinematicPlan, retractions: &RetractionPlan) -> Self {
        Self {
            motion_seconds: kinematics.totals.seconds,
            retraction_seconds: retractions.seconds(),
            cooling_seconds: kinematics.waiting_seconds(),
            peaks: Peaks::default(),
        }
    }

    pub fn seconds(&self) -> f64 {
        self.motion_seconds + self.retraction_seconds + self.cooling_seconds
    }
}
impl Hash for Timing {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { motion_seconds, retraction_seconds, cooling_seconds, ref peaks } = *self;
        [motion_seconds, retraction_seconds, cooling_seconds].map(f64::to_bits).hash(h);
        peaks.hash(h);
    }
}

type Moving = (Artifact<ExtrusionPlan>, Artifact<KinematicPlan>);

#[derive(Hash)]
pub(crate) struct EstimateTime;
impl Stage for EstimateTime {
    type Input = (Artifact<Moving>, Artifact<RetractionPlan>);
    type Output = Timing;
    const NAME: &'static str = "Timing";
    fn settings(&self) -> String {
        "XYZ · retract and prime · cooling waits".into()
    }
    fn run(&self, input: &Self::Input) -> Result<Timing> {
        let (extrusion, kinematics) = &*input.0;
        let peaks = Peaks::of(extrusion, kinematics);
        Ok(Timing { peaks, ..Timing::from_motion(kinematics, &input.1) })
    }
    fn bytes(_: &Timing) -> usize {
        size_of::<Timing>()
    }
}

/// What the views need of the timing if the time itself comes from Studio's estimate.
#[derive(Hash)]
pub(crate) struct FindPeaks;
impl Stage for FindPeaks {
    type Input = Moving;
    type Output = Peaks;
    const NAME: &'static str = "Peaks";
    fn settings(&self) -> String {
        "Greatest flow and average speed of a deposit".into()
    }
    fn run(&self, (extrusion, kinematics): &Self::Input) -> Result<Peaks> {
        Ok(Peaks::of(extrusion, kinematics))
    }
    fn bytes(_: &Peaks) -> usize {
        size_of::<Peaks>()
    }
}

/// The time of the print, whoever estimates it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Seconds(pub f64);
impl Hash for Seconds {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.0.to_bits().hash(h);
    }
}

/// Constant-size summary of the independent time and consumption branches.
#[derive(Debug, Default)]
pub struct Estimate {
    seconds: f64,
    pub peaks: Peaks,
    pub volume_mm3: f64,
    pub filament_mm: f64,
    pub peak_filament_mm: f64,
}
impl Estimate {
    /// All that the listing takes: with the printer's procedures and Studio's moves the time that
    /// its marks count down from.
    pub fn seconds(&self) -> f64 {
        self.seconds
    }
}
impl Hash for Estimate {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { seconds, ref peaks, volume_mm3, filament_mm, peak_filament_mm } = *self;
        [seconds, volume_mm3, filament_mm, peak_filament_mm].map(f64::to_bits).hash(h);
        peaks.hash(h);
    }
}

#[derive(Hash)]
pub(crate) struct EstimatePrint;
impl Stage for EstimatePrint {
    type Input = (Artifact<(Artifact<Seconds>, Artifact<Peaks>)>, Artifact<FilamentUsage>);
    type Output = Estimate;
    const NAME: &'static str = "Estimate";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        "Combine time and material totals".into()
    }
    fn run(&self, (time, usage): &Self::Input) -> Result<Estimate> {
        Ok(Estimate {
            seconds: time.0.0,
            peaks: *time.1,
            volume_mm3: usage.volume_mm3,
            filament_mm: usage.filament_mm,
            peak_filament_mm: usage.peak_filament_mm,
        })
    }
    fn bytes(_: &Estimate) -> usize {
        size_of::<Estimate>()
    }
}

pub(crate) fn estimate(
    seconds: &Port<Seconds>,
    peaks: &Port<Peaks>,
    filament: &Port<FilamentPlan>,
) -> Port<Estimate> {
    let usage = filament.select("Consumption", |f| &f.usage);
    seconds.zip(peaks).zip(&usage).then(EstimatePrint)
}

/// Of a print that takes as long as its own moves.
pub(crate) fn own_estimate(timing: &Port<Timing>, filament: &Port<FilamentPlan>) -> Port<Estimate> {
    let seconds = timing.derive("Total time", |timing| Seconds(timing.seconds()));
    let peaks = timing.derive("Peaks", |timing| timing.peaks);
    estimate(&seconds, &peaks, filament)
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
        if let Some(w) = self.retraction.wipe_at(index) {
            return -(w.distance_nm as f64) / 1e6;
        }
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
