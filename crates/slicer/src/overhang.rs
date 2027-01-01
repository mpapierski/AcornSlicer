//! Split in object space, then link directed local segments to their
//! execution indices. Numeric speed edits only affect downstream rates.
mod beads;
pub use beads::WallBeads;
pub(crate) use beads::WallStrand;
mod seams;
pub use seams::WallTransitions;
pub(crate) use seams::{SeamContours, Transitions};
mod split;
pub(crate) mod support;
use crate::{Segment, Speed, SpeedSettings};
use pipeline::{Artifact, Result, Stage};
pub use split::WallBands;
pub(crate) use split::build;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub enum WallBand {
    /// Thousandths of the interpolated degree from 1 through 4.
    Partial(u16),
    /// Continuous straight unsupported run with a landing at each end.
    Span,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct WallChange {
    pub index: usize,
    pub band: WallBand,
}

impl SpeedSettings {
    pub fn split_overhangs(&self) -> bool {
        self.overhang_wall_mm_s.is_some() && self.overhang_bands_mm_s != [Speed::ZERO; 4]
    }
}

impl WallBand {
    /// In mm/s. A zero band inherits the ordinary wall rate. None of these
    /// settings can accelerate a wall beyond its ordinary request.
    pub fn request(self, normal: f64, bands: [Speed; 4], unsupported: Speed, bridge: Speed) -> f64 {
        normal.min(match self {
            Self::Unsupported => unsupported.mm_s(),
            Self::Span => bridge.mm_s(),
            Self::Partial(value) => {
                let degree = usize::from(value.clamp(1000, 4000)) - 1000;
                let rate = |i: usize| match bands[i.min(3)] {
                    Speed::ZERO => normal,
                    band => band.mm_s().min(normal),
                };
                let k = degree / 1000;
                let f = (degree % 1000) as f64;
                (rate(k) * (1000. - f) + rate(k + 1) * f) / 1000.
            }
        })
    }
}
