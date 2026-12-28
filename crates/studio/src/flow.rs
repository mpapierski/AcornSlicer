// SPDX-License-Identifier: AGPL-3.0-only
//! Cross-section of an extrusion: Bambu Studio v02.09.02.62, src/libslic3r/Flow.{hpp,cpp}
//! (Prusa Research, Bambu Lab and contributors).
use crate::scale;
use std::f64::consts::PI;
use std::hash::{Hash, Hasher};

/// `BRIDGE_EXTRA_SPACING`.
const BRIDGE_EXTRA_SPACING: f32 = 0.05;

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
        let spacing = diameter + BRIDGE_EXTRA_SPACING;
        Self { width: diameter, height: diameter, spacing, nozzle, bridge: true }
    }

    /// `Flow::with_spacing()`: wider or narrower by the difference.
    pub fn with_spacing(self, spacing: f32) -> Self {
        if self.bridge {
            let diameter = spacing - (self.spacing - self.width);
            Self { width: diameter, height: diameter, spacing, ..self }
        } else {
            Self { width: self.width + (spacing - self.spacing), spacing, ..self }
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
}
