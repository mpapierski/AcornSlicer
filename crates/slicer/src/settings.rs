//! Typed effective settings shared by native presets, vendor adapters and job overrides.
use crate::{
    Density, InfillConnections, OverhangFan, OwnSpeed, Planning, Seam, SparsePattern, Speed, Strength,
    TopPattern,
};
use mesh::SliceSettings;

/// Numeric settings, in slicer units, before per-object overrides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrintOptions {
    pub slice: SliceSettings,
    pub strength: Strength,
    pub planning: Planning,
    pub bed_size: [f32; 2],
}

impl Default for PrintOptions {
    fn default() -> Self {
        Self {
            slice: SliceSettings::default(),
            strength: Strength::default(),
            planning: Planning::default(),
            bed_size: [220.0, 220.0],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OptionKey {
    FirstNozzle,
    Nozzle,
    FirstBed,
    Bed,
    FirstFanLayers,
    FirstFan,
    FanMin,
    FanMax,
    FanThreshold,
    AuxiliaryFan,
    AuxiliaryOffLayers,
    SlowShortLayers,
    MinLayerTime,
    MinPrintSpeed,
    ApproachLift,
    StartupPrime,
    ParkLift,

    ElephantFoot,
    AutoBrim,
    BrimGap,
    SliceClosingRadius,
    WallResolution,
    SeamGap,
    WallSeam,
    SeamsAvoidOverhangs,
    InfillOverlap,
    InfillConnectionLength,
    LineWidth,
    OuterWidth,
    InnerWidth,
    SolidWidth,
    TopWidth,
    SparseWidth,
    FirstWidth,
    FirstFillWidth,
    LayerHeight,
    FirstLayerHeight,
    BedWidth,
    BedDepth,
    Walls,
    Infill,
    SparsePattern,
    InfillDirection,
    TopLayers,
    BottomLayers,
    Diameter,
    Multiplier,
    MaxFlow,
    WallSpeed,
    InnerWallSpeed,
    SmallLoopSpeed,
    SmallLoopRadius,
    FirstLayerSpeed,
    FirstFillSpeed,
    InfillSpeed,
    GapSpeed,
    GapFilter,
    ThinWalls,
    OverhangWalls,
    SingleTopWall,
    TopAreaThreshold,
    MinimumSparseArea,
    MonotonicBottom,
    MonotonicTop,
    MonotonicSubTop,
    SingleFirstWall,
    BridgeAngle,
    BridgeFlow,
    ThickBridges,
    BridgeSpeed,
    OverhangWallSpeed,
    OverhangQuarter,
    OverhangHalf,
    OverhangThreeQuarters,
    OverhangFull,
    SkinSpeed,
    TopSpeed,
    VerticalShellSpeed,
    TravelSpeed,
    DefaultAccel,
    FirstAccel,
    OuterAccel,
    InnerAccel,
    TopAccel,
    SparseAccel,
    TravelAccel,
    FirstTravelAccel,
    ShortTravelAccel,
    RetractDistance,
    RetractSpeed,
    DeretractSpeed,
    HopHeight,
    HopAbove,
    HopBelow,
    WipeDistance,
    BeforeWipe,
    MinTravel,
    BuildHeight,
    MaxX,
    MaxY,
    MaxZ,
    AccelX,
    AccelY,
    AccelZ,
    Junction,
    HeadRadius,
    GantryHeight,
    SupportSpeed,
    RaftGap,
}

fn speed(mm_s: f32) -> Speed {
    Speed::from_thousandths((mm_s * 1000.).round() as u32)
}

/// Zero stands for no speed.
fn positive(mm_s: f32) -> Option<Speed> {
    Some(speed(mm_s)).filter(|&speed| speed > Speed::ZERO)
}

fn optional(speed: Option<Speed>) -> f32 {
    speed.unwrap_or_default().mm_s() as f32
}

/// Zero stands for the speed of the others, and less for the limit of the flow.
fn own_speed(mm_s: f32) -> OwnSpeed {
    if mm_s < 0. { OwnSpeed::FlowLimit } else { positive(mm_s).map_or(OwnSpeed::Shared, OwnSpeed::At) }
}

fn own(speed: OwnSpeed) -> f32 {
    match speed {
        OwnSpeed::FlowLimit => -1.,
        _ => optional(speed.set()),
    }
}

impl OptionKey {
    pub const ALL: [OptionKey; 109] = [
        Self::FirstNozzle,
        Self::Nozzle,
        Self::FirstBed,
        Self::Bed,
        Self::FirstFanLayers,
        Self::FirstFan,
        Self::FanMin,
        Self::FanMax,
        Self::FanThreshold,
        Self::AuxiliaryFan,
        Self::AuxiliaryOffLayers,
        Self::SlowShortLayers,
        Self::MinLayerTime,
        Self::MinPrintSpeed,
        Self::ApproachLift,
        Self::StartupPrime,
        Self::ParkLift,
        OptionKey::LayerHeight,
        OptionKey::FirstLayerHeight,
        Self::FirstWidth,
        Self::FirstFillWidth,
        Self::SliceClosingRadius,
        Self::WallResolution,
        Self::SeamGap,
        Self::WallSeam,
        Self::SeamsAvoidOverhangs,
        Self::ElephantFoot,
        Self::AutoBrim,
        Self::BrimGap,
        Self::InfillOverlap,
        Self::LineWidth,
        Self::OuterWidth,
        Self::InnerWidth,
        Self::SolidWidth,
        Self::TopWidth,
        Self::SparseWidth,
        OptionKey::BedWidth,
        OptionKey::BedDepth,
        OptionKey::Walls,
        OptionKey::TopLayers,
        OptionKey::BottomLayers,
        OptionKey::Infill,
        Self::SparsePattern,
        Self::InfillDirection,
        Self::InfillConnectionLength,
        OptionKey::Diameter,
        OptionKey::Multiplier,
        OptionKey::MaxFlow,
        OptionKey::WallSpeed,
        OptionKey::InnerWallSpeed,
        Self::SmallLoopSpeed,
        Self::SmallLoopRadius,
        OptionKey::FirstLayerSpeed,
        OptionKey::FirstFillSpeed,
        OptionKey::InfillSpeed,
        Self::GapSpeed,
        Self::GapFilter,
        Self::ThinWalls,
        Self::OverhangWalls,
        Self::SingleTopWall,
        Self::TopAreaThreshold,
        Self::MinimumSparseArea,
        Self::MonotonicBottom,
        Self::MonotonicTop,
        Self::MonotonicSubTop,
        Self::SingleFirstWall,
        OptionKey::BridgeAngle,
        OptionKey::BridgeFlow,
        Self::ThickBridges,
        OptionKey::BridgeSpeed,
        OptionKey::OverhangWallSpeed,
        OptionKey::OverhangQuarter,
        OptionKey::OverhangHalf,
        OptionKey::OverhangThreeQuarters,
        OptionKey::OverhangFull,
        OptionKey::SkinSpeed,
        Self::TopSpeed,
        OptionKey::VerticalShellSpeed,
        OptionKey::TravelSpeed,
        Self::DefaultAccel,
        Self::FirstAccel,
        Self::OuterAccel,
        Self::InnerAccel,
        Self::TopAccel,
        Self::SparseAccel,
        Self::TravelAccel,
        Self::FirstTravelAccel,
        Self::ShortTravelAccel,
        OptionKey::RetractDistance,
        OptionKey::RetractSpeed,
        Self::DeretractSpeed,
        OptionKey::HopHeight,
        OptionKey::HopAbove,
        OptionKey::HopBelow,
        OptionKey::WipeDistance,
        OptionKey::BeforeWipe,
        OptionKey::MinTravel,
        OptionKey::BuildHeight,
        OptionKey::MaxX,
        OptionKey::MaxY,
        OptionKey::MaxZ,
        OptionKey::AccelX,
        OptionKey::AccelY,
        OptionKey::AccelZ,
        OptionKey::Junction,
        OptionKey::HeadRadius,
        OptionKey::GantryHeight,
        OptionKey::SupportSpeed,
        OptionKey::RaftGap,
    ];

    pub fn get(self, o: &PrintOptions) -> f32 {
        let w = o.planning.widths;
        let m = &o.planning.machine;
        let p = &o.planning.profile;
        match self {
            Self::FirstNozzle => o.planning.job.thermal.first_nozzle_c as f32,
            Self::Nozzle => o.planning.job.thermal.nozzle_c as f32,
            Self::FirstBed => o.planning.job.thermal.first_bed_c as f32,
            Self::Bed => o.planning.job.thermal.bed_c as f32,
            Self::FirstFanLayers => o.planning.job.fan.first_layers as f32,
            Self::FirstFan => o.planning.job.fan.first_percent as f32,
            Self::FanMin => o.planning.job.fan.min_percent as f32,
            Self::FanMax => o.planning.job.fan.max_percent as f32,
            Self::FanThreshold => o.planning.job.fan.threshold_ms as f32 / 1000.,
            Self::AuxiliaryFan => o.planning.job.auxiliary_fan.map_or(0, |fan| fan.percent) as f32,
            Self::AuxiliaryOffLayers => o.planning.job.auxiliary_fan.map_or(0, |fan| fan.off_layers) as f32,
            Self::MinLayerTime => o.planning.job.slowdown.min_layer_ms as f32 / 1000.,
            Self::SlowShortLayers => u8::from(o.planning.job.slowdown.enabled).into(),
            Self::MinPrintSpeed => optional(o.planning.job.slowdown.min_print_mm_s),
            Self::ApproachLift => o.planning.job.approach.lift_um as f32 / 1000.,
            Self::StartupPrime => o.planning.job.lifecycle.prime_hundredths as f32 / 100.,
            Self::ParkLift => o.planning.job.lifecycle.park_lift_um as f32 / 1000.,
            Self::ElephantFoot => o.planning.elephant_foot_um as f32 / 1000.,
            Self::AutoBrim => u8::from(o.planning.brim.auto).into(),
            Self::BrimGap => o.planning.brim.gap_um as f32 / 1000.,
            Self::SupportSpeed => o.planning.brim.support_mm_s.mm_s() as f32,
            Self::RaftGap => (f64::from(o.planning.raft_gap_nm) / 1e6) as f32,
            Self::InfillConnectionLength => match o.strength.infill_connections {
                InfillConnections::Studio => -1.,
                InfillConnections::Separate => 0.,
                InfillConnections::Limited(um) => um as f32 / 1000.,
            },
            Self::InfillOverlap => o.planning.infill_overlap_percent as f32,
            Self::SeamGap => o.planning.seam_gap_um as f32 / 1000.,
            Self::WallSeam => match o.planning.seam {
                Seam::Aligned => 0.,
                Seam::Nearest => 1.,
                Seam::Rear => 2.,
                Seam::Random => 3.,
                Seam::Front => 4.,
            },
            Self::SeamsAvoidOverhangs => u8::from(o.planning.seam_placement_away_from_overhangs).into(),
            Self::SliceClosingRadius => o.planning.slice_closing_radius_um as f32 / 1000.,
            Self::WallResolution => o.planning.wall_resolution.max_deviation_um as f32 / 1000.,
            Self::LineWidth => w.base_um as f32 / 1000.,
            Self::OuterWidth => w.outer_um as f32 / 1000.,
            Self::InnerWidth => w.inner_um as f32 / 1000.,
            Self::SolidWidth => w.solid_um as f32 / 1000.,
            Self::SparseWidth => w.sparse_um as f32 / 1000.,
            Self::TopWidth => w.top_um as f32 / 1000.,
            Self::FirstWidth => w.first_um.unwrap_or(0) as f32 / 1000.,
            Self::FirstFillWidth => w.first_fill_um.unwrap_or(0) as f32 / 1000.,
            Self::BuildHeight => p.build_height_um as f32 / 1000.,
            Self::MaxX => p.axes.velocity_mm_s[0] as f32,
            Self::MaxY => p.axes.velocity_mm_s[1] as f32,
            Self::MaxZ => p.axes.velocity_mm_s[2] as f32,
            Self::AccelX => p.axes.acceleration_mm_s2[0] as f32,
            Self::AccelY => p.axes.acceleration_mm_s2[1] as f32,
            Self::AccelZ => p.axes.acceleration_mm_s2[2] as f32,
            Self::Junction => p.junction_deviation_um as f32 / 1000.,
            Self::HeadRadius => p.clearance.radius_um as f32 / 1000.,
            Self::GantryHeight => p.clearance.gantry_height_um as f32 / 1000.,

            Self::Diameter => (f64::from(m.extrusion.filament_diameter_nm) / 1e6) as f32,
            Self::Multiplier => m.extrusion.multiplier() as f32,
            Self::MaxFlow => m.speed.max_flow_mm3_s() as f32,
            Self::WallSpeed => m.speed.wall_mm_s.mm_s() as f32,
            Self::InnerWallSpeed => own(m.speed.inner_wall_mm_s),
            Self::SmallLoopSpeed => m.speed.small_loop.resolve(m.speed.wall_mm_s) as f32,
            Self::SmallLoopRadius => m.speed.small_loop_um as f32 / 1000.,
            Self::FirstLayerSpeed => optional(m.speed.first_layer_mm_s),
            Self::FirstFillSpeed => optional(m.speed.first_fill_mm_s),
            Self::InfillSpeed => m.speed.infill_mm_s.mm_s() as f32,
            Self::GapSpeed => m.speed.gap_mm_s.mm_s() as f32,
            Self::GapFilter => {
                o.planning
                    .classic
                    .unwrap_or_default()
                    .filter_out_gap_fill_um as f32
                    / 1000.
            }
            Self::ThinWalls => {
                u8::from(o.planning.classic.is_some_and(|s| s.detect_thin_wall)) as f32
            }
            Self::OverhangWalls => {
                u8::from(o.planning.classic.is_some_and(|s| s.detect_overhang_wall)) as f32
            }
            Self::SingleTopWall => match o.planning.classic.unwrap_or_default().top_one_wall {
                crate::TopOneWall::Off => 0.,
                crate::TopOneWall::All => 1.,
                crate::TopOneWall::Topmost => 2.,
            },
            Self::MonotonicSubTop => {
                u8::from(o.planning.surfaces.is_some_and(|s| s.monotonic_sub_top)) as f32
            }
            Self::MonotonicBottom => {
                u8::from(o.planning.surfaces.is_some_and(|s| s.monotonic_bottom)) as f32
            }
            Self::MonotonicTop => match o.planning.surfaces.unwrap_or_default().top_pattern {
                TopPattern::Rectilinear => 0.,
                TopPattern::MonotonicLines => 1.,
                TopPattern::Monotonic => 2.,
            },
            Self::MinimumSparseArea => {
                o.planning
                    .surfaces
                    .unwrap_or_default()
                    .minimum_sparse_area_milli_mm2 as f32
                    / 1000.
            }
            Self::TopAreaThreshold => {
                o.planning
                    .classic
                    .unwrap_or_default()
                    .top_area_threshold_percent as f32
            }
            Self::SingleFirstWall => u8::from(
                o.planning
                    .classic
                    .is_some_and(|s| s.only_one_wall_first_layer),
            ) as f32,
            Self::BridgeAngle => o.planning.bridges.angle_degrees as f32,
            Self::BridgeFlow => o.planning.bridges.flow_permille as f32 / 1000.,
            Self::ThickBridges => u8::from(o.planning.bridges.thick_external) as f32,
            Self::BridgeSpeed => m.speed.bridge_mm_s.mm_s() as f32,
            Self::OverhangWallSpeed => optional(m.speed.overhang_wall_mm_s),
            Self::OverhangQuarter => m.speed.overhang_bands_mm_s[0].mm_s() as f32,
            Self::OverhangHalf => m.speed.overhang_bands_mm_s[1].mm_s() as f32,
            Self::OverhangThreeQuarters => m.speed.overhang_bands_mm_s[2].mm_s() as f32,
            Self::OverhangFull => m.speed.overhang_bands_mm_s[3].mm_s() as f32,
            Self::SkinSpeed => m.speed.skin_mm_s.mm_s() as f32,
            Self::TopSpeed => own(m.speed.top_mm_s),
            Self::VerticalShellSpeed => m.speed.vertical_shell.resolve(m.speed.skin_mm_s) as f32,
            Self::TravelSpeed => m.speed.travel_mm_s.mm_s() as f32,
            Self::DefaultAccel => o.planning.acceleration.default as f32,
            Self::FirstAccel => o.planning.acceleration.first as f32,
            Self::OuterAccel => o.planning.acceleration.outer as f32,
            Self::InnerAccel => o.planning.acceleration.inner as f32,
            Self::TopAccel => o.planning.acceleration.top as f32,
            Self::SparseAccel => o.planning.acceleration.sparse as f32,
            Self::TravelAccel => o.planning.acceleration.travel as f32,
            Self::FirstTravelAccel => o.planning.acceleration.first_travel as f32,
            Self::ShortTravelAccel => o.planning.acceleration.short_travel as f32,
            Self::RetractDistance => m.retraction.distance_um as f32 / 1000.,
            Self::RetractSpeed => m.retraction.speed_mm_s as f32,
            Self::DeretractSpeed => m.retraction.deretract_mm_s.unwrap_or(0) as f32,
            Self::HopHeight => o.planning.hop.height_um as f32 / 1000.,
            Self::HopAbove => o.planning.hop.above_um as f32 / 1000.,
            Self::HopBelow => match o.planning.hop.below_um {
                None => 0.,
                Some(0) => -1.,
                Some(um) => um as f32 / 1000.,
            },
            Self::WipeDistance => o.planning.wipe.distance_um as f32 / 1000.,
            Self::BeforeWipe => o.planning.wipe.before_percent as f32,
            Self::MinTravel => m.retraction.min_travel_um as f32 / 1000.,

            OptionKey::Walls => f32::from(o.strength.walls),
            OptionKey::TopLayers => f32::from(o.strength.top_layers),
            OptionKey::BottomLayers => f32::from(o.strength.bottom_layers),
            OptionKey::Infill => o.strength.density.percent() as f32,
            Self::SparsePattern => match o.strength.sparse_pattern {
                SparsePattern::Rectilinear => 0.,
                SparsePattern::Grid => 1.,
                SparsePattern::Gyroid => 2.,
            },
            Self::InfillDirection => o.strength.infill_degrees.into(),
            OptionKey::LayerHeight => o.slice.layer_height,
            OptionKey::FirstLayerHeight => o.slice.first_layer_height,
            OptionKey::BedWidth => o.bed_size[0],
            OptionKey::BedDepth => o.bed_size[1],
        }
    }

    /// Whether the value asks for what only Studio's algorithms do. Where a plate has an
    /// `Obstacle`, it has no effect.
    #[must_use]
    pub fn needs_studio(self, o: &PrintOptions) -> bool {
        let w = o.planning.widths;
        match self {
            Self::SparsePattern => o.strength.sparse_pattern != SparsePattern::default(),
            Self::InfillDirection => o.strength.infill_degrees != 0,
            // Other algorithms fill tops like all solid areas, and the first layer like its walls.
            Self::TopWidth => w.top_um != w.solid_um,
            Self::FirstFillWidth => w.first_fill_um.is_some_and(|um| Some(um) != w.first_um),
            Self::MonotonicTop => {
                o.planning.surfaces.is_some_and(|s| s.top_pattern == TopPattern::Monotonic)
            }
            Self::AutoBrim => o.planning.brim.auto,
            Self::WallSeam => matches!(o.planning.seam, Seam::Nearest | Seam::Random),
            Self::SeamsAvoidOverhangs => {
                o.planning.seam_placement_away_from_overhangs && o.planning.seam == Seam::Rear
            }
            Self::SmallLoopRadius => o.planning.machine.speed.small_loop_um > 0,
            // It matters below an object that starts above the bed.
            Self::RaftGap => o.planning.raft_gap(crate::Heights::from(o.slice).normal_um),
            _ => false,
        }
    }

    pub fn set(self, o: &mut PrintOptions, v: f32) {
        let w = &mut o.planning.widths;
        let m = &mut o.planning.machine;
        let p = &mut o.planning.profile;
        match self {
            Self::FirstNozzle => o.planning.job.thermal.first_nozzle_c = v as u32,
            Self::Nozzle => o.planning.job.thermal.nozzle_c = v as u32,
            Self::FirstBed => o.planning.job.thermal.first_bed_c = v as u32,
            Self::Bed => o.planning.job.thermal.bed_c = v as u32,
            Self::FirstFanLayers => o.planning.job.fan.first_layers = v as u32,
            Self::FirstFan => o.planning.job.fan.first_percent = v as u32,
            Self::FanMin => o.planning.job.fan.min_percent = v as u32,
            Self::FanMax => o.planning.job.fan.max_percent = v as u32,
            Self::FanThreshold => o.planning.job.fan.threshold_ms = (v * 1000.).round() as u32,
            Self::AuxiliaryFan | Self::AuxiliaryOffLayers => {
                if let Some(fan) = &mut o.planning.job.auxiliary_fan {
                    if self == Self::AuxiliaryFan {
                        fan.percent = v as u32;
                    } else {
                        fan.off_layers = v as u32;
                    }
                }
            }
            Self::MinLayerTime => o.planning.job.slowdown.min_layer_ms = (v * 1000.).round() as u32,
            Self::SlowShortLayers => o.planning.job.slowdown.enabled = v != 0.,
            Self::MinPrintSpeed => o.planning.job.slowdown.min_print_mm_s = positive(v),
            Self::ApproachLift => o.planning.job.approach.lift_um = (v * 1000.).round() as u32,
            Self::StartupPrime => o.planning.job.lifecycle.prime_hundredths = (v * 100.).round() as u32,
            Self::ParkLift => o.planning.job.lifecycle.park_lift_um = (v * 1000.).round() as u32,
            Self::InfillConnectionLength => {
                o.strength.infill_connections = if v < 0. {
                    InfillConnections::Studio
                } else {
                    match (v * 1000.).round() as u32 {
                        0 => InfillConnections::Separate,
                        um => InfillConnections::Limited(um),
                    }
                }
            }
            Self::InfillOverlap => o.planning.infill_overlap_percent = v.round() as u8,
            Self::ElephantFoot => o.planning.elephant_foot_um = (v * 1000.).round() as u32,
            Self::AutoBrim => o.planning.brim.auto = v != 0.,
            Self::BrimGap => o.planning.brim.gap_um = (v * 1000.).round() as u32,
            Self::SupportSpeed => o.planning.brim.support_mm_s = speed(v),
            Self::RaftGap => o.planning.raft_gap_nm = (f64::from(v) * 1e6).round() as i32,
            Self::SeamGap => o.planning.seam_gap_um = (v * 1000.).round() as u32,
            Self::WallSeam => {
                o.planning.seam = match v.round() as u8 {
                    0 => Seam::Aligned,
                    1 => Seam::Nearest,
                    3 => Seam::Random,
                    4 => Seam::Front,
                    _ => Seam::Rear,
                }
            }
            Self::SeamsAvoidOverhangs => o.planning.seam_placement_away_from_overhangs = v != 0.,
            Self::SliceClosingRadius => {
                o.planning.slice_closing_radius_um = (v * 1000.).round() as u32
            }
            Self::WallResolution => {
                o.planning.wall_resolution.max_deviation_um = (v * 1000.).round() as u32
            }
            Self::LineWidth => w.base_um = (v * 1000.).round() as u32,
            Self::OuterWidth => w.outer_um = (v * 1000.).round() as u32,
            Self::InnerWidth => {
                (w.inner_um, w.inner_unset) = ((v * 1000.).round() as u32, false)
            }
            Self::SolidWidth => w.solid_um = (v * 1000.).round() as u32,
            Self::SparseWidth => w.sparse_um = (v * 1000.).round() as u32,
            Self::TopWidth => w.top_um = (v * 1000.).round() as u32,
            Self::FirstWidth => {
                w.first_um = ((v * 1000.).round() >= 1.).then_some((v * 1000.).round() as u32)
            }
            Self::FirstFillWidth => {
                w.first_fill_um = ((v * 1000.).round() >= 1.).then_some((v * 1000.).round() as u32)
            }
            Self::BuildHeight => p.build_height_um = (v * 1000.).round() as u32,
            Self::MaxX => p.axes.velocity_mm_s[0] = v as u32,
            Self::MaxY => p.axes.velocity_mm_s[1] = v as u32,
            Self::MaxZ => p.axes.velocity_mm_s[2] = v as u32,
            Self::AccelX => p.axes.acceleration_mm_s2[0] = v as u32,
            Self::AccelY => p.axes.acceleration_mm_s2[1] = v as u32,
            Self::AccelZ => p.axes.acceleration_mm_s2[2] = v as u32,
            Self::Junction => p.junction_deviation_um = (v * 1000.).round() as u32,
            Self::HeadRadius => p.clearance.radius_um = (v * 1000.).round() as u32,
            Self::GantryHeight => p.clearance.gantry_height_um = (v * 1000.).round() as u32,

            Self::Diameter => m.extrusion.filament_diameter_nm = (f64::from(v) * 1e4).round() as u32 * 100,
            Self::Multiplier => m.extrusion.multiplier_bp = (v * 10_000.).round() as u32,
            Self::MaxFlow => m.speed.max_flow_milli = (v * 1000.).round() as u32,
            Self::WallSpeed => m.speed.wall_mm_s = speed(v),
            Self::InnerWallSpeed => m.speed.inner_wall_mm_s = own_speed(v),
            Self::SmallLoopSpeed => {
                m.speed.small_loop = crate::SpeedOrPercent::Absolute(speed(v))
            }
            Self::SmallLoopRadius => m.speed.small_loop_um = (v * 1000.).round() as u32,
            Self::FirstLayerSpeed => m.speed.first_layer_mm_s = positive(v),
            Self::FirstFillSpeed => m.speed.first_fill_mm_s = positive(v),
            Self::InfillSpeed => m.speed.infill_mm_s = speed(v),
            Self::GapSpeed => m.speed.gap_mm_s = speed(v),
            Self::GapFilter => {
                o.planning
                    .classic
                    .get_or_insert_default()
                    .filter_out_gap_fill_um = (v * 1000.).round() as u32
            }
            Self::ThinWalls => {
                o.planning.classic.get_or_insert_default().detect_thin_wall = v != 0.
            }
            Self::OverhangWalls => {
                o.planning.classic.get_or_insert_default().detect_overhang_wall = v != 0.
            }
            Self::SingleTopWall => {
                o.planning.classic.get_or_insert_default().top_one_wall = match v.round() as u8 {
                    1 => crate::TopOneWall::All,
                    2 => crate::TopOneWall::Topmost,
                    _ => crate::TopOneWall::Off,
                }
            }
            Self::MonotonicSubTop => {
                o.planning
                    .surfaces
                    .get_or_insert_default()
                    .monotonic_sub_top = v >= 0.5
            }
            Self::MonotonicBottom => {
                o.planning.surfaces.get_or_insert_default().monotonic_bottom = v >= 0.5
            }
            Self::MonotonicTop => {
                o.planning.surfaces.get_or_insert_default().top_pattern = match v.round() as u8 {
                    1 => TopPattern::MonotonicLines,
                    2 => TopPattern::Monotonic,
                    _ => TopPattern::Rectilinear,
                }
            }
            Self::MinimumSparseArea => {
                o.planning
                    .surfaces
                    .get_or_insert_default()
                    .minimum_sparse_area_milli_mm2 = (v * 1000.).round() as u32
            }
            Self::TopAreaThreshold => {
                o.planning
                    .classic
                    .get_or_insert_default()
                    .top_area_threshold_percent = v.clamp(0., 500.).round() as u16
            }
            Self::SingleFirstWall => {
                o.planning
                    .classic
                    .get_or_insert_default()
                    .only_one_wall_first_layer = v != 0.
            }
            Self::BridgeAngle => o.planning.bridges.angle_degrees = v.round() as u16,
            Self::BridgeFlow => o.planning.bridges.flow_permille = (v * 1000.).round() as u32,
            Self::ThickBridges => o.planning.bridges.thick_external = v != 0.,
            Self::BridgeSpeed => m.speed.bridge_mm_s = speed(v),
            Self::OverhangWallSpeed => m.speed.overhang_wall_mm_s = positive(v),
            Self::OverhangQuarter => m.speed.overhang_bands_mm_s[0] = speed(v),
            Self::OverhangHalf => m.speed.overhang_bands_mm_s[1] = speed(v),
            Self::OverhangThreeQuarters => m.speed.overhang_bands_mm_s[2] = speed(v),
            Self::OverhangFull => m.speed.overhang_bands_mm_s[3] = speed(v),
            Self::SkinSpeed => m.speed.skin_mm_s = speed(v),
            Self::TopSpeed => m.speed.top_mm_s = own_speed(v),
            Self::VerticalShellSpeed => {
                m.speed.vertical_shell = crate::SpeedOrPercent::Absolute(speed(v))
            }
            Self::TravelSpeed => m.speed.travel_mm_s = speed(v),
            Self::DefaultAccel => o.planning.acceleration.default = v as u32,
            Self::FirstAccel => o.planning.acceleration.first = v as u32,
            Self::OuterAccel => o.planning.acceleration.outer = v as u32,
            Self::InnerAccel => o.planning.acceleration.inner = v as u32,
            Self::TopAccel => o.planning.acceleration.top = v as u32,
            Self::SparseAccel => o.planning.acceleration.sparse = v as u32,
            Self::TravelAccel => o.planning.acceleration.travel = v as u32,
            Self::FirstTravelAccel => o.planning.acceleration.first_travel = v as u32,
            Self::ShortTravelAccel => o.planning.acceleration.short_travel = v as u32,
            Self::RetractDistance => m.retraction.distance_um = (v * 1000.).round() as u32,
            Self::RetractSpeed => m.retraction.speed_mm_s = v as u32,
            Self::DeretractSpeed => m.retraction.deretract_mm_s = (v >= 1.).then_some(v as u32),
            Self::HopHeight => o.planning.hop.height_um = (v * 1000.).round() as u32,
            Self::HopAbove => o.planning.hop.above_um = (v * 1000.).round() as u32,
            Self::HopBelow => {
                o.planning.hop.below_um = if v < 0. {
                    Some(0)
                } else {
                    Some((v * 1000.).round() as u32).filter(|&um| um > 0)
                }
            }
            Self::WipeDistance => o.planning.wipe.distance_um = (v * 1000.).round() as u32,
            Self::BeforeWipe => o.planning.wipe.before_percent = (v).round() as u32,
            Self::MinTravel => m.retraction.min_travel_um = (v * 1000.).round() as u32,

            OptionKey::Walls => o.strength.walls = v as u8,
            OptionKey::TopLayers => o.strength.top_layers = v as u8,
            OptionKey::BottomLayers => o.strength.bottom_layers = v as u8,
            OptionKey::Infill => {
                let hundredths = ((v * 100.).round() as u32).min(10_000);
                o.strength.density = Density::from_hundredths(hundredths).expect("at most full");
            }
            Self::SparsePattern => {
                o.strength.sparse_pattern = match v.round() as u8 {
                    1 => SparsePattern::Grid,
                    2 => SparsePattern::Gyroid,
                    _ => SparsePattern::Rectilinear,
                }
            }
            Self::InfillDirection => o.strength.infill_degrees = v.round() as u16,
            OptionKey::LayerHeight => o.slice.layer_height = v,
            OptionKey::FirstLayerHeight => o.slice.first_layer_height = v,
            OptionKey::BedWidth => o.bed_size[0] = v,
            OptionKey::BedDepth => o.bed_size[1] = v,
        }
    }
}

impl Planning {
    /// As `OptionKey::needs_studio()`, for what profiles set and no key does: what each of those
    /// settings asks for.
    #[must_use]
    pub fn needs_studio(&self) -> Vec<String> {
        let fan = self.job.fan;
        let mut out = Vec::new();
        if let Some(OverhangFan { degree: Some(degree), percent, lead_ms }) = fan.overhang
            && percent > if fan.keeps_running { fan.min_percent } else { 0 }
        {
            // The thresholds that Studio offers.
            let of = match degree {
                0 => "all outer walls",
                1 => "overhangs from 10%",
                2 => "overhangs from 25%",
                3 => "overhangs from 50%",
                4 => "overhangs from 75%",
                _ => "overhangs from 95%",
            };
            let lead = f64::from(lead_ms) / 1000.;
            let early = if lead_ms > 0 { format!(", {lead} s early") } else { String::new() };
            out.push(format!("Fan {percent}% for {of}{early}"));
        }
        // On the first layers it is as slow as they ask for.
        if fan.full_layer > 0 && (fan.first_layers == 0 || fan.full_layer > fan.first_layers + 1) {
            out.push(format!("Full fan from layer {}", fan.full_layer));
        }
        if self.machine.speed.smooth_coefficient_milli > 0 {
            out.push("Smooth changes of wall speeds".into());
        }
        out
    }
}

/// Settings of Bambu Studio's algorithms that are no `OptionKey`: the app has no field for them
/// or one of its own. A stage that reads one names it, like a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Switch {
    VerticalShells,
    FloatingShells,
    NarrowFill,
    PrintSequence,
    ArcFitting,
    LoopDirection,
    SmoothSpeeds,
    LayerRetraction,
    InfillRetraction,
    LiftStrategy,
    Wipe,
    FirstLayerScan,
    OverhangFan,
    FullFanLayer,
    SlowLayerFan,
}

/// The words for a setting that is on or off.
pub(crate) const fn on(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

impl Switch {
    pub const ALL: [Self; 15] = [
        Self::VerticalShells,
        Self::FloatingShells,
        Self::NarrowFill,
        Self::PrintSequence,
        Self::ArcFitting,
        Self::LoopDirection,
        Self::SmoothSpeeds,
        Self::LayerRetraction,
        Self::InfillRetraction,
        Self::LiftStrategy,
        Self::Wipe,
        Self::FirstLayerScan,
        Self::OverhangFan,
        Self::FullFanLayer,
        Self::SlowLayerFan,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::VerticalShells => "Vertical shell",
            Self::FloatingShells => "Floating detection",
            Self::NarrowFill => "Narrow fill",
            Self::PrintSequence => "Print sequence",
            Self::ArcFitting => "Arc fitting",
            Self::LoopDirection => "Loop direction",
            Self::SmoothSpeeds => "Smooth speeds",
            Self::LayerRetraction => "Layer retraction",
            Self::InfillRetraction => "Reduce infill retraction",
            Self::LiftStrategy => "Lift strategy",
            Self::Wipe => "Wipe",
            Self::FirstLayerScan => "First layer scan",
            Self::OverhangFan => "Overhang fan",
            Self::FullFanLayer => "Full fan layer",
            Self::SlowLayerFan => "Fan on slow layers",
        }
    }

    /// The value in words, which are the same only for the same value.
    #[must_use]
    pub fn value(self, p: &Planning) -> String {
        let fan = &p.job.fan;
        match self {
            Self::VerticalShells => p.vertical_shell.as_str().into(),
            Self::FloatingShells => on(p.detect_floating_vertical_shell).into(),
            Self::NarrowFill => on(p.detect_narrow_internal_solid_infill).into(),
            Self::PrintSequence => match p.sequence {
                crate::Sequence::ByLayer => "by layer",
                crate::Sequence::ByObject => "by object",
            }
            .into(),
            Self::ArcFitting => on(p.curves == crate::Curves::Arcs).into(),
            Self::LoopDirection => match p.loop_direction {
                crate::LoopDirection::Source => "original",
                crate::LoopDirection::CounterClockwise => "counterclockwise",
                crate::LoopDirection::Clockwise => "clockwise",
            }
            .into(),
            Self::SmoothSpeeds => match p.machine.speed.smooth_coefficient_milli {
                0 => on(false).into(),
                milli => (f64::from(milli) / 1000.).to_string(),
            },
            Self::LayerRetraction => on(p.machine.retraction.on_layer_change).into(),
            Self::InfillRetraction => on(p.reduce_infill_retraction).into(),
            Self::LiftStrategy => format!("{:?}", p.hop.strategy).to_lowercase(),
            Self::Wipe => on(p.wipe.enabled).into(),
            Self::FirstLayerScan => on(p.job.firmware.scan_first_layer).into(),
            Self::OverhangFan => fan.overhang.map_or_else(|| on(false).into(), |fan| fan.describe()),
            Self::FullFanLayer => match fan.full_layer {
                0 => "none".into(),
                layer => layer.to_string(),
            },
            Self::SlowLayerFan => on(fan.keeps_running).into(),
        }
    }
}
