// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, RegionExpansion.cpp
//! (Bambu Lab, Prusa Research and contributors). Each contour launches
//! a wave only from the parts of its offset inside the receiving island.
use super::{ClipType, ClipperOffset, EndType, FinePolygons, JoinType, Paths64, SCALE};
use crate::geometry::{Clipper64, FillRule};
use pipeline::Result;

fn paths_open(mut loops: Paths64, bank: &FinePolygons, op: ClipType) -> Result<Paths64> {
    for ring in &mut loops {
        if let Some(&first) = ring.first() {
            ring.push(first);
        }
    }
    let mut clip = Clipper64::new();
    clip.add_clip(&bank.0);
    clip.add_open_subject(&loops);
    let mut result = vec![];
    if !clip.execute(op, FillRule::NonZero, &mut vec![], Some(&mut result)) {
        return Err("Bridge boundary clipping failed".into());
    }
    Ok(result)
}

fn inflate(mut offset: ClipperOffset, um: f64) -> Result<FinePolygons> {
    let mut output = vec![];
    offset.execute(um * SCALE as f64, &mut output);
    if offset.error_code() != 0 {
        return Err("Bridge wave offset failed".into());
    }
    Ok(FinePolygons(output))
}

impl FinePolygons {
    /// Directions of the unsupported boundary segments. The length of
    /// each vector is the weight in the projection cost.
    pub(crate) fn exposed(self, bank: &Self) -> Result<Vec<[f64; 2]>> {
        let edges = paths_open(self.0, &bank.safety()?, ClipType::Difference)?;
        Ok(edges
            .iter()
            .flat_map(|p| {
                p.array_windows()
                    .map(|[a, b]| [(b.x - a.x) as f64, (b.y - a.y) as f64])
            })
            .collect())
    }

    pub(crate) fn round_grow(&self, distance: f64, tolerance: f64) -> Result<Self> {
        let mut offset = ClipperOffset::new(
            2.,
            tolerance.min(distance * 0.25) * SCALE as f64,
            false,
            false,
        );
        offset.add_paths(&self.0, JoinType::Round, EndType::Polygon);
        inflate(offset, distance)
    }

    pub(crate) fn wave(&self, bank: &Self, reach: f64) -> Result<Option<Self>> {
        if reach <= 0. || self.is_empty() || bank.is_empty() {
            return Ok(None);
        }
        // A seed offset can cross a slit before its first clip. Do
        // not launch a wave into a disconnected island across that slit.
        if self.safety()?.intersection(bank)?.is_empty() {
            return Ok(None);
        }
        // RegionExpansionParameters::build. Use at most five steps
        // and keep each at least four times the seed displacement.
        let mut tiny = (reach * 0.25).min(50.);
        let mut steps = ((reach - tiny) / 100.).ceil().clamp(1., 5.);
        if (reach - tiny) / steps < 4. * tiny {
            steps = ((reach - tiny) / (4. * tiny)).floor().max(1.);
        }
        if steps == 1. {
            tiny = reach * 0.2;
        }
        let step = (reach - tiny) / steps;
        let mut offset = ClipperOffset::new(2., 0., false, false);
        offset.add_paths(&self.0, JoinType::Square, EndType::Polygon);
        let seed = inflate(offset, tiny)?;
        let paths = paths_open(seed.0, bank, ClipType::Intersection)?;
        if paths.is_empty() {
            return Ok(None);
        }

        // Grow open pieces with round caps, closed rings on both sides.
        // Clipping after every step keeps the front inside its own bank.
        let mut offset =
            ClipperOffset::new(2., (step * 0.25).min(100.) * SCALE as f64, false, false);
        for path in &paths {
            let end = if path.first() == path.last() {
                EndType::Joined
            } else {
                EndType::Round
            };
            offset.add_path(path, JoinType::Round, end);
        }
        let mut wave = inflate(offset, step)?.intersection(bank)?;
        for _ in 1..steps as usize {
            wave = wave.round_grow(step, 100.)?.intersection(bank)?;
        }
        Ok(Some(wave))
    }
}
