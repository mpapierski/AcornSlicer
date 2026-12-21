// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, based on PrusaSlicer
//! and Slic3r. See src/libslic3r/GCode/SeamPlacer.cpp and SeamPlacer.hpp.
//! https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/GCode/SeamPlacer.cpp
//!
//! Aligned seams for classic, single-region objects. All walls
//! have neutral paint and no multi-material embedding or adaptive merging.
//! Keep mesh samples in source coordinates, wall XY in object coordinates
//! and seam Z on the physical slice plane. Route after placing the seams.
mod align;
mod candidates;
mod index;
mod place;
mod score;
mod spline;
mod visibility;

use crate::{Point, Regions, WallPaths, stages::Source};
pub use align::{AlignedSeam, Alignment, SeamChain};
pub use candidates::{Candidate, Candidates, Perimeter};
use pipeline::{Boundary, LayerPort, Port};
pub use score::{Score, Scores};
pub use visibility::Visibility;

// Source treats signed zeroes as identical. Preserve that convention
// in downstream fingerprints, including normals and signed distances.
fn bits(value: f32) -> u32 {
    if value == 0. { 0 } else { value.to_bits() }
}

/// Angle arms use the nozzle diameter. Flow widths and heights are resolved per layer.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct AlignedSettings {
    pub nozzle_um: u32,
    pub away_from_overhangs: bool,
}

pub struct SeamStages {
    pub visibility: Port<Visibility>,
    pub candidates: LayerPort<Candidates>,
    pub scores: LayerPort<Scores>,
    pub alignment: Port<Alignment>,
    /// Object-local µm targets for all loops, in WallPaths order. Wall
    /// starts projects them onto the final (possibly subdivided) paths.
    pub targets: LayerPort<Vec<Point>>,
}

pub(crate) fn on_section_grid(
    regions: &LayerPort<Regions>,
) -> LayerPort<crate::geometry::FineRegions> {
    regions.derive("Section grid", |r| {
        crate::geometry::FineRegions::from_regions(r)
    })
}

/// Supply the simplified wall loops before any overhang band splits and
/// the same Z translation as Cut. XY placement never enters this branch.
pub(crate) fn build(
    mesh: &Port<Source>,
    (walls, contours): (
        &LayerPort<WallPaths>,
        Option<&LayerPort<crate::SeamGeometry>>,
    ),
    regions: &LayerPort<crate::geometry::FineRegions>,
    frame: crate::stages::SectionFrame,
    z_offset_mm: f32,
    settings: AlignedSettings,
    widths: crate::LineWidths,
) -> SeamStages {
    let visibility = mesh.then(visibility::SampleMesh);
    // process_perimeter_polygon reads the region's external flow even on
    // loops whose deposited width Classic reduced for a narrow island.
    let generate = |outer_um| candidates::Generate {
        nozzle_um: settings.nozzle_um,
        outer_um,
    };
    let detail = match contours {
        Some(c) => c.select("Opening fractions", |g| &g.detail),
        None => walls.context("Object-grid openings", |_, _| Default::default()),
    };
    let candidates = walls.zip(&detail).map_first(
        generate(widths.first_um.unwrap_or(widths.outer_um)),
        generate(widths.outer_um),
    );
    let outlines = regions
        .window(-1..=0, Boundary::Empty)
        .expect("fixed window");
    let span = walls.context("Seam slice plane", |schedule, id| {
        schedule.span_um(id).unwrap()
    });
    let stage = |away_from_overhangs| score::Evaluate {
        frame,
        z_offset_bits: bits(z_offset_mm),
        away_from_overhangs,
    };
    let scores = candidates
        .zip(&outlines)
        .zip(&span)
        .zip_shared(&visibility)
        .map_first(stage(false), stage(settings.away_from_overhangs));
    let alignment = scores.all().then(align::Align);
    let external = alignment.project_layers(|a| &a.external);
    let targets = walls.zip(&candidates).zip(&external).map(place::Place);
    SeamStages {
        visibility,
        candidates,
        scores,
        alignment,
        targets,
    }
}

#[cfg(test)]
mod tests;
