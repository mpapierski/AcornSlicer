//! Editable print options and their stepper rules.

use mesh::SliceSettings;
use slicer::{Density, Strength};

/// Everything the Options pane edits.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionKey {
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

/// Printer and process settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionGroup {
    Bed,
    Quality,
    Strength,
    Filament,
    Speed,
    Retraction,
    Velocity,
    Acceleration,
    Clearance,
}

impl OptionGroup {
    pub fn title(self) -> &'static str {
        match self {
            OptionGroup::Bed => "Build volume",
            OptionGroup::Velocity => "Maximum axis speeds",
            OptionGroup::Acceleration => "Acceleration and corners",
            OptionGroup::Clearance => "Sequential clearance",
            OptionGroup::Quality => "Layer height",
            OptionGroup::Strength => "Walls, skins and infill",
            OptionGroup::Filament => "Filament and flow",
            OptionGroup::Speed => "Move speeds",
            OptionGroup::Retraction => "Retraction",
        }
    }

    /// The settings in this section.
    pub fn keys(self) -> impl Iterator<Item = OptionKey> {
        OptionKey::ALL.into_iter().filter(move |k| k.group() == self)
    }
}

pub struct OptionSpec {
    pub label: &'static str,
    pub step: f32,
    pub min: f32,
    pub max: f32,
    pub decimals: usize,
    pub unit: &'static str,
}

