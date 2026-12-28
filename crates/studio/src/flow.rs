// SPDX-License-Identifier: AGPL-3.0-only
//! Cross-section of an extrusion: Bambu Studio v02.09.02.62, src/libslic3r/Flow.{hpp,cpp}
//! (Prusa Research, Bambu Lab and contributors).
use crate::scale;
use clipper6::EPSILON;
use std::f64::consts::PI;
use std::fmt;
use std::hash::{Hash, Hasher};

/// `BRIDGE_EXTRA_SPACING`.
const BRIDGE_EXTRA_SPACING: f64 = 0.05;

/// Millimetres, in the single precision that Studio keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flow {
    pub width: f32,
    pub height: f32,
    pub spacing: f32,
    pub nozzle: f32,
    pub bridge: bool,
}

impl Hash for Flow {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { width, height, spacing, nozzle, bridge } = *self;
        [width, height, spacing, nozzle].map(f32::to_bits).hash(h);
        bridge.hash(h);
    }
}

/// Studio does not print lines that are narrower than their layer is high.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TooNarrow {
    pub width: f32,
    pub height: f32,
}

impl fmt::Display for TooNarrow {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self { width, height } = self;
        write!(f, "Lines of {width:.3} mm are too narrow for a height of {height:.3} mm")
    }
}

/// `Flow::rounded_rectangle_extrusion_spacing()`. Negative spacing is Studio's error.
pub fn rounded_spacing(width: f32, height: f32) -> f32 {
    height.mul_add(-((1. - 0.25 * PI) as f32), width)
}

/// `Flow::rounded_rectangle_extrusion_width_from_spacing()`.
pub fn rounded_width(spacing: f32, height: f32) -> f32 {
    f64::from(height).mul_add(1. - 0.25 * PI, f64::from(spacing)) as f32
}

impl Flow {
    /// `Flow::new_from_config_width()` for a width that is set.
    pub fn new(width: f32, height: f32, nozzle: f32) -> Self {
        let spacing = rounded_spacing(width, height);
        Self { width, height, spacing, nozzle, bridge: false }
    }

    /// `Flow::bridging_flow()`.
    pub fn bridging(diameter: f32, nozzle: f32) -> Self {
        let spacing = (f64::from(diameter) + BRIDGE_EXTRA_SPACING) as f32;
        Self { width: diameter, height: diameter, spacing, nozzle, bridge: true }
    }

    /// `Flow::with_spacing()`: wider or narrower by the difference.
    pub fn with_spacing(self, spacing: f32) -> Result<Self, TooNarrow> {
        if self.bridge {
            let diameter = spacing - (self.spacing - self.width);
            return Ok(Self { width: diameter, height: diameter, spacing, ..self });
        }
        let width = self.width + (spacing - self.spacing);
        if width < self.height {
            return Err(TooNarrow { width, height: self.height });
        }
        Ok(Self { width, spacing, ..self })
    }

    /// `Flow::with_width()`
    fn with_width(self, width: f32) -> Self {
        Self { width, spacing: rounded_spacing(width, self.height), ..self }
    }

    /// `Flow::with_flow_ratio()`: another amount of material for a line that is not round. More
    /// makes it higher at the same distance, less makes it narrower.
    pub fn with_ratio(self, ratio: f64) -> Self {
        // `Flow::with_cross_section()`
        let area = self.mm3_per_mm() as f32;
        let wanted = (self.mm3_per_mm() * ratio) as f32;
        if f64::from(wanted) > f64::from(area) + EPSILON {
            if wanted / self.height > self.spacing {
                let height = wanted / self.spacing;
                Self { width: rounded_width(self.spacing, height), height, ..self }
            } else {
                self.with_width(rounded_width(area / self.height, self.height))
            }
        } else if f64::from(wanted) < f64::from(area) - EPSILON {
            let width = self.width - (area - wanted) / self.height;
            if width > self.height {
                self.with_width(width)
            } else {
                // Studio takes the radius of a round line for its diameter.
                let size = (f64::from(wanted) / PI).sqrt() as f32;
                Self { width: size, height: size, ..self }
            }
        } else {
            self
        }
    }

    pub fn scaled_width(&self) -> i32 {
        scale(f64::from(self.width)) as i32
    }

    pub fn scaled_spacing(&self) -> i32 {
        scale(f64::from(self.spacing)) as i32
    }

    /// Extruded volume per length of the path.
    pub fn mm3_per_mm(&self) -> f64 {
        let area = if self.bridge {
            f64::from(self.width * self.width) * 0.25 * PI
        } else {
            let height = f64::from(self.height);
            height * height.mul_add(-(1. - 0.25 * PI), f64::from(self.width))
        };
        f64::from(area as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_layer_line_is_that_of_the_listing() {
        let flow = Flow::new(0.5, 0.2, 0.4);
        assert_eq!((flow.scaled_width(), flow.scaled_spacing()), (49999, 45707));
        assert_eq!(flow.mm3_per_mm(), 0.09141592681407928);
    }

    #[test]
    fn a_ratio_changes_the_height_or_the_width() {
        let line = Flow::new(0.42, 0.2, 0.4);
        let area = |flow: Flow| flow.mm3_per_mm() / line.mm3_per_mm();
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-5, "{a} is not {b}");
        assert_eq!(line.with_ratio(1.), line);
        // Too little to matter to Studio.
        assert_eq!(line.with_ratio(1.001), line);

        let more = line.with_ratio(1.5);
        assert_eq!(more.spacing, line.spacing);
        near(more.height.into(), 0.3);
        near(area(more), 1.5);

        let less = line.with_ratio(0.8);
        assert_eq!(less.height, line.height);
        near((line.width - less.width).into(), 0.2 * f64::from(line.spacing));
        near((line.spacing - less.spacing).into(), 0.2 * f64::from(line.spacing));
        near(area(less), 0.8);

        // Studio extrudes a quarter of what a line gets that would be narrower than high.
        let least = line.with_ratio(0.4);
        assert_eq!((least.width, least.spacing), (least.height, line.spacing));
        near(area(least), 0.1);
    }

    #[test]
    fn lines_that_are_not_round_are_at_least_as_wide_as_high() {
        let line = Flow::new(0.42, 0.2, 0.4).with_ratio(0.4);
        assert_eq!(line.with_spacing(line.spacing), Ok(line));
        assert!(line.with_spacing(line.spacing + 0.01).is_ok());
        let refused = line.with_spacing(line.spacing - 0.00001).unwrap_err();
        assert!(refused.width < refused.height);
        let thread = Flow::bridging(0.4, 0.4);
        let thinner = thread.with_spacing(0.4).unwrap();
        assert_eq!(thinner.width, thinner.height);
    }

    /// Studio adds the gap in double precision. A sum in single precision is one step higher here,
    /// which changes the last digit of some extrusions.
    #[test]
    fn the_distance_of_threads_is_rounded_once() {
        let of_flow = |ratio: f64| Flow::bridging(ratio.sqrt() as f32 * 0.2, 0.2).spacing;
        assert_eq!([0.12, 0.13, 0.137].map(of_flow), [0.11928203, 0.12211103, 0.12402702]);
    }
}
