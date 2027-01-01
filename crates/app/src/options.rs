//! Editable print options and their stepper rules.

pub use profiles::{OptionKey, PrintOptions};
use slicer::Overrides;

/// Printer and process settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionGroup {
    Thermal,
    Cooling,
    Lifecycle,
    Bed,
    Quality,
    Outlines,
    Strength,
    Bridges,
    Filament,
    Speed,
    FeatureAcceleration,
    Retraction,
    Velocity,
    Acceleration,
    Clearance,
}

impl OptionGroup {
    pub fn title(self) -> &'static str {
        match self {
            OptionGroup::Thermal => "Temperatures",
            OptionGroup::Cooling => "Part cooling",
            OptionGroup::Lifecycle => "Startup and shutdown",
            OptionGroup::Bed => "Build volume",
            OptionGroup::Velocity => "Maximum axis speeds",
            OptionGroup::Acceleration => "Acceleration and corners",
            OptionGroup::Clearance => "Sequential clearance",
            OptionGroup::Quality => "Layer heights and widths",
            OptionGroup::Outlines => "Outlines and brims",
            OptionGroup::Strength => "Walls, skins and infill",
            OptionGroup::Bridges => "Bridges",
            OptionGroup::Filament => "Filament and flow",
            OptionGroup::Speed => "Move speeds",
            OptionGroup::FeatureAcceleration => "Feature acceleration",
            OptionGroup::Retraction => "Retraction",
        }
    }

    /// The settings in this section.
    pub fn keys(self) -> impl Iterator<Item = OptionKey> {
        OptionKey::ALL.into_iter().filter(move |k| k.group() == self)
    }
}

/// When the part fan runs with its lowest speed, or not at all. Studio's `reduce_fan_stop_start_freq`
/// decides between the two.
pub fn fan_hint(keeps_running: bool) -> &'static str {
    if keeps_running {
        "Layers that take longer than the fan threshold have the minimum fan. A threshold of zero means the minimum layer time."
    } else {
        "Layers that take longer than the fan threshold have no fan, as the filament asks for. A threshold of zero means the minimum layer time."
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

/// The value of a job or an object for a setting. None is that of the preset or the plate.
pub trait OwnValue {
    fn is_there(&self) -> bool;
    fn clear(&mut self);
}

impl<T> OwnValue for Option<T> {
    fn is_there(&self) -> bool {
        self.is_some()
    }
    fn clear(&mut self) {
        *self = None;
    }
}

/// None for a setting that objects have no value of their own for.
fn own_value(local: &mut Overrides, key: OptionKey) -> Option<&mut dyn OwnValue> {
    Some(match key {
        OptionKey::Walls => &mut local.walls,
        OptionKey::TopLayers => &mut local.top_layers,
        OptionKey::BottomLayers => &mut local.bottom_layers,
        OptionKey::Infill => &mut local.density,
        OptionKey::SparsePattern => &mut local.sparse_pattern,
        OptionKey::InfillDirection => &mut local.infill_degrees,
        OptionKey::SingleTopWall => &mut local.top_one_wall,
        OptionKey::SingleFirstWall => &mut local.only_one_wall_first_layer,
        OptionKey::SliceClosingRadius => &mut local.slice_closing_radius_um,
        OptionKey::MinimumSparseArea => &mut local.minimum_sparse_area_milli_mm2,
        OptionKey::MonotonicSubTop => &mut local.monotonic_sub_top,
        OptionKey::MonotonicBottom => &mut local.monotonic_bottom,
        OptionKey::MonotonicTop => &mut local.top_pattern,
        OptionKey::TopAreaThreshold => &mut local.top_area_threshold_percent,
        OptionKey::ThinWalls => &mut local.detect_thin_wall,
        OptionKey::OverhangWalls => &mut local.detect_overhang_wall,
        OptionKey::GapFilter => &mut local.filter_out_gap_fill_um,
        OptionKey::WallSeam => &mut local.seam,
        OptionKey::SeamsAvoidOverhangs => &mut local.seam_placement_away_from_overhangs,
        OptionKey::BridgeAngle => &mut local.bridge_angle_degrees,
        OptionKey::BridgeFlow => &mut local.bridge_flow_permille,
        OptionKey::ThickBridges => &mut local.thick_bridges,
        _ => return None,
    })
}

/// Whether an object has a value of its own for a setting.
pub fn has_own(local: &Overrides, key: OptionKey) -> bool {
    own_value(&mut local.clone(), key).is_some_and(|value| value.is_there())
}

pub fn clear_own(local: &mut Overrides, key: OptionKey) {
    if let Some(value) = own_value(local, key) {
        value.clear();
    }
}

pub trait OptionEditor: Copy {
    fn spec(self) -> OptionSpec;
    fn group(self) -> OptionGroup;
    #[cfg(test)]
    fn changes_bed(self) -> bool;
    fn unit(self, o: &PrintOptions) -> &'static str;
    /// What a value below zero stands for, if it is no number.
    fn below_zero(self, o: &PrintOptions) -> Option<&'static str>;
    /// Whether a key can add to what is typed into the field so far.
    fn accepts(self, text: &str, typed: &str) -> bool;
    /// Its values from 0 up, for one that has a button for each and no field.
    fn names(self) -> &'static [&'static str];
    fn format(self, o: &PrintOptions) -> String;
    fn value_text(self, o: &PrintOptions) -> String;
    fn set_value(self, o: &mut PrintOptions, v: f32) -> bool;
    #[cfg(test)]
    fn can_step(self, o: &PrintOptions, dir: i32) -> bool;
    fn step(self, o: &mut PrintOptions, dir: i32) -> bool;
}

