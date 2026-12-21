// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, ElephantFootCompensation.cpp
//! and ClipperUtils.cpp (Bambu Lab, Prusa Research and contributors).
//! Distances here are in 10 nm units. Only the bed layer uses this grid.
use crate::{
    Point, Regions, Ring,
    geometry::{self, FinePolygons},
};
use glam::DVec2;
use pipeline::Result;
use std::{collections::HashMap, f64::consts::PI};

const SCALE: i64 = FinePolygons::UNITS_PER_UM;
const STEP: f64 = (500 * SCALE) as f64;

fn xy(p: Point) -> DVec2 {
    DVec2::new(p[0] as f64, p[1] as f64)
}

struct Sample {
    p: DVec2,
    along: f64,
}
struct Edge {
    ring: usize,
    start: usize,
    along: f64,
    length: f64,
    a: DVec2,
    v: DVec2,
}

struct Index {
    edges: Vec<Edge>,
    cells: HashMap<[i64; 2], Vec<usize>>,
    size: f64,
}

impl Index {
    fn cell(&self, p: DVec2) -> [i64; 2] {
        (p / self.size).floor().to_array().map(|v| v as i64)
    }

    fn insert(&mut self, p: DVec2, index: usize) {
        let cell = self.cell(p);
        let list = self.cells.entry(cell).or_default();
        if list.last() != Some(&index) {
            list.push(index);
        }
    }

    // Parameter zero is the final vertex. Use unrounded lengths for
    // distance along the curve and truncated coordinates for the offset.
    fn resample(&mut self, id: usize, ring: &Ring) -> Vec<Sample> {
        let mut result = Vec::new();
        let mut along = 0.;
        let mut start = ring.len() - 1;
        for (i, &p) in ring.iter().enumerate() {
            let a = xy(ring[start]);
            let v = xy(p) - a;
            let length = v.length();
            let n = (length / STEP).ceil() as usize;
            if n > 0 {
                let index = self.edges.len();
                self.edges.push(Edge {
                    ring: id,
                    start,
                    along,
                    length,
                    a,
                    v,
                });
                self.insert(a, index);
                for k in 1..=n {
                    let p = if k == n {
                        xy(p)
                    } else {
                        (a + v * (k as f64 / n as f64)).trunc()
                    };
                    along += length / n as f64;
                    result.push(Sample { p, along });
                    self.insert(p, index);
                }
            }
            start = i;
        }
        result
    }

    fn clearance(
        &self,
        rings: &[Ring],
        id: usize,
        contour: &[Sample],
        i: usize,
        inset: f64,
        radius: f64,
    ) -> f64 {
        let sample = &contour[i];
        let n = contour.len();
        let tangent = contour[(i + 1) % n].p - contour[(i + n - 1) % n].p;
        let perimeter = contour[n - 1].along;
        let mut best = radius;
        let [x, y] = self.cell(sample.p);
        // Every point on a segment is within one sample interval of
        // an indexed point, so these nine cells cover the search disk.
        for u in x - 1..=x + 1 {
            for v in y - 1..=y + 1 {
                let Some(indices) = self.cells.get(&[u, v]) else {
                    continue;
                };
                for &index in indices {
                    let e = &self.edges[index];
                    let t = ((sample.p - e.a).dot(e.v) / e.v.length_squared()).clamp(0., 1.);
                    let inward = e.a + e.v * t - sample.p;
                    let distance = inward.length();
                    if distance >= best || tangent.perp_dot(inward) <= 0. {
                        continue;
                    }
                    if e.ring == id {
                        // Reject a nearby part of the same turn. At a corner
                        // it must face us across material on the correct side.
                        let along = (sample.along - (e.along + t * e.length)).abs();
                        let travel = along.min(perimeter - along);
                        if travel < 0.5 * inset * PI || travel <= 0.6 * PI * distance {
                            continue;
                        }
                        let ring = &rings[id];
                        let facing = if t == 0. || t == 1. {
                            let j = (e.start + usize::from(t == 1.)) % ring.len();
                            let a = xy(ring[(j + ring.len() - 1) % ring.len()]);
                            let b = xy(ring[j]);
                            let c = xy(ring[(j + 1) % ring.len()]);
                            let left = (b - a).perp_dot(sample.p - a) > 0.;
                            let right = (c - b).perp_dot(sample.p - b) > 0.;
                            if (b - a).perp_dot(c - b) > 0. {
                                left && right
                            } else {
                                left || right
                            }
                        } else {
                            e.v.perp_dot(sample.p - e.a) > 0.
                        };
                        if !facing {
                            continue;
                        }
                    }
                    best = distance;
                }
            }
        }
        best
    }
}

