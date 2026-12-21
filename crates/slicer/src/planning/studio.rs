// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, Layer::make_slices,
//! PerimeterGenerator::traverse_loops, GCode::process_layer and
//! GCode::extrude_infill (Bambu Lab, Prusa Research and contributors).
//! Resolve slice order before looking at seams or deposited geometry.
mod chain;
mod index;
