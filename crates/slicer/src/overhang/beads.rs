// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, LayerRegion::bridging_flow(frPerimeter)
//! and Flow::with_cross_section. Select the bead after clipping the seam.
//! Neither changing a feed nor changing the order changes this projection.
use crate::{MoveKind, Segment, Wall};

/// Sorted, directed pieces of the deposited wall with bridge cross sections.
/// Empty layers have the same identity for every choice of bridge flow.
#[derive(Default, Hash)]
pub struct WallBeads {
    pub segments: Vec<Segment>,
    pub width_um: i64,
    nominal_um: u32,
}

impl WallBeads {
    /// `segments` are sorted.
    pub(crate) fn new(segments: Vec<Segment>, width_um: i64) -> Self {
        Self { segments, width_um, nominal_um: width_um.try_into().unwrap_or_default() }
    }

    pub(crate) fn strand(&self, wall: &Wall, segment: Segment) -> (MoveKind, i64) {
        let depth = wall.depth;
        if self.segments.binary_search(&segment).is_ok() {
            (
                MoveKind::OverhangWall {
                    depth,
                    nominal_um: self.nominal_um,
                },
                self.width_um,
            )
        } else {
            (MoveKind::Wall { depth }, wall.width_um)
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<WallBeads>() + self.segments.capacity() * size_of::<Segment>()
    }
}

