// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, based on PrusaSlicer
//! and Slic3r. GCode/SeamPlacer.cpp (place_seam). WallStarts performs
//! vertex snapping, projection, splitting and gap trimming downstream.
use super::{AlignedSeam, Candidates, index::Index};
use crate::{Point, WallPaths, geometry};
use glam::Vec2;
use pipeline::{Artifact, Result, Stage};

const EPSILON: f32 = 1e-4;
#[expect(
    clippy::approx_constant,
    reason = "Match Studio's rounded corner overshoot"
)]
const OVERSHOOT: f64 = 1.4142;

fn microns(xy: Vec2) -> Point {
    xy.to_array().map(|x| (x * 1000.).round() as i64)
}

#[derive(Hash)]
pub(super) struct ExternalTarget {
    point: Point,
    recess: Option<usize>,
}

impl ExternalTarget {
    pub fn new(seam: &AlignedSeam, candidates: &Candidates) -> Self {
        let [x, y, _] = seam.position_mm;
        let xy = Vec2::new(x, y);
        let point = candidates.points[seam.candidate];
        let near_corner =
            point.angle_rad < -EPSILON && xy.distance_squared(point.xy_mm.into()) < 4.;
        Self {
            point: microns(xy),
            recess: near_corner.then_some(seam.candidate),
        }
    }

    fn inner(&self, ring: &[Point], candidates: &Candidates) -> Point {
        let Some(i) = self.recess else {
            return self.point;
        };
        let corner = candidates.points[i];
        let range = &candidates.perimeters[corner.perimeter].range;
        let prev = if i == range.start {
            range.end - 1
        } else {
            i - 1
        };
        let next = if i + 1 == range.end {
            range.start
        } else {
            i + 1
        };
        let origin = Vec2::from(corner.xy_mm);
        let direction =
            |j: usize| (origin - Vec2::from(candidates.points[j].xy_mm)).try_normalize();
        let (Some(a), Some(b)) = (direction(prev), direction(next)) else {
            return self.point;
        };
        let factor = (-corner.angle_rad / 2.).cos();
        if factor <= EPSILON {
            return self.point;
        }
        // Aim beyond the perpendicular projection so that even an offset
        // inside corner snaps to its apex instead of either adjacent edge.
        let xy = self.point.map(|v| v as f64);
        let depth_um = geometry::edges(ring)
            .map(|[a, b]| geometry::distance2(xy, a.map(|v| v as f64), b.map(|v| v as f64)))
            .fold(f64::INFINITY, f64::min)
            .sqrt();
        let depth = (depth_um / 1000.) as f32;
        let scale = (OVERSHOOT * f64::from(depth) / f64::from(factor)) as f32;
        let target = origin + scale * ((a + b) * 0.5);
        if target.is_finite() {
            microns(target)
        } else {
            self.point
        }
    }
}

#[derive(Hash)]
pub(super) struct Place;

type Geometry = (Artifact<WallPaths>, Artifact<Candidates>);

impl Stage for Place {
    type Input = (Artifact<Geometry>, Artifact<Vec<ExternalTarget>>);
    type Output = Vec<Point>;
    const NAME: &'static str = "Seam targets";
    const VERSION: u32 = 2;

    fn settings(&self) -> String {
        "External seams and inner wall corners".into()
    }

    fn run(&self, (geometry, external): &Self::Input) -> Result<Self::Output> {
        let (walls, candidates) = &**geometry;
        let mut targets: Vec<_> = walls
            .loops
            .iter()
            .map(|w| w.points.first().copied().unwrap_or_default())
            .collect();
        // Direct ownership is unambiguous even for coincident external
        // vertices. Keep the first vertex for a loop without candidates.
        for (perimeter, target) in candidates.perimeters.iter().zip(external.iter()) {
            targets[perimeter.wall] = target.point;
        }
        if walls.loops.iter().any(|wall| wall.depth > 0) {
            let index = Index::new(&candidates.points);
            for (wall, target) in walls.loops.iter().zip(&mut targets) {
                if wall.depth == 0 {
                    continue;
                }
                // Match Studio's query at the *first vertex* of the inset,
                // not at the nozzle or at the already aligned seam.
                let first = target.map(|v| (v as f64 / 1000.) as f32);
                if let Some(i) = index.nearest(first.into(), None, |_| true) {
                    let owner = candidates.points[i].perimeter;
                    *target = external[owner].inner(&wall.points, candidates);
                }
            }
        }
        Ok(targets)
    }

    fn bytes(out: &Self::Output) -> usize {
        size_of::<Self::Output>() + out.capacity() * size_of::<Point>()
    }
}
