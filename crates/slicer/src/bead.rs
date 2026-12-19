//! Nominal geometry of supported, non-bridging FDM lines. Coordinates and
//! offsets snap to micrometres, volume keeps the unrounded cross section.
use crate::{Regions, geometry, stages::Normalize};
use pipeline::{Result, Stage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BeadShape {
    #[default]
    Rectangular,
    /// Straight sides between two semicircular ends of diameter layer height.
    Rounded,
}

impl BeadShape {
    pub(crate) fn spacing_um(self, width_um: i64, height_um: u32) -> f64 {
        match self {
            Self::Rectangular => width_um as f64,
            Self::Rounded => width_um as f64 - f64::from(height_um) * (1. - std::f64::consts::FRAC_PI_4),
        }
    }

    /// The extrusion multiplier is a material property, outside this calculation.
    pub fn area_mm2(self, width_um: i64, height_um: u32) -> Result<f64> {
        if width_um <= 0 || height_um == 0 {
            return Err("Extruding moves require positive width and height".into());
        }
        if self == Self::Rounded && width_um < i64::from(height_um) {
            return Err("Rounded line width must be at least the layer height".into());
        }
        Ok(self.spacing_um(width_um, height_um) * f64::from(height_um) / 1e6)
    }

    pub(crate) fn line(self, width_um: u32, height_um: u32) -> Line {
        let width_um = i64::from(width_um);
        let pitch_um = if self == Self::Rounded && width_um < i64::from(height_um) {
            0
        } else {
            self.spacing_um(width_um, height_um).round() as i64
        };
        Line { width_um, pitch_um }
    }
}

/// Projection for integer geometry. Different heights that round to the same
/// spacing can reuse paths while their actual extrusion still changes.
#[derive(Clone, Copy, Default, Hash)]
pub(crate) struct Line {
    pub width_um: i64,
    pub pitch_um: i64,
}

impl Line {
    pub fn validate(self) -> Result<()> {
        if self.width_um <= 0 {
            return Err("Line width must be positive".into());
        }
        if self.pitch_um <= 0 {
            return Err("Rounded line width must be at least the layer height".into());
        }
        Ok(())
    }
}

impl std::fmt::Display for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:.3} mm wide · {:.3} mm spacing",
            self.width_um as f64 / 1000.,
            self.pitch_um as f64 / 1000.
        )
    }
}

/// Expand the post-wall interior before partitioning it into fill roles.
/// Percentage refers to the mean of the last wall and solid line spacings.
#[derive(Hash)]
pub(crate) struct Overlap {
    pub percent: u8,
    pub wall_pitch_um: i64,
    pub solid_pitch_um: i64,
}
impl Overlap {
    pub(crate) fn extension(&self) -> i64 {
        ((self.wall_pitch_um + self.solid_pitch_um) * i64::from(self.percent) + 100) / 200
    }
}
impl Stage for Overlap {
    type Input = Regions;
    type Output = Regions;
    const NAME: &'static str = "Infill overlap";
    fn settings(&self) -> String {
        format!(
            "{}% · extend fill by {:.3} mm",
            self.percent,
            self.extension() as f64 / 1000.
        )
    }
    fn run(&self, interior: &Regions) -> Result<Regions> {
        let distance = self.extension();
        if distance == 0 || interior.is_empty() {
            return Ok(interior.clone());
        }
        if distance > (self.wall_pitch_um + 1) / 2 {
            return Err("Infill overlap exceeds the innermost wall centre".into());
        }
        geometry::expand(interior, distance)
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}
