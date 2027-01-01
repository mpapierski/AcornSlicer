//! Scalar acceleration requests for the firmware and Cartesian planner.
//! An axis may still limit a directed move below its requested acceleration.
use crate::{AxisLimits, MotionLimits, PrintPlan};
use pipeline::{Artifact, Result, Stage};

/// All rates are mm/s². Zero disables the default, inherits it for feature
/// overrides, or disables the short approach rule.
#[derive(Clone, Copy, Default, Debug, Hash, PartialEq, Eq)]
pub struct AccelerationSettings {
    pub default: u32,
    pub first: u32,
    pub outer: u32,
    pub inner: u32,
    pub top: u32,
    pub sparse: u32,
    pub travel: u32,
    pub first_travel: u32,
    pub short_travel: u32,
}

impl AccelerationSettings {
    /// Those that count, for the key of a stage: without a default to go back to, paths do not
    /// have their own.
    pub(crate) fn effective(self) -> Self {
        let Self { travel, first_travel, short_travel, .. } = self;
        match self.default {
            0 => Self { travel, first_travel, short_travel, ..Self::default() },
            _ => self,
        }
    }
}

/// The X1C legacy Marlin profile uses the printing maximum for both P
/// and T. Keep the preset's physical XYZ ceilings separate from overrides.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ControllerLimits {
    pub axes: AxisLimits,
    pub e_velocity_mm_s: u32,
    pub e_acceleration_mm_s2: u32,
    pub print_mm_s2: u32,
    pub retract_mm_s2: u32,
    pub jerk_hundredths: [u32; 4],
}

#[derive(Default, Hash)]
pub struct AccelerationPlan {
    pub approach_mm_s2: u32,
    /// Exactly one entry per XYZ move, including lifts. Retract and
    /// unretract are E-only moves governed by the controller's R limit.
    pub mm_s2: Vec<u32>,
}

#[derive(Hash)]
pub(crate) struct Directed(pub AxisLimits);
impl Stage for Directed {
    type Input = (Artifact<PrintPlan>, Artifact<AccelerationPlan>);
    type Output = MotionLimits;
    const NAME: &'static str = "Motion limits";
    fn settings(&self) -> String {
        format!("{} · per-move acceleration", self.0.settings())
    }
    fn run(&self, (p, rates): &Self::Input) -> Result<MotionLimits> {
        let mut limits = self.0.run(p)?;
        if limits.len() != rates.mm_s2.len() {
            return Err("Missing acceleration requests".into());
        }
        for (l, &rate) in limits.iter_mut().zip(&rates.mm_s2) {
            l.acceleration_mm_s2 = l.acceleration_mm_s2.min(f64::from(rate));
        }
        Ok(limits)
    }
    fn bytes(p: &MotionLimits) -> usize {
        AxisLimits::bytes(p)
    }
}
