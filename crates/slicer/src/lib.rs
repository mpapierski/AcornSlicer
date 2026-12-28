//! Headless FDM plan. `PlateObject` is the editable instance, `Arc<Mesh>` its
//! shared asset. Assembly introduces the instance ID and XY placement.
/// For what tests inside and outside of the crate share.
#[cfg(test)]
extern crate self as slicer;
mod settings;
pub use settings::{OptionKey, PrintOptions, Switch};
mod reads;
pub use reads::SettingInputs;
mod acceleration;
mod overhang;
pub use acceleration::{AccelerationBranch, AccelerationPlan, AccelerationSettings, ControllerLimits};
pub use overhang::{WallBand, WallBands, WallChange, WallTransitions};
mod bead;
mod fitted;
mod bridge;
pub use bead::BeadShape;
pub use bridge::{
    BridgeAreas, BridgeBranch, BridgeCandidates, BridgeDirection, BridgeDraft, BridgeFit,
    BridgeLines, BridgePath, BridgePaths, BridgeSettings, BridgeSurface, DirectionGuides,
};
mod classic;
pub use classic::{
    BandBoundary, ClassicSettings, GapAreas, GapBranch, GapPath, GapPaths, GapTrace, TopOneWall,
    TopWallAreas, TopWallBranch,
};
pub use skin::{
    SurfaceSettings, TopPattern,
    monotonic::{TopRaster, TopResidual, TopRowVisit, TopSweep},
};
mod connect;
use connect::ConnectInfill;
pub use connect::{ConnectedInfill, InfillConnections, SparseContours, SparseWalk};
mod commands;
pub use commands::{Axes, Command, CommandStream, Curve, Notation};
mod job;
pub use job::{
    ApproachSettings, AuxiliaryFanSettings, FanSettings, Heater, JobAction, JobEvent, JobPhase, OverhangFan,
    JobSettings, LayerRun, Lifecycle, LifecycleSettings, PrintJob, Targets, ThermalPlan, ThermalSettings,
};
mod cooling;
pub use cooling::{
    CoolingAtFloor, CoolingPlan, FanTurn, LayerControl, LayerTime, Moment, SlowdownSettings,
};
mod gcode;
pub mod replay;
pub use gcode::{
    Dialect, Firmware, Frame, Gcode, GcodeStyle, PrintTime, PrinterLine, ProcedureLine, ProgressUpdate,
    ViewerTags,
};
mod footprint;
mod layout;
pub use layout::{Contact, PlateLayout};
mod geometry;
mod resolution;
pub use resolution::{SeamGeometry, WallContours, WallCurve, WallResolution};
mod kinematics;
pub use kinematics::{
    AxisLimits, KinematicPlan, MachineProfile, Motion, MotionLimits, MotionTotals, ProcedureTimes,
    SegmentLimits,
    ToolheadClearance,
};
mod validation;
pub use validation::{
    Axis, IslandAudit, LandingAudit, MeshAudit, PrintArea, SupportBranch, SupportSettings, Validation,
    Warning, WarningKind,
};
mod machine;
pub use machine::{
    Deposit, Estimate, ExtrusionPlan, ExtrusionSettings, FilamentMapping, FilamentMove,
    FilamentPlan, FilamentUsage, FlowDemand, MachinePlan, MachineSettings, MachineStep, OwnSpeed,
    Peaks, Rate, RetractionPlan, RetractionSettings, Speed, SpeedOrPercent, SpeedPlan, SpeedSettings, Timing,
    VolumeStats,
};
mod mt19937;
mod native;
pub use native::{
    BrimSettings, Drawing, Fact, Look, Obstacle, Shape, StageResult, StageView,
};
mod nesting;
pub mod seam;
mod wall_starts;
pub use overhang::WallBeads;
pub use wall_starts::{LoopDirection, WallStart, WallStarts};
mod planning;
pub use nesting::WallNesting;
pub use planning::studio::IslandOrder;
pub mod procedures;
pub use planning::routes::{RouteCandidates, RouteCost, RouteDecision, RouteKind, RouteSelection};
pub use planning::{
    Curves, DepositPlan, Fill, Gap, LIFT_UM, LineWidths, LocalOrder, LocalPath, Move, MoveKind, Planning,
    Position, PrintPlan, Routing, RunIndex, Schedule, Seam, Sequence, Transfer, TransferPlan, Travel, Visit,
};
mod transfer;
pub use transfer::{
    Crossing, HopSettings, HopStrategy, LiftKind, RetractionDecision, TransferBranch, WipeMove, WipePaths,
    WipeSettings,
};
mod retraction;
pub use retraction::{InfillCrossings, InfillLinks};
mod shell;
mod skin;
pub use shell::{ShellBranch, ShellPartition, VerticalShell};
mod slices;
pub use slices::Islands;
mod solid;
pub use solid::{BandPaths, BridgeRims, SolidAreas, SolidBranch, SolidDraft, SolidPath, SolidPaths};
mod stages;
pub use geometry::{Point, Ring, Segment, area_mm2};
use mesh::{LayerSpan, ObjectId, Plate, SliceSettings};
pub use pipeline::{
    Action, Address, Behind, Dependency, Event, Fingerprint, LayerId, LayerPort, LayerSchedule, LayerStack, Node,
    StageStats,
};
use pipeline::{Artifact, Evaluation, Port, Result, Stage};
pub use skin::FillAreas;
use skin::{Side, SolidLines, SplitFill};
use stages::{Classic, Cut, MakeLayers, Normalize, Rectilinear, Source, Tops};
pub use stages::{
    Contour, Contours, Cuts, Direction, InfillPaths, LINE_WIDTH_UM, Perimeters, Regions, SectionXY,
    SectionZ, SkinRun, Wall, WallPaths,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, atomic::AtomicBool};

/// In hundredths of a percent.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct Density(u16);
impl Density {
    pub const NONE: Self = Self(0);
    pub const FULL: Self = Self(10_000);

    pub fn new(percent: u8) -> Option<Self> {
        Self::from_hundredths(100 * u32::from(percent))
    }
    pub fn from_hundredths(hundredths: u32) -> Option<Self> {
        u16::try_from(hundredths).ok().map(Self).filter(|&density| density <= Self::FULL)
    }
    pub fn percent(self) -> f64 {
        f64::from(self.0) / 100.
    }
}