// Banded Laplacian: at least 0.4 mm away when the neighbouring facet
// is short. Smoothing may only reduce the magnitude of the correction.
fn smooth(points: &[Sample], deltas: &mut Vec<f32>) {
    let n = points.len();
    let mut buffer = deltas.clone();
    for _ in 0..3 {
        for (i, dst) in buffer.iter_mut().enumerate() {
            let neighbour = |step: usize| {
                let mut from = i;
                let mut dist = 0.;
                let band = 0.8 * STEP as f32;
                loop {
                    let next = (from + step) % n;
                    if next == i {
                        return deltas[from];
                    }
                    let length = points[next].p.as_vec2().distance(points[from].p.as_vec2());
                    if dist + length >= band {
                        if from == i {
                            return deltas[next];
                        }
                        return deltas[from]
                            + (deltas[next] - deltas[from]) * ((band - dist) / length);
                    }
                    from = next;
                    dist += length;
                }
            };
            *dst = deltas[i].max(0.7 * deltas[i] + 0.15 * (neighbour(n - 1) + neighbour(1)));
        }
        std::mem::swap(deltas, &mut buffer);
    }
}

// Insert re-entrant joins for positive-winding cleanup, mitres up to
// twice the offset, and a square join beyond that limit.
fn offset(samples: &[Sample], deltas: &[f32]) -> Ring {
    let shortest = f64::from(deltas.iter().copied().fold(f32::NEG_INFINITY, f32::max)) * 0.005;
    let limit = shortest * shortest;
    let first = samples[0].p;
    let Some(last) = (1..samples.len()).rfind(|&i| samples[i].p.distance_squared(first) > limit)
    else {
        return Vec::new();
    };
    let normal = |v: DVec2| -v.normalize().perp();
    let mut prev = normal(first - samples[last].p);
    let mut out = Vec::new();
    let mut add = |p: DVec2| out.push(p.to_array().map(|v| v.round() as i64));
    let mut i = 0;
    while i <= last {
        let p = samples[i].p;
        let mut j = i + 1;
        while j <= last && samples[j].p.distance_squared(p) <= limit {
            j += 1;
        }
        let q = if j <= last { samples[j].p } else { first };
        if p == q {
            break;
        }
        let next = normal(q - p);
        let d = f64::from(deltas[if j > last { last } else { i }]);
        let sin = prev.perp_dot(next).clamp(-1., 1.);
        let dot = prev.dot(next);
        if sin * d <= -1. {
            add(p + prev * d);
            add(p);
            add(p + next * d);
        } else if sin * d < 1. && dot > 0. {
            add(p + prev * d);
        } else if 1. + dot >= 0.5 {
            add(p + (prev + next) * (d / (1. + dot)));
        } else {
            let dx = (sin.atan2(dot) * 0.25).tan();
            add(p + (prev + prev.perp() * dx) * d);
            add(p + (next - next.perp() * dx) * d);
        }
        i = j;
        prev = next;
    }
    out
}

