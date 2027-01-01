// SPDX-License-Identifier: AGPL-3.0-only
//! What a process says about contours, walls, surfaces and bridges. The defaults are those of Bambu
//! Studio v02.09.02.62 (PrintConfig.cpp) for settings that a preset leaves open.

/// `resolution`: how far a path may leave its outline, in micrometres.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WallResolution {
    pub max_deviation_um: u32,
}

impl Default for WallResolution {
    fn default() -> Self {
        Self { max_deviation_um: 10 }
    }
}

/// `print_in_clockwise`: the way around of outer contours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LoopDirection {
    #[default]
    CounterClockwise,
    Clockwise,
}

/// `top_one_wall_type`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TopOneWall {
    Off,
    #[default]
    All,
    Topmost,
}

impl TopOneWall {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "not apply",
            Self::All => "all top",
            Self::Topmost => "topmost",
        }
    }
}

/// Classic walls, of one width each, and what fills the gaps between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClassicSettings {
    pub top_one_wall: TopOneWall,
    pub top_area_threshold_percent: u16,
    pub only_one_wall_first_layer: bool,
    /// Optional single tracks where even the outer loop cannot fit.
    pub detect_thin_wall: bool,
    /// Whether walls over air are bridges, whatever their speed is.
    pub detect_overhang_wall: bool,
    /// Shorter gaps stay empty.
    pub filter_out_gap_fill_um: u32,
}

impl Default for ClassicSettings {
    fn default() -> Self {
        Self {
            top_one_wall: TopOneWall::default(),
            top_area_threshold_percent: 200,
            only_one_wall_first_layer: false,
            detect_thin_wall: false,
            detect_overhang_wall: true,
            filter_out_gap_fill_um: 0,
        }
    }
}

/// `top_surface_pattern`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TopPattern {
    #[default]
    Rectilinear,
    Monotonic,
    MonotonicLines,
}

/// How solid areas are filled, and which sparse areas are too small to be one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceSettings {
    /// Minimum net area of a sparse island, in thousandths of a square millimetre.
    pub minimum_sparse_area_milli_mm2: u32,
    pub top_pattern: TopPattern,
    pub monotonic_bottom: bool,
    /// The solid areas right below a top surface.
    pub monotonic_sub_top: bool,
}

impl Default for SurfaceSettings {
    fn default() -> Self {
        Self {
            minimum_sparse_area_milli_mm2: 15_000,
            top_pattern: TopPattern::default(),
            monotonic_bottom: false,
            monotonic_sub_top: true,
        }
    }
}

/// `ensure_vertical_shell_thickness`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VerticalShell {
    Disabled,
    Partial,
    #[default]
    Enabled,
}

impl VerticalShell {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Partial => "partial",
            Self::Enabled => "enabled",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BridgeSettings {
    /// Diameter of the selected tool, independent of solid line width.
    pub nozzle_um: u32,
    pub flow_permille: u32,
    /// Zero selects automatic direction, 180 selects the X axis.
    pub angle_degrees: u16,
    /// Bridges over infill are always round. Those over air can be as thin as a layer.
    pub thick_external: bool,
}

impl Default for BridgeSettings {
    fn default() -> Self {
        Self { nozzle_um: 400, flow_permille: 1000, angle_degrees: 0, thick_external: false }
    }
}
