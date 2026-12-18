//! Typed effective settings shared by native presets, vendor adapters and job overrides.
use mesh::SliceSettings;
use slicer::{Density, Strength};

/// Numeric settings, in slicer units, before per-object overrides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrintOptions {
    pub slice: SliceSettings,
    pub strength: Strength,
    pub planning: slicer::Planning,
    pub bed_size: [f32; 2],
}

impl Default for PrintOptions {
    fn default() -> Self {
        Self {
            slice: SliceSettings::default(),
            strength: Strength::default(),
            planning: slicer::Planning::default(),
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
    MinLayerTime,
    MinPrintSpeed,
    StartupPrime,
    ParkLift,

    OuterWidth,
    InnerWidth,
    SolidWidth,
    SparseWidth,
    FirstWidth,
    LayerHeight,
    FirstLayerHeight,
    BedWidth,
    BedDepth,
    Walls,
    Infill,
    TopLayers,
    BottomLayers,
    Diameter,
    Multiplier,
    MaxFlow,
    WallSpeed,
    InfillSpeed,
    SkinSpeed,
    TravelSpeed,
    RetractDistance,
    RetractSpeed,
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
}

impl OptionKey {
    pub const ALL: [OptionKey; 46] = [
        Self::FirstNozzle,
        Self::Nozzle,
        Self::FirstBed,
        Self::Bed,
        Self::FirstFanLayers,
        Self::FirstFan,
        Self::FanMin,
        Self::FanMax,
        Self::FanThreshold,
        Self::MinLayerTime,
        Self::MinPrintSpeed,
        Self::StartupPrime,
        Self::ParkLift,
        OptionKey::LayerHeight,
        OptionKey::FirstLayerHeight,
        Self::FirstWidth,
        Self::OuterWidth,
        Self::InnerWidth,
        Self::SolidWidth,
        Self::SparseWidth,
        OptionKey::BedWidth,
        OptionKey::BedDepth,
        OptionKey::Walls,
        OptionKey::TopLayers,
        OptionKey::BottomLayers,
        OptionKey::Infill,
        OptionKey::Diameter,
        OptionKey::Multiplier,
        OptionKey::MaxFlow,
        OptionKey::WallSpeed,
        OptionKey::InfillSpeed,
        OptionKey::SkinSpeed,
        OptionKey::TravelSpeed,
        OptionKey::RetractDistance,
        OptionKey::RetractSpeed,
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
            Self::MinLayerTime => o.planning.job.slowdown.min_layer_ms as f32 / 1000.,
            Self::MinPrintSpeed => o.planning.job.slowdown.min_print_mm_s as f32,
            Self::StartupPrime => o.planning.job.lifecycle.prime_hundredths as f32 / 100.,
            Self::ParkLift => o.planning.job.lifecycle.park_lift_um as f32 / 1000.,
            Self::OuterWidth => w.outer_um as f32 / 1000.,
            Self::InnerWidth => w.inner_um as f32 / 1000.,
            Self::SolidWidth => w.solid_um as f32 / 1000.,
            Self::SparseWidth => w.sparse_um as f32 / 1000.,
            Self::FirstWidth => w.first_um.unwrap_or(0) as f32 / 1000.,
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

            Self::Diameter => m.extrusion.filament_diameter_um as f32 / 1000.,
            Self::Multiplier => m.extrusion.multiplier_permille as f32 / 1000.,
            Self::MaxFlow => m.speed.max_flow_hundredths as f32 / 100.,
            Self::WallSpeed => m.speed.wall_mm_s as f32,
            Self::InfillSpeed => m.speed.infill_mm_s as f32,
            Self::SkinSpeed => m.speed.skin_mm_s as f32,
            Self::TravelSpeed => m.speed.travel_mm_s as f32,
            Self::RetractDistance => m.retraction.distance_um as f32 / 1000.,
            Self::RetractSpeed => m.retraction.speed_mm_s as f32,
            Self::MinTravel => m.retraction.min_travel_um as f32 / 1000.,

            OptionKey::Walls => f32::from(o.strength.walls),
            OptionKey::TopLayers => f32::from(o.strength.top_layers),
            OptionKey::BottomLayers => f32::from(o.strength.bottom_layers),
            OptionKey::Infill => f32::from(o.strength.density.percent()),
            OptionKey::LayerHeight => o.slice.layer_height,
            OptionKey::FirstLayerHeight => o.slice.first_layer_height,
            OptionKey::BedWidth => o.bed_size[0],
            OptionKey::BedDepth => o.bed_size[1],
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
            Self::MinLayerTime => o.planning.job.slowdown.min_layer_ms = (v * 1000.).round() as u32,
            Self::MinPrintSpeed => o.planning.job.slowdown.min_print_mm_s = v as u32,
            Self::StartupPrime => o.planning.job.lifecycle.prime_hundredths = (v * 100.).round() as u32,
            Self::ParkLift => o.planning.job.lifecycle.park_lift_um = (v * 1000.).round() as u32,
            Self::OuterWidth => w.outer_um = (v * 1000.).round() as u32,
            Self::InnerWidth => w.inner_um = (v * 1000.).round() as u32,
            Self::SolidWidth => w.solid_um = (v * 1000.).round() as u32,
            Self::SparseWidth => w.sparse_um = (v * 1000.).round() as u32,
            Self::FirstWidth => {
                w.first_um = ((v * 1000.).round() >= 1.).then_some((v * 1000.).round() as u32)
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

            Self::Diameter => m.extrusion.filament_diameter_um = (v * 1000.).round() as u32,
            Self::Multiplier => m.extrusion.multiplier_permille = (v * 1000.).round() as u32,
            Self::MaxFlow => m.speed.max_flow_hundredths = (v * 100.).round() as u32,
            Self::WallSpeed => m.speed.wall_mm_s = v as u32,
            Self::InfillSpeed => m.speed.infill_mm_s = v as u32,
            Self::SkinSpeed => m.speed.skin_mm_s = v as u32,
            Self::TravelSpeed => m.speed.travel_mm_s = v as u32,
            Self::RetractDistance => m.retraction.distance_um = (v * 1000.).round() as u32,
            Self::RetractSpeed => m.retraction.speed_mm_s = v as u32,
            Self::MinTravel => m.retraction.min_travel_um = (v * 1000.).round() as u32,

            OptionKey::Walls => o.strength.walls = v as u8,
            OptionKey::TopLayers => o.strength.top_layers = v as u8,
            OptionKey::BottomLayers => o.strength.bottom_layers = v as u8,
            OptionKey::Infill => o.strength.density = Density::new((v as u8).min(100)).unwrap(),
            OptionKey::LayerHeight => o.slice.layer_height = v,
            OptionKey::FirstLayerHeight => o.slice.first_layer_height = v,
            OptionKey::BedWidth => o.bed_size[0] = v,
            OptionKey::BedDepth => o.bed_size[1] = v,
        }
    }
}