/// `sparse_infill_pattern`
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub enum SparsePattern {
    /// Lines one way, across those of the layer below. Studio also calls them zig-zag.
    #[default]
    Rectilinear,
    /// Lines both ways on every layer. Only Studio's order knows this and the next.
    Grid,
    Gyroid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Strength {
    pub walls: u8,
    pub top_layers: u8,
    pub bottom_layers: u8,
    pub density: Density,
    /// Solid infill does not follow it, nor does infill without gaps.
    pub sparse_pattern: SparsePattern,
    /// Of all infill but bridges, on the first layer. Only Studio's order knows it.
    pub infill_degrees: u16,
    pub infill_connections: InfillConnections,
}
impl Default for Strength {
    fn default() -> Self {
        Self {
            walls: 2,
            top_layers: 3,
            bottom_layers: 3,
            density: Density(1500),
            sparse_pattern: SparsePattern::default(),
            infill_degrees: 0,
            infill_connections: InfillConnections::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overrides {
    pub walls: Option<u8>,
    pub top_layers: Option<u8>,
    pub bottom_layers: Option<u8>,
    pub density: Option<Density>,
    pub sparse_pattern: Option<SparsePattern>,
    pub infill_degrees: Option<u16>,
    pub infill_connections: Option<InfillConnections>,
    pub vertical_shell: Option<VerticalShell>,
    pub detect_narrow_internal_solid_infill: Option<bool>,
    pub detect_floating_vertical_shell: Option<bool>,
    pub top_one_wall: Option<TopOneWall>,
    pub top_area_threshold_percent: Option<u16>,
    pub minimum_sparse_area_milli_mm2: Option<u32>,
    pub slice_closing_radius_um: Option<u32>,
    pub top_pattern: Option<TopPattern>,
    pub monotonic_bottom: Option<bool>,
    pub monotonic_sub_top: Option<bool>,
    pub only_one_wall_first_layer: Option<bool>,
    pub detect_thin_wall: Option<bool>,
    pub detect_overhang_wall: Option<bool>,
    pub filter_out_gap_fill_um: Option<u32>,
    pub seam: Option<Seam>,
    pub seam_placement_away_from_overhangs: Option<bool>,
    pub bridge_angle_degrees: Option<u16>,
    pub bridge_flow_permille: Option<u32>,
    pub thick_bridges: Option<bool>,
}
impl Overrides {
    /// Apply object-local Classic, shell and seam settings before building this branch.
    pub fn apply_shells(self, planning: &mut Planning) {
        if let Some(radius) = self.slice_closing_radius_um {
            planning.slice_closing_radius_um = radius;
        }
        if let Some(classic) = planning.classic.as_mut() {
            if let Some(mode) = self.top_one_wall {
                classic.top_one_wall = mode;
            }
            if let Some(percent) = self.top_area_threshold_percent {
                classic.top_area_threshold_percent = percent;
            }
            if let Some(first) = self.only_one_wall_first_layer {
                classic.only_one_wall_first_layer = first;
            }
            if let Some(thin) = self.detect_thin_wall {
                classic.detect_thin_wall = thin;
            }
            if let Some(overhangs) = self.detect_overhang_wall {
                classic.detect_overhang_wall = overhangs;
            }
            if let Some(min) = self.filter_out_gap_fill_um {
                classic.filter_out_gap_fill_um = min;
            }
        }
        if let Some(enabled) = self.monotonic_bottom {
            planning.surfaces.get_or_insert_default().monotonic_bottom = enabled;
        }
        if let Some(enabled) = self.monotonic_sub_top {
            planning.surfaces.get_or_insert_default().monotonic_sub_top = enabled;
        }
        if let Some(pattern) = self.top_pattern {
            planning.surfaces.get_or_insert_default().top_pattern = pattern;
        }
        if let Some(value) = self.minimum_sparse_area_milli_mm2 {
            planning
                .surfaces
                .get_or_insert_default()
                .minimum_sparse_area_milli_mm2 = value;
        }
        let bridges = &mut planning.bridges;
        bridges.angle_degrees = self.bridge_angle_degrees.unwrap_or(bridges.angle_degrees);
        bridges.flow_permille = self.bridge_flow_permille.unwrap_or(bridges.flow_permille);
        bridges.thick_external = self.thick_bridges.unwrap_or(bridges.thick_external);
        if let Some(mode) = self.vertical_shell {
            planning.vertical_shell = mode;
        }
        if let Some(value) = self.detect_narrow_internal_solid_infill {
            planning.detect_narrow_internal_solid_infill = value;
        }
        if let Some(value) = self.detect_floating_vertical_shell {
            planning.detect_floating_vertical_shell = value;
        }
        if let Some(seam) = self.seam {
            planning.seam = seam;
        }
        if let Some(value) = self.seam_placement_away_from_overhangs {
            planning.seam_placement_away_from_overhangs = value;
        }
    }
    /// The settings of a plate for an object that has these. The older algorithms make all
    /// bridges of a plate alike.
    pub(crate) fn planning(self, plate: Planning, native: bool) -> Planning {
        let mut own = plate;
        self.apply_shells(&mut own);
        if !native {
            own.bridges = plate.bridges;
        }
        own
    }
    /// Take the value of an option. False if objects have none of their own.
    pub fn capture(&mut self, key: OptionKey, options: &PrintOptions) -> bool {
        let PrintOptions { strength, planning, .. } = options;
        let (classic, surfaces) = (planning.classic, planning.surfaces);
        match key {
            OptionKey::Walls => self.walls = Some(strength.walls),
            OptionKey::TopLayers => self.top_layers = Some(strength.top_layers),
            OptionKey::BottomLayers => self.bottom_layers = Some(strength.bottom_layers),
            OptionKey::Infill => self.density = Some(strength.density),
            OptionKey::SparsePattern => self.sparse_pattern = Some(strength.sparse_pattern),
            OptionKey::InfillDirection => self.infill_degrees = Some(strength.infill_degrees),
            OptionKey::InfillConnectionLength => self.infill_connections = Some(strength.infill_connections),
            OptionKey::SliceClosingRadius => {
                self.slice_closing_radius_um = Some(planning.slice_closing_radius_um);
            }
            OptionKey::SingleTopWall => self.top_one_wall = classic.map(|c| c.top_one_wall),
            OptionKey::TopAreaThreshold => {
                self.top_area_threshold_percent = classic.map(|c| c.top_area_threshold_percent);
            }
            OptionKey::SingleFirstWall => {
                self.only_one_wall_first_layer = classic.map(|c| c.only_one_wall_first_layer);
            }
            OptionKey::ThinWalls => self.detect_thin_wall = classic.map(|c| c.detect_thin_wall),
            OptionKey::OverhangWalls => {
                self.detect_overhang_wall = classic.map(|c| c.detect_overhang_wall);
            }
            OptionKey::GapFilter => {
                self.filter_out_gap_fill_um = classic.map(|c| c.filter_out_gap_fill_um);
            }
            OptionKey::MonotonicBottom => self.monotonic_bottom = surfaces.map(|s| s.monotonic_bottom),
            OptionKey::MonotonicSubTop => self.monotonic_sub_top = surfaces.map(|s| s.monotonic_sub_top),
            OptionKey::MonotonicTop => self.top_pattern = surfaces.map(|s| s.top_pattern),
            OptionKey::MinimumSparseArea => {
                self.minimum_sparse_area_milli_mm2 = surfaces.map(|s| s.minimum_sparse_area_milli_mm2);
            }
            OptionKey::WallSeam => self.seam = Some(planning.seam),
            OptionKey::SeamsAvoidOverhangs => {
                self.seam_placement_away_from_overhangs = Some(planning.seam_placement_away_from_overhangs);
            }
            OptionKey::BridgeAngle => self.bridge_angle_degrees = Some(planning.bridges.angle_degrees),
            OptionKey::BridgeFlow => self.bridge_flow_permille = Some(planning.bridges.flow_permille),
            OptionKey::ThickBridges => self.thick_bridges = Some(planning.bridges.thick_external),
            _ => return false,
        }
        true
    }
    pub fn resolve(self, default: Strength) -> Strength {
        Strength {
            walls: self.walls.unwrap_or(default.walls),
            top_layers: self.top_layers.unwrap_or(default.top_layers),
            bottom_layers: self.bottom_layers.unwrap_or(default.bottom_layers),
            density: self.density.unwrap_or(default.density),
            sparse_pattern: self.sparse_pattern.unwrap_or(default.sparse_pattern),
            infill_degrees: self.infill_degrees.unwrap_or(default.infill_degrees),
            infill_connections: self.infill_connections.unwrap_or(default.infill_connections),
        }
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub struct Heights {
    first_um: u32,
    normal_um: u32,
}
impl Heights {
    fn height_um(self, first: bool) -> u32 {
        if first { self.first_um } else { self.normal_um }
    }

    pub fn settings(self) -> SliceSettings {
        SliceSettings {
            first_layer_height: self.first_um as f32 / 1000.,
            layer_height: self.normal_um as f32 / 1000.,
        }
    }
}
impl From<SliceSettings> for Heights {
    fn from(s: SliceSettings) -> Self {
        let um = |mm: f32| (mm.max(SliceSettings::MIN_LAYER_HEIGHT) * 1000.).round() as u32;
        Self {
            first_um: um(s.first_layer_height),
            normal_um: um(s.layer_height),
        }
    }
}

#[derive(Hash)]
pub struct PlacedPaths {
    pub id: ObjectId,
    xy_um: Point,
    pub order: Artifact<LayerStack<LocalOrder>>,
    pub walls: Artifact<LayerStack<WallPaths>>,
    pub gap_paths: Artifact<LayerStack<GapPaths>>,
    pub wall_starts: Artifact<LayerStack<Vec<WallStart>>>,
    pub wall_beads: Artifact<LayerStack<WallBeads>>,
    pub top_skin: Artifact<LayerStack<InfillPaths>>,
    pub solid_paths: Artifact<LayerStack<SolidPaths>>,
    pub bottom_skin: Artifact<LayerStack<InfillPaths>>,
    /// Original clips retained for inspection. Orders index connected_infill.
    pub infill: Artifact<LayerStack<InfillPaths>>,
    pub connected_infill: Artifact<LayerStack<ConnectedInfill>>,
    pub internal_bridges: Artifact<LayerStack<BridgeLines>>,
    pub external_bridges: Artifact<LayerStack<BridgeLines>>,
}
impl PlacedPaths {
    /// Authoritative translation of every local deposit and support mask.
    pub fn offset_um(&self) -> Point {
        self.xy_um
    }

    pub fn offset(&self) -> [f32; 2] {
        self.xy_um.map(|v| v as f32 / 1000.)
    }
}

#[derive(Hash)]
pub struct PlatePaths {
    pub heights: Heights,
    pub objects: Vec<PlacedPaths>,
}

type Spans = Artifact<LayerStack<BridgeLines>>;
type Lines = Artifact<LayerStack<InfillPaths>>;
type LocalPaths = (Artifact<Features>, Artifact<LocalRoute>);
type WallRuns = Artifact<(
    Artifact<LayerStack<Vec<WallStart>>>,
    Artifact<LayerStack<WallBeads>>,
)>;
type LocalRoute = (Artifact<LayerStack<LocalOrder>>, WallRuns);
type SparsePaths = Artifact<(Lines, Artifact<LayerStack<ConnectedInfill>>)>;
type SolidStacks = Artifact<(Artifact<(Lines, Lines)>, Artifact<LayerStack<SolidPaths>>)>;
type PerimeterStacks = Artifact<(
    Artifact<LayerStack<WallPaths>>,
    Artifact<LayerStack<GapPaths>>,
)>;
type Features = (
    Artifact<(PerimeterStacks, SparsePaths)>,
    Artifact<(SolidStacks, Artifact<(Spans, Spans)>)>,
);
#[derive(Hash)]
struct Assemble {
    heights: Heights,
    count: usize,
}
impl Stage for Assemble {
    type Input = (Artifact<Vec<Artifact<LocalPaths>>>, Artifact<Vec<Placement>>);
    type Output = PlatePaths;
    const NAME: &'static str = "Plate";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        format!("{} visible", self.count)
    }
    fn run(&self, (local, placements): &Self::Input) -> Result<PlatePaths> {
        if self.count != local.len() || local.len() != placements.len() {
            return Err("Placement and path counts differ".into());
        }
        let objects: Vec<_> = placements
            .iter()
            .zip(local.iter())
            .map(|(placement, p)| {
                let (walls, infill) = &*p.0.0;
                let (skins, solid_paths) = &*p.0.1.0;
                let (top_skin, bottom_skin) = &**skins;
                let (internal_bridges, external_bridges) = &*p.0.1.1;
                Ok(PlacedPaths {
                    id: placement.id,
                    xy_um: placement.offset_um()?,
                    order: p.1.0.clone(),
                    wall_starts: p.1.1.0.clone(),
                    wall_beads: p.1.1.1.clone(),
                    walls: walls.0.clone(),
                    gap_paths: walls.1.clone(),
                    infill: infill.0.clone(),
                    connected_infill: infill.1.clone(),
                    internal_bridges: internal_bridges.clone(),
                    external_bridges: external_bridges.clone(),
                    top_skin: top_skin.clone(),
                    solid_paths: solid_paths.clone(),
                    bottom_skin: bottom_skin.clone(),
                })
            })
            .collect::<Result<_>>()?;
        Ok(PlatePaths {
            heights: self.heights,
            objects,
        })
    }
    fn bytes(p: &PlatePaths) -> usize {
        // A flat stack can have thousands of references to just one wall
        // geometry. Count shared allocations once within the plate.
        let mut walls = std::collections::HashSet::new();
        let mut infill = std::collections::HashSet::new();
        let mut bridges = std::collections::HashSet::new();
        let mut connected = std::collections::HashSet::new();
        let mut solids = std::collections::HashSet::new();
        let mut gaps = std::collections::HashSet::new();
        let mut orders = std::collections::HashSet::new();
        let mut starts = std::collections::HashSet::new();
        let mut beads = std::collections::HashSet::new();
        let mut bytes = p.objects.capacity() * size_of::<PlacedPaths>();
        for o in &p.objects {
            bytes += o.walls.len()
                * (size_of::<Artifact<WallPaths>>()
                    + 3 * size_of::<Artifact<InfillPaths>>()
                    + 2 * size_of::<Artifact<BridgeLines>>()
                    + size_of::<Artifact<ConnectedInfill>>()
                    + size_of::<Artifact<SolidPaths>>()
                    + size_of::<Artifact<GapPaths>>()
                    + size_of::<Artifact<LocalOrder>>()
                    + size_of::<Artifact<Vec<WallStart>>>()
                    + size_of::<Artifact<WallBeads>>()
                    + size_of::<u64>());
            for paths in o.gap_paths.iter() {
                if gaps.insert(paths.fingerprint()) {
                    bytes += paths.bytes();
                }
            }
            for paths in o.solid_paths.iter() {
                if solids.insert(paths.fingerprint()) {
                    bytes += paths.bytes();
                }
            }
            for paths in o.connected_infill.iter() {
                if connected.insert(paths.fingerprint()) {
                    bytes += ConnectInfill::bytes(paths);
                }
            }
            for order in o.order.iter() {
                if orders.insert(order.fingerprint()) {
                    bytes += planning::OrderPaths::bytes(order);
                }
            }
            for layer in o.wall_starts.iter() {
                if starts.insert(layer.fingerprint()) {
                    bytes += layer.capacity() * size_of::<WallStart>();
                }
            }
            for layer in o.wall_beads.iter() {
                if beads.insert(layer.fingerprint()) {
                    bytes += layer.bytes();
                }
            }
            for w in o.walls.iter() {
                if walls.insert(w.fingerprint()) {
                    bytes += stages::path_bytes(w);
                }
            }
            for f in o.external_bridges.iter().chain(o.internal_bridges.iter()) {
                if bridges.insert(f.fingerprint()) {
                    bytes += f.bytes();
                }
            }
            for f in o
                .infill
                .iter()
                .chain(o.top_skin.iter())
                .chain(o.bottom_skin.iter())
            {
                if infill.insert(f.fingerprint()) {
                    bytes += Rectilinear::bytes(f);
                }
            }
        }
        bytes
    }
}

/// One source for plate assembly, bed contact and mapping local observations
/// to machine moves. Apply the local grid correction before rounding XY.
#[derive(Clone, Copy, Hash)]
pub struct Placement {
    pub id: ObjectId,
    xy: [u64; 2],
    frame: stages::SectionFrame,
}
impl Placement {
    fn new(id: ObjectId, xy: [f64; 2]) -> Self {
        Self {
            id,
            xy: xy.map(f64::to_bits),
            frame: stages::SectionFrame::default(),
        }
    }

    fn in_frame(mut self, frame: stages::SectionFrame) -> Self {
        self.frame = frame;
        self
    }

    /// Raw mesh sections precede the local XY frame change.
    pub fn source_offset(&self) -> [f64; 2] {
        self.xy.map(f64::from_bits)
    }

    /// The same for the machine, if the bed starts there.
    pub(crate) fn source_offset_on(&self, bed_um: Point) -> [f64; 2] {
        std::array::from_fn(|i| self.source_offset()[i] + bed_um[i] as f64 / 1000.)
    }

    pub fn offset_um(&self) -> Result<Point> {
        let xy = self.source_offset();
        if xy.iter().any(|mm| !mm.is_finite() || mm.abs() > 1e8) {
            return Err("Object placement exceeds the path coordinate range".into());
        }
        Ok(self.frame.placement(xy))
    }

    /// `PrintInstance::shift` in Studio's units, to which `Point::new_scale()` truncates.
    pub(crate) fn shift(&self) -> Result<clipper6::Point> {
        self.shift_on([0; 2])
    }

    /// The same for a bed that starts there for the machine, from where Studio measures. A point
    /// is only rounded as it does if this is part of the shift.
    pub(crate) fn shift_on(&self, bed_um: Point) -> Result<clipper6::Point> {
        self.offset_um()?;
        let [x, y] = self.source_offset_on(bed_um).map(|mm| studio::scale(mm) as i64);
        let [dx, dy] = self.frame.origin();
        let unit = |v: i64| i32::try_from(v).map_err(|_| "Object is too far from the origin");
        Ok(clipper6::Point { x: unit(x + dx)?, y: unit(y + dy)? })
    }
}
type PlacedLayers<T> = (Artifact<Vec<Placement>>, Artifact<Vec<Artifact<LayerStack<T>>>>);
fn placed_layers<T>(
    (placements, layers): &PlacedLayers<T>,
) -> Result<std::collections::BTreeMap<ObjectId, (Point, &LayerStack<T>)>> {
    if placements.len() != layers.len() {
        return Err("Placement and layer counts differ".into());
    }
    placements
        .iter()
        .zip(layers.iter())
        .map(|(p, stack)| Ok((p.id, (p.offset_um()?, &**stack))))
        .collect()
}

pub struct Branch {
    pub id: ObjectId,
    pub name: String,
    pub strength: Strength,
    pub overrides: Overrides,
    pub cut: Port<Cuts>,
    pub contours: LayerPort<Contours>,
    /// Optional producer of the fine outline. The geometry viewport uses
    /// its public µm projection in `regions`.
    pub slice_closing: Option<Arc<Node>>,
    /// Studio's islands at 10 nm after bed repairs, in visit order.
    pub islands: Option<LayerPort<Islands>>,
    pub regions: LayerPort<Regions>,
    /// Contact-layer correction, with untouched regions on later layers.
    pub footprint: LayerPort<Regions>,
    /// Producer of the footprint, including any retained section samples.
    pub footprint_stage: Arc<Node>,
    pub perimeters: LayerPort<Perimeters>,
    pub top_walls: Option<TopWallBranch>,
    pub gap_fill: Option<GapBranch>,
    pub gap_paths: LayerPort<GapPaths>,
    pub raw_walls: LayerPort<WallPaths>,
    /// Cuts at changes in support. Numeric speeds are downstream of fitting.
    pub wall_transitions: Option<LayerPort<WallTransitions>>,
    /// Classic wall resolution and its independent seam contour projection.
    pub wall_contours: Option<LayerPort<WallContours>>,
    /// External contours retain geometric overhang transitions for aligned seams.
    pub seam_contours: Option<LayerPort<SeamGeometry>>,
    pub walls: LayerPort<WallPaths>,
    pub wall_nesting: Option<LayerPort<WallNesting>>,
    pub island_order: Option<LayerPort<IslandOrder>>,
    pub wall_bands: Option<LayerPort<WallBands>>,
    pub seams: Option<seam::SeamStages>,
    pub wall_starts: LayerPort<WallStarts>,
    pub wall_beads: Option<LayerPort<WallBeads>>,
    pub raw_interior: LayerPort<Regions>,
    /// Classic fill before projection to the public object grid.
    pub classic_fill: Option<LayerPort<geometry::FineRegions>>,
    pub interior: LayerPort<Regions>,
    pub top_mask: LayerPort<Regions>,
    pub bottom_mask: LayerPort<Regions>,
    pub fill_areas: LayerPort<FillAreas>,
    pub vertical_shell: Option<ShellBranch>,
    pub surfaces: Option<LayerPort<FillAreas>>,
    pub top_raster: Option<TopRaster>,
    pub solids: SolidBranch,
    pub bridges: Option<BridgeBranch>,
    pub top_area: LayerPort<Regions>,
    pub bottom_area: LayerPort<Regions>,
    pub sparse_area: LayerPort<Regions>,
    pub direction: LayerPort<Direction>,
    pub exposed_tops: Option<LayerPort<Vec<Segment>>>,
    pub top_skin: LayerPort<InfillPaths>,
    pub bottom_draft: Option<LayerPort<SolidDraft>>,
    pub bottom_skin: LayerPort<InfillPaths>,
    pub infill: LayerPort<InfillPaths>,
    pub sparse_contours: Option<LayerPort<SparseContours>>,
    /// Unfitted return contours, exposed only when a later fit is active.
    pub sparse_walks: Option<LayerPort<SparseWalk>>,
    pub connected_infill: LayerPort<ConnectedInfill>,
    pub support: Option<SupportBranch>,
    /// The placement-independent baseline. PlacedPaths::order is the chosen order.
    pub order: LayerPort<LocalOrder>,
    pub route_candidates: Option<LayerPort<RouteCandidates>>,
    pub internal_regions: Option<LayerPort<Regions>>,
    pub infill_crossings: Option<LayerPort<InfillCrossings>>,
    pub infill_links: Option<LayerPort<InfillLinks>>,
    /// What decides whether a travel lifts in a spiral. Studio's travels have a stage of their own.
    pub hop_areas: Option<LayerPort<Regions>>,
    /// Which layers the object has.
    pub layer_heights: StageView,
    /// What Studio does to layers near the bed, on its fine grid.
    pub bottom_repair: Option<StageView>,
    /// Bambu Studio's algorithms in the order of their work, if they make this object's paths.
    pub studio_stages: Vec<StageView>,
    pub(crate) studio_bridges: Option<StudioBridges>,
    /// Outputs for the views alone. Nothing in the print reads them.
    pub(crate) shown: Option<Port<()>>,
    /// Exact material of each deposit, if Studio's algorithms made the paths.
    pub(crate) strands: Option<LayerPort<Vec<native::Strand>>>,
}

impl Branch {
    /// Whether Bambu Studio's own algorithms make this object's paths.
    #[must_use]
    pub const fn is_native(&self) -> bool {
        self.strands.is_some()
    }

    /// The stages that a view can show the results of, in the order of their work.
    pub fn stage_views(&self) -> impl Iterator<Item = &StageView> {
        std::iter::once(&self.layer_heights).chain(&self.bottom_repair).chain(&self.studio_stages)
    }

    /// Areas of bridges over sparse infill, or of those over air.
    #[must_use]
    pub fn bridge_areas(&self, internal: bool) -> Option<&LayerPort<Regions>> {
        match (&self.bridges, &self.studio_bridges) {
            (Some(b), _) => Some(if internal { &b.internal_area } else { &b.external_area }),
            (_, Some(b)) => Some(if internal { &b.internal_area } else { &b.external_area }),
            _ => None,
        }
    }

    /// What makes the lines in `bridge_areas()`.
    #[must_use]
    pub fn bridge_node(&self, internal: bool) -> Option<&Node> {
        match (&self.bridges, &self.studio_bridges) {
            (Some(b), _) => Some(if internal { &b.internal.node } else { &b.external.node }),
            (_, Some(b)) => Some(if internal { &b.internal.node } else { &b.external.node }),
            _ => None,
        }
    }
}

type Runs = (Artifact<LayerStack<Vec<WallStart>>>, Artifact<LayerStack<WallBeads>>);

pub(crate) struct StudioBridges {
    pub internal_area: LayerPort<Regions>,
    pub external_area: LayerPort<Regions>,
    pub internal: LayerPort<BridgeLines>,
    pub external: LayerPort<BridgeLines>,
}

/// Bambu Studio's algorithms that work on all objects together: for the layers of the plate, or for
/// those of each object if one is finished before the next begins.
pub struct StudioStages(Vec<(Option<mesh::ObjectId>, PlateStages)>);

impl StudioStages {
    pub fn all(&self) -> impl Iterator<Item = &StageView> {
        self.0.iter().flat_map(|(_, stages)| stages.all())
    }

    /// Those with the layers that print this object.
    #[must_use]
    pub fn of(&self, object: mesh::ObjectId) -> Option<&PlateStages> {
        let own = self.0.iter().find(|(id, _)| id.is_none_or(|id| id == object));
        own.map(|(_, stages)| stages)
    }
}

pub struct PlateStages {
    pub brims: StageView,
    pub order: StageView,
    pub travels: StageView,
    /// Of the paths, as the settings ask for them.
    pub speeds: StageView,
    /// Where they slow down for cooling, and the lines of the listing.
    pub text: StageView,
    pub fan: StageView,
}

impl PlateStages {
    fn for_object(&self, object: mesh::ObjectId) -> Self {
        let Self { brims, order, travels, speeds, text, fan } = self;
        let [brims, order, travels, speeds, text, fan] =
            [brims, order, travels, speeds, text, fan].map(|stage| stage.of(object));
        Self { brims, order, travels, speeds, text, fan }
    }

    /// In the order of their work.
    #[must_use]
    pub const fn all(&self) -> [&StageView; 6] {
        [&self.brims, &self.order, &self.travels, &self.speeds, &self.text, &self.fan]
    }
}

/// What decides on the part fan.
const FAN: [OptionKey; 6] = {
    use OptionKey::*;
    [FirstFanLayers, FirstFan, FanMin, FanMax, FanThreshold, MinLayerTime]
};

/// The layers that Studio's algorithms wrote, for a listing with the printer's procedures.
pub(crate) struct WrittenLayers {
    lines: Port<gcode::Written>,
    order: Port<Vec<Artifact<native::Ordered>>>,
    marks: Port<Vec<native::LayerMarks>>,
    /// The part fan of each layer.
    fan: Port<Vec<cooling::LayerFan>>,
    /// Size of the bed.
    bed_um: [i64; 2],
    first_layer_um: u32,
}

/// What the plate takes from an object.
pub(crate) struct ObjectPaths {
    features: Port<Features>,
    paths: LayerPort<planning::LayerPaths>,
    walls: LayerPort<WallPaths>,
    runs: Port<Runs>,
}

/// Optional publication leaves supplied by a downstream file adapter. A policy
/// failure is inspectable data, so it never prevents a diagnostic preview.
pub struct ExportPlan {
    pub gates: Vec<Port<Result<()>>>,
    pub checked: Port<Result<Artifact<Gcode>>>,
    pub file: Port<Result<Artifact<String>>>,
}

pub struct Plan {
    pub export: Option<ExportPlan>,
    reads: reads::Reads,
    pub replay: Option<replay::ReplayPlan>,
    /// Bambu Studio's algorithms for the whole plate, from brims to the speeds of paths.
    pub studio: Option<StudioStages>,
    /// What keeps the plate from these algorithms.
    pub obstacle: Option<Obstacle>,
    bed_size: [f32; 2],
    /// What only a listing with Studio's own lines needs.
    pub(crate) written: Option<WrittenLayers>,
    pub procedures: Option<procedures::ProcedurePlan>,
    pub composition: Option<procedures::CompositionPlan>,
    runs: Port<Vec<LayerRun>>,
    /// What procedures ask about the objects rather than about their paths.
    extent: procedures::PlateExtent,
    pub branches: Vec<Branch>,
    pub placements: Port<Vec<Placement>>,
    pub plate: Port<PlatePaths>,
    pub planning: Planning,
    heights: Heights,
    pub schedule: Port<Schedule>,
    pub route_selection: Option<Port<RouteSelection>>,
    pub deposits: Port<DepositPlan>,
    pub transfers: Port<TransferPlan>,
    pub transfer_policy: Option<TransferBranch>,
    pub print: Port<PrintPlan>,
    /// The cross-sections of the deposits.
    fits: Port<Option<fitted::Fits>>,
    flow_geometry: Port<fitted::FlowGeometry>,
    pub extrusion: Port<ExtrusionPlan>,
    pub filament: Port<FilamentPlan>,
    pub overhangs: Port<Vec<WallChange>>,
    pub speed: Port<SpeedPlan>,
    pub feature_speed: Port<SpeedPlan>,
    pub retraction: Port<RetractionPlan>,
    pub notation: Port<Notation>,
    pub acceleration: Option<AccelerationBranch>,
    pub limits: Port<MotionLimits>,
    /// Before the slowdown. None in Studio's order, whose cooling has decided by then.
    pub nominal: Option<Port<KinematicPlan>>,
    pub kinematics: Port<KinematicPlan>,
    pub thermal: Port<ThermalPlan>,
    pub layer_times: Port<Vec<LayerTime>>,
    pub cooling: Port<CoolingPlan>,
    pub lifecycle: Port<Lifecycle>,
    pub job: Port<PrintJob>,
    pub landings: Port<LandingAudit>,
    pub validation: Port<Validation>,
    /// How long the moves of this plan take. Not requested if the time is Studio's.
    pub timing: Port<Timing>,
    pub estimate: Port<Estimate>,
    pub commands: Port<CommandStream>,
    pub gcode: Port<Gcode>,
    emit: gcode::Emit,
}

/// The executor and mesh digests persist across preview generations.
///
/// ```
/// use mesh::{Mesh, Plate, SliceSettings};
/// use slicer::{Density, Overrides, Slicer, Strength};
/// use std::{collections::HashMap, sync::atomic::AtomicBool};
///
/// let engine = Slicer::default();
/// let mut plate = Plate::default();
/// let id = plate.add("block", Mesh::cuboid([0.; 3], [20., 20., 2.])).unwrap();
/// let mut overrides = HashMap::new();
/// let preview = |options: &HashMap<_, _>| {
///     let plan = engine.plan(&plate, SliceSettings::default(), Strength::default(), options);
///     engine.slice(plan, &AtomicBool::new(false)).unwrap()
/// };
/// let first = preview(&overrides);
/// overrides.insert(id, Overrides { density: Density::new(30), ..Overrides::default() });
/// let second = preview(&overrides);
/// let branch = &second.plan.branches[0];
/// assert_eq!(second.run.stats(&branch.perimeters.node).computed, 0);
/// assert_eq!(second.run.stats(&branch.top_skin.node).computed, 0);
/// assert_eq!((first.layers[4].infill, second.layers[4].infill), (7, 13));
/// assert!(second.layers[0].bottom_skin > 0);
/// ```
#[derive(Clone)]
pub struct Slicer {
    pub engine: pipeline::Engine,
    assets: Arc<Mutex<HashMap<ObjectId, Artifact<Source>>>>,
}
/// The cache of a default `Slicer`, which is that of the app. It retains a Benchy job, several
/// firmware listings and their replay checkpoints when switching between profile and generic
/// previews.
pub const DEFAULT_CACHE_BYTES: usize = 384 << 20;

impl Default for Slicer {
    fn default() -> Self {
        Self::with_cache_budget(DEFAULT_CACHE_BYTES)
    }
}
impl Slicer {
    /// Estimated retained artifact bytes, excluding live reports and GPU buffers.
    pub fn with_cache_budget(bytes: usize) -> Self {
        Self {
            engine: pipeline::Engine::new(bytes),
            assets: Arc::default(),
        }
    }

    pub fn plan(
        &self,
        plate: &Plate,
        settings: SliceSettings,
        defaults: Strength,
        overrides: &HashMap<ObjectId, Overrides>,
    ) -> Plan {
        self.plan_with(plate, settings, defaults, overrides, Planning::default())
    }
    pub fn plan_with(
        &self,
        plate: &Plate,
        settings: SliceSettings,
        defaults: Strength,
        overrides: &HashMap<ObjectId, Overrides>,
        planning: Planning,
    ) -> Plan {
        self.plan_in_area(
            plate,
            settings,
            defaults,
            overrides,
            planning,
            PrintArea::default(),
        )
    }

    /// The plate stays in world coordinates. Only automatic brims and validation consume the
    /// non-rectangular bed, its excluded areas and the area of the active tool. The first take no
    /// more than what bounds them, so they stay the same for a tool with the same area.
    pub fn plan_in_area(
        &self,
        plate: &Plate,
        settings: SliceSettings,
        defaults: Strength,
        overrides: &HashMap<ObjectId, Overrides>,
        mut planning: Planning,
        area: PrintArea,
    ) -> Plan {
        // The wall speed policy consumes the same local contact observations
        // as validation. Build these only once, also for custom profiles.
        let checks_support = planning.support_check.is_some();
        if planning.machine.speed.overhang_wall_mm_s.is_some() {
            planning.support_check.get_or_insert_default();
        }
        let heights = Heights::from(settings);
        use OptionKey::*;
        let mut reads = reads::Reads::default();
        let mut branches = vec![];
        let mut placements = vec![];
        let mut extents = vec![];
        let mut parts = vec![];
        let mut assets = self.assets.lock().unwrap();
        assets.retain(|id, _| plate.get(*id).is_some());
        // Where the nozzle goes next depends on every object, so all of them or none.
        let mut visible = plate.objects().iter().filter(|o| o.visible).peekable();
        let any = visible.peek().is_some();
        let obstacle = Obstacle::in_settings(plate, defaults, overrides, planning).or_else(|| {
            // Studio puts every object on the bed.
            let above = visible.find(|o| {
                let known = assets.get(&o.id).filter(|s| Arc::ptr_eq(&s.mesh, &o.mesh));
                let bounds = known.map_or_else(|| o.mesh.bounds(), |s| s.bounds);
                !bounds.is_some_and(|b| (f64::from(b.min[2]) + o.offset[2]).abs() < 1e-3)
            })?;
            Some(Obstacle { object: above.id, reason: "The object does not stand on the bed" })
        });
        let native = any && obstacle.is_none();
        let mut natives = vec![];
        let mut models = vec![];
        for object in plate.objects().iter().filter(|o| o.visible) {
            let id = object.id;
            let overrides = overrides.get(&id).copied().unwrap_or_default();
            let strength = overrides.resolve(defaults);
            let mut planning = overrides.planning(planning, native);
            if !native {
                // The older algorithms only know half a turn, and lines have no direction.
                let turned = &mut planning.bridges.angle_degrees;
                *turned -= turned.saturating_sub(1) / 180 * 180;
            }
            if !assets.get(&id).is_some_and(|s| Arc::ptr_eq(&s.mesh, &object.mesh)) {
                let shared = assets.values().find(|s| Arc::ptr_eq(&s.mesh, &object.mesh)).cloned();
                assets.insert(
                    id,
                    shared.unwrap_or_else(|| Artifact::new(Source::new(object.mesh.clone()))),
                );
            }
            let mesh = Port::source("Mesh", assets[&id].clone());
            models.push(mesh.clone());
            let section_z = planning.section_z;
            // There is one zero, as in the key of the mesh.
            let z = object.offset[2] as f32 + 0.;
            let tops = mesh
                .derive("Top of the object", move |mesh| MakeLayers::object(mesh, section_z, z))
                .then(MakeLayers { section_z, heights, least_um: planning.min_layer_um });
            reads.bind(&tops.node, [FirstLayerHeight, LayerHeight]);
            let layer_heights = StageView::new(&tops.node, tops.clone());
            let cut = mesh.zip(&tops.derive("Planes", Tops::planes)).then(Cut {
                side: planning.plane_side,
                section_z,
                z_bits: z.to_bits(),
            });
            let contours = cut.project_layers(|batch| &batch.layers);
            let closing_radius_um = planning.slice_closing_radius_um;
            let center = assets[&id].bounds.map_or([0.; 3], |b| b.center());
            let section =
                assets[&id].bounds.map_or([0; 2], |bounds| mesh::ObjectFrame::new(bounds).shift());
            // The fine grid follows Studio's object, whose centre it truncates to a tick.
            let simplify = planning.wall_resolution.max_deviation_um > 1;
            let fine = native || closing_radius_um > 0 && simplify;
            let (frame, center_um) = if fine && planning.section_xy == SectionXY::Centered {
                (stages::SectionFrame::centered(section), [0; 2])
            } else {
                let center_um =
                    [center[0], center[1]].map(|x| (f64::from(x) * 1000.).round() as i64);
                (stages::SectionFrame::default(), center_um)
            };
            let section_origin = frame.local(section);
            let islands = fine.then(|| {
                let detail = cut.project_layers(|batch| &batch.detail);
                let closed = contours.zip(&detail).map(slices::CloseCuts {
                    radius_um: closing_radius_um,
                    simplify,
                    frame,
                });
                reads.bind(&closed.node, [SliceClosingRadius, WallResolution]);
                let widths = planning.widths;
                let first_um = widths.first_um.unwrap_or(widths.outer_um);
                let nozzle = planning.bridges.nozzle_um;
                let [first_mm, height_mm, nozzle_mm] = [first_um, heights.first_um, nozzle]
                    .map(|um| (f64::from(um) / 1000.) as f32);
                let mut external = studio::Flow::new(first_mm, height_mm, nozzle_mm);
                if planning.bead_shape == BeadShape::Rectangular {
                    external.spacing = first_mm;
                }
                let outer_mm = (f64::from(widths.outer_um) / 1000.) as f32;
                let branch = slices::SliceBranch::build(
                    tops.clone(),
                    closed,
                    (planning.elephant_foot_um > 0).then_some(slices::Compensate {
                        distance_um: planning.elephant_foot_um,
                        external,
                    }),
                    [first_mm, outer_mm].map(|width| studio::scale(f64::from(width)) as i32),
                );
                let width = if widths.first_um.is_some() { FirstWidth } else { OuterWidth };
                if planning.elephant_foot_um > 0 {
                    reads.first_line(&branch.footprint, planning.bead_shape, [ElephantFoot, width]);
                }
                // Only layers near the bed can be replaced.
                let mut keys = vec![OuterWidth, ElephantFoot, LayerHeight, FirstLayerHeight];
                if width != OuterWidth {
                    keys.push(width);
                }
                reads.bind(&branch.repaired, keys);
                branch
            });
            let (regions, detailed) = if let Some(islands) = &islands {
                let rings = islands.outlines.map(slices::Rings);
                (rings.map(stages::Quantize), Some(rings))
            } else {
                let regions = contours.map(Normalize { closing_radius_um });
                if closing_radius_um > 0 {
                    reads.bind(&regions.node, [SliceClosingRadius, WallResolution]);
                } else {
                    reads.bind(&regions.node, [SliceClosingRadius]);
                }
                (regions, None)
            };
            extents.push(procedures::Extent::new(object.id, &mesh, &tops, islands.as_ref(), &regions));
            // Without compensation the slices are the outlines in another order, which rings do not
            // have.
            let walled = islands.as_ref().filter(|_| planning.elephant_foot_um > 0).map(|islands| {
                let rings = islands.slices.map(slices::Rings);
                (rings.map(stages::Quantize), rings)
            });
            let slice_closing = islands.as_ref().map(|p| p.closed.node.clone());
            let bottom_repair = islands.as_ref().map(|p| p.repaired.clone());
            let widths = planning.widths;
            let line = |first: bool, width: u32| {
                let (width, height) = if first {
                    (widths.first_um.unwrap_or(width), heights.first_um)
                } else {
                    (width, heights.normal_um)
                };
                planning.bead_shape.line(width, height)
            };
            let studio = planning.classic.filter(|_| strength.walls > 0);
            let correction = |first| {
                classic::PitchCorrection::new(planning.bead_shape, heights.height_um(first))
            };
            if let (true, Some(slices)) = (native, &islands) {
                let paths =
                    native::Object::build(&mesh, slices, &planning, strength, heights, &mut reads);
                let source = native::Source {
                    id,
                    name: object.name.clone(),
                    strength,
                    overrides,
                    cut,
                    contours,
                    slice_closing,
                    footprint: walled.map_or_else(|| regions.clone(), |(projected, _)| projected),
                    regions,
                    footprint_stage: slices.footprint.clone(),
                    layer_heights,
                    bottom_repair: slices.repaired.clone(),
                };
                placements
                    .push(Placement::new(id, [object.offset[0], object.offset[1]]).in_frame(frame));
                natives.push((source, paths, planning));
                continue;
            }
            let hop_areas = transfer::areas(planning, &regions);
            if let Some(areas) = &hop_areas {
                reads.bind(&areas.node, [LineWidth]);
                reads.first(&areas.node, []);
            }
            let mode = |first| {
                studio.map(|s| classic::OffsetSettings {
                    correction: correction(first),
                    resolution: planning.wall_resolution.max_deviation_um,
                    thin_nozzle_um: s.detect_thin_wall.then_some(planning.bridges.nozzle_um),
                    min_width_um: match planning.bead_shape {
                        BeadShape::Rectangular => 1,
                        BeadShape::Rounded => i64::from(if first {
                            heights.first_um
                        } else {
                            heights.normal_um
                        }),
                    },
                })
            };
            let classic = |first| Classic {
                studio: mode(first),
                count: strength.walls,
                outer: if strength.walls > 0 {
                    line(first, widths.outer_um)
                } else {
                    Default::default()
                },
                inner: if strength.walls > 1 {
                    line(first, widths.inner_um)
                } else {
                    Default::default()
                },
            };
            let (footprint, wall_layer, footprint_stage) = if let (Some(islands), Some(outlines)) =
                (&islands, &detailed)
            {
                let (projected, rings) =
                    walled.unwrap_or_else(|| (regions.clone(), outlines.clone()));
                let walls = projected.zip(&rings);
                (projected, walls, islands.footprint.clone())
            } else {
                let path = if planning.elephant_foot_um == 0 {
                    regions.clone()
                } else {
                    let role = if strength.walls == 0 { widths.solid_um } else { widths.outer_um };
                    regions.map_first_only(footprint::Compensate {
                        distance_um: planning.elephant_foot_um,
                        width_um: widths.first_um.unwrap_or(role),
                    })
                };
                let coarse =
                    path.context("Object-grid walls", |_, _| geometry::FineRegions::default());
                let walls = path.zip(&coarse);
                let node = path.node.clone();
                (path, walls, node)
            };
            let width_key = |role, first| {
                if first && widths.first_um.is_some() {
                    FirstWidth
                } else {
                    role
                }
            };
            if planning.elephant_foot_um != 0 && islands.is_none() {
                let role = if strength.walls == 0 {
                    SolidWidth
                } else {
                    OuterWidth
                };
                let keys = [ElephantFoot, width_key(role, true)];
                reads.first(&footprint_stage, keys);
            }
            let (top_walls, perimeters) = if let Some(settings) = studio.filter(|s| {
                strength.walls > 1
                    && (s.top_one_wall != TopOneWall::Off || s.only_one_wall_first_layer)
            }) {
                let (tops, paths) = TopWallBranch::build(
                    &wall_layer,
                    &regions,
                    detailed.as_ref(),
                    settings,
                    planning.machine.speed.gap_mm_s > Speed::ZERO,
                    |first| (classic(first), line(first, widths.sparse_um).width_um),
                );
                reads.lines(&tops.outer.node, planning.bead_shape, |first| {
                    vec![width_key(OuterWidth, first), ThinWalls, WallResolution]
                });
                reads.lines(&tops.zones.node, planning.bead_shape, |first| {
                    let mut keys = vec![SingleTopWall];
                    if first {
                        keys.push(SingleFirstWall);
                    }
                    if settings.top_one_wall == TopOneWall::All {
                        keys.extend([
                            TopAreaThreshold,
                            Walls,
                            GapSpeed,
                            width_key(OuterWidth, first),
                        ]);
                        if width_key(InnerWidth, first) != FirstWidth {
                            keys.extend([InnerWidth, SparseWidth]);
                        }
                    }
                    keys
                });
                (Some(tops), paths)
            } else {
                (None, wall_layer.map_first(classic(true), classic(false)))
            };
            if strength.walls == 0 {
                reads.bind(&perimeters.node, [Walls]);
            } else {
                reads.lines(&perimeters.node, planning.bead_shape, |first| {
                    let mut keys = vec![Walls, width_key(OuterWidth, first)];
                    if studio.is_some() && top_walls.is_none() {
                        keys.extend([ThinWalls, WallResolution, SingleTopWall]);
                        if first {
                            keys.push(SingleFirstWall);
                        }
                    }
                    if strength.walls > 1 && width_key(InnerWidth, first) != FirstWidth {
                        keys.push(InnerWidth);
                    }
                    keys
                });
            }
            let raw_walls = perimeters.select("Wall paths", |p| &p.walls);
            let resolve = planning.wall_resolution.max_deviation_um > 0;
            let detect = planning.bridges.enabled && studio.is_some_and(|s| s.detect_overhang_wall);
            let wall_transitions = (resolve && detect && strength.walls > 0).then(|| {
                let previous = regions.window(-1..=-1, pipeline::Boundary::Empty).unwrap();
                raw_walls.zip(&previous).map(overhang::Transitions {
                    nozzle_um: planning.bridges.nozzle_um,
                })
            });
            let wall_samples = (resolve && studio.is_some()).then(|| {
                let detail = perimeters.select("Wall fractions", |p| &p.wall_detail);
                raw_walls
                    .zip(&detail)
                    .derive("Classic wall samples", move |(paths, detail)| {
                        resolution::WallSamples {
                            paths: paths.clone(),
                            detail: detail.clone(),
                            origin: section_origin,
                        }
                    })
            });
            let wall_contours = wall_samples.as_ref().map(|samples| {
                let cuts = wall_transitions.clone().unwrap_or_else(|| {
                    raw_walls.context("Continuous contours", |_, _| WallTransitions::default())
                });
                let c = samples
                    .zip(&cuts)
                    .map(resolution::ClassicResolution(planning.wall_resolution));
                reads.bind(&c.node, [WallResolution]);
                c
            });
            let walls = if let Some(c) = &wall_contours {
                c.select("Printable walls", |w| &w.paths)
            } else if resolve {
                let paths = raw_walls.map(planning.wall_resolution);
                reads.bind(&paths.node, [WallResolution]);
                paths
            } else {
                raw_walls.clone()
            };
            let (last_wall, last_key) = if strength.walls > 1 {
                (widths.inner_um, InnerWidth)
            } else {
                (widths.outer_um, OuterWidth)
            };
            let (gap_fill, raw_interior) = if let Some(settings) = studio {
                let (gaps, interior) = GapBranch::build(
                    &perimeters,
                    settings,
                    &planning,
                    strength.density,
                    top_walls.as_ref(),
                    |first| {
                        (
                            line(first, widths.outer_um),
                            line(first, widths.inner_um),
                            correction(first),
                            heights.height_um(first),
                        )
                    },
                );
                reads.lines(&gaps.areas.node, planning.bead_shape, |first| {
                    let mut keys = vec![
                        GapSpeed,
                        Infill,
                        WallResolution,
                        width_key(InnerWidth, first),
                    ];
                    if last_key != InnerWidth && width_key(last_key, first) != FirstWidth {
                        keys.push(last_key);
                    }
                    keys
                });
                reads.lines(&gaps.axes.node, planning.bead_shape, |first| {
                    let mut keys = vec![width_key(InnerWidth, first)];
                    if settings.detect_thin_wall && width_key(OuterWidth, first) != FirstWidth {
                        keys.push(OuterWidth);
                    }
                    keys
                });
                reads.bind(&gaps.paths.node, [GapFilter]);
                reads.lines(gaps.boundary_node(), planning.bead_shape, |first| {
                    vec![width_key(last_key, first), WallResolution]
                });
                (Some(gaps), interior)
            } else {
                (None, perimeters.select("Fill area", |p| &p.interior))
            };
            let overlap = |first| bead::Overlap {
                percent: if strength.walls > 0 { planning.infill_overlap_percent } else { 0 },
                wall_pitch_um: line(first, last_wall).pitch_um,
                solid_pitch_um: line(first, widths.solid_um).pitch_um,
            };
            let overlap_keys = |first| {
                let mut keys = Vec::new();
                if strength.walls > 0 {
                    keys.push(InfillOverlap);
                    if planning.infill_overlap_percent != 0 {
                        keys.push(width_key(last_key, first));
                        if width_key(SolidWidth, first) != FirstWidth {
                            keys.push(SolidWidth);
                        }
                    }
                }
                keys
            };
            let finish = |first| classic::Finish {
                overlap_percent: planning.infill_overlap_percent,
                solid_pitch_um: line(first, widths.solid_um).pitch_um,
                correction: correction(first),
            };
            let finish_keys = |first| {
                let mut keys = overlap_keys(first);
                if planning.infill_overlap_percent == 0 {
                    keys.push(width_key(SolidWidth, first));
                }
                keys
            };
            let classic_fill = gap_fill.as_ref().map(|gaps| {
                let fill = gaps.boundary.map_first(finish(true), finish(false));
                reads.lines(&fill.node, planning.bead_shape, finish_keys);
                fill
            });
            let interior = if let Some(fill) = &classic_fill {
                fill.map(classic::ProjectFill)
            } else if strength.walls > 0 && planning.infill_overlap_percent > 0 {
                let interior = raw_interior.map_first(overlap(true), overlap(false));
                reads.lines(&interior.node, planning.bead_shape, overlap_keys);
                interior
            } else {
                raw_interior.clone()
            };
            let outer = line(false, widths.outer_um);
            let project = planning.vertical_shell == VerticalShell::Disabled;
            let depth = |n: u8| {
                if planning.surfaces.is_some() && !project {
                    n.min(1)
                } else {
                    n
                }
            };
            let minimum = planning.surfaces.map(|c| {
                if strength.density == Density::NONE {
                    0
                } else {
                    c.minimum_sparse_area_milli_mm2
                }
            });
            let top_mask = Side::Top.mask(&regions, depth(strength.top_layers));
            let bottom_mask = Side::Bottom.mask(&regions, depth(strength.bottom_layers));
            reads.bind(&top_mask.node, [TopLayers]);
            reads.bind(&bottom_mask.node, [BottomLayers]);
            let split = interior.zip(&top_mask.zip(&bottom_mask));
            let fill_areas = if let Some(minimum_sparse_area_milli_mm2) = minimum {
                let neighbours = regions.window(-1..=1, pipeline::Boundary::Empty).unwrap();
                let prepared = split.zip(&neighbours).map(skin::Prepare {
                    minimum_sparse_area_milli_mm2,
                    projected: project,
                    top: strength.top_layers > 0,
                    bottom: strength.bottom_layers > 0,
                    opening_um: outer.width_um / 10,
                });
                reads.bind(
                    &prepared.node,
                    [
                        OuterWidth,
                        Infill,
                        MinimumSparseArea,
                        TopLayers,
                        BottomLayers,
                    ],
                );
                prepared
            } else {
                split.map(SplitFill)
            };
            let vertical_shell = (planning.vertical_shell != VerticalShell::Disabled).then(|| {
                ShellBranch::build(
                    if planning.surfaces.is_some() {
                        &interior
                    } else {
                        &raw_interior
                    },
                    classic_fill.as_ref().filter(|_| {
                        planning.surfaces.is_some()
                            && planning.vertical_shell == VerticalShell::Enabled
                            && strength.walls > 0
                    }),
                    &regions,
                    &fill_areas,
                    strength,
                    &planning,
                    heights,
                )
            });
            if let Some(shell) = &vertical_shell {
                reads.lines(&shell.partition.node, planning.bead_shape, |first| {
                    let mut keys =
                        vec![TopLayers, BottomLayers, Walls, width_key(SolidWidth, first)];
                    if planning.surfaces.is_some()
                        || ((strength.top_layers == 1 || strength.bottom_layers == 1)
                            && width_key(OuterWidth, first) != FirstWidth)
                    {
                        keys.push(OuterWidth);
                    }
                    let rounded = planning.bead_shape == BeadShape::Rounded;
                    if (planning.top_shell_thickness_um > 0
                        || planning.bottom_shell_thickness_um > 0)
                        && (first || !rounded)
                    {
                        keys.push(LayerHeight);
                    }
                    if planning.bottom_shell_thickness_um > 0 && (!first || !rounded) {
                        keys.push(FirstLayerHeight);
                    }
                    keys
                });
            }
            let projected = vertical_shell.as_ref().map_or(&fill_areas, |p| &p.areas);
            let inner = line(false, widths.inner_um);
            let shell_um = if strength.walls == 0 {
                0
            } else {
                outer.width_um / 2 + outer.pitch_um + i64::from(strength.walls - 1) * inner.pitch_um
            };
            let wall_pitch_um = if strength.walls > 0 {
                inner.pitch_um
            } else {
                0
            };
            let surfaces = minimum.map(|minimum_sparse_area_milli_mm2| {
                let faces = projected.zip(&interior).map(skin::Faces {
                    minimum_sparse_area_milli_mm2,
                    shell_um,
                    wall_pitch_um,
                    solid_pitch_um: line(false, widths.solid_um).pitch_um,
                });
                let mut keys = vec![Walls, OuterWidth, SolidWidth, Infill, MinimumSparseArea];
                if strength.walls > 0 {
                    keys.push(InnerWidth);
                }
                reads.pitch(&faces.node, planning.bead_shape, keys);
                faces
            });
            let partition = surfaces.as_ref().unwrap_or(projected);
            let raw_sparse = partition.select("Sparse area", |areas| &areas.sparse);
            let direction = contours.context("Direction", |_, id| {
                if id.0.is_multiple_of(2) {
                    Direction::Horizontal
                } else {
                    Direction::Vertical
                }
            });
            let solid = |area: &LayerPort<Regions>| {
                let lines = |first| SolidLines {
                    line: line(first, widths.solid_um),
                };
                area.zip(&direction).map_first(lines(true), lines(false))
            };
            // The grid follows the immutable source mesh, independent of placement
            // metadata. Only the coordinate perpendicular to the lines sets phase.
            let grid = direction.derive("Sparse grid", move |&axis| {
                let origin_um = center_um[usize::from(axis == Direction::Horizontal)];
                // Match the source origin to the object/placement grid once.
                // Keep the pitch fractional when stepping away from this row.
                (axis, origin_um * 1000)
            });
            let sparse = |first| {
                let line = line(first, widths.sparse_um);
                let height = if first { heights.first_um } else { heights.normal_um };
                let pitch = planning.bead_shape.spacing_um(line.width_um, height);
                (Rectilinear::new(strength.density, line, pitch), pitch)
            };
            let (first_sparse, _) = sparse(true);
            let (normal_sparse, normal_pitch) = sparse(false);
            let connect = |first| ConnectInfill {
                settings: strength.infill_connections,
                grid: if first { first_sparse } else { normal_sparse },
                correction: studio.map(|_| correction(first)),
                overlap_um: overlap(first).extension(),
                deviation_um: if strength.walls == 0 { 0 } else { planning.wall_resolution.max_deviation_um },
            };
            // Studio selects guides and post-rim walks before testing the
            // printable approximation against the actual wall paths.
            let fit_sparse =
                wall_contours.is_some() && strength.infill_connections == InfillConnections::Studio;
            // Fully dense fill fits a different spacing to the fill bounds.
            let sparse_grid = (fit_sparse
                && studio.is_some()
                && strength.density > Density::NONE
                && strength.density < Density::FULL)
            .then(|| {
                connect::SparseGrid::build(&grid, section_origin, connect(true), connect(false))
            });
            let shell_source = vertical_shell
                .as_ref()
                .filter(|branch| branch.mode == VerticalShell::Enabled && classic_fill.is_some())
                .zip(surfaces.as_ref());
            let sparse_outline = classic_fill.as_ref().map(|detail| {
                let source = connect::Outline::build(&interior, detail);
                let Some((shell, faces)) = shell_source else {
                    return source;
                };
                // Fill.cpp, SurfaceFillParams::operator<. In our single
                // extruder rectilinear pair, smaller spacing goes first.
                // On ties sparse sorts first by its lower density.
                let precedes = [true, false].map(|first| {
                    let solid = line(first, widths.solid_um);
                    planning
                        .bead_shape
                        .spacing_um(solid.width_um, heights.height_um(first))
                        < normal_pitch
                });
                let priority = grid.context("Solid precedes sparse", move |_, layer| {
                    precedes[usize::from(layer.0 != 0)]
                });
                connect::Outline::with_shell(&source, shell, faces, &priority)
            });
            let sparse_lines =
                |area: &LayerPort<Regions>,
                 reads: &mut reads::Reads,
                 lattice: Option<&LayerPort<connect::SparseGrid>>| {
                    let infill = area.zip(&grid).map_first(first_sparse, normal_sparse);
                    reads.lines(&infill.node, planning.bead_shape, |first| {
                        vec![Infill, width_key(SparseWidth, first)]
                    });
                    let pass = ConnectInfill::build(
                        &infill,
                        area,
                        (!fit_sparse).then_some(&walls),
                        sparse_outline.as_ref(),
                        lattice,
                        [connect(true), connect(false)],
                    );
                    if let Some(contours) = &pass.contours {
                        reads.lines(&contours.node, planning.bead_shape, |first| {
                            let mut keys = vec![width_key(SparseWidth, first)];
                            if shell_source.is_some() {
                                for key in [width_key(SolidWidth, first), SparseWidth] {
                                    if !keys.contains(&key) {
                                        keys.push(key);
                                    }
                                }
                                if first && planning.bead_shape == BeadShape::Rounded {
                                    keys.push(LayerHeight);
                                }
                            }
                            keys
                        });
                    }
                    let connected_infill = &pass.connected;
                    if let Some(walk) = &pass.walk {
                        reads.lines(&walk.node, planning.bead_shape, |first| {
                            vec![
                                InfillConnectionLength,
                                Infill,
                                width_key(SparseWidth, first),
                            ]
                        });
                    } else if strength.infill_connections == InfillConnections::Separate {
                        reads.bind(&connected_infill.node, [InfillConnectionLength]);
                    } else {
                        reads.lines(&connected_infill.node, planning.bead_shape, |first| {
                            let mut keys = vec![
                                InfillConnectionLength,
                                Infill,
                                width_key(SparseWidth, first),
                            ];
                            keys.extend(
                                overlap_keys(first).into_iter().filter(|k| *k != FirstWidth),
                            );
                            if strength.walls > 0 {
                                keys.push(WallResolution);
                            }
                            keys
                        });
                    }
                    pass
                };
            let prepared = planning.bridges.enabled.then(|| {
                let guide_grid = sparse_grid.as_ref().filter(|_| surfaces.is_some()).cloned();
                let prep = bridge::Detection {
                    // Air directions need the fill boundary even if there
                    // are no sparse rows or connections are disabled.
                    classic: classic_fill
                        .as_ref()
                        .filter(|_| surfaces.is_some())
                        .cloned(),
                    guide_grid,
                    settings: planning.bridges,
                    solid: line(false, widths.solid_um),
                    bead_shape: planning.bead_shape,
                    layer_um: heights.normal_um,
                    over_sparse: strength.density < Density::FULL,
                    walls: strength.walls,
                    outer,
                    inner,
                }
                .build(
                    &regions,
                    &interior,
                    partition,
                    projected,
                    &raw_sparse,
                    |area| sparse_lines(area, &mut reads, None),
                );
                if let Some(guides) = &prep.direction_guides {
                    reads.lines(&guides.node, planning.bead_shape, |first| {
                        vec![
                            InfillConnectionLength,
                            Infill,
                            width_key(SparseWidth, first),
                        ]
                    });
                }
                let mut keys = vec![Infill, SolidWidth, Walls];
                if strength.walls > 0 {
                    keys.extend([OuterWidth, InnerWidth]);
                }
                reads.pitch(&prep.candidates.node, planning.bead_shape, keys);
                if surfaces.is_none()
                    || planning.bridges.thick_external
                    || strength.density == Density::FULL
                {
                    reads.bind(&prep.areas.node, [BridgeAngle, BridgeFlow, LayerHeight]);
                } else {
                    let mut keys = vec![BridgeAngle, BridgeFlow, SolidWidth];
                    if planning.bead_shape == BeadShape::Rectangular {
                        keys.push(LayerHeight);
                    }
                    reads.pitch(&prep.areas.node, planning.bead_shape, keys);
                }
                prep
            });
            let bridge_areas = prepared.as_ref().map(|p| &p.areas);
            let rims = bridge_areas.filter(|_| strength.walls > 0).map(|areas| {
                solid::rims(
                    areas,
                    partition,
                    shell_source.map(|(branch, _)| &branch.partition),
                    line(false, widths.solid_um).pitch_um,
                    correction(false),
                )
            });
            let sparse_area = if let Some(r) = &rims {
                reads.pitch(&r.node, planning.bead_shape, vec![SolidWidth]);
                r.select("Sparse after rims", |a| &a.sparse)
            } else if let Some(areas) = bridge_areas {
                areas.select("Residual sparse area", |a| &a.sparse)
            } else {
                raw_sparse.clone()
            };
            // A wall-free object has no rims. Its sparse remainder still
            // supplies the next layer's narrow-shell contact test.
            let sparse_contact = if let Some(r) = &rims {
                Some(r.derive("Sparse contact", |r| r.sparse_contact.clone()))
            } else {
                bridge_areas.map(|a| a.derive("Sparse contact", |a| a.sparse_contact.clone()))
            };
            let (top_area, bottom_area) = if let Some(areas) = bridge_areas {
                (
                    areas.select("Top area", |a| &a.top),
                    areas.select("Bottom area", |a| &a.bottom),
                )
            } else {
                (
                    partition.select("Top area", |a| &a.top),
                    partition.select("Bottom area", |a| &a.bottom),
                )
            };
            let connect::SparseLines {
                clips: infill,
                connected: contour_paths,
                walk: sparse_walks,
                contours: sparse_contours,
            } = sparse_lines(&sparse_area, &mut reads, sparse_grid.as_ref());
            // Enforce our dense-fill link limit before simplification.
            let connected_infill = if let Some(walk) = &sparse_walks {
                let fits = ConnectInfill::fit(
                    walk,
                    &sparse_area,
                    &walls,
                    section_origin,
                    connect(true),
                    connect(false),
                );
                reads.lines(&fits.node, planning.bead_shape, |first| {
                    let mut keys = overlap_keys(first);
                    let width = width_key(SparseWidth, first);
                    if !keys.contains(&width) {
                        keys.push(width);
                    }
                    keys.push(WallResolution);
                    keys
                });
                fits
            } else {
                contour_paths.clone()
            };
            let allowance = [true, false].map(|first| {
                if surfaces.is_some() && strength.walls > 0 {
                    let resolution = planning.wall_resolution.max_deviation_um;
                    solid::TurnClearance {
                        allowance_um: overlap(first).extension() + i64::from(resolution),
                        fit_um: wall_contours.as_ref().map_or(0, |_| resolution),
                    }
                } else {
                    solid::TurnClearance::default()
                }
            });
            let solids = solid::SolidOptions {
                center_um,
                monotonic_sub_top: planning.surfaces.is_some_and(|s| s.monotonic_sub_top),
                allowance,
                narrow: planning.detect_narrow_internal_solid_infill,
                floating: planning.detect_floating_vertical_shell,
                first: line(true, widths.solid_um),
                normal: line(false, widths.solid_um),
                nozzle_um: planning.bridges.nozzle_um,
            }
            .build(solid::SolidInput {
                band_limit: gap_fill.as_ref().map(|gaps| classic::BandLimit {
                    boundary: &gaps.boundary,
                    first: finish(true),
                    normal: finish(false),
                }),
                regions: &regions,
                interior: &raw_interior,
                walls: &walls,
                top: &top_area,
                bottom: &bottom_area,
                surfaces: surfaces.as_ref(),
                bridges: prepared.as_ref(),
                rims,
                sparse: &sparse_area,
                sparse_contact,
                direction: &direction,
                connected: &connected_infill,
                seam_walks: sparse_walks.as_ref().map(|_| &contour_paths),
            });
            if let Some(limit) = &solids.band_boundary {
                reads.lines(&limit.node, planning.bead_shape, finish_keys);
            }
            if let Some(sub_top) = &solids.sub_top {
                reads.lines(&sub_top.node, planning.bead_shape, |first| {
                    vec![width_key(SolidWidth, first), MonotonicSubTop]
                });
            }
            let (top_area, bottom_area) = if let Some(areas) = &solids.areas {
                (
                    areas.select("Top after narrow fill", |a| &a.top),
                    areas.select("Bottom after narrow fill", |a| &a.bottom),
                )
            } else {
                (top_area, bottom_area)
            };
            let (top_raster, top_skin) = if planning
                .surfaces
                .is_some_and(|s| s.top_pattern == TopPattern::MonotonicLines)
                && planning.machine.speed.gap_mm_s > Speed::ZERO
            {
                let rows = |first| {
                    let line = line(first, widths.solid_um);
                    let height = if first {
                        heights.first_um
                    } else {
                        heights.normal_um
                    };
                    let pitch = planning.bead_shape.spacing_um(line.width_um, height);
                    skin::monotonic::Rows {
                        line,
                        step_nm: (pitch * 100.) as i64 * 10,
                    }
                };
                let (raster, lines) = TopRaster::build(
                    &top_area,
                    &raw_interior,
                    &grid,
                    rows(true),
                    rows(false),
                    studio.map_or(0, |s| s.filter_out_gap_fill_um),
                );
                reads.lines(&raster.residual.node, planning.bead_shape, |first| {
                    vec![width_key(SolidWidth, first)]
                });
                reads.lines(&raster.gaps.node, planning.bead_shape, |first| {
                    vec![width_key(SolidWidth, first), GapFilter, GapSpeed]
                });
                (Some(raster), lines)
            } else {
                (None, solid(&top_area))
            };
            let (bottom_draft, bottom_skin) =
                if planning.surfaces.is_some_and(|s| s.monotonic_bottom) {
                    let (draft, paths) = solid::bottom(
                        &bottom_area,
                        &direction,
                        &walls,
                        [true, false].map(|first| line(first, widths.solid_um)),
                        allowance,
                    );
                    reads.lines(&draft.node, planning.bead_shape, |first| {
                        vec![width_key(SolidWidth, first), MonotonicBottom]
                    });
                    (Some(draft), paths)
                } else {
                    (None, solid(&bottom_area))
                };
            let exposed_tops = acceleration::classify(&planning, &top_skin, &regions);
            let plain_keys = |first| vec![width_key(SolidWidth, first)];
            let monotonic_keys = |first| vec![width_key(SolidWidth, first), MonotonicTop, GapSpeed];
            let turn_keys = |first| {
                let mut keys = overlap_keys(first);
                if !keys.contains(&width_key(SolidWidth, first)) {
                    keys.push(width_key(SolidWidth, first));
                }
                keys.push(WallResolution);
                keys
            };
            let drafts = [solids.draft.as_ref().map(|d| &d.node), solids.bands.as_ref().map(|d| &d.node)];
            for node in drafts.into_iter().flatten() {
                reads.lines(node, planning.bead_shape, plain_keys);
            }
            if let Some(raster) = &top_raster {
                reads.lines(&raster.rows.node, planning.bead_shape, monotonic_keys);
            }
            let monotonic = surfaces.is_some() && top_raster.is_none();
            reads.lines(&top_skin.node, planning.bead_shape, |first| {
                if monotonic { monotonic_keys(first) } else { plain_keys(first) }
            });
            let turns = surfaces.is_some() && strength.walls > 0;
            reads.lines(&solids.paths.node, planning.bead_shape, |first| {
                if turns { turn_keys(first) } else { plain_keys(first) }
            });
            reads.lines(&bottom_skin.node, planning.bead_shape, |first| {
                if turns && bottom_draft.is_some() { turn_keys(first) } else { plain_keys(first) }
            });
            let bridges = prepared.map(|prep| {
                prep.finish(
                    &walls,
                    &connected_infill,
                    &solids.seamed,
                    &raw_sparse,
                    planning.wall_resolution.max_deviation_um,
                )
            });
            if let Some(b) = &bridges {
                reads.bind(&b.proposed.node, [BridgeFlow]);
                reads.bind(&b.external.node, [WallResolution]);
                if planning.bridges.thick_external {
                    reads.bind(&b.air_draft.node, [BridgeFlow]);
                } else {
                    reads.pitch(&b.air_draft.node, planning.bead_shape, vec![SolidWidth]);
                }
            }
            let (internal, external) = if let Some(b) = &bridges {
                (
                    b.internal.select("Internal bridge lines", |p| &p.lines),
                    b.external.select("External bridge lines", |p| &p.lines),
                )
            } else {
                let empty = top_skin.context("No bridges", |_, _| BridgeLines::default());
                (empty.clone(), empty)
            };
            let skins = top_skin.zip(&bottom_skin);
            let spans = internal.zip(&external);
            let raw_gaps = gap_fill
                .as_ref()
                .map(|g| g.paths.select("Deposited gap geometry", |t| &t.geometry))
                .unwrap_or_else(|| walls.context("No variable paths", |_, _| GapPaths::default()));
            let raw_gaps = match &top_raster {
                Some(t) => t.with_perimeter_gaps(&raw_gaps),
                None => raw_gaps,
            };
            let bundle = |walls: &LayerPort<WallPaths>,
                          solid: &LayerPort<SolidPaths>,
                          gaps: &LayerPort<GapPaths>| {
                let fill_paths = skins.zip(solid).zip(&spans);
                walls
                    .zip(gaps)
                    .zip(&connected_infill)
                    .zip(&fill_paths)
                    .derive("Layer paths", |(base, fill)| {
                        let (walls, sparse) = &**base;
                        let (dense, bridges) = &**fill;
                        let (skins, solids) = &**dense;
                        planning::LayerPaths {
                            walls: walls.0.clone(),
                            gaps: walls.1.clone(),
                            wall_cuts: None,
                            wall_beads: Artifact::default(),
                            sparse: sparse.clone(),
                            top: skins.0.clone(),
                            bottom: skins.1.clone(),
                            solids: solids.clone(),
                            internal: bridges.0.clone(),
                            external: bridges.1.clone(),
                        }
                    },
                )
            };
            let original = bundle(&walls, &solids.seamed, &raw_gaps);
            // Classic bridge flow is geometric. Disabling the optional rate
            // policy must not change the strand or the seam-cut geometry.
            let wall_bands = (detect || planning.machine.speed.split_overhangs()).then(|| {
                overhang::build(
                    &walls,
                    detect.then_some(&raw_walls),
                    wall_contours.as_ref(),
                    &original,
                    &regions,
                    planning.bridges.nozzle_um,
                )
            });
            let final_walls = if let Some(bands) = &wall_bands {
                bands.select("Split walls", |b| &b.walls)
            } else {
                walls.clone()
            };
            let limits = if let Some(bands) = &wall_bands {
                bands.select("Local wall bands", |a| &a.limits)
            } else {
                walls.context("No partial overhangs", |_, _| vec![])
            };
            // Classic classification affects the available openings, independently
            // of numeric speeds or the deposited paths used to audit contact.
            let seam_outlines = detailed
                .clone()
                .unwrap_or_else(|| seam::on_section_grid(&regions));
            let seam_contours =
                wall_transitions
                    .as_ref()
                    .zip(wall_samples.as_ref())
                    .zip(wall_contours.as_ref())
                    .filter(|_| planning.seam == Seam::Aligned)
                    .map(|((cuts, samples), fitted)| {
                        let arcs = fitted.select("External arc boundaries", |w| &w.arc_ends);
                        let previous = seam_outlines
                            .window(-1..=-1, pipeline::Boundary::Empty)
                            .unwrap();
                        let contours = samples.zip(cuts).zip(&arcs.zip(&previous)).map(
                            overhang::SeamContours {
                                resolution: planning.wall_resolution,
                                nozzle_um: planning.bridges.nozzle_um,
                            },
                        );
                        reads.bind(&contours.node, [WallResolution]);
                        contours
                    });
            let seam_walls = seam_contours
                .as_ref()
                .map(|c| c.select("Opening contours", |w| &w.paths))
                .or_else(|| {
                    wall_contours
                        .as_ref()
                        .map(|c| c.select("Seam contours", |w| &w.seams))
                });
            let seams = (planning.seam == Seam::Aligned && strength.walls > 0).then(|| {
                let stages = seam::build(
                    &mesh,
                    (
                        seam_walls.as_ref().unwrap_or(&walls),
                        seam_contours.as_ref(),
                    ),
                    &seam_outlines,
                    frame,
                    object.offset[2] as f32,
                    seam::AlignedSettings {
                        nozzle_um: planning.bridges.nozzle_um,
                        away_from_overhangs: planning.seam_placement_away_from_overhangs,
                    },
                    widths,
                );
                reads.bind(&stages.candidates.node, [OuterWidth]);
                reads.first(&stages.candidates.node, [width_key(OuterWidth, true)]);
                reads.bind(&stages.scores.node, [SeamsAvoidOverhangs]);
                reads.first(&stages.scores.node, Vec::new());
                reads.bind(&stages.alignment.node, [WallSeam]);
                stages
            });
            let classified = final_walls.zip(&limits);
            let gap_um = planning.seam_gap_um;
            let wall_starts = if let Some(stages) = &seams {
                let starts = wall_starts::AlignedStarts {
                    gap_um,
                    direction: planning.loop_direction,
                };
                if let Some(source) = &seam_walls {
                    classified
                        .zip(&stages.targets.zip(source))
                        .map(wall_starts::ContourStarts(starts))
                } else {
                    classified.zip(&stages.targets).map(starts)
                }
            } else {
                classified.map(wall_starts::SelectStarts {
                    // Only Studio's order knows the others.
                    seam: match planning.seam {
                        Seam::Nearest | Seam::Random => Seam::Rear,
                        seam => seam,
                    },
                    gap_um,
                    direction: planning.loop_direction,
                })
            };
            reads.bind(&wall_starts.node, [WallSeam, SeamGap]);
            let starts = wall_starts.select("Wall traversals", |a| &a.loops);
            let wall_beads = detect.then(|| {
                let beads = wall_starts
                    .select("Deposited wall bands", |a| &a.limits)
                    .map(overhang::WallStrand::new(planning, heights.normal_um));
                if planning.bridges.thick_external {
                    reads.bind(&beads.node, [BridgeFlow]);
                } else {
                    reads.deposition(&beads.node, planning.bridges, [InnerWidth, LayerHeight]);
                }
                beads
            });
            let beads = wall_beads
                .clone()
                .unwrap_or_else(|| starts.context("Regular walls", |_, _| WallBeads::default()));
            let gap_paths = if gap_fill.is_some() || top_raster.is_some() {
                let port = raw_gaps
                    .zip(&walls.zip(&starts))
                    .derive("Gap wall exits", |(gaps, source)| {
                        (gaps.clone(), classic::exits(gaps, &source.0, &source.1))
                    })
                    .map(classic::StartLoops {
                        resolution_um: planning.wall_resolution.max_deviation_um,
                        gap_um,
                        direction: planning.loop_direction,
                    });
                reads.bind(&port.node, [SeamGap, WallResolution]);
                port
            } else {
                raw_gaps
            };
            let paths = bundle(&final_walls, &solids.seamed, &gap_paths);
            // The audit counts actual deposits, including speed splits.
            // Ordering and wall bands only require unsplit chain geometry.
            let support = planning.support_check.map(|settings| {
                let checked = if solids.detect_floating {
                    bundle(&final_walls, &solids.marked, &gap_paths)
                } else {
                    paths.clone()
                };
                let checked =
                    checked
                        .zip(&wall_starts.zip(&beads))
                        .derive("Deposited paths", |(p, wall)| planning::LayerPaths {
                            wall_cuts: wall.0.changed.then(|| wall.0.loops.clone()),
                            wall_beads: wall.1.clone(),
                            ..(**p).clone()
                        });
                SupportBranch::build(settings, &cut, &regions, &checked)
            });
            // Simplification and overhang splits preserve loop indices. Nest
            // before splitting so lower-layer support cannot invalidate it.
            let wall_nesting = (planning.routing != Routing::Scanlines && strength.walls > 0)
                .then(|| walls.map(nesting::NestWalls));
            let nesting = wall_nesting
                .clone()
                .unwrap_or_else(|| paths.context("No wall nesting", |_, _| WallNesting::default()));
            let routing_input = paths.zip(&nesting.zip(&starts));
            let top_order = match &top_raster {
                Some(t) => t.rows.select("Monotonic islands", |r| &r.island_ends),
                None => top_skin.context("No monotonic islands", |_, _| Vec::new()),
            };
            let island_order = (planning.routing == Routing::Studio)
                .then(|| regions.map(planning::studio::ChainIslands));
            let order = if let Some(islands) = &island_order {
                let sweep = match &top_raster {
                    Some(t) => t.sweep.select("Initial top row order", |s| &s.order),
                    None => top_skin.context("No top sweep", |_, _| Vec::new()),
                };
                let surfaces = match &solids.draft {
                    Some(draft) => {
                        draft.derive("Split solid surfaces", |s| s.shared_surfaces.clone())
                    }
                    None => paths.context("No split solid surfaces", |_, _| Vec::new()),
                };
                let anchors = match &gap_fill {
                    Some(g) => g.paths.select("Gap search positions", |t| &t.anchors),
                    None => walls.context("No gap anchors", |_, _| classic::GapAnchors::default()),
                };
                let sources = surfaces.zip(&anchors);
                routing_input
                    .zip(&top_order.zip(&sweep).zip(&sources).zip(islands))
                    .map(planning::studio::Order { center: center_um })
            } else {
                routing_input.zip(&top_order).map(planning::OrderPaths {
                    shorter: planning.routing == Routing::Shorter,
                })
            };
            if surfaces.is_some() {
                reads.bind(&order.node, [MonotonicTop]);
            }
            let route_candidates = (planning.routing == Routing::Shorter)
                .then(|| order.zip(&routing_input).map(planning::routes::BuildRoutes));
            let skins = top_skin
                .all()
                .zip(&bottom_skin.all())
                .zip(&solids.marked.all())
                .zip(&internal.all().zip(&external.all()));
            let features = final_walls
                .all()
                .zip(&gap_paths.all())
                .zip(&infill.all().zip(&connected_infill.all()))
                .zip(&skins);
            parts.push(ObjectPaths {
                features,
                paths,
                walls: final_walls,
                runs: starts.all().zip(&beads.all()),
            });
            placements
                .push(Placement::new(id, [object.offset[0], object.offset[1]]).in_frame(frame));
            branches.push(Branch {
                id,
                name: object.name.clone(),
                strength,
                overrides,
                cut,
                contours,
                slice_closing,
                islands: islands.map(|p| p.outlines),
                regions,
                footprint,
                footprint_stage,
                perimeters,
                top_walls,
                gap_fill,
                gap_paths,
                raw_walls,
                wall_transitions,
                wall_contours,
                seam_contours,
                walls,
                wall_bands,
                seams,
                wall_starts,
                wall_beads,
                raw_interior,
                classic_fill,
                interior,
                top_mask,
                bottom_mask,
                fill_areas,
                vertical_shell,
                surfaces,
                top_raster,
                solids,
                bridges,
                top_area,
                bottom_area,
                sparse_area,
                direction,
                exposed_tops,
                top_skin,
                bottom_draft,
                bottom_skin,
                infill,
                sparse_contours,
                sparse_walks,
                connected_infill,
                support,
                internal_regions: None,
                infill_crossings: None,
                infill_links: None,
                route_candidates,
                hop_areas,
                wall_nesting,
                island_order,
                order,
                layer_heights,
                bottom_repair,
                studio_stages: vec![],
                studio_bridges: None,
                shown: None,
                strands: None,
            });
        }
        let placements = Port::source("XY placement", Artifact::new(placements));
        let (sources, objects): (Vec<_>, Vec<_>) =
            natives.into_iter().map(|(source, object, own)| ((source, own), object)).unzip();
        let travels = native.then(|| native::MotionSource::new(&objects));
        let standing = objects.iter().map(|o| o.standing.clone()).collect();
        let brims = native::BrimBranch::build(
            standing, &placements, &planning, heights, plate.bed_size, &area, &mut reads,
        );
        let validate = validation::Validate::new(plate, planning, area);
        let route =
            native::RouteBranch::build(&objects, &placements, &brims.loops, &planning, &mut reads);
        let extent =
            procedures::PlateExtent::build(extents, &placements, &brims.areas, &planning);
        for (slot, (((source, own), object), strokes)) in
            sources.into_iter().zip(objects).zip(&route.objects).enumerate()
        {
            let placement = placements.derive("Placement", move |all| all[slot]);
            let (mut branch, paths) = native::branch(source, object, strokes, &placement, &own);
            branch.studio_stages.extend(travels.iter().map(|t| t.overhangs[slot].clone()));
            branches.push(branch);
            parts.push(paths);
        }
        let schedule = planning::routes::schedule(&branches, native.then_some(&route), planning.sequence);
        reads.switches(&schedule.node, &[Switch::PrintSequence]);
        let (route_selection, orders) = planning::routes::build(&branches, &placements, &schedule);
        let fitted = fitted::build(&branches, &orders, &schedule);
        let mut ordered = Vec::with_capacity(parts.len());
        for ((b, part), order) in branches.iter_mut().zip(parts).zip(orders) {
            if planning.check_infill_links() && !b.is_native() {
                retraction::build(b, &order, &part.paths, &part.walls, planning, &mut reads);
            }
            ordered.push(part.features.zip(&order.all().zip(&part.runs)));
        }
        let assembled = Port::gather(ordered).zip(&placements).then(Assemble {
            heights,
            count: branches.len(),
        });
        reads.bind(&assembled.node, [LayerHeight, FirstLayerHeight]);
        if !native {
            overhang::declare(&branches, &assembled.node, planning, &mut reads);
        }
        let deposits = assembled.zip(&schedule).then(planning::PlaceDeposits);
        let gaps = deposits.select("Transfer gaps", |p| &p.gaps);
        let bed_size = plate.bed_size;
        let bed_um = bed_size.map(|mm| (f64::from(mm) * 1000.).round() as i64);
        let travels = travels
            .map(|t| t.travels(&route.layers, &placements, &extent.layers, &deposits, &planning, bed_um));
        let moves = travels.as_ref().map(|t| &t.moves);
        let transfer_policy = match &travels {
            Some(travels) => {
                let mut keys =
                    vec![RetractDistance, RetractSpeed, DeretractSpeed, MinTravel, TravelSpeed];
                if planning.wipe.enabled {
                    keys.extend([WipeDistance, BeforeWipe]);
                }
                keys.push(HopHeight);
                if planning.hop.height_um > 0 {
                    keys.extend([HopAbove, HopBelow, BedWidth, BedDepth]);
                }
                keys.extend([DefaultAccel, TravelAccel, FirstTravelAccel, ShortTravelAccel]);
                if planning.acceleration.default > 0 {
                    keys.extend([FirstAccel, InnerAccel, OuterAccel, TopAccel, SparseAccel]);
                }
                if planning.reduce_infill_retraction {
                    keys.extend([InnerWidth, Infill]);
                }
                reads.bind(&travels.stage, keys);
                let mut switches =
                    vec![Switch::LayerRetraction, Switch::InfillRetraction, Switch::Wipe];
                if planning.hop.height_um > 0 {
                    switches.push(Switch::LiftStrategy);
                }
                if planning.profile.controller.is_some() {
                    switches.push(Switch::FirstLayerScan);
                }
                reads.switches(&travels.stage, &switches);
                reads.bind(
                    &travels.moves.node,
                    [RetractDistance, RetractSpeed, DeretractSpeed, MinTravel],
                );
                reads.switches(&travels.moves.node, &[Switch::LayerRetraction]);
                Some(TransferBranch::native(travels))
            }
            None => TransferBranch::build(
                planning, plate.bed_size, &branches, &placements, &deposits, &gaps,
            ),
        };
        let transfers = transfer_policy
            .as_ref()
            .map_or_else(|| gaps.then(planning.travel), |t| t.routes.clone());
        let print = deposits.zip(&transfers).then(planning::ExpandMotion);
        let acceleration = AccelerationBranch::build(
            planning, &branches, &placements, &print, &transfers, moves,
        );
        if let Some(a) = acceleration.as_ref().filter(|_| !native) {
            let mut keys = vec![
                DefaultAccel,
                FirstAccel,
                InnerAccel,
                OuterAccel,
                TopAccel,
                SparseAccel,
                TravelAccel,
                FirstTravelAccel,
                ShortTravelAccel,
            ];
            if planning.acceleration.top != 0 || planning.acceleration.short_travel != 0 {
                keys.push(MinTravel);
            }
            reads.bind(&a.plan.node, keys);
        }
        let overhangs = if native {
            Port::source("Speeds are those of the walls", Artifact::default())
        } else if planning.machine.speed.overhang_wall_mm_s.is_some() {
            overhang::link(&branches, &placements, &print)
        } else {
            Port::source("No wall slowdown", Artifact::default())
        };
        let retraction = if let Some(t) = transfer_policy.as_ref().filter(|_| native) {
            t.retraction.clone()
        } else if let Some(t) = &transfer_policy {
            reads.bind(&t.decisions.node, [RetractDistance, MinTravel]);
            if let Some(crossings) = &t.crossings {
                reads.bind(&crossings.node, [HopHeight]);
            }
            if let Some(w) = &t.wipes {
                reads.bind(&w.node, [WipeDistance]);
            }
            let mut keys = vec![HopHeight];
            if planning.hop.height_um > 0 {
                keys.extend([HopAbove, HopBelow]);
                if matches!(planning.hop.strategy, HopStrategy::Spiral | HopStrategy::Auto) {
                    keys.extend([BedWidth, BedDepth]);
                }
            }
            reads.bind(&transfers.node, keys);
            let mut keys = vec![RetractDistance, RetractSpeed, DeretractSpeed];
            if t.wipes.is_some() {
                keys.extend([BeforeWipe, WipeDistance]);
            }
            reads.bind(&t.retraction.node, keys);
            t.retraction.clone()
        } else {
            let plain = if planning.check_infill_links() {
                retraction::link(&branches, &placements, &transfers, planning.machine.retraction)
            } else {
                transfers.then(planning.machine.retraction)
            };
            reads.bind(&plain.node, [RetractDistance, RetractSpeed, DeretractSpeed, MinTravel]);
            plain
        };
        let plate = assembled;
        let flow_geometry = print.zip(&fitted);
        // Studio's paths bring their volume with them.
        let bridges = if native { BridgeSettings::default() } else { planning.bridges };
        let extrusion = flow_geometry.then(machine::Deposition {
            external: bridges.external_flow(),
            shape: planning.bead_shape,
            multiplier_bp: planning.machine.extrusion.multiplier_bp,
        });
        let filament = extrusion
            .select("Volume totals", |p| &p.volumes)
            .then(machine::MapFilament {
                diameter_nm: planning.machine.extrusion.filament_diameter_nm,
            });
        reads.deposition(&extrusion.node, bridges, [Multiplier]);
        reads.bind(&filament.node, [Diameter]);
        let demand = extrusion.select("Flow demand", |p| &p.demand);
        let monotonic =
            planning.travel == Travel::Direct && branches.iter().any(|b| b.top_raster.is_some());
        // Studio's paths have their speeds before and after the slowdown for cooling.
        let mut studio = None;
        let mut written = None;
        let speeds = [
            FirstLayerSpeed,
            FirstFillSpeed,
            OverhangWallSpeed,
            OverhangQuarter,
            OverhangHalf,
            OverhangThreeQuarters,
            OverhangFull,
            WallSpeed,
            InnerWallSpeed,
            SmallLoopSpeed,
            SmallLoopRadius,
            InfillSpeed,
            GapSpeed,
            SkinSpeed,
            TopSpeed,
            VerticalShellSpeed,
            BridgeSpeed,
            MaxFlow,
            TravelSpeed,
        ];
        let paces = travels.as_ref().map(|native::Travels { stage, script, moves, .. }| {
            let pace = native::Pace {
                speed: planning.machine.speed,
                gap: planning.raft_gap(heights.normal_um),
                slowdown: planning.job.slowdown,
                overhang_fan: planning.job.fan.overhang.and_then(|overhang| overhang.degree),
                extrusion: planning.machine.extrusion,
            }
            .build(&route.on_plate, script);
            // The last only moves the nozzle.
            reads.bind(&pace.speeds, &speeds[..speeds.len() - 1]);
            reads.also(&pace.speeds, &[RaftGap]);
            if planning.raft_gap_nm < 0 {
                reads.also(&pace.speeds, &[LayerHeight]);
            }
            reads.switches(&pace.speeds, &[Switch::SmoothSpeeds]);
            let mut keys = vec![SlowShortLayers, Diameter, Multiplier, TravelSpeed];
            if planning.job.slowdown.enabled {
                keys.extend([MinLayerTime, MinPrintSpeed]);
            }
            reads.bind(&pace.layers.node, keys);
            reads.switches(&pace.layers.node, &[Switch::OverhangFan]);
            let mut turning = planning.job.fan;
            if branches.len() < 2 {
                // Without a turn for overhangs the rest matters only to labels.
                turning.overhang = turning.overhang.filter(|overhang| overhang.degree.is_some());
            }
            let fan = native::Fan::new(
                &pace.layers,
                script,
                moves,
                turning,
                planning.job.slowdown.min_layer_ms,
            );
            reads.bind(&fan.layers.node, FAN);
            let switches = [Switch::OverhangFan, Switch::FullFanLayer, Switch::SlowLayerFan];
            reads.switches(&fan.layers.node, &switches);
            let of_plate = PlateStages {
                brims: brims.stage.clone(),
                order: route.stage.clone(),
                travels: stage.clone(),
                speeds: pace.speeds,
                text: pace.text,
                fan: fan.stage,
            };
            studio = Some(StudioStages(if native::one_by_one(planning.sequence, branches.len()) {
                branches.iter().map(|b| (Some(b.id), of_plate.for_object(b.id))).collect()
            } else {
                vec![(None, of_plate)]
            }));
            let done = moves.select("Finished moves", |m| &m.done);
            let lines = script
                .zip(&done)
                .zip(&pace.layers.zip(&fan.layers))
                .derive("Written layers", |(script, layers)| gcode::Written {
                    script: script.0.clone(),
                    done: script.1.clone(),
                    layers: layers.0.clone(),
                    fan: layers.1.clone(),
                });
            let marks = moves.select("Marks of layers", |m| &m.marks);
            written = Some(WrittenLayers {
                lines,
                order: route.layers.clone(),
                marks,
                fan: fan.plan,
                bed_um,
                first_layer_um: heights.first_um,
            });
            let of_moves = demand.zip(&moves.select("Speeds of moves", |m| &m.paces));
            let rates = |speeds: Port<_>| of_moves.zip(&speeds).then(native::MoveRates(planning.machine.speed));
            let (printed, cooled) = (rates(pace.printed), rates(pace.cooled));
            reads.bind(&cooled.node, speeds);
            reads.switches(&cooled.node, &[Switch::SmoothSpeeds]);
            (printed, cooled)
        });
        let speed = if let Some((printed, _)) = &paces {
            printed.clone()
        } else if monotonic || planning.machine.speed.overhang_wall_mm_s.is_some() {
            let links = if monotonic {
                transfers.derive("Top multipath moves", |routes| {
                    routes
                        .iter()
                        .filter(|t| t.is_top_link())
                        .map(|t| t.moves.start)
                        .collect()
                })
            } else {
                Port::source("No top links", Artifact::default())
            };
            demand
                .zip(&overhangs)
                .zip(&links)
                .then(machine::FeatureRates(planning.machine.speed))
        } else {
            demand.then(planning.machine.speed)
        };
        reads.bind(&speed.node, speeds);
        reads.switches(&speed.node, &[Switch::SmoothSpeeds]);
        let feature_speed = speed;
        let speed = if transfer_policy.as_ref().is_some_and(|t| t.wipes.is_some()) {
            let v = transfer::speed(planning, &feature_speed, &retraction);
            reads.bind(&v.node, [RetractSpeed]);
            v
        } else {
            feature_speed.clone()
        };
        let limits = if let Some(a) = &acceleration {
            print
                .zip(&a.plan)
                .then(acceleration::Directed(planning.profile.axes))
        } else {
            print.then(planning.profile.axes)
        };
        // The default also decides whether moves have accelerations of their own.
        reads.bind(&limits.node, [MaxX, MaxY, MaxZ, AccelX, AccelY, AccelZ, DefaultAccel]);
        let stops = retraction.select("XYZ stops", |r| &r.stops);
        let printed = if native::one_by_one(planning.sequence, branches.len()) {
            print.select("Object layers", |p| &p.by_object)
        } else {
            print.select("Plate layers", |p| &p.by_layer)
        };
        let runs = match &written {
            Some(written) => printed.zip(&written.marks).derive("Printed layers", |(runs, marks)| {
                runs.with_empty(marks.iter().map(|marks| (marks.layer, marks.object)))
            }),
            None => printed,
        };
        let settings = planning.job;
        let thermal = runs
            .select("Initial layers", |r| &r.initial)
            .then(settings.thermal);
        let runs = runs.select("Move ranges", |r| &r.runs);
        let lifecycle = print
            .select("Job endpoints", |p| &p.endpoints)
            .then(settings.lifecycle);
        let junction_deviation_um = planning.profile.junction_deviation_um;
        let (nominal, kinematics) = if let Some((printed, cooled)) = &paces {
            let speeds = printed.zip(cooled);
            let reduced =
                limits.zip(&speeds).zip(&stops).then(cooling::Reduced { junction_deviation_um });
            reads.bind(&reduced.node, [Junction]);
            (None, reduced)
        } else {
            let nominal = limits
                .zip(&speed)
                .zip(&stops)
                .then(kinematics::Kinematics { junction_deviation_um });
            reads.bind(&nominal.node, [Junction]);
            let slowdown = settings.slowdown;
            let kinematics = if slowdown.enabled && slowdown.min_layer_ms > 0 {
                let slowed = runs
                    .zip(&nominal)
                    .zip(&limits.zip(&speed).zip(&retraction))
                    .then(cooling::Slowdown { settings: slowdown, junction_deviation_um });
                reads.bind(&slowed.node, [SlowShortLayers, MinLayerTime, MinPrintSpeed, Junction]);
                slowed
            } else {
                nominal.clone()
            };
            (Some(nominal), kinematics)
        };
        reads.bind(&lifecycle.node, [StartupPrime, ParkLift]);
        reads.bind(&thermal.node, [FirstNozzle, Nozzle, FirstBed, Bed]);
        let layer_times = runs
            .zip(&Port::gather(nominal.iter().cloned().collect()))
            .zip(&kinematics.zip(&retraction))
            .then(cooling::LayerTimes);
        let fan = written.as_ref().map_or_else(
            || Port::source("Layer times decide on the fan", Artifact::default()),
            |written: &WrittenLayers| written.fan.clone(),
        );
        let cooling = layer_times.zip(&fan).then(cooling::Cooling {
            fan: written.is_none().then(|| settings.fan.of_any_order()),
            auxiliary: settings.auxiliary_fan,
            full_fan_ms: settings.slowdown.min_layer_ms,
            slows: settings.slowdown.enabled,
        });
        let mut fans = if written.is_some() { vec![MinLayerTime] } else { FAN.to_vec() };
        fans.push(SlowShortLayers);
        if settings.auxiliary_fan.is_some() {
            fans.extend([AuxiliaryFan, AuxiliaryOffLayers]);
        }
        reads.bind(&cooling.node, fans);
        let landings = if planning.bridges.enabled {
            print.then(validation::CheckLandings)
        } else {
            Port::source("No bridges", Artifact::default())
        };
        let support = Port::gather(
            branches
                .iter()
                .filter_map(|b| b.support.as_ref().map(SupportBranch::results))
                .collect(),
        );
        let models = if validate.one_by_one() { models } else { vec![] };
        let outlines = validation::clearance::outlines(models);
        let validation = print.zip(&landings).zip(&support.zip(&outlines)).then(validate);
        let mut bed = vec![BedWidth, BedDepth, BuildHeight, ParkLift];
        if !checks_support {
            bed.push(OverhangWallSpeed);
        }
        if planning.sequence == planning::Sequence::ByObject {
            bed.extend([HeadRadius, GantryHeight]);
        }
        reads.bind(&validation.node, bed);
        // An object alone has no others to hit.
        if branches.len() > 1 {
            reads.switches(&validation.node, &[Switch::PrintSequence]);
        }
        let timing = extrusion
            .zip(&kinematics)
            .zip(&retraction)
            .then(machine::EstimateTime);
        let estimate = machine::own_estimate(&timing, &filament);
        let feeds = match &paces {
            // As fast as Studio asks. The controller holds the limits of its axes.
            Some((_, cooled)) => cooled.derive("Feeds", |rates| {
                kinematics::Feeds(rates.iter().map(|rate| rate.actual_mm_s).collect())
            }),
            None => kinematics.select("Feed ceilings", |p| &p.feeds),
        };
        let notation = moves.as_ref().map_or_else(
            || Port::source("Every coordinate", Artifact::default()),
            |moves| moves.select("Notation", |m| &m.notation),
        );
        let commands = print
            .zip(&extrusion)
            .zip(&feeds.zip(&retraction).zip(&notation))
            .then(commands::BuildCommands);
        let marks = written.as_ref().map_or_else(
            || Port::source("Layers start with their moves", Artifact::default()),
            |written| written.marks.clone(),
        );
        let job = commands
            .zip(&lifecycle)
            .zip(&thermal.zip(&cooling.zip(&marks)))
            .then(job::AssembleJob {
                start: written.is_some().then_some(Targets {
                    nozzle_c: settings.thermal.first_nozzle_c,
                    bed_c: settings.thermal.first_bed_c,
                }),
            });
        if written.is_some() {
            reads.bind(&job.node, [FirstNozzle, FirstBed]);
        }
        let emit = gcode::Emit::planned(&planning, heights);
        let gcode = emit.plain(&job, &filament.select("Linear E", |f| &f.mapping), &mut reads);
        Plan {
            reads,
            export: None,
            emit,
            extent,
            acceleration,
            replay: None,
            studio,
            obstacle,
            bed_size,
            written,
            procedures: None,
            composition: None,
            runs,
            branches,
            placements,
            plate,
            planning,
            heights,
            schedule,
            route_selection,
            deposits,
            transfer_policy,
            feature_speed,
            transfers,
            print,
            fits: fitted,
            flow_geometry,
            extrusion,
            filament,
            overhangs,
            speed,
            retraction,
            notation,
            limits,
            nominal,
            kinematics,
            thermal,
            layer_times,
            cooling,
            lifecycle,
            job,
            landings,
            validation,
            timing,
            estimate,
            commands,
            gcode,
        }
    }
    pub fn slice(&self, plan: Plan, superseded: &AtomicBool) -> Result<Report> {
        // All leaves remain independently addressable. A full preview
        // joins their results without coupling their cache keys.
        let preview = plan
            .estimate
            .zip(&plan.validation.zip(&plan.gcode))
            .select("Preview", |p| &p.0);
        let preview = match &plan.procedures {
            Some(p) => preview.zip(&p.all).select("Preview with procedures", |v| &v.0),
            None => preview,
        };
        let preview = match &plan.replay {
            Some(p) => preview.zip(&p.check).select("Preview with replay", |v| &v.0),
            None => preview,
        };
        let composition = plan.composition.as_ref();
        let preview = match composition.and_then(|p| p.layout.as_ref()) {
            Some(layout) => preview.zip(layout).select("Preview with plate layout", |v| &v.0),
            None => preview,
        };
        let preview = match composition.and_then(|p| p.viewer.as_ref()) {
            Some(viewer) => preview.zip(viewer).select("Preview with viewer tags", |v| &v.0),
            None => preview,
        };
        let preview = match &plan.export {
            Some(export) => preview
                .zip(&export.file)
                .select("Preview with export checks", |v| &v.0),
            None => preview,
        };
        let shown = plan.branches.iter().filter_map(|b| b.shown.as_ref());
        let preview = shown.fold(preview, |preview, areas| {
            preview.zip(areas).select("Preview with areas", |v| &v.0)
        });
        let preview = match plan.transfer_policy.as_ref().filter(|_| plan.studio.is_some()) {
            Some(policy) => {
                preview.zip(&policy.decisions).select("Preview with retractions", |v| &v.0)
            }
            None => preview,
        };
        let run = self.engine.evaluate(&preview, superseded)?;
        let mut report = Report {
            machine: MachinePlan {
                print: run.output(&plan.print).unwrap().clone(),
                extrusion: run.output(&plan.extrusion).unwrap().clone(),
                filament: run.output(&plan.filament).unwrap().clone(),
                speed: run.output(&plan.speed).unwrap().clone(),
                retraction: run.output(&plan.retraction).unwrap().clone(),
                limits: run.output(&plan.limits).unwrap().clone(),
                kinematics: run.output(&plan.kinematics).unwrap().clone(),
                validation: run.output(&plan.validation).unwrap().clone(),
            },
            plate: run.output(&plan.plate).unwrap().clone(),
            commands: run.output(&plan.commands).unwrap().clone(),
            job: run.output(&plan.job).unwrap().clone(),
            layer_times: run.output(&plan.layer_times).unwrap().clone(),
            cooling: run.output(&plan.cooling).unwrap().clone(),
            thermal: run.output(&plan.thermal).unwrap().clone(),
            gcode: run.output(&plan.gcode).unwrap().clone(),
            run,
            plan,
            layers: vec![],
            open_contours: 0,
            truncated: false,
        };
        for (branch, part) in report.plan.branches.iter().zip(&report.plate.objects) {
            let c = report.run.output(&branch.cut).unwrap();
            report.open_contours += c.open;
            report.truncated |= c.truncated;
            if report.layers.len() < c.layers.len() {
                for index in report.layers.len()..c.layers.len() {
                    let z = c.layers.schedule().span_um(LayerId(index)).unwrap();
                    let span = LayerSpan {
                        bottom: z.start as f32 / 1000.,
                        top: z.end as f32 / 1000.,
                    };
                    report.layers.push(Summary {
                        span,
                        index,
                        contours: 0,
                        walls: 0,
                        top_skin: 0,
                        bottom_skin: 0,
                        gap_paths: 0,
                        thin_walls: 0,
                        solid_paths: 0,
                        infill: 0,
                    });
                }
            }
            for (i, l) in c.layers.iter().enumerate() {
                let summary = &mut report.layers[i];
                summary.contours += l.len();
                summary.walls += part.walls[i].loops.len();
                let paths = &part.gap_paths[i].paths;
                let thin = paths.iter().filter(|p| p.fill == crate::Fill::ThinWall).count();
                summary.thin_walls += thin;
                summary.gap_paths += paths.len() - thin;
                summary.top_skin += part.top_skin[i].segments.len();
                summary.bottom_skin += part.bottom_skin[i].segments.len();
                summary.solid_paths += part.solid_paths[i].paths.len();
                summary.infill += part.infill[i].segments.len();
            }
        }
        Ok(report)
    }
}

pub struct Summary {
    pub index: usize,
    pub span: LayerSpan,
    pub contours: usize,
    pub walls: usize,
    pub top_skin: usize,
    pub bottom_skin: usize,
    pub gap_paths: usize,
    pub thin_walls: usize,
    pub solid_paths: usize,
    pub infill: usize,
}
pub struct Report {
    pub plan: Plan,
    pub run: Evaluation<Estimate>,
    pub machine: MachinePlan,
    pub commands: Artifact<CommandStream>,
    pub job: Artifact<PrintJob>,
    pub layer_times: Artifact<Vec<LayerTime>>,
    pub cooling: Artifact<CoolingPlan>,
    pub thermal: Artifact<ThermalPlan>,
    pub gcode: Artifact<Gcode>,
    pub plate: Artifact<PlatePaths>,
    pub layers: Vec<Summary>,
    pub open_contours: usize,
    pub truncated: bool,
}
impl Report {
    /// The settings that an object was sliced with, its own included.
    #[must_use]
    pub fn options(&self, b: &Branch) -> PrintOptions {
        PrintOptions {
            slice: self.plate.heights.settings(),
            strength: b.strength,
            planning: b.overrides.planning(self.plan.planning, b.is_native()),
            bed_size: self.plan.bed_size,
        }
    }

    /// The lines in `Branch::bridge_areas()`.
    pub fn bridge_lines(&self, b: &Branch, internal: bool, id: LayerId) -> Option<&Artifact<BridgeLines>> {
        if let Some(b) = &b.bridges {
            let paths = self.run.layer_output(if internal { &b.internal } else { &b.external }, id)?;
            return Some(&paths.lines);
        }
        let b = b.studio_bridges.as_ref()?;
        self.run.layer_output(if internal { &b.internal } else { &b.external }, id)
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }
    /// Batched and plate stages execute once per logical node.
    pub fn event<T>(&self, port: &Port<T>) -> Option<&Event> {
        self.run.event(&port.node, None)
    }

    /// Projections have no independent execution. Use `run.layer_output`
    /// for the individual wall paths and fill area from `perimeters`.
    pub fn layer_event<T>(&self, port: &LayerPort<T>, id: LayerId) -> Option<&Event> {
        self.run.event(&port.node, Some(id))
    }
}
