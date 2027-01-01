//! How the nozzle gets from one stroke to the next. What decides on it is in `native::motion`.
use crate::{Planning, RetractionPlan, TransferPlan};
use pipeline::{Artifact, Port};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HopStrategy {
    #[default]
    Normal,
    Slope,
    Spiral,
    Auto,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HopSettings {
    /// Zero disables retraction lifts. Limits refer to the departure plane.
    pub height_um: u32,
    pub strategy: HopStrategy,
    pub above_um: u32,
    /// None has no limit. Zero only lifts from the bed, so never after a path.
    pub below_um: Option<u32>,
}

impl HopSettings {
    /// Whether the nozzle lifts from a height.
    pub(crate) fn lifts_at(self, z_um: i64) -> bool {
        self.height_um > 0
            && z_um >= self.above_um.into()
            && self.below_um.is_none_or(|below| z_um <= below.into())
    }

    /// Omit disabled strategy and bounds from planner and replay cache keys.
    pub(crate) fn effective(self) -> Self {
        if self.height_um == 0 {
            Self::default()
        } else {
            self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WipeSettings {
    pub enabled: bool,
    /// Maximum XY length retraced at the end of one stroke.
    pub distance_um: u32,
    /// Fraction retracted before motion, from 0 to 100. At 100 the wipe is omitted.
    pub before_percent: u32,
}

impl Default for WipeSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            distance_um: 2000,
            before_percent: 0,
        }
    }
}

impl WipeSettings {
    /// Omit the lengths of a disabled wipe from cache keys.
    pub(crate) fn effective(self) -> Self {
        if self.enabled { self } else { Self::default() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LiftKind {
    Direct,
    Normal,
    Slope,
    Spiral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RetractionDecision {
    Direct,
    /// A zero-flow multipath leg beyond the normal retraction threshold.
    TopLink,
    Infill,
    Retract,
}

pub const SPIRAL_LEGS: usize = 32;

/// Linear filament displacement, independent of deposited volume and
/// filament diameter. Distance is a positive magnitude of negative E.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct WipeMove {
    pub index: usize,
    pub distance_nm: u64,
    pub length_nm: u64,
}

/// The travels of a plate, which come all at once.
pub struct TransferBranch {
    pub decisions: Port<Vec<RetractionDecision>>,
    pub routes: Port<TransferPlan>,
    pub retraction: Port<RetractionPlan>,
    /// Where they are.
    pub(crate) grounds: Port<Vec<Artifact<crate::native::Grounds>>>,
}

impl TransferBranch {
    pub(crate) fn new(travels: &crate::native::Travels) -> Self {
        let moves = &travels.moves;
        Self {
            decisions: moves.select("Retract gaps", |m| &m.decisions),
            routes: moves.select("Transfers", |m| &m.routes),
            retraction: moves.select("Retraction", |m| &m.retraction),
            grounds: travels.grounds.clone(),
        }
    }
}

impl Planning {
    /// Whether the nozzle pulls the filament back while it wipes.
    pub(crate) fn coordinated_wipe(&self) -> bool {
        self.machine.retraction.distance_um > 0
            && self.wipe.enabled
            && self.wipe.distance_um > 0
            && self.wipe.before_percent < 100
    }
}
