// SPDX-License-Identifier: AGPL-3.0-only
//! Runs for one layer that may give the same output again because of a setting, for tests
//! inside and outside of the crate. `docs/studio-parity.md` has the rule and the reasons.
use slicer::OptionKey::{self, *};

/// Stages for one layer that only find out whether a setting matters as they run: cooling adds
/// up the time of a layer to compare it with the shortest, and the part fan can come from the layer
/// before with another speed. The other stages for a layer have a setting in their input only if
/// the layer needs it.
const DECIDE_LATE: [&str; 5] =
    ["Print order", "Travel moves", "Path speeds", "Layer G-code", "Part fan"];

/// Settings that take part in the work of a stage on every layer, or on those that it hands
/// them to. That they made no difference shows in the result, not before.
const PART_OF_THE_WORK: [(&str, &[OptionKey]); 19] = [
    ("Slice closing", &[SliceClosingRadius, WallResolution]),
    ("Footprint", &[FirstLayerHeight, ElephantFoot]),
    ("External walls", &[ThinWalls, WallResolution]),
    (
        "Classic walls",
        &[
            Walls, SingleFirstWall, SingleTopWall, GapSpeed, OverhangWalls, OverhangWallSpeed,
            Infill, WallResolution,
        ],
    ),
    ("Islands without walls", &[WallResolution]),
    ("Open tops", &[TopAreaThreshold]),
    ("Inside walls", &[GapFilter, InfillOverlap, WallResolution]),
    ("Arc fitting", &[WallResolution]),
    ("Surface types", &[TopLayers, BottomLayers]),
    ("Vertical shells", &[TopLayers, BottomLayers, MinimumSparseArea, Infill]),
    ("External surfaces", &[Walls]),
    // How far a surface of another layer reaches does not tell whether it does more than others.
    ("Shells above bottoms", &[BottomLayers, Infill]),
    ("Shells below tops", &[TopLayers, Infill]),
    ("Bridge candidates", &[Infill]),
    (
        "Infill below bridges",
        &[Infill, InfillDirection, MonotonicTop, MonotonicBottom, MonotonicSubTop],
    ),
    ("Bridges over infill", &[BridgeFlow]),
    ("Fill groups", &[MonotonicTop, MonotonicBottom, MonotonicSubTop]),
    ("Fills", &[InfillDirection]),
    ("Seam candidates", &[WallSeam, SeamsAvoidOverhangs]),
];

/// A layer reads its widths before it is known whether they make a difference.
pub const WIDTHS: [OptionKey; 8] = [
    LineWidth, OuterWidth, InnerWidth, SolidWidth, TopWidth, SparseWidth, FirstWidth, FirstFillWidth,
];

pub fn may_repeat(stage: &str, key: OptionKey) -> bool {
    let named = PART_OF_THE_WORK.iter().any(|(name, keys)| *name == stage && keys.contains(&key));
    named || DECIDE_LATE.contains(&stage) || WIDTHS.contains(&key)
}