fn compensate(rings: &[Ring], min_width: f64, inset: f64) -> Result<Regions> {
    let threshold = min_width + 2. * inset;
    let area = rings.iter().map(|r| geometry::twice_area(r)).sum::<i128>() as f64 / 2.;
    if area < 5. * threshold * threshold
        || (0..2).any(|axis| {
            let mut extent = rings[0].iter().map(|p| p[axis]);
            let first = extent.next().unwrap();
            let (lo, hi) = extent.fold((first, first), |(a, b), x| (a.min(x), b.max(x)));
            ((hi - lo) as f64) < threshold + 10.
        })
    {
        return Ok(rings.to_vec());
    }
    let radius = threshold + 0.5 * min_width;
    let mut index = Index {
        edges: Vec::new(),
        cells: HashMap::new(),
        size: radius + STEP,
    };
    let all: Vec<_> = rings
        .iter()
        .enumerate()
        .map(|(i, ring)| index.resample(i, ring))
        .collect();
    let mut outside = Vec::new();
    let mut holes = Vec::new();
    for (id, points) in all.iter().enumerate() {
        let mut deltas: Vec<_> = (0..points.len())
            .map(|i| {
                let d = index.clearance(rings, id, points, i, inset, radius) as f32;
                -((d - min_width as f32) / 2.).clamp(0., inset as f32)
            })
            .collect();
        smooth(points, &mut deltas);
        let mut path = offset(points, &deltas);
        if id == 0 {
            outside = geometry::normalize(&[path])?;
        } else {
            path.reverse();
            holes.push(path);
        }
    }
    let result = geometry::difference(&outside, &holes)?;
    // Compensation must not split an island or erase it.
    if result
        .iter()
        .filter(|r| geometry::twice_area(r) > 0)
        .count()
        != 1
    {
        return Ok(rings.to_vec());
    }
    Ok(result)
}

fn reduce(model: &geometry::FineRegions, min_width: i64, distance_um: u32) -> Result<Regions> {
    let mut reduced = Vec::new();
    for island in model.components() {
        reduced.extend(compensate(
            island.working_rings(),
            min_width as f64,
            f64::from(distance_um) * SCALE as f64,
        )?);
    }
    Ok(reduced)
}

pub(super) fn native(
    model: &geometry::FineRegions,
    min_width: i64,
    distance_um: u32,
) -> Result<geometry::FineRegions> {
    let reduced = reduce(model, min_width, distance_um)?;
    Ok(geometry::FineRegions::from_normalized_ticks(clean(
        &reduced,
    )?))
}

pub(super) fn apply(model: &Regions, min_width: i64, distance_um: u32) -> Result<Regions> {
    // The coarse branch has always snapped the individual samples before
    // removing collinear runs. Keep that order for diagonal boundaries.
    let mut reduced = reduce(
        &geometry::FineRegions::from_regions(model),
        min_width,
        distance_um,
    )?;
    for p in reduced.iter_mut().flatten() {
        *p = p.map(|x| (x as f64 / SCALE as f64).round() as i64);
    }
    clean(&reduced)
}

pub(super) fn clean(reduced: &[Ring]) -> Result<Regions> {
    // Remove redundant sample points on straight runs before caching
    // the canonical footprint, just as Clipper's union does in Studio.
    let mut result = geometry::normalize(reduced)?;
    for ring in &mut result {
        let n = ring.len();
        *ring = (0..n)
            .filter(|&i| geometry::cross(ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]) != 0)
            .map(|i| ring[i])
            .collect();
    }
    geometry::normalize(&result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rect(x: i64, y: i64, width: i64, height: i64) -> Ring {
        vec![
            [x, y],
            [x + width, y],
            [x + width, y + height],
            [x, y + height],
        ]
    }

    #[test]
    fn compensation_is_per_island_and_widens_an_interior_opening() {
        let mut hole = rect(2_000, 2_000, 6_000, 6_000);
        hole.reverse();
        let narrow = rect(11_000, 0, 1_150, 8_000);
        let source = vec![rect(0, 0, 10_000, 10_000), hole, narrow.clone()];
        let result = apply(&source, 95_708, 150).unwrap();
        let mut larger = rect(1_850, 1_850, 6_300, 6_300);
        larger.reverse();
        let expected =
            geometry::normalize(&[rect(150, 150, 9_700, 9_700), larger, narrow]).unwrap();
        assert_eq!(result, expected);
    }

    #[test]
    fn two_sides_share_only_the_clearance_left_over_a_narrow_neck() {
        let shape = geometry::normalize(&[
            rect(0, 0, 4_000, 5_000),
            rect(8_000, 0, 4_000, 5_000),
            rect(3_900, 2_000, 4_200, 1_100),
        ])
        .unwrap();
        let result = apply(&shape, 95_708, 150).unwrap();
        assert!(geometry::difference(&result, &shape).unwrap().is_empty());
        assert_eq!(geometry::components(&result).len(), 1);
        let [span]: [crate::Segment; 1] = geometry::inside(&result, [[6000, 0], [6000, 5000]])
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(span[0][1].abs_diff(span[1][1]), 958);
        assert!(result[0].iter().any(|p| p[0] == 150));
    }
}
