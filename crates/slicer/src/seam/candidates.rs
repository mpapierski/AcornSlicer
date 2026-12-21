// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, SeamPlacer.cpp,
//! calculate_polygon_angles_at_vertices and process_perimeter_polygon.
use crate::{Point, WallPaths, geometry};
use pipeline::{Result, Stage};
use std::hash::{Hash, Hasher};
use std::ops::Range;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct Perimeter {
    /// Index in WallPaths::loops, preserved by simplification and splitting.
    pub wall: usize,
    pub hole: bool,
    /// Regional external flow, independent of any narrow-loop adjustment.
    pub width_um: i64,
    /// Half-open range in both Candidates::points and Scores::points.
    pub range: Range<usize>,
}

impl Perimeter {
    pub fn width_mm(&self) -> f32 {
        self.width_um as f32 / 1000.
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub perimeter: usize,
    /// Retain the sub-micrometre position of an edge midpoint.
    pub xy_mm: [f32; 2],
    /// Signed turn on the counter-clockwise loop, negative at a recess.
    pub angle_rad: f32,
    pub midpoint: bool,
}

impl Hash for Candidate {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.perimeter.hash(state);
        self.xy_mm.map(super::bits).hash(state);
        super::bits(self.angle_rad).hash(state);
        self.midpoint.hash(state);
    }
}

#[derive(Debug, Default, Hash, PartialEq)]
pub struct Candidates {
    pub perimeters: Vec<Perimeter>,
    pub points: Vec<Candidate>,
}

#[derive(Hash)]
pub(super) struct Generate {
    pub nozzle_um: u32,
    pub outer_um: u32,
}

impl Stage for Generate {
    type Input = WallPaths;
    type Output = Candidates;
    const NAME: &'static str = "Seam candidates";
    const VERSION: u32 = 2;

    fn settings(&self) -> String {
        format!(
            "{} µm external flow · {} µm angle arms",
            self.outer_um, self.nozzle_um
        )
    }

    fn run(&self, walls: &WallPaths) -> Result<Candidates> {
        let mut result = Candidates::default();
        for (wall, path) in walls.loops.iter().enumerate().filter(|(_, w)| w.depth == 0) {
            let area = geometry::twice_area(&path.points);
            if area == 0 {
                continue;
            }
            if self.nozzle_um == 0 || self.outer_um == 0 || path.width_um <= 0 {
                return Err("Seam candidates require positive nozzle and wall widths".into());
            }
            // Studio makes even holes CCW before measuring turns. Keep the
            // original wall index and winding separately for projection.
            let mut ring = path.points.clone();
            if area < 0 {
                ring.reverse();
            }
            let start = result.points.len();
            append(
                &mut result,
                &ring,
                self.outer_um as f32 / 1000.,
                self.nozzle_um as f32 / 1000.,
            );
            result.perimeters.push(Perimeter {
                wall,
                hole: area < 0,
                width_um: i64::from(self.outer_um),
                range: start..result.points.len(),
            });
        }
        result.points.shrink_to_fit();
        Ok(result)
    }

    fn bytes(out: &Candidates) -> usize {
        size_of::<Candidates>()
            + out.perimeters.capacity() * size_of::<Perimeter>()
            + out.points.capacity() * size_of::<Candidate>()
    }
}

fn append(out: &mut Candidates, ring: &[Point], width: f32, arm: f32) {
    let n = ring.len();
    let mut lengths: Vec<_> = geometry::edges(ring)
        .map(|[a, b]| ((b[0] - a[0]) as f64).hypot((b[1] - a[1]) as f64) as f32 / 1000.)
        .collect();
    // Studio floors just the closing length for the angle walk. Bound the
    // arm on tiny features so neither pointer can wind around indefinitely.
    let closing = lengths[n - 1];
    lengths[n - 1] = closing.max(0.1);
    let arm = arm.min(lengths.iter().sum::<f32>() * 0.5);
    let (mut prev, mut next) = (0, 0);
    let (mut back, mut ahead) = (0., 0.);
    while back < arm {
        prev = (prev + n - 1) % n;
        back += lengths[prev];
    }
    for (i, [p, q]) in geometry::edges(ring).enumerate() {
        while back - lengths[prev] > arm {
            back -= lengths[prev];
            prev = (prev + 1) % n;
        }
        while ahead < arm {
            ahead += lengths[next];
            next = (next + 1) % n;
        }
        let a = ring[prev];
        let b = ring[next];
        let cross = geometry::cross(a, p, b) as f64;
        let dot =
            (p[0] - a[0]) as f64 * (b[0] - p[0]) as f64 + (p[1] - a[1]) as f64 * (b[1] - p[1]) as f64;
        let perimeter = out.perimeters.len();
        out.points.push(Candidate {
            perimeter,
            xy_mm: p.map(|x| (x as f64 / 1000.) as f32),
            angle_rad: cross.atan2(dot) as f32,
            midpoint: false,
        });
        // The upstream test really compares length to four times width²
        // in mm. Unpainted, exposed edges get exactly one extra sample.
        let distance = if i == n - 1 { closing } else { lengths[i] };
        if distance > width * width * 4. {
            out.points.push(Candidate {
                perimeter,
                xy_mm: std::array::from_fn(|j| ((p[j] + q[j]) as f64 / 2000.) as f32),
                angle_rad: 0.,
                midpoint: true,
            });
        }
        back += lengths[i];
        ahead -= lengths[i];
    }
}
