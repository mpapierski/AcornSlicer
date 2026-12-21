// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, PrintObject.cpp 3177–3259,
//! Line::orientation and Point.hpp::scaled (Bambu Lab, Prusa Research
//! and contributors). Only the automatic direction search uses these units.
use super::{Sweep, index::Index};
use crate::{Point, Regions, geometry::FinePolygons};
use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

// Point.hpp divides in double, then casts to coord_t. At 10 nm resolution
// scaled(2.0) is 199999. Multiplication by a reciprocal gives a different
// answer on exact 2 mm edges.
const INTERVAL: f64 = (2.0 / (0.001 / FinePolygons::UNITS_PER_UM as f64)) as i64 as f64;

// Studio iterates adjacent vertices, omitting the implicit closing edge.
// Short edges contribute to the threshold but only the crossing edge is
// sampled. Unit-vector division precedes the single-precision advance.
fn sample_ring(ring: &[Point], scale: i64, mut visit: impl FnMut(Point)) {
    let mut carry = 0.;
    for &edge in ring.array_windows::<2>() {
        let [a, b] = edge.map(|p| p.map(|x| x * scale));
        let v = [0, 1].map(|i| (b[i] - a[i]) as f64);
        let d = (v[0] * v[0] + v[1] * v[1]).sqrt();
        carry += d;
        if carry <= INTERVAL {
            continue;
        }
        carry = 0.;
        let unit = v.map(|x| x / d);
        let n = (d / INTERVAL).ceil() as usize;
        let step = (d / n as f64) as f32;
        for i in 0..n {
            let advance = f64::from(i as f32 * step);
            visit([0, 1].map(|j| (a[j] as f64 + unit[j] * advance) as i64));
        }
    }
}

// Sorted by full directed angle in radians, including separate horizontal
// headings at π/2 and 3π/2. Keep the order of std::map for sums and ties.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Votes(Vec<(f64, i64)>);

impl Votes {
    #[cfg(test)]
    pub(super) fn from_headings(counts: &[(i32, i64)]) -> Self {
        let mut votes: Vec<_> = counts
            .iter()
            .map(|&(angle, n)| ((angle as f64 / 1000.).to_radians() + FRAC_PI_2, n))
            .collect();
        votes.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self(votes)
    }

    fn record(&mut self, dx: f64, dy: f64) {
        let mut angle = dy.atan2(dx);
        if angle < 0. {
            angle += TAU;
        }
        if angle > PI {
            angle -= PI;
        }
        angle += FRAC_PI_2;
        match self.0.binary_search_by(|(a, _)| a.total_cmp(&angle)) {
            Ok(i) => self.0[i].1 += 1,
            Err(i) => self.0.insert(i, (angle, 1)),
        }
    }

    pub(super) fn count(&self) -> usize {
        self.0.iter().map(|&(_, n)| n as usize).sum()
    }

    /// The separate axis ranking used for crossing checks and geometric
    /// alternatives stays on the same millidegree grid as BridgeDirection.
    pub(super) fn headings(&self) -> BTreeMap<i32, i64> {
        let mut result = BTreeMap::new();
        for &(angle, n) in &self.0 {
            let heading = ((angle - FRAC_PI_2).to_degrees() * 1000.).round() as i32;
            *result.entry(heading).or_default() += n;
        }
        result
    }

    fn radians(&self) -> f64 {
        // With no samples Studio substitutes 0.001 radians.
        let (mut best, mut winner) = (0, 0.001);
        for &(center, _) in &self.0 {
            let (mut count, mut sum) = (0, 0.);
            let lo = center - PI * 0.1;
            let hi = center + PI * 0.1;
            // Only a window starting below π/2 includes the opposite end.
            // Count those angles at their original values, after the main
            // window. The upper wrap in Studio requires lo > 3π/2, which
            // cannot occur for the directed headings above.
            let wrap = 1.5 * PI - (FRAC_PI_2 - lo);
            for &(angle, n) in &self.0 {
                if (lo..=hi).contains(&angle) || (lo < FRAC_PI_2 && angle >= wrap) {
                    count += n;
                    sum += angle * n as f64;
                }
            }
            if count > best {
                best = count;
                winner = sum / count as f64;
            }
        }
        winner
    }

    pub(super) fn sweep(&self) -> Sweep {
        Sweep::directed((self.radians().to_degrees() * 1000.).round() as u32)
    }
}

pub(super) fn samples(area: &Regions, anchors: &Index) -> Votes {
    let mut votes = Votes::default();
    for ring in area {
        sample_ring(ring, FinePolygons::UNITS_PER_UM, |point| {
            if let Some([a, b]) = anchors.nearest_grid(point) {
                votes.record(b[0] - a[0], b[1] - a[1]);
            }
        });
    }
    votes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_interval_is_strict_and_truncated_before_counting() {
        let points = |ring: &[Point]| {
            let mut out = vec![];
            sample_ring(ring, 1, |p| out.push(p));
            out
        };
        assert!(points(&[[0, 0], [199999, 0]]).is_empty());
        assert_eq!(points(&[[0, 0], [200000, 0]]), [[0, 0], [100000, 0]]);
        assert_eq!(
            points(&[[0, 0], [100000, 0], [100000, 100000]]),
            [[100000, 0]]
        );
    }

    #[test]
    fn normalizing_before_advancing_preserves_a_nearest_guide_tie() {
        // Sample 3 is at (198000, 475200). Reversing the operations
        // moves it down one tick and changes the winning direction.
        let index = Index::from_um(&[[[1480, 4652], [2030, 4652]], [[2080, 4702], [2080, 5252]]]);
        let votes = samples(&vec![vec![[0, 0], [4620, 11088]]], &index);
        assert_eq!(votes.headings(), [(0, 3), (90000, 4)].into());
        assert_eq!(votes.sweep(), Sweep::directed(180000));
    }

    #[test]
    fn the_vote_window_and_weighted_average_precede_angle_rounding() {
        let sweep = |dx, dy| {
            let mut votes = Votes::default();
            votes.record(1., 0.);
            votes.record(1., 0.);
            votes.record(dx, dy);
            votes.sweep()
        };
        // One 10 nm step straddles the 18° boundary in both windows.
        assert_eq!(sweep(200000., 64983.), Sweep::directed(96000));
        assert_eq!(sweep(200000., 64984.), Sweep::directed(90000));
        assert_eq!(sweep(-200000., 64983.), Sweep::directed(144000));
        assert_eq!(sweep(-200000., 64984.), Sweep::directed(90000));
        let mut votes = Votes::default();
        assert_eq!(votes.sweep(), Sweep::directed(57));
        votes.record(1., 0.);
        votes.record(114591., 1.);
        assert_eq!(votes.sweep(), Sweep::directed(90000));
    }
}
