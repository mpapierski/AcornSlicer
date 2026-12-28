//! Profile identity and provenance stay outside slice computation keys.
//! Vendor procedures enter independent, inspection-only branches.
mod import;
mod native;
mod procedures;
mod resolve;

pub use import::bring_up_to_date;
use mesh::SliceSettings;
pub use resolve::{Job, JobOverrides, Resolved};
use slicer::{
    ExtrusionSettings, LineWidths, OwnSpeed, RetractionSettings, Ring, Seam, Speed, SpeedOrPercent, Strength,
};
pub use slicer::{OptionKey, PrintOptions};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Names are scoped by the source bundle, including compatibility references.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Id {
    pub vendor: Arc<str>,
    pub name: Arc<str>,
}
impl Id {
    pub fn new(vendor: &str, name: &str) -> Self {
        Self {
            vendor: vendor.into(),
            name: name.into(),
        }
    }
    pub fn family(&self) -> &str {
        self.name.split(" @").next().unwrap().trim()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Metadata {
    pub version: Arc<str>,
    /// Name of the actual defining preset, including inherited values.
    pub origins: BTreeMap<OptionKey, Arc<str>>,
    pub unsupported: Vec<Arc<str>>,
    pub diagnostics: Vec<String>,
    /// Opaque at import time. Only expanded for procedure inspection.
    pub procedures: BTreeMap<String, Arc<str>>,
    pub procedure_origins: BTreeMap<String, Arc<str>>,
    pub template_fields: BTreeMap<&'static str, (gcode_template::Value, Arc<str>)>,
    pub compatible_printers: Vec<Id>,
}

/// Before the names of conditions in a preset that nobody evaluates.
const UNEVALUATED: &str = "Unevaluated condition";

impl Metadata {
    /// The diagnostics of settings: what Studio would print with and we do not. The other ones are
    /// about the printers and processes that a preset is for.
    pub fn differences(&self) -> impl Iterator<Item = &str> {
        self.diagnostics.iter().map(String::as_str).filter(|text| !text.starts_with(UNEVALUATED))
    }
}

#[derive(Clone, Debug)]
pub struct Preset<T> {
    pub data: T,
    pub meta: Metadata,
}

#[derive(Clone, Debug)]
pub struct MachineProfile {
    pub model: String,
    pub model_id: Option<String>,
    pub bed_um: [u32; 2],
    /// Machine-space origin of the lower left of the local bed.
    pub origin_um: [i64; 2],
    pub printable: Ring,
    pub excluded: Vec<Ring>,
    pub motion: slicer::MachineProfile,
}

#[derive(Clone, Debug)]
pub struct ToolProfile {
    pub transfers: TransferDefaults,
    pub nozzle_um: u32,
    pub offset_um: [i64; 2],
    pub layer_range_um: [u32; 2],
    pub retraction: RetractionSettings,
    pub change: FilamentChangeSettings,
    pub reach: Ring,
    pub reach_height_um: Option<u32>,
    pub excluded_materials: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Sourced<T> {
    pub value: T,
    pub origin: Arc<str>,
}

#[derive(Clone, Debug, Default)]
pub struct FilamentChangeSettings {
    pub retract_mm: Option<Sourced<f64>>,
    pub long_cut: Option<Sourced<bool>>,
    pub cut_distance_mm: Option<Sourced<f64>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutMode {
    Disabled,
    Machine,
    Filament,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BedSurface {
    HighTemp,
    TexturedPei,
    Cool,
    Engineering,
    Supertack,
    Effect,
}

impl BedSurface {
    pub const ALL: [Self; 6] = [
        Self::HighTemp,
        Self::TexturedPei,
        Self::Cool,
        Self::Engineering,
        Self::Supertack,
        Self::Effect,
    ];

    /// Exact names consumed by vendor template conditionals.
    pub fn label(self) -> &'static str {
        match self {
            Self::HighTemp => "High Temp Plate",
            Self::TexturedPei => "Textured PEI Plate",
            Self::Cool => "Cool Plate",
            Self::Engineering => "Engineering Plate",
            Self::Supertack => "Supertack Plate",
            Self::Effect => "3D Effect Plate",
        }
    }

    fn temperature_keys(self) -> (&'static str, &'static str) {
        match self {
            Self::HighTemp => ("hot_plate_temp", "hot_plate_temp_initial_layer"),
            Self::TexturedPei => ("textured_plate_temp", "textured_plate_temp_initial_layer"),
            Self::Cool => ("cool_plate_temp", "cool_plate_temp_initial_layer"),
            Self::Engineering => ("eng_plate_temp", "eng_plate_temp_initial_layer"),
            Self::Supertack => ("supertack_plate_temp", "supertack_plate_temp_initial_layer"),
            Self::Effect => ("effect_plate_temp", "effect_plate_temp_initial_layer"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct BedTargets {
    pub first: Sourced<u32>,
    pub regular: Sourced<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct FlushSettings {
    /// Zero requests the filament flow limit or upper nozzle temperature.
    /// Absent values have no known policy.
    pub speed_mm3_s: Option<Sourced<f64>>,
    pub temperature_c: Option<Sourced<u32>>,
    pub fast_temperature_c: Option<Sourced<u32>>,
    pub nozzle_max_c: Option<Sourced<u32>>,
}

#[derive(Clone, Debug)]
pub struct MaterialProfile {
    pub transfers: TransferDefaults,
    pub overhang_override: Option<OverhangSpeeds>,
    pub kind: String,
    /// Vendor tray identifier and material density are used for plate metadata.
    pub filament_id: Option<String>,
    pub density_g_cm3: Option<Sourced<f64>>,
    pub vendor: Option<String>,
    pub extrusion: ExtrusionSettings,
    /// Only a declared positive limit can supply a purge speed. The motion
    /// preview has a separate default for missing or unlimited flow.
    pub max_flow_milli: Option<u32>,
    pub nozzle_c: Option<u32>,
    pub first_nozzle_c: Option<u32>,
    pub bed_c: Option<u32>,
    pub first_bed_c: Option<u32>,
    pub surfaces: BTreeMap<BedSurface, BedTargets>,
    pub flush: FlushSettings,
    pub change: FilamentChangeSettings,
    pub air_filtration: Option<Sourced<bool>>,
    pub exhaust_percent: Option<Sourced<u8>>,
    pub first_fan_layers: Option<u32>,
    pub auxiliary_fan: Option<slicer::AuxiliaryFanSettings>,
    pub first_fan_percent: Option<u32>,
    pub fan_threshold_ms: Option<u32>,
    pub slow_short_layers: bool,
    pub min_layer_ms: Option<u32>,
    /// None slows down without a limit.
    pub min_print_mm_s: Option<Speed>,
    pub fan_min_percent: Option<u32>,
    pub fan_max_percent: Option<u32>,
    /// Whether the fan runs at its minimum on slow layers.
    pub fan_keeps_running: bool,
    pub full_fan_layer: Option<u32>,
    pub overhang_fan: Option<slicer::OverhangFan>,
    pub retract_distance_um: Option<u32>,
    pub retract_speed_mm_s: Option<u32>,
    /// Zero is as fast as the retraction.
    pub deretract_speed_mm_s: Option<u32>,
    pub retract_min_travel_um: Option<u32>,
    pub retract_on_layer_change: Option<bool>,
    pub allow_auto_reduction: bool,
    pub compatible_processes: Vec<Id>,
}

/// Missing or "nil" filament entries inherit the active tool's values.
#[derive(Clone, Copy, Debug, Default)]
pub struct TransferDefaults {
    pub hop_um: Option<u32>,
    pub strategy: Option<slicer::HopStrategy>,
    pub above_um: Option<u32>,
    /// Zero lifts nowhere above the bed.
    pub below_um: Option<u32>,
    pub wipe: Option<bool>,
    pub wipe_um: Option<u32>,
    pub before_percent: Option<u32>,
}

/// When selected by a material this replaces the entire process policy,
/// including its enable switch and bridge speed.
#[derive(Clone, Copy, Debug)]
pub struct OverhangSpeeds {
    pub bridge_mm_s: Speed,
    pub unsupported_mm_s: Option<Speed>,
    pub bands_mm_s: [Speed; 4],
}

#[derive(Clone, Debug)]
pub struct ProcessSpeeds {
    pub wall_mm_s: Speed,
    pub inner_wall_mm_s: OwnSpeed,
    pub small_loop: SpeedOrPercent,
    pub small_loop_um: u32,
    pub first_layer_mm_s: Option<Speed>,
    pub first_fill_mm_s: Option<Speed>,
    pub infill_mm_s: Speed,
    pub gap_mm_s: Speed,
    pub skin_mm_s: Speed,
    pub top_mm_s: OwnSpeed,
    pub smooth_coefficient_milli: u32,
    pub vertical_shell: SpeedOrPercent,
    pub overhang: OverhangSpeeds,
    pub travel_mm_s: Speed,
    pub acceleration: slicer::AccelerationSettings,
    /// Relative presets must follow later edits of the default acceleration.
    pub sparse_percent: Option<f64>,
    pub default_acceleration: Option<Sourced<f64>>,
    pub initial_layer_acceleration: Option<Sourced<f64>>,
    pub outer_wall_acceleration: Option<Sourced<f64>>,
}
impl Default for ProcessSpeeds {
    /// Our speeds, and Studio's rules from its PrintConfig.cpp for walls that need others.
    fn default() -> Self {
        let v = slicer::SpeedSettings::default();
        Self {
            wall_mm_s: v.wall_mm_s,
            inner_wall_mm_s: v.inner_wall_mm_s,
            small_loop: SpeedOrPercent::percent(50),
            small_loop_um: v.small_loop_um,
            first_layer_mm_s: v.first_layer_mm_s,
            first_fill_mm_s: v.first_fill_mm_s,
            infill_mm_s: v.infill_mm_s,
            gap_mm_s: v.gap_mm_s,
            skin_mm_s: v.skin_mm_s,
            top_mm_s: v.top_mm_s,
            smooth_coefficient_milli: 80_000,
            vertical_shell: SpeedOrPercent::percent(80),
            overhang: OverhangSpeeds {
                bridge_mm_s: v.bridge_mm_s,
                unsupported_mm_s: v.overhang_wall_mm_s,
                bands_mm_s: v.overhang_bands_mm_s,
            },
            travel_mm_s: v.travel_mm_s,
            acceleration: Default::default(),
            sparse_percent: None,
            default_acceleration: None,
            initial_layer_acceleration: None,
            outer_wall_acceleration: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfillRetraction {
    Disabled,
    Auto,
    Enabled,
}

/// Resolve percentages only once the job has selected a physical nozzle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SeamGap {
    None,
    NozzlePercent(f64),
    FixedUm(u32),
}
impl SeamGap {
    pub fn resolve_um(self, nozzle_um: u32) -> Result<u32, String> {
        match self {
            Self::None => Ok(0),
            Self::FixedUm(um) => Ok(um),
            Self::NozzlePercent(percent) => {
                let um = f64::from(nozzle_um) * percent / 100.;
                if !(0.0..=f64::from(u32::MAX)).contains(&um) {
                    return Err("Invalid wall seam gap".into());
                }
                Ok(um.round() as u32)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProcessProfile {
    pub slice: SliceSettings,
    pub strength: Strength,
    pub widths: LineWidths,
    pub plane_side: mesh::PlaneSide,
    pub section_xy: slicer::SectionXY,
    pub section_z: slicer::SectionZ,
    pub slice_closing_radius_um: u32,
    pub bridges: slicer::BridgeSettings,
    pub vertical_shell: slicer::VerticalShell,
    pub classic: Option<slicer::ClassicSettings>,
    pub surfaces: Option<slicer::SurfaceSettings>,
    pub detect_narrow_internal_solid_infill: bool,
    pub detect_floating_vertical_shell: bool,
    pub top_shell_thickness_um: u32,
    pub bottom_shell_thickness_um: u32,
    pub infill_retraction: InfillRetraction,
    pub bead_shape: slicer::BeadShape,
    pub elephant_foot_um: u32,
    pub brim: slicer::BrimSettings,
    pub infill_overlap_percent: u8,
    pub wall_resolution: slicer::WallResolution,
    pub curves: slicer::Curves,
    pub seam: Seam,
    pub sequence: slicer::Sequence,
    pub routing: slicer::Routing,
    pub loop_direction: slicer::LoopDirection,
    pub seam_placement_away_from_overhangs: bool,
    pub seam_gap: SeamGap,
    pub speeds: ProcessSpeeds,
    /// Optional per-extruder overrides, indexed by zero-based physical tool.
    pub tool_speeds: BTreeMap<usize, ProcessSpeeds>,
    /// Less than zero for one that is rounded to whole layers.
    pub raft_gap_nm: i32,
}

impl Default for ProcessProfile {
    /// What Bambu Studio v02.09.02.62 takes for settings that a preset leaves open, from its
    /// PrintConfig.cpp, so that its algorithms make the paths. Layers, widths, shells, infill and
    /// most speeds are ours.
    fn default() -> Self {
        Self {
            slice: SliceSettings::default(),
            strength: Strength::default(),
            widths: LineWidths::default(),
            // TriangleMeshSlicer.cpp:195-225, 503-510. Only top edges contribute on an exact tie
            // after centering the mesh and placing it back on the plate.
            plane_side: mesh::PlaneSide::Below,
            section_xy: slicer::SectionXY::Centered,
            section_z: slicer::SectionZ::Centered,
            slice_closing_radius_um: 49,
            bridges: slicer::BridgeSettings { enabled: true, ..Default::default() },
            vertical_shell: slicer::VerticalShell::Enabled,
            classic: Some(slicer::ClassicSettings {
                top_one_wall: slicer::TopOneWall::All,
                ..Default::default()
            }),
            surfaces: Some(slicer::SurfaceSettings {
                minimum_sparse_area_milli_mm2: 15_000,
                top_pattern: slicer::TopPattern::Rectilinear,
                monotonic_bottom: false,
                monotonic_sub_top: true,
            }),
            detect_narrow_internal_solid_infill: true,
            detect_floating_vertical_shell: true,
            top_shell_thickness_um: 0,
            bottom_shell_thickness_um: 0,
            infill_retraction: InfillRetraction::Auto,
            bead_shape: slicer::BeadShape::Rounded,
            elephant_foot_um: 0,
            brim: slicer::BrimSettings {
                auto: true,
                support_mm_s: Speed::new(80),
                ..Default::default()
            },
            infill_overlap_percent: 15,
            wall_resolution: slicer::WallResolution { max_deviation_um: 10 },
            // Not every printer knows arcs.
            curves: slicer::Curves::Lines,
            seam: Seam::Aligned,
            sequence: slicer::Sequence::ByLayer,
            routing: slicer::Routing::Studio,
            loop_direction: slicer::LoopDirection::CounterClockwise,
            seam_placement_away_from_overhangs: false,
            seam_gap: SeamGap::NozzlePercent(15.),
            speeds: ProcessSpeeds::default(),
            tool_speeds: BTreeMap::new(),
            raft_gap_nm: 100_000,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FirmwareProfile {
    pub dialect: String,
    pub heated_bed: Option<bool>,
    pub part_fan: Option<bool>,
    pub auxiliary_fan: Option<bool>,
    /// Whether its exhaust fan can filter the air.
    pub air_filtration: Option<bool>,
    pub scan_first_layer: Option<bool>,
    pub relative_e: Option<bool>,
    /// Example XY waypoints for template inspection only. No path planning.
    pub reload_preview_mm: Option<Sourced<[[f64; 2]; 3]>>,
    /// Keys into the printer's opaque procedure table.
    pub procedures: Vec<String>,
}

/// A concrete nozzle configuration of a printer model.
#[derive(Clone, Debug)]
pub struct Printer {
    pub machine: MachineProfile,
    pub tools: Vec<ToolProfile>,
    pub cut_mode: CutMode,
    pub firmware: FirmwareProfile,
    pub default_tool: usize,
    pub default_materials: Vec<Id>,
    pub default_process: Option<Id>,
}

#[derive(Default)]
pub struct Registry {
    pub printers: BTreeMap<Id, Preset<Printer>>,
    pub materials: BTreeMap<Id, Preset<MaterialProfile>>,
    pub processes: BTreeMap<Id, Preset<ProcessProfile>>,
    pub diagnostics: Vec<String>,
}
