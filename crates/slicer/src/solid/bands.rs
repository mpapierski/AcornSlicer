// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillConcentricInternal, FillFloatingConcentric
//! and Arachne/WallToolPaths (Bambu Lab, Prusa Research, Ultimaker and
//! contributors). Geometry is object-local. The layer below only affects
//! how we classify, support and open these paths in subsequent stages.
mod junctions;
mod ordering;
mod skeleton;
mod spacing;
