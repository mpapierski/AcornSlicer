//! Headless FDM plan. `PlateObject` is the editable instance, `Arc<Mesh>` its
//! shared asset. Assembly introduces the instance ID and XY placement.
//!
//! Modules that may have dead code belong to older algorithms, which no plan reaches any more. They
//! go with the next change.
/// For what tests inside and outside of the crate share.
#[cfg(test)]
extern crate self as slicer;
mod settings;
pub use settings::{OptionKey, PrintOptions, Switch};
mod reads;
pub use reads::SettingInputs;
mod acceleration;
#[allow(dead_code, unused_imports)]
mod overhang;
pub use acceleration::{AccelerationPlan, AccelerationSettings, ControllerLimits};
pub use overhang::{WallBand, WallBands, WallChange, WallTransitions};
#[allow(dead_code, unused_imports)]
mod bead;
#[allow(dead_code, unused_imports)]
mod bridge;
pub use bridge::{
    BridgeAreas, BridgeBranch, BridgeCandidates, BridgeDirection, BridgeDraft, BridgeFit,
    BridgeLines, BridgePath, BridgePaths, BridgeSurface, DirectionGuides,
};
#[allow(dead_code, unused_imports)]
mod classic;
pub use classic::{
    BandBoundary, GapAreas, GapBranch, GapPath, GapPaths, GapTrace, TopWallAreas, TopWallBranch,
};
mod process;
pub use process::{
    BridgeSettings, ClassicSettings, LoopDirection, SurfaceSettings, TopOneWall, TopPattern, VerticalShell,
    WallResolution,
};
pub use skin::monotonic::{TopRaster, TopResidual, TopRowVisit, TopSweep};
#[allow(dead_code, unused_imports)]
mod connect;
use connect::ConnectInfill;
pub use connect::{ConnectedInfill, SparseContours, SparseWalk};
mod commands;
pub use commands::{Axes, Command, CommandStream, Curve, Notation};
mod job;
pub use job::{
    ApproachSettings, AuxiliaryFanSettings, FanSettings, Heater, JobAction, JobEvent, JobPhase, OverhangFan,
    JobSettings, LayerRun, Lifecycle, LifecycleSettings, PrintJob, Targets, ThermalPlan, ThermalSettings,
};
mod cooling;
pub use cooling::{
    CoolingPlan, FanTurn, LayerControl, LayerTime, Moment, SlowdownSettings,
};
mod gcode;
pub mod replay;
pub use gcode::{
    Dialect, Firmware, Frame, Gcode, GcodeStyle, PrintTime, PrinterLine, ProcedureLine, ProgressUpdate,
    ViewerTags,
};
#[allow(dead_code, unused_imports)]
mod footprint;
mod layout;
pub use layout::{Contact, PlateLayout};
#[allow(dead_code, unused_imports)]
mod geometry;
#[allow(dead_code, unused_imports)]
mod resolution;
pub use resolution::{SeamGeometry, WallContours, WallCurve};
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
pub use native::{BrimSettings, Drawing, Fact, Look, Shape, StageResult, StageView};
#[allow(dead_code, unused_imports)]
mod nesting;
#[allow(dead_code, unused_imports)]
pub mod seam;
#[allow(dead_code, unused_imports)]
mod wall_starts;
pub use overhang::WallBeads;
pub use wall_starts::{WallStart, WallStarts};
mod planning;
pub use nesting::WallNesting;
pub use planning::studio::IslandOrder;
pub mod procedures;
pub use planning::routes::{RouteCandidates, RouteCost, RouteDecision, RouteKind, RouteSelection};
pub use planning::{
    Curves, DepositPlan, Fill, Gap, LineWidths, LocalOrder, LocalPath, Move, MoveKind, Planning,
    Position, PrintPlan, RunIndex, Schedule, Seam, Sequence, Transfer, TransferPlan, Visit,
};
mod transfer;
pub use transfer::{
    HopSettings, HopStrategy, LiftKind, RetractionDecision, TransferBranch, WipeMove, WipeSettings,
};
#[allow(dead_code, unused_imports)]
mod retraction;
pub use retraction::{InfillCrossings, InfillLinks};
#[allow(dead_code, unused_imports)]
mod shell;
#[allow(dead_code, unused_imports)]
mod skin;
pub use shell::{ShellBranch, ShellPartition};
mod slices;
pub use slices::Islands;
#[allow(dead_code, unused_imports)]
mod solid;
pub use solid::{BandPaths, BridgeRims, SolidAreas, SolidBranch, SolidDraft, SolidPath, SolidPaths};
mod stages;
pub use geometry::{Point, Ring, Segment, area_mm2};
use mesh::{LayerSpan, ObjectId, Plate, PlateObject, SliceSettings};
pub use pipeline::{
    Action, Address, Behind, Dependency, Event, Fingerprint, LayerId, LayerPort, LayerSchedule, LayerStack, Node,
    StageStats,
};
use pipeline::{Artifact, Evaluation, Port, Result, Stage};
pub use skin::FillAreas;
use stages::{Cut, MakeLayers, Rectilinear, Source, Tops};
pub use stages::{
    Contour, Contours, Cuts, Direction, InfillPaths, LINE_WIDTH_UM, Perimeters, Regions, SkinRun,
    Wall, WallPaths,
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
    /// Lines both ways on every layer.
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
    /// Of all infill but bridges, on the first layer.
    pub infill_degrees: u16,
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
    /// Put the object's own values in the place of those of the plate.
    pub fn apply_shells(self, planning: &mut Planning) {
        fn set<T>(value: &mut T, own: Option<T>) {
            if let Some(own) = own {
                *value = own;
            }
        }
        let p = planning;
        set(&mut p.slice_closing_radius_um, self.slice_closing_radius_um);
        set(&mut p.classic.top_one_wall, self.top_one_wall);
        set(&mut p.classic.top_area_threshold_percent, self.top_area_threshold_percent);
        set(&mut p.classic.only_one_wall_first_layer, self.only_one_wall_first_layer);
        set(&mut p.classic.detect_thin_wall, self.detect_thin_wall);
        set(&mut p.classic.detect_overhang_wall, self.detect_overhang_wall);
        set(&mut p.classic.filter_out_gap_fill_um, self.filter_out_gap_fill_um);
        set(&mut p.surfaces.monotonic_bottom, self.monotonic_bottom);
        set(&mut p.surfaces.monotonic_sub_top, self.monotonic_sub_top);
        set(&mut p.surfaces.top_pattern, self.top_pattern);
        set(&mut p.surfaces.minimum_sparse_area_milli_mm2, self.minimum_sparse_area_milli_mm2);
        set(&mut p.bridges.angle_degrees, self.bridge_angle_degrees);
        set(&mut p.bridges.flow_permille, self.bridge_flow_permille);
        set(&mut p.bridges.thick_external, self.thick_bridges);
        set(&mut p.vertical_shell, self.vertical_shell);
        set(&mut p.detect_narrow_internal_solid_infill, self.detect_narrow_internal_solid_infill);
        set(&mut p.detect_floating_vertical_shell, self.detect_floating_vertical_shell);
        set(&mut p.seam, self.seam);
        set(&mut p.seam_placement_away_from_overhangs, self.seam_placement_away_from_overhangs);
    }

    /// The settings of a plate for an object that has these.
    pub(crate) fn planning(self, mut plate: Planning) -> Planning {
        self.apply_shells(&mut plate);
        plate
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
            OptionKey::SliceClosingRadius => {
                self.slice_closing_radius_um = Some(planning.slice_closing_radius_um);
            }
            OptionKey::SingleTopWall => self.top_one_wall = Some(classic.top_one_wall),
            OptionKey::TopAreaThreshold => {
                self.top_area_threshold_percent = Some(classic.top_area_threshold_percent);
            }
            OptionKey::SingleFirstWall => {
                self.only_one_wall_first_layer = Some(classic.only_one_wall_first_layer);
            }
            OptionKey::ThinWalls => self.detect_thin_wall = Some(classic.detect_thin_wall),
            OptionKey::OverhangWalls => self.detect_overhang_wall = Some(classic.detect_overhang_wall),
            OptionKey::GapFilter => self.filter_out_gap_fill_um = Some(classic.filter_out_gap_fill_um),
            OptionKey::MonotonicBottom => self.monotonic_bottom = Some(surfaces.monotonic_bottom),
            OptionKey::MonotonicSubTop => self.monotonic_sub_top = Some(surfaces.monotonic_sub_top),
            OptionKey::MonotonicTop => self.top_pattern = Some(surfaces.top_pattern),
            OptionKey::MinimumSparseArea => {
                self.minimum_sparse_area_milli_mm2 = Some(surfaces.minimum_sparse_area_milli_mm2);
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
        }
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub struct Heights {
    first_um: u32,
    normal_um: u32,
}
impl Heights {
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
    fn new(id: ObjectId, xy: [f64; 2], frame: stages::SectionFrame) -> Self {
        Self { id, xy: xy.map(f64::to_bits), frame }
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
    pub support: SupportBranch,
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
    /// Bambu Studio's algorithms in the order of their work.
    pub studio_stages: Vec<StageView>,
    pub(crate) studio_bridges: StudioBridges,
    /// Outputs for the views alone. Nothing in the print reads them.
    pub(crate) shown: Port<()>,
    /// Exact material of each deposit.
    pub(crate) strands: LayerPort<Vec<native::Strand>>,
}

impl Branch {
    /// The stages that a view can show the results of, in the order of their work.
    pub fn stage_views(&self) -> impl Iterator<Item = &StageView> {
        std::iter::once(&self.layer_heights).chain(&self.bottom_repair).chain(&self.studio_stages)
    }

    /// Areas of bridges over sparse infill, or of those over air.
    #[must_use]
    pub fn bridge_areas(&self, internal: bool) -> &LayerPort<Regions> {
        let bridges = &self.studio_bridges;
        if internal { &bridges.internal_area } else { &bridges.external_area }
    }

    /// What makes the lines in `bridge_areas()`.
    #[must_use]
    pub fn bridge_node(&self, internal: bool) -> &Node {
        &self.studio_bridges.lines(internal).node
    }
}

pub(crate) struct StudioBridges {
    pub internal_area: LayerPort<Regions>,
    pub external_area: LayerPort<Regions>,
    pub internal: LayerPort<BridgeLines>,
    pub external: LayerPort<BridgeLines>,
}

impl StudioBridges {
    fn lines(&self, internal: bool) -> &LayerPort<BridgeLines> {
        if internal { &self.internal } else { &self.external }
    }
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
    pub studio: StudioStages,
    bed_size: [f32; 2],
    pub(crate) written: WrittenLayers,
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
    pub deposits: Port<DepositPlan>,
    pub transfers: Port<TransferPlan>,
    pub transfer_policy: TransferBranch,
    pub print: Port<PrintPlan>,
    /// The material of the deposits.
    strands: Port<Vec<native::Strand>>,
    flow_geometry: Port<machine::FlowGeometry>,
    pub extrusion: Port<ExtrusionPlan>,
    pub filament: Port<FilamentPlan>,
    /// Before layers slow down for cooling.
    pub speed: Port<SpeedPlan>,
    pub retraction: Port<RetractionPlan>,
    pub notation: Port<Notation>,
    /// None leaves it to the printer.
    pub acceleration: Option<Port<AccelerationPlan>>,
    pub limits: Port<MotionLimits>,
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

/// An object of a plate up to its own paths.
struct Part {
    mesh: Port<Source>,
    /// With the settings of its own.
    planning: Planning,
    placement: Placement,
    extent: procedures::Extent,
    source: native::Source,
    paths: native::Object,
}

impl Part {
    fn build(
        object: &PlateObject,
        mesh: Artifact<Source>,
        strength: Strength,
        overrides: Overrides,
        plate: Planning,
        heights: Heights,
        reads: &mut reads::Reads,
    ) -> Self {
        use OptionKey::*;
        let planning = overrides.planning(plate);
        // The fine grid follows Studio's object, whose centre it truncates to a tick.
        let shift = mesh.bounds.map_or([0; 2], |bounds| mesh::ObjectFrame::new(bounds).shift());
        let frame = stages::SectionFrame::centered(shift);
        let mesh = Port::source("Mesh", mesh);
        let tops = mesh
            .derive("Top of the object", MakeLayers::object)
            .then(MakeLayers { heights, least_um: planning.min_layer_um });
        reads.bind(&tops.node, [FirstLayerHeight, LayerHeight]);
        let cut = mesh.zip(&tops.derive("Planes", Tops::planes)).then(Cut);
        let contours = cut.project_layers(|batch| &batch.layers);
        let slices = slice_branch(&cut, &contours, &tops, frame, &planning, heights, reads);
        let regions = slices.outlines.map(slices::Rings).map(stages::Quantize);
        // Without compensation the slices are the outlines in another order, which rings do not
        // have.
        let footprint = if planning.elephant_foot_um > 0 {
            slices.slices.map(slices::Rings).map(stages::Quantize)
        } else {
            regions.clone()
        };
        let extent = procedures::Extent::new(object.id, &mesh, &slices);
        let paths = native::Object::build(&mesh, &slices, &planning, strength, heights, reads);
        let source = native::Source {
            id: object.id,
            name: object.name.clone(),
            strength,
            overrides,
            cut,
            contours,
            slice_closing: slices.closed.node.clone(),
            regions,
            footprint,
            footprint_stage: slices.footprint.clone(),
            layer_heights: StageView::new(&tops.node.clone(), tops),
            bottom_repair: slices.repaired.clone(),
        };
        let placement = Placement::new(object.id, object.offset, frame);
        Self { mesh, planning, placement, extent, source, paths }
    }
}

/// From the cuts of an object to the islands of its layers.
fn slice_branch(
    cut: &Port<Cuts>,
    contours: &LayerPort<Contours>,
    tops: &Port<Tops>,
    frame: stages::SectionFrame,
    planning: &Planning,
    heights: Heights,
    reads: &mut reads::Reads,
) -> slices::SliceBranch {
    use OptionKey::*;
    let detail = cut.project_layers(|batch| &batch.detail);
    let closed = contours.zip(&detail).map(slices::CloseCuts {
        radius_um: planning.slice_closing_radius_um,
        simplify: planning.wall_resolution.max_deviation_um > 1,
        frame,
    });
    reads.bind(&closed.node, [SliceClosingRadius, WallResolution]);
    let widths = planning.widths;
    let first_um = widths.first_um.unwrap_or(widths.outer_um);
    let [first_mm, outer_mm, height_mm, nozzle_mm] =
        [first_um, widths.outer_um, heights.first_um, planning.bridges.nozzle_um]
            .map(|um| (f64::from(um) / 1000.) as f32);
    let compensates = planning.elephant_foot_um > 0;
    let branch = slices::SliceBranch::build(
        tops.clone(),
        closed,
        compensates.then(|| slices::Compensate {
            distance_um: planning.elephant_foot_um,
            external: studio::Flow::new(first_mm, height_mm, nozzle_mm),
        }),
        [first_mm, outer_mm].map(|width| studio::scale(f64::from(width)) as i32),
    );
    let width = if widths.first_um.is_some() { FirstWidth } else { OuterWidth };
    if compensates {
        reads.first(&branch.footprint, [ElephantFoot, width, FirstLayerHeight]);
    }
    // Only layers near the bed can be replaced.
    let mut keys = vec![OuterWidth, ElephantFoot, LayerHeight, FirstLayerHeight];
    if width != OuterWidth {
        keys.push(width);
    }
    reads.bind(&branch.repaired, keys);
    branch
}

/// The settings that decide on the ways between strokes.
fn declare_travels(travels: &native::Travels, planning: &Planning, reads: &mut reads::Reads) {
    use OptionKey::*;
    let mut keys = vec![RetractDistance, RetractSpeed, DeretractSpeed, MinTravel, TravelSpeed];
    if planning.wipe.enabled {
        keys.extend([WipeDistance, BeforeWipe]);
    }
    keys.push(HopHeight);
    let mut switches = vec![Switch::LayerRetraction, Switch::InfillRetraction, Switch::Wipe];
    if planning.hop.height_um > 0 {
        keys.extend([HopAbove, HopBelow, BedWidth, BedDepth]);
        switches.push(Switch::LiftStrategy);
    }
    keys.extend([DefaultAccel, TravelAccel, FirstTravelAccel, ShortTravelAccel]);
    if planning.acceleration.default > 0 {
        keys.extend([FirstAccel, InnerAccel, OuterAccel, TopAccel, SparseAccel]);
    }
    if planning.reduce_infill_retraction {
        keys.extend([InnerWidth, Infill]);
    }
    if planning.profile.controller.is_some() {
        switches.push(Switch::FirstLayerScan);
    }
    reads.bind(&travels.stage, keys);
    reads.switches(&travels.stage, &switches);
    reads.bind(&travels.moves.node, [RetractDistance, RetractSpeed, DeretractSpeed, MinTravel]);
    reads.switches(&travels.moves.node, &[Switch::LayerRetraction]);
}

/// How fast the nozzle moves, and the layers as text.
struct Paces {
    studio: StudioStages,
    written: WrittenLayers,
    /// Of each move, as the settings ask for it.
    printed: Port<SpeedPlan>,
    /// After layers that take too little time slowed down.
    cooled: Port<SpeedPlan>,
}

impl Paces {
    #[allow(clippy::too_many_arguments)]
    fn build(
        brims: &native::BrimBranch,
        route: &native::RouteBranch,
        travels: &native::Travels,
        extrusion: &Port<ExtrusionPlan>,
        branches: &[Branch],
        planning: &Planning,
        heights: Heights,
        bed_um: [i64; 2],
        reads: &mut reads::Reads,
    ) -> Self {
        use OptionKey::*;
        // The last only moves the nozzle.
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
        let native::Travels { stage, script, moves, .. } = travels;
        let pace = native::Pace {
            speed: planning.machine.speed,
            gap: planning.raft_gap(heights.normal_um),
            slowdown: planning.job.slowdown,
            overhang_fan: planning.job.fan.overhang.and_then(|overhang| overhang.degree),
            extrusion: planning.machine.extrusion,
        }
        .build(&route.on_plate, script);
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
        let min_layer_ms = planning.job.slowdown.min_layer_ms;
        let fan = native::Fan::new(&pace.layers, script, moves, turning, min_layer_ms);
        reads.bind(
            &fan.layers.node,
            [FirstFanLayers, FirstFan, FanMin, FanMax, FanThreshold, MinLayerTime],
        );
        let switches = [Switch::OverhangFan, Switch::FullFanLayer, Switch::SlowLayerFan];
        reads.switches(&fan.layers.node, &switches);

        let of_moves = extrusion
            .select("Flow demand", |p| &p.demand)
            .zip(&moves.select("Speeds of moves", |m| &m.paces));
        let mut rates = |paces: Port<_>| {
            let rates = of_moves.zip(&paces).then(native::MoveRates(planning.machine.speed));
            reads.bind(&rates.node, speeds);
            reads.switches(&rates.node, &[Switch::SmoothSpeeds]);
            rates
        };
        let (printed, cooled) = (rates(pace.printed), rates(pace.cooled));

        let done = moves.select("Finished moves", |m| &m.done);
        let lines = script.zip(&done).zip(&pace.layers.zip(&fan.layers)).derive(
            "Written layers",
            |(script, layers)| gcode::Written {
                script: script.0.clone(),
                done: script.1.clone(),
                layers: layers.0.clone(),
                fan: layers.1.clone(),
            },
        );
        let written = WrittenLayers {
            lines,
            order: route.layers.clone(),
            marks: moves.select("Marks of layers", |m| &m.marks),
            fan: fan.plan,
            bed_um,
            first_layer_um: heights.first_um,
        };
        let stages = PlateStages {
            brims: brims.stage.clone(),
            order: route.stage.clone(),
            travels: stage.clone(),
            speeds: pace.speeds,
            text: pace.text,
            fan: fan.stage,
        };
        let studio = StudioStages(if native::one_by_one(planning.sequence, branches.len()) {
            branches.iter().map(|b| (Some(b.id), stages.for_object(b.id))).collect()
        } else {
            vec![(None, stages)]
        });
        Self { studio, written, printed, cooled }
    }
}

/// The executor and mesh digests persist across preview generations.
///
/// ```
/// use mesh::{Mesh, Plate, SliceSettings};
/// use slicer::{Action, Density, Overrides, Slicer, Strength};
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
/// // The walls stay. The sparse lines get closer.
/// let walls = second.run.events.values().find(|event| event.node.name == "Classic walls").unwrap();
/// assert_eq!(walls.action, Action::Reused);
/// assert!(first.layers[4].infill < second.layers[4].infill);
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
        planning: Planning,
        area: PrintArea,
    ) -> Plan {
        use OptionKey::*;
        let heights = Heights::from(settings);
        let mut reads = reads::Reads::default();
        let bed_size = plate.bed_size;
        let bed_um = bed_size.map(|mm| (f64::from(mm) * 1000.).round() as i64);

        // What does not depend on the other objects.
        let parts: Vec<_> = self
            .meshes(plate)
            .into_iter()
            .map(|(object, mesh)| {
                let overrides = overrides.get(&object.id).copied().unwrap_or_default();
                let strength = overrides.resolve(defaults);
                Part::build(object, mesh, strength, overrides, planning, heights, &mut reads)
            })
            .collect();
        let placements = parts.iter().map(|part| part.placement).collect();
        let placements = Port::source("XY placement", Artifact::new(placements));
        let models: Vec<_> = parts.iter().map(|part| part.mesh.clone()).collect();
        let mut sources = Vec::with_capacity(parts.len());
        let mut extents = Vec::with_capacity(parts.len());
        let mut objects = Vec::with_capacity(parts.len());
        for part in parts {
            sources.push((part.source, part.planning));
            extents.push(part.extent);
            objects.push(part.paths);
        }

        // Where the nozzle goes next depends on all of them.
        let standing = objects.iter().map(|o| o.standing.clone()).collect();
        let brims = native::BrimBranch::build(
            standing, &placements, &planning, heights, bed_size, &area, &mut reads,
        );
        let route =
            native::RouteBranch::build(&objects, &placements, &brims.loops, &planning, &mut reads);
        let extent = procedures::PlateExtent::build(extents, &placements, &brims.areas, &planning);
        let motion = native::MotionSource::new(&objects);
        let mut branches = Vec::with_capacity(objects.len());
        let mut ordered = Vec::with_capacity(objects.len());
        for (slot, (((source, own), object), strokes)) in
            sources.into_iter().zip(objects).zip(&route.objects).enumerate()
        {
            let placement = placements.derive("Placement", move |all| all[slot]);
            let (mut branch, paths) = native::branch(source, object, strokes, &placement, &own);
            branch.studio_stages.push(motion.overhangs[slot].clone());
            branches.push(branch);
            ordered.push(paths);
        }
        let schedule = planning::schedule(&branches, &route, planning.sequence);
        reads.switches(&schedule.node, &[Switch::PrintSequence]);
        let assembled = Port::gather(ordered).zip(&placements).then(Assemble {
            heights,
            count: branches.len(),
        });
        reads.bind(&assembled.node, [LayerHeight, FirstLayerHeight]);
        let deposits = assembled.zip(&schedule).then(planning::PlaceDeposits);

        // The ways between the strokes, with what the nozzle does on them.
        let travels =
            motion.travels(&route.layers, &placements, &extent.layers, &deposits, &planning, bed_um);
        declare_travels(&travels, &planning, &mut reads);
        let moves = &travels.moves;
        let transfer_policy = TransferBranch::new(&travels);
        let transfers = transfer_policy.routes.clone();
        let retraction = transfer_policy.retraction.clone();
        let print = deposits.zip(&transfers).then(planning::ExpandMotion);
        // Without a default, the printer keeps its own.
        let acceleration =
            (planning.acceleration.default > 0).then(|| moves.select("Acceleration", |m| &m.acceleration));

        let strands = planning::strands(&branches, &schedule);
        let flow_geometry = print.zip(&strands);
        let extrusion = flow_geometry
            .then(machine::Deposition { multiplier_bp: planning.machine.extrusion.multiplier_bp });
        reads.bind(&extrusion.node, [Multiplier]);
        let filament = extrusion.select("Volume totals", |p| &p.volumes).then(machine::MapFilament {
            diameter_nm: planning.machine.extrusion.filament_diameter_nm,
        });
        reads.bind(&filament.node, [Diameter]);

        // Speeds as the settings ask for them, then those after the slowdown for cooling.
        let paces = Paces::build(
            &brims, &route, &travels, &extrusion, &branches, &planning, heights, bed_um, &mut reads,
        );
        let Paces { studio, written, printed: speed, cooled } = paces;
        let limits = match &acceleration {
            Some(rates) => print.zip(rates).then(acceleration::Directed(planning.profile.axes)),
            None => print.then(planning.profile.axes),
        };
        // The default also decides whether moves have accelerations of their own.
        reads.bind(&limits.node, [MaxX, MaxY, MaxZ, AccelX, AccelY, AccelZ, DefaultAccel]);
        let stops = retraction.select("XYZ stops", |r| &r.stops);
        let speeds = speed.zip(&cooled);
        let kinematics = limits.zip(&speeds).zip(&stops).then(cooling::Reduced {
            junction_deviation_um: planning.profile.junction_deviation_um,
        });
        reads.bind(&kinematics.node, [Junction]);

        // What the printer does besides moving.
        let printed = if native::one_by_one(planning.sequence, branches.len()) {
            print.select("Object layers", |p| &p.by_object)
        } else {
            print.select("Plate layers", |p| &p.by_layer)
        };
        let runs = printed.zip(&written.marks).derive("Printed layers", |(runs, marks)| {
            runs.with_empty(marks.iter().map(|marks| (marks.layer, marks.object)))
        });
        let settings = planning.job;
        let thermal = runs.select("Initial layers", |r| &r.initial).then(settings.thermal);
        reads.bind(&thermal.node, [FirstNozzle, Nozzle, FirstBed, Bed]);
        let runs = runs.select("Move ranges", |r| &r.runs);
        let lifecycle = print.select("Job endpoints", |p| &p.endpoints).then(settings.lifecycle);
        reads.bind(&lifecycle.node, [StartupPrime, ParkLift]);
        let layer_times = runs.zip(&kinematics.zip(&retraction)).then(cooling::LayerTimes);
        let cooling = layer_times.zip(&written.fan).then(cooling::Cooling {
            auxiliary: settings.auxiliary_fan,
            min_layer_ms: settings.slowdown.min_layer_ms,
            slows: settings.slowdown.enabled,
        });
        let mut fans = vec![MinLayerTime, SlowShortLayers];
        if settings.auxiliary_fan.is_some() {
            fans.extend([AuxiliaryFan, AuxiliaryOffLayers]);
        }
        reads.bind(&cooling.node, fans);

        let landings = print.then(validation::CheckLandings);
        let validate = validation::Validate::new(plate, planning, area);
        let support = Port::gather(branches.iter().map(|b| b.support.results()).collect());
        // An object alone has no others to hit.
        let one_by_one = validate.one_by_one();
        let models = if one_by_one { models } else { vec![] };
        let outlines = validation::clearance::outlines(models);
        let validation = print.zip(&landings).zip(&support.zip(&outlines)).then(validate);
        let mut bed = vec![BedWidth, BedDepth, BuildHeight, ParkLift];
        if one_by_one {
            bed.extend([HeadRadius, GantryHeight]);
        }
        reads.bind(&validation.node, bed);
        if branches.len() > 1 {
            reads.switches(&validation.node, &[Switch::PrintSequence]);
        }

        let timing = extrusion.zip(&kinematics).zip(&retraction).then(machine::EstimateTime);
        let estimate = machine::own_estimate(&timing, &filament);
        // As fast as Studio asks. The controller holds the limits of its axes.
        let feeds = cooled.derive("Feeds", |rates| {
            kinematics::Feeds(rates.iter().map(|rate| rate.actual_mm_s).collect())
        });
        let notation = moves.select("Notation", |m| &m.notation);
        let commands = print
            .zip(&extrusion)
            .zip(&feeds.zip(&retraction).zip(&notation))
            .then(commands::BuildCommands);
        let job = commands
            .zip(&lifecycle)
            .zip(&thermal.zip(&cooling.zip(&written.marks)))
            .then(job::AssembleJob {
                start: Targets {
                    nozzle_c: settings.thermal.first_nozzle_c,
                    bed_c: settings.thermal.first_bed_c,
                },
            });
        reads.bind(&job.node, [FirstNozzle, FirstBed]);
        let emit = gcode::Emit::planned(&planning);
        let gcode = emit.plain(&job, &filament.select("Linear E", |f| &f.mapping), &mut reads);
        Plan {
            reads,
            export: None,
            emit,
            extent,
            acceleration,
            replay: None,
            studio,
            bed_size,
            written,
            procedures: None,
            composition: None,
            runs,
            branches,
            placements,
            plate: assembled,
            planning,
            heights,
            schedule,
            deposits,
            transfer_policy,
            transfers,
            print,
            strands,
            flow_geometry,
            extrusion,
            filament,
            speed,
            retraction,
            notation,
            limits,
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

    /// The visible objects with their meshes, which keep their digests between plans.
    fn meshes<'a>(&self, plate: &'a Plate) -> Vec<(&'a PlateObject, Artifact<Source>)> {
        let mut assets = self.assets.lock().unwrap();
        assets.retain(|id, _| plate.get(*id).is_some());
        let visible = plate.objects().iter().filter(|o| o.visible);
        visible
            .map(|object| {
                let is_own = |asset: &&Artifact<Source>| Arc::ptr_eq(&asset.mesh, &object.mesh);
                let asset = assets.get(&object.id).filter(is_own);
                let asset = asset.or_else(|| assets.values().find(is_own)).cloned();
                let asset = asset.unwrap_or_else(|| Artifact::new(Source::new(object.mesh.clone())));
                assets.insert(object.id, asset.clone());
                (object, asset)
            })
            .collect()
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
        let shown = plan.branches.iter().map(|b| &b.shown);
        let preview = shown.fold(preview, |preview, areas| {
            preview.zip(areas).select("Preview with areas", |v| &v.0)
        });
        let decisions = &plan.transfer_policy.decisions;
        let preview = preview.zip(decisions).select("Preview with retractions", |v| &v.0);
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
            planning: b.overrides.planning(self.plan.planning),
            bed_size: self.plan.bed_size,
        }
    }

    /// The lines in `Branch::bridge_areas()`.
    pub fn bridge_lines(&self, b: &Branch, internal: bool, id: LayerId) -> Option<&Artifact<BridgeLines>> {
        self.run.layer_output(b.studio_bridges.lines(internal), id)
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