impl OptionKey {
    pub const ALL: [OptionKey; 28] = [
        OptionKey::LayerHeight,
        OptionKey::FirstLayerHeight,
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

    pub fn spec(self) -> OptionSpec {
        let field = |label, unit, step, min, max, decimals| OptionSpec {
            label,
            unit,
            step,
            min,
            max,
            decimals,
        };
        match self {
            Self::BuildHeight => field("Height (Z)", "mm", 10.0, 1.0, 2000.0, 1),
            Self::MaxX => field("X speed", "mm/s", 10.0, 1.0, 2000.0, 0),
            Self::MaxY => field("Y speed", "mm/s", 10.0, 1.0, 2000.0, 0),
            Self::MaxZ => field("Z speed", "mm/s", 1.0, 1.0, 2000.0, 0),
            Self::AccelX => field("X acceleration", "mm/s²", 100.0, 1.0, 100000.0, 0),
            Self::AccelY => field("Y acceleration", "mm/s²", 100.0, 1.0, 100000.0, 0),
            Self::AccelZ => field("Z acceleration", "mm/s²", 10.0, 1.0, 100000.0, 0),
            Self::Junction => field("Junction deviation", "mm", 0.005, 0.0, 1.0, 3),
            Self::HeadRadius => field("Toolhead radius", "mm", 1.0, 0.0, 500.0, 2),
            Self::GantryHeight => field("Gantry height", "mm", 1.0, 0.0, 2000.0, 2),
            Self::Diameter => field("Filament diameter", "mm", 0.05, 0.1, 5.0, 2),
            Self::Multiplier => field("Extrusion multiplier", "×", 0.01, 0.01, 3.0, 3),
            Self::MaxFlow => field("Max volumetric flow", "mm³/s", 0.5, 0.01, 500.0, 2),
            Self::RetractDistance => field("Distance", "mm", 0.1, 0.0, 20.0, 2),
            Self::MinTravel => field("Minimum XY travel", "mm", 0.5, 0.0, 500.0, 2),
            Self::WallSpeed => field("Walls", "mm/s", 5.0, 1.0, 1000.0, 0),
            Self::InfillSpeed => field("Sparse infill", "mm/s", 5.0, 1.0, 1000.0, 0),
            Self::SkinSpeed => field("Top and bottom skins", "mm/s", 5.0, 1.0, 1000.0, 0),
            Self::TravelSpeed => field("Travel", "mm/s", 5.0, 1.0, 1000.0, 0),
            Self::RetractSpeed => field("Retract and prime", "mm/s", 1.0, 1.0, 200.0, 0),
            OptionKey::Walls | OptionKey::TopLayers | OptionKey::BottomLayers => OptionSpec {
                label: match self {
                    OptionKey::TopLayers => "Top layers",
                    OptionKey::BottomLayers => "Bottom layers",
                    _ => "Wall loops",
                },
                step: 1.0,
                min: 0.0,
                max: 100.0,
                decimals: 0,
                unit: "",
            },
            OptionKey::Infill => OptionSpec {
                label: "Sparse infill",
                step: 1.0,
                min: 0.0,
                max: 100.0,
                decimals: 0,
                unit: "%",
            },
            OptionKey::LayerHeight => OptionSpec {
                label: "Layer height",
                step: 0.02,
                min: 0.04,
                max: 0.6,
                decimals: 2,
                unit: "mm",
            },
            OptionKey::FirstLayerHeight => OptionSpec {
                label: "Initial layer height",
                step: 0.02,
                min: 0.04,
                max: 0.6,
                decimals: 2,
                unit: "mm",
            },
            OptionKey::BedWidth => OptionSpec {
                label: "Width (X)",
                step: 10.0,
                min: 50.0,
                max: 500.0,
                decimals: 0,
                unit: "mm",
            },
            OptionKey::BedDepth => OptionSpec {
                label: "Depth (Y)",
                step: 10.0,
                min: 50.0,
                max: 500.0,
                decimals: 0,
                unit: "mm",
            },
        }
    }

    pub fn group(self) -> OptionGroup {
        match self {
            OptionKey::Walls | OptionKey::Infill | OptionKey::TopLayers | OptionKey::BottomLayers => {
                OptionGroup::Strength
            }
            OptionKey::LayerHeight | OptionKey::FirstLayerHeight => OptionGroup::Quality,
            OptionKey::BedWidth | OptionKey::BedDepth | Self::BuildHeight => OptionGroup::Bed,
            Self::MaxX | Self::MaxY | Self::MaxZ => OptionGroup::Velocity,
            Self::AccelX | Self::AccelY | Self::AccelZ | Self::Junction => OptionGroup::Acceleration,
            Self::HeadRadius | Self::GantryHeight => OptionGroup::Clearance,

            Self::Diameter | Self::Multiplier | Self::MaxFlow => OptionGroup::Filament,
            Self::WallSpeed | Self::InfillSpeed | Self::SkinSpeed | Self::TravelSpeed => OptionGroup::Speed,
            Self::RetractDistance | Self::RetractSpeed | Self::MinTravel => OptionGroup::Retraction,
        }
    }

    /// Whether changing this option moves objects (bed) or only re-slices.
    pub fn changes_bed(self) -> bool {
        matches!(self, OptionKey::BedWidth | OptionKey::BedDepth)
    }

    pub fn get(self, o: &PrintOptions) -> f32 {
        let m = &o.planning.machine;
        let p = &o.planning.profile;
        match self {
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

    fn set(self, o: &mut PrintOptions, v: f32) {
        let m = &mut o.planning.machine;
        let p = &mut o.planning.profile;
        match self {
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
            OptionKey::Infill => o.strength.density = Density::new(v as u8).unwrap(),
            OptionKey::LayerHeight => o.slice.layer_height = v,
            OptionKey::FirstLayerHeight => o.slice.first_layer_height = v,
            OptionKey::BedWidth => o.bed_size[0] = v,
            OptionKey::BedDepth => o.bed_size[1] = v,
        }
    }

    #[cfg(test)]
    pub fn format(self, o: &PrintOptions) -> String {
        let spec = self.spec();
        format!("{:.*} {}", spec.decimals, self.get(o), spec.unit)
    }

    /// The value as typed into its field, without the unit.
    pub fn value_text(self, o: &PrintOptions) -> String {
        format!("{:.*}", self.spec().decimals, self.get(o))
    }

    /// Sets a typed value, rounded to the option's decimals and kept in its
    /// range. Returns whether it changed.
    pub fn set_value(self, o: &mut PrintOptions, v: f32) -> bool {
        let spec = self.spec();
        if !v.is_finite() {
            return false;
        }
        let scale = 10f32.powi(spec.decimals as i32);
        let v = ((v * scale).round() / scale).clamp(spec.min, spec.max);
        let old = self.get(o);
        self.set(o, v);
        v != old
    }

    /// Whether a step in `dir` (+1 or -1) would change the value.
    #[cfg(test)]
    pub fn can_step(self, o: &PrintOptions, dir: i32) -> bool {
        stepped(self.get(o), &self.spec(), dir) != self.get(o)
    }

    /// Moves the option one step up (`dir > 0`) or down. Returns whether it changed.
    pub fn step(self, o: &mut PrintOptions, dir: i32) -> bool {
        let old = self.get(o);
        let new = stepped(old, &self.spec(), dir);
        self.set(o, new);
        new != old
    }
}

/// Next value on the `step` grid in direction `dir`, clamped to the range.
/// Off-grid values snap to the neighbouring grid line first.
fn stepped(value: f32, spec: &OptionSpec, dir: i32) -> f32 {
    let units = value as f64 / spec.step as f64;
    let target = if dir > 0 {
        (units + 1e-4).floor() + 1.0
    } else {
        (units - 1e-4).ceil() - 1.0
    };
    let v = (target * spec.step as f64) as f32;
    // Round away float noise (0.2 + 0.02 = 0.22000001).
    let scale = 10f32.powi(spec.decimals as i32 + 2);
    ((v * scale).round() / scale).clamp(spec.min, spec.max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_values_round_and_clamp() {
        let mut o = PrintOptions::default();
        assert_eq!(OptionKey::LayerHeight.value_text(&o), "0.20");
        assert!(OptionKey::LayerHeight.set_value(&mut o, 0.123));
        assert_eq!(OptionKey::LayerHeight.value_text(&o), "0.12");
        assert!(OptionKey::LayerHeight.set_value(&mut o, 5.0));
        assert_eq!(OptionKey::LayerHeight.value_text(&o), "0.60");
        assert!(!OptionKey::LayerHeight.set_value(&mut o, f32::NAN));
        assert!(OptionKey::BedWidth.set_value(&mut o, 256.4));
        assert_eq!(OptionKey::BedWidth.value_text(&o), "256");
    }

    #[test]
    fn layer_height_steps_on_grid_and_clamps() {
        let mut o = PrintOptions::default();
        assert_eq!(OptionKey::LayerHeight.format(&o), "0.20 mm");
        assert!(OptionKey::LayerHeight.step(&mut o, 1));
        assert_eq!(OptionKey::LayerHeight.format(&o), "0.22 mm");
        for _ in 0..100 {
            OptionKey::LayerHeight.step(&mut o, -1);
        }
        assert_eq!(o.slice.layer_height, 0.04);
        assert!(!OptionKey::LayerHeight.can_step(&o, -1));
        assert!(OptionKey::LayerHeight.can_step(&o, 1));
        for _ in 0..100 {
            OptionKey::LayerHeight.step(&mut o, 1);
        }
        assert_eq!(o.slice.layer_height, 0.6);
    }

    #[test]
    fn off_grid_values_snap() {
        let spec = OptionKey::LayerHeight.spec();
        assert_eq!(stepped(0.21, &spec, 1), 0.22);
        assert_eq!(stepped(0.21, &spec, -1), 0.2);
        // Repeated stepping does not accumulate float error.
        let mut v = 0.04;
        for _ in 0..13 {
            v = stepped(v, &spec, 1);
        }
        assert_eq!(v, 0.3);
    }

    #[test]
    fn strength_defaults_and_integer_limits() {
        let mut o = PrintOptions::default();
        assert_eq!(OptionKey::Walls.get(&o), 2.);
        assert_eq!(OptionKey::Infill.get(&o), 15.);
        for key in [OptionKey::TopLayers, OptionKey::BottomLayers] {
            assert_eq!(key.get(&o), 3.);
            assert!(key.set_value(&mut o, 0.));
            assert!(!key.step(&mut o, -1));
            assert!(key.step(&mut o, 1));
            assert_eq!(key.get(&o), 1.);
        }
        assert!(OptionKey::Walls.set_value(&mut o, 3.8));
        assert_eq!(o.strength.walls, 4);
        assert!(OptionKey::Infill.set_value(&mut o, 120.));
        assert_eq!(o.strength.density.percent(), 100);
        assert!(!OptionKey::Infill.step(&mut o, 1));
        assert!(OptionKey::Walls.set_value(&mut o, 0.));
        assert!(!OptionKey::Walls.step(&mut o, -1));
    }

    #[test]
    fn machine_controls_round_trip_and_keep_geometry_settings() {
        let mut o = PrintOptions::default();
        for key in OptionKey::ALL {
            if matches!(
                key.group(),
                OptionGroup::Filament
                    | OptionGroup::Speed
                    | OptionGroup::Retraction
                    | OptionGroup::Velocity
                    | OptionGroup::Acceleration
                    | OptionGroup::Clearance
            ) || key == OptionKey::BuildHeight
            {
                let initial = key.get(&o);
                assert!(key.step(&mut o, 1));
                assert!(key.get(&o) > initial);
                assert!(key.set_value(&mut o, initial));
                assert_eq!(o, PrintOptions::default());
            }
        }
        assert!(!OptionKey::BuildHeight.changes_bed());
        OptionKey::Junction.set_value(&mut o, 0.015);
        assert_eq!(o.planning.profile.junction_deviation_um, 15);
        OptionKey::Diameter.set_value(&mut o, 2.85);
        OptionKey::Multiplier.set_value(&mut o, 1.015);
        OptionKey::MaxFlow.set_value(&mut o, 8.73);
        OptionKey::RetractDistance.set_value(&mut o, -1.);
        OptionKey::TravelSpeed.set_value(&mut o, 0.);
        let m = o.planning.machine;
        assert_eq!(m.extrusion.filament_diameter_um, 2850);
        assert_eq!(m.extrusion.multiplier_permille, 1015);
        assert_eq!(m.speed.max_flow_hundredths, 873);
        assert_eq!(m.retraction.distance_um, 0);
        assert_eq!(m.speed.travel_mm_s, 1);
    }

    #[test]
    fn bed_steps() {
        let mut o = PrintOptions::default();
        OptionKey::BedWidth.step(&mut o, -1);
        assert_eq!(o.bed_size, [210.0, 220.0]);
        assert!(OptionKey::BedWidth.changes_bed());
        assert!(!OptionKey::LayerHeight.changes_bed());
    }
}
