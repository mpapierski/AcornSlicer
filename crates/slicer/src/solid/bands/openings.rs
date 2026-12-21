// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillConcentricInternal.cpp:52–84.
//! Opening candidates come from the original thick polyline. Subdivision
//! for variable widths may add printable vertices but never a new seam.
use super::junctions::Pass;
use crate::{Point, Ring, geometry::FinePolygons};
use pipeline::Artifact;
use std::collections::BTreeMap;

/// (Index after reversing the closed loop, position in working ticks).
pub(in crate::solid) type Candidates = Vec<(usize, Point)>;

/// Component and pass numbers change during solid assembly. Match the
/// complete unmodified loop and reject ambiguous or replaced paths.
#[derive(Default, Hash)]
pub(in crate::solid) struct Openings(BTreeMap<Ring, Option<Artifact<Candidates>>>);

impl Openings {
    pub(super) fn insert(&mut self, printed: &Ring, candidates: Candidates) {
        self.0
            .entry(printed.clone())
            .and_modify(|v| *v = None)
            .or_insert_with(|| Some(Artifact::new(candidates)));
    }

    pub(in crate::solid) fn get(&self, printed: &Ring) -> Option<&Artifact<Candidates>> {
        self.0.get(printed)?.as_ref()
    }

    pub(super) fn len(&self) -> usize {
        self.0.values().filter(|v| v.is_some()).count()
    }

    pub(super) fn bytes(&self) -> usize {
        self.0
            .iter()
            .map(|(ring, starts)| {
                size_of::<Ring>()
                    + ring.capacity() * size_of::<Point>()
                    + size_of_val(starts)
                    + starts
                        .as_ref()
                        .map_or(0, |v| v.capacity() * size_of::<(usize, Point)>())
            })
            .sum()
    }
}

impl Pass {
    pub(super) fn candidates(&self, printed: &[Point]) -> Option<Candidates> {
        let first = *self.native_loop.first()?;
        let width =
            |i: usize| (self.samples[i].spacing * FinePolygons::UNITS_PER_UM as f64).round() as i64;
        let last = self.samples.len() - 1;
        // Studio keeps the seed if the endpoints do not share a width.
        if self.native_loop[last] != first || width(0) != width(last) {
            return Some(vec![(0, first)]);
        }
        let mut points = printed.iter().rev().take(printed.len() - 1).enumerate();
        let mut starts = Vec::with_capacity(last);
        for i in (1..=last).rev() {
            let (index, _) = points.find(|&(_, p)| *p == self.samples[i].p)?;
            starts.push((index, self.native_loop[i]));
        }
        Some(starts)
    }
}
