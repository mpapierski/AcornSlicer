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
}

/// Printer settings and the Quality and Strength sections under Process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionGroup {
    Bed,
    Quality,
    Strength,
}

impl OptionGroup {
    pub fn title(self) -> &'static str {
        match self {
            OptionGroup::Bed => "Bed size",
            OptionGroup::Quality => "Layer height",
            OptionGroup::Strength => "Walls, skins and infill",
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
    pub const ALL: [OptionKey; 8] = [
        OptionKey::LayerHeight,
        OptionKey::FirstLayerHeight,
        OptionKey::BedWidth,
        OptionKey::BedDepth,
        OptionKey::Walls,
        OptionKey::TopLayers,
        OptionKey::BottomLayers,
        OptionKey::Infill,
    ];

    pub fn spec(self) -> OptionSpec {
        match self {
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
            OptionKey::BedWidth | OptionKey::BedDepth => OptionGroup::Bed,
        }
    }

    /// Whether changing this option moves objects (bed) or only re-slices.
    pub fn changes_bed(self) -> bool {
        matches!(self, OptionKey::BedWidth | OptionKey::BedDepth)
    }

    pub fn get(self, o: &PrintOptions) -> f32 {
        match self {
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
        match self {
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
    fn bed_steps() {
        let mut o = PrintOptions::default();
        OptionKey::BedWidth.step(&mut o, -1);
        assert_eq!(o.bed_size, [210.0, 220.0]);
        assert!(OptionKey::BedWidth.changes_bed());
        assert!(!OptionKey::LayerHeight.changes_bed());
    }
}