impl OptionEditor for OptionKey {
    fn spec(self) -> OptionSpec {
        let field = |label, unit, step, min, max, decimals| OptionSpec {
            label,
            unit,
            step,
            min,
            max,
            decimals,
        };
        match self {
            Self::FirstNozzle => field("Initial nozzle", "°C", 5.0, 1.0, 600.0, 0),
            Self::Nozzle => field("Nozzle", "°C", 5.0, 1.0, 600.0, 0),
            Self::FirstBed => field("Initial bed", "°C", 5.0, 0.0, 250.0, 0),
            Self::Bed => field("Bed", "°C", 5.0, 0.0, 250.0, 0),
            Self::FirstFanLayers => field("Initial layers", "", 1.0, 0.0, 100.0, 0),
            Self::FirstFan => field("Initial fan", "%", 5.0, 0.0, 100.0, 0),
            Self::FanMin => field("Minimum fan", "%", 5.0, 0.0, 100.0, 0),
            Self::FanMax => field("Maximum fan", "%", 5.0, 0.0, 100.0, 0),
            Self::AuxiliaryFan => field("Auxiliary fan", "%", 5.0, 0.0, 100.0, 0),
            Self::AuxiliaryOffLayers => field("Aux off for layers", "", 1.0, 0.0, 100.0, 0),
            Self::FanThreshold => field("Fan threshold", "s", 1.0, 0.0, 600.0, 2),
            Self::SlowShortLayers => field("Slow short layers", "", 1.0, 0.0, 1.0, 0),
            Self::MinLayerTime => field("Minimum layer time", "s", 0.5, 0.0, 600.0, 2),
            Self::MinPrintSpeed => field("Minimum print speed (0 = none)", "mm/s", 1.0, 0.0, 500.0, 0),
            Self::StartupPrime => field("Startup prime", "mm³", 0.1, 0.0, 100.0, 2),
            Self::ParkLift => field("Park lift", "mm", 0.5, 0.0, 100.0, 2),
            Self::FirstWidth => field("First width (0 = auto)", "mm", 0.01, 0., 3., 3),
            Self::FirstFillWidth => field("First fill width (0 = as walls)", "mm", 0.01, 0., 3., 3),
            Self::ElephantFoot => field("Elephant foot (0 = off)", "mm", 0.005, 0., 0.5, 3),
            Self::AutoBrim => field("Automatic brim", "", 1., 0., 1., 0),
            Self::BrimGap => field("Brim gap", "mm", 0.05, 0., 2., 2),
            Self::InfillOverlap => field("Infill/wall overlap", "%", 1., 0., 50., 0),
            Self::WallResolution => field("Wall resolution", "mm", 0.001, 0., 0.1, 3),
            Self::RaftGap => field("Gap to a raft (below 0 = whole layers)", "mm", 0.05, -10., 10., 4),
            Self::SeamGap => field("Wall seam gap (0 = closed)", "mm", 0.005, 0., 1., 3),
            Self::WallSeam => field("Wall seam", "", 1., 0., 3., 0),
            Self::SeamsAvoidOverhangs => field("Avoid seams near overhangs", "", 1., 0., 1., 0),
            Self::LineWidth => field("Base line width (Auto lift)", "mm", 0.01, 0., 3., 3),
            Self::OuterWidth => field("Outer wall width", "mm", 0.01, 0.05, 3., 3),
            Self::InnerWidth => field("Inner wall width", "mm", 0.01, 0.05, 3., 3),
            Self::SolidWidth => field("Solid width", "mm", 0.01, 0.05, 3., 3),
            Self::TopWidth => field("Top width", "mm", 0.01, 0.05, 3., 3),
            Self::SparseWidth => field("Sparse width", "mm", 0.01, 0.05, 3., 3),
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
            Self::Multiplier => field("Extrusion multiplier", "×", 0.01, 0.01, 3.0, 4),
            Self::MaxFlow => field("Max volumetric flow", "mm³/s", 0.5, 0.01, 500.0, 2),
            Self::RetractDistance => field("Distance", "mm", 0.1, 0.0, 20.0, 2),
            Self::HopHeight => field("Z-hop height", "mm", 0.1, 0., 10.0, 3),
            Self::HopAbove => field("Lift above Z", "mm", 1.0, 0., 2000.0, 3),
            Self::HopBelow => field("Lift below Z (0 = no limit)", "mm", 1.0, -1., 2000.0, 3),
            Self::WipeDistance => field("Wipe distance", "mm", 0.5, 0., 50.0, 3),
            Self::BeforeWipe => field("Retract before wipe", "%", 5.0, 0., 100.0, 0),
            Self::MinTravel => field("Minimum XY travel", "mm", 0.5, 0.0, 500.0, 2),
            Self::InnerWallSpeed => field("Inner walls (0 = outer)", "mm/s", 5.0, -1.0, 1000.0, 0),
            Self::SmallLoopSpeed => field("Small wall loops (0 = normal)", "mm/s", 5.0, 0.0, 1000.0, 0),
            Self::SmallLoopRadius => field("Small loops up to radius", "mm", 0.5, 0.0, 1000.0, 2),
            Self::FirstLayerSpeed => field("First layer (0 = auto)", "mm/s", 5.0, 0.0, 1000.0, 0),
            Self::FirstFillSpeed => field("First bottom fill (0 = auto)", "mm/s", 5.0, 0.0, 1000.0, 0),
            Self::WallSpeed => field("Outer walls", "mm/s", 5.0, 1.0, 1000.0, 0),
            Self::GapSpeed => field("Gap infill (0 = off)", "mm/s", 5., 0., 1000., 0),
            Self::SliceClosingRadius => field("Slice gap closing radius", "mm", 0.001, 0., 1., 3),
            Self::GapFilter => field("Minimum gap path", "mm", 0.1, 0., 100., 2),
            Self::SingleTopWall => field("One wall on top", "", 1., 0., 2., 0),
            Self::SingleFirstWall => field("One wall on layer one", "", 1., 0., 1., 0),
            Self::MonotonicSubTop => field("Monotonic sub-top", "", 1., 0., 1., 0),
            Self::MonotonicBottom => field("Monotonic bottom", "", 1., 0., 1., 0),
            Self::SparsePattern => field("Infill pattern", "", 1., 0., 2., 0),
            Self::InfillDirection => field("Infill direction", "°", 5., 0., 360., 0),
            Self::MonotonicTop => field("Top pattern", "", 1., 0., 2., 0),
            Self::MinimumSparseArea => field("Minimum sparse area", "mm²", 1., 0., 1000., 3),
            Self::TopAreaThreshold => field("Top area threshold", "%", 10., 0., 500., 0),
            Self::ThinWalls => field("Detect thin walls", "", 1., 0., 1., 0),
            Self::OverhangWalls => field("Detect overhang walls", "", 1., 0., 1., 0),
            Self::InfillSpeed => field("Sparse infill", "mm/s", 5.0, 1.0, 1000.0, 0),
            Self::BridgeAngle => field("Bridge angle (0 = auto)", "°", 1., 0., 360., 0),
            Self::BridgeFlow => field("Bridge flow", "×", 0.01, 0.1, 2., 3),
            Self::ThickBridges => field("Thick bridges", "", 1., 0., 1., 0),
            Self::BridgeSpeed => field("Bridges", "mm/s", 5., 1., 500., 0),
            Self::OverhangWallSpeed => field("Unsupported walls (0 = off)", "mm/s", 1., 0., 500., 0),
            Self::OverhangQuarter => field("Overhang 25% (0 = normal)", "mm/s", 1., 0., 500., 0),
            Self::OverhangHalf => field("Overhang 50% (0 = normal)", "mm/s", 1., 0., 500., 0),
            Self::OverhangThreeQuarters => field("Overhang 75% (0 = normal)", "mm/s", 1., 0., 500., 0),
            Self::OverhangFull => field("Overhang 100% (0 = normal)", "mm/s", 1., 0., 500., 0),
            Self::VerticalShellSpeed => field("Vertical shell speed", "mm/s", 5., 1., 1000., 0),
            Self::SkinSpeed => field("Solid infill and bottoms", "mm/s", 5.0, 1.0, 1000.0, 0),
            Self::TopSpeed => field("Top surfaces (0 = solid infill)", "mm/s", 5.0, -1.0, 1000.0, 0),
            Self::TravelSpeed => field("Travel", "mm/s", 5.0, 1.0, 2000.0, 0),
            Self::SupportSpeed => field("Supports (width of brims)", "mm/s", 5., 0., 1000., 0),
            Self::DefaultAccel => field("Default (0 = off)", "mm/s²", 50., 0., 100000., 0),
            Self::FirstAccel => field("First layer", "mm/s²", 50., 0., 100000., 0),
            Self::OuterAccel => field("Outer walls", "mm/s²", 50., 0., 100000., 0),
            Self::InnerAccel => field("Inner walls", "mm/s²", 50., 0., 100000., 0),
            Self::TopAccel => field("Top surfaces", "mm/s²", 50., 0., 100000., 0),
            Self::SparseAccel => field("Sparse infill", "mm/s²", 50., 0., 100000., 0),
            Self::TravelAccel => field("Travel", "mm/s²", 50., 0., 100000., 0),
            Self::FirstTravelAccel => field("First layer travel", "mm/s²", 50., 0., 100000., 0),
            Self::ShortTravelAccel => field("Short trips to outer walls", "mm/s²", 50., 0., 100000., 0),
            Self::RetractSpeed => field("Retract", "mm/s", 1.0, 1.0, 200.0, 0),
            Self::DeretractSpeed => field("Prime (0 = as retract)", "mm/s", 1.0, 0.0, 200.0, 0),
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

    fn group(self) -> OptionGroup {
        match self {
            Self::FirstNozzle | Self::Nozzle | Self::FirstBed | Self::Bed => OptionGroup::Thermal,
            Self::FirstFanLayers
            | Self::FirstFan
            | Self::FanMin
            | Self::FanMax
            | Self::AuxiliaryFan
            | Self::AuxiliaryOffLayers
            | Self::FanThreshold
            | Self::SlowShortLayers
            | Self::MinLayerTime
            | Self::MinPrintSpeed => OptionGroup::Cooling,
            Self::StartupPrime | Self::ParkLift => OptionGroup::Lifecycle,
            Self::ThinWalls
            | Self::OverhangWalls
            | Self::SingleTopWall
            | Self::SingleFirstWall
            | Self::TopAreaThreshold
            | Self::SliceClosingRadius
            | Self::MinimumSparseArea
            | Self::MonotonicBottom
            | Self::MonotonicSubTop
            | Self::MonotonicTop
            | Self::SparsePattern
            | Self::InfillDirection
            | Self::GapFilter
            | Self::WallSeam
            | Self::SeamsAvoidOverhangs
            | OptionKey::Walls
            | OptionKey::Infill
            | OptionKey::TopLayers
            | OptionKey::BottomLayers => OptionGroup::Strength,
            Self::InfillOverlap
            | Self::ElephantFoot
            | Self::AutoBrim
            | Self::BrimGap
            | Self::RaftGap
            | Self::WallResolution
            | Self::SeamGap => OptionGroup::Outlines,
            Self::LineWidth
            | Self::OuterWidth
            | Self::InnerWidth
            | Self::SolidWidth
            | Self::TopWidth
            | Self::FirstFillWidth
            | Self::SparseWidth
            | Self::FirstWidth
            | OptionKey::LayerHeight
            | OptionKey::FirstLayerHeight => OptionGroup::Quality,
            Self::BridgeAngle | Self::BridgeFlow | Self::ThickBridges => OptionGroup::Bridges,
            OptionKey::BedWidth | OptionKey::BedDepth | Self::BuildHeight => OptionGroup::Bed,
            Self::MaxX | Self::MaxY | Self::MaxZ => OptionGroup::Velocity,
            Self::DefaultAccel
            | Self::FirstAccel
            | Self::OuterAccel
            | Self::InnerAccel
            | Self::TopAccel
            | Self::SparseAccel
            | Self::TravelAccel
            | Self::FirstTravelAccel
            | Self::ShortTravelAccel => OptionGroup::FeatureAcceleration,
            Self::AccelX | Self::AccelY | Self::AccelZ | Self::Junction => OptionGroup::Acceleration,
            Self::HeadRadius | Self::GantryHeight => OptionGroup::Clearance,

            Self::Diameter | Self::Multiplier | Self::MaxFlow => OptionGroup::Filament,
            Self::WallSpeed
            | Self::InnerWallSpeed
            | Self::SmallLoopSpeed
            | Self::SmallLoopRadius
            | Self::FirstLayerSpeed
            | Self::FirstFillSpeed
            | Self::InfillSpeed
            | Self::GapSpeed
            | Self::BridgeSpeed
            | Self::OverhangWallSpeed
            | Self::OverhangQuarter
            | Self::OverhangHalf
            | Self::OverhangThreeQuarters
            | Self::OverhangFull
            | Self::VerticalShellSpeed
            | Self::SkinSpeed
            | Self::TopSpeed
            | Self::TravelSpeed
            | Self::SupportSpeed => OptionGroup::Speed,
            Self::RetractDistance
            | Self::RetractSpeed
            | Self::DeretractSpeed
            | Self::HopHeight
            | Self::HopAbove
            | Self::HopBelow
            | Self::WipeDistance
            | Self::BeforeWipe
            | Self::MinTravel => OptionGroup::Retraction,
        }
    }

    /// Whether the displayed bed dimensions changed.
    #[cfg(test)]
    fn changes_bed(self) -> bool {
        matches!(self, OptionKey::BedWidth | OptionKey::BedDepth)
    }

    fn unit(self, o: &PrintOptions) -> &'static str {
        if self.below_zero(o).is_some() { "" } else { self.spec().unit }
    }

    fn below_zero(self, o: &PrintOptions) -> Option<&'static str> {
        let name = match self {
            Self::HopBelow => "Never",
            Self::InnerWallSpeed | Self::TopSpeed => "Flow limit",
            _ => return None,
        };
        (self.get(o) < 0.).then_some(name)
    }

    fn accepts(self, text: &str, typed: &str) -> bool {
        match typed.as_bytes() {
            [b'0'..=b'9' | b'.' | b','] => text.len() < 8,
            [b'-'] => text.is_empty() && self.spec().min < 0.,
            _ => false,
        }
    }

    fn names(self) -> &'static [&'static str] {
        match self {
            Self::WallSeam => &["Aligned", "Nearest", "Rear", "Random"],
            Self::SingleTopWall => &["Off", "All tops", "Topmost"],
            Self::SparsePattern => &["Rectilinear", "Grid", "Gyroid"],
            Self::MonotonicTop => &["Rectilinear", "Monotonic lines", "Monotonic"],
            Self::AutoBrim
            | Self::OverhangWalls
            | Self::MonotonicBottom
            | Self::MonotonicSubTop
            | Self::SeamsAvoidOverhangs
            | Self::SingleFirstWall
            | Self::SlowShortLayers
            | Self::ThickBridges
            | Self::ThinWalls => &["Off", "On"],
            _ => &[],
        }
    }

    fn format(self, o: &PrintOptions) -> String {
        if let Some(name) = self.names().get(self.get(o) as usize) {
            return (*name).to_owned();
        }
        format!("{} {}", self.value_text(o), self.unit(o)).trim_end().to_owned()
    }

    /// The value as typed into its field, without the unit.
    fn value_text(self, o: &PrintOptions) -> String {
        if let Some(name) = self.below_zero(o) {
            return name.into();
        }
        let value = self.get(o);
        let text = format!("{:.*}", self.spec().decimals, value);
        // Presets may have finer values.
        if text.parse() == Ok(value) { text } else { value.to_string() }
    }

    /// Sets a typed value, rounded to the option's decimals and kept in its
    /// range. Returns whether it changed.
    fn set_value(self, o: &mut PrintOptions, v: f32) -> bool {
        let spec = self.spec();
        let old = self.get(o);
        if !v.is_finite() || v == old {
            return false;
        }
        let scale = 10f32.powi(spec.decimals as i32);
        let v = ((v * scale).round() / scale).clamp(spec.min, spec.max);
        self.set(o, v);
        v != old
    }

    /// Whether a step in `dir` (+1 or -1) would change the value.
    #[cfg(test)]
    fn can_step(self, o: &PrintOptions, dir: i32) -> bool {
        stepped(self.get(o), &self.spec(), dir) != self.get(o)
    }

    /// Moves the option one step up (`dir > 0`) or down. Returns whether it changed.
    fn step(self, o: &mut PrintOptions, dir: i32) -> bool {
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
    fn values_with_names_are_all_named() {
        let mut o = PrintOptions::default();
        for key in OptionKey::ALL {
            let (spec, names) = (key.spec(), key.names());
            if names.is_empty() {
                // One that is on or off needs no number.
                assert!((spec.min, spec.max, spec.decimals) != (0., 1., 0), "{key:?}");
                continue;
            }
            assert_eq!((spec.min, spec.max), (0., (names.len() - 1) as f32), "{key:?}");
            for (i, name) in names.iter().enumerate() {
                key.set_value(&mut o, i as f32);
                assert_eq!((key.get(&o), key.format(&o).as_str()), (i as f32, *name), "{key:?}");
            }
        }
        // The names belong to the values that they set.
        type Value = fn(&PrintOptions) -> String;
        let values: [(OptionKey, Value); 4] = [
            (OptionKey::WallSeam, |o| format!("{:?}", o.planning.seam)),
            (OptionKey::SingleTopWall, |o| format!("{:?}", o.planning.classic.top_one_wall)),
            (OptionKey::SparsePattern, |o| format!("{:?}", o.strength.sparse_pattern)),
            (OptionKey::MonotonicTop, |o| format!("{:?}", o.planning.surfaces.top_pattern)),
        ];
        for (key, value) in values {
            for (i, name) in key.names().iter().enumerate() {
                key.set_value(&mut o, i as f32);
                let plain = |text: &str| text.replace(' ', "").to_lowercase();
                let same = plain(name) == plain(&value(&o)) || (*name, value(&o).as_str()) == ("All tops", "All");
                assert!(same, "{name} sets {}", value(&o));
            }
        }
    }

    #[test]
    fn objects_can_take_every_value_of_their_own_back() {
        let o = PrintOptions::default();
        let mut own = 0;
        for key in OptionKey::ALL {
            let mut local = Overrides::default();
            assert!(!has_own(&local, key), "{key:?}");
            let captured = local.capture(key, &o);
            assert_eq!(has_own(&local, key), captured, "{key:?}");
            // The panel offers these for an object.
            let offered = matches!(key.group(), OptionGroup::Strength | OptionGroup::Bridges);
            assert_eq!(captured, offered, "{key:?}");
            let others = OptionKey::ALL.into_iter().filter(|&other| has_own(&local, other)).count();
            assert_eq!(others, usize::from(captured), "{key:?}");
            clear_own(&mut local, key);
            assert_eq!(local, Overrides::default(), "{key:?}");
            own += usize::from(captured);
        }
        assert!(own > 20);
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
        assert_eq!(o.strength.density.percent(), 100.);
        assert!(!OptionKey::Infill.step(&mut o, 1));
        assert!(OptionKey::Walls.set_value(&mut o, 0.));
        assert!(!OptionKey::Walls.step(&mut o, -1));
    }

    #[test]
    fn machine_controls_round_trip_and_keep_geometry_settings() {
        let mut default = PrintOptions::default();
        // The editor writes a speed where the default is a share of that of the walls.
        let speed = |mm_s| slicer::SpeedOrPercent::Absolute(slicer::Speed::new(mm_s));
        default.planning.machine.speed.small_loop = speed(23);
        default.planning.machine.speed.vertical_shell = speed(36);
        let mut o = default;
        for key in OptionKey::ALL {
            if matches!(
                key.group(),
                OptionGroup::Filament
                    | OptionGroup::Speed
                    | OptionGroup::FeatureAcceleration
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
                assert_eq!(o, default, "{key:?}");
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
        assert_eq!(m.extrusion.filament_diameter_nm, 2_850_000);
        assert_eq!(m.extrusion.multiplier_bp, 10_150);
        assert_eq!(m.speed.max_flow_milli, 8730);
        assert_eq!(m.retraction.distance_um, 0);
        assert_eq!(m.speed.travel_mm_s, slicer::Speed::new(1));
    }

    #[test]
    fn seams_step_through_their_names() {
        let mut o = PrintOptions::default();
        o.planning.seam = slicer::Seam::Aligned;
        let key = OptionKey::WallSeam;
        let mut names = vec![key.format(&o)];
        while key.step(&mut o, 1) {
            names.push(key.format(&o));
        }
        assert_eq!(names, ["Aligned", "Nearest", "Rear", "Random"]);
        assert_eq!(OptionKey::SeamsAvoidOverhangs.format(&o), "Off");
        assert!(OptionKey::SeamsAvoidOverhangs.step(&mut o, 1));
        assert!(o.planning.seam_placement_away_from_overhangs);
    }

    /// A number is shown as one, and no name hides what it is.
    #[test]
    fn values_below_zero_can_be_typed_and_are_told() {
        let mut signed = Vec::new();
        for key in OptionKey::ALL {
            let (mut o, spec) = (PrintOptions::default(), key.spec());
            assert!(!key.accepts("1", "-") && !key.accepts("", "a") && key.accepts("-", "1"), "{key:?}");
            assert_eq!(key.accepts("", "-"), spec.min < 0., "{key:?}");
            if spec.min >= 0. {
                continue;
            }
            signed.push(key);
            key.set_value(&mut o, -1.);
            assert_eq!(key.get(&o), -1., "{key:?}");
            let named = spec.min == -1.;
            assert_eq!(key.value_text(&o).parse() == Ok(-1_f32), !named, "{key:?} says {}", key.format(&o));
            assert_eq!(key.unit(&o).is_empty(), named, "{key:?}");
        }
        assert_eq!(signed.len(), 4, "{signed:?}");
        assert!(signed.contains(&OptionKey::RaftGap));
    }

    #[test]
    fn values_below_zero_have_names() {
        let mut o = PrintOptions::default();
        for (key, name) in [
            (OptionKey::InnerWallSpeed, "Flow limit"),
            (OptionKey::TopSpeed, "Flow limit"),
            (OptionKey::HopBelow, "Never"),
        ] {
            assert_eq!(key.get(&o), 0.);
            assert!(key.step(&mut o, -1));
            assert_eq!(key.format(&o), name);
            assert!(!key.step(&mut o, -1));
        }
        let speed = o.planning.machine.speed;
        assert_eq!([speed.inner_wall_mm_s, speed.top_mm_s], [slicer::OwnSpeed::FlowLimit; 2]);
        assert_eq!(o.planning.hop.below_um, Some(0));
        for key in [OptionKey::InnerWallSpeed, OptionKey::TopSpeed, OptionKey::HopBelow] {
            assert!(key.step(&mut o, 1));
        }
        assert_eq!(o, PrintOptions::default());
    }

    #[test]
    fn finer_values_of_presets_are_shown_and_kept() {
        let mut o = PrintOptions::default();
        o.planning.machine.speed.wall_mm_s = slicer::Speed::from_thousandths(62_500);
        o.strength.density = slicer::Density::from_hundredths(1250).unwrap();
        let before = o;
        for (key, text) in [(OptionKey::WallSpeed, "62.5"), (OptionKey::Infill, "12.5")] {
            assert_eq!(key.value_text(&o), text);
            assert!(!key.set_value(&mut o, text.parse().unwrap()));
        }
        assert_eq!(o, before);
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
