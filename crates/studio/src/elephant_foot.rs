// SPDX-License-Identifier: AGPL-3.0-only
//! Narrower contours on the bed: Bambu Studio v02.09.02.62,
//! src/libslic3r/ElephantFootCompensation.cpp (Prusa Research, Bambu Lab and contributors).
use crate::{Flow, scale, unscale};
use clipper6::point::{Vec2d, cross2};
use clipper6::{
    ExPolygon, ExPolygons, Point, SCALED_EPSILON, expolygons_simplify, union_ex,
    variable_offset_inner_ex,
};
use std::f64::consts::PI;

/// A point of a resampled contour.
struct Sample {
    /// The original point it is, or precedes on the same edge.
    source: usize,
    /// Distance along the contour.
    along: f64,
}

/// `resample_polygon()`. The first edge ends at the first point.
fn resample(contour: &[Point], interval: f64) -> (Vec<Point>, Vec<Sample>) {
    let mut out = Vec::with_capacity(contour.len());
    let mut samples = Vec::<Sample>::with_capacity(contour.len());
    if contour.len() <= 2 {
        return (out, samples);
    }
    let mut previous = contour[contour.len() - 1].cast();
    let mut along = 0.;
    for (source, &point) in contour.iter().enumerate() {
        let end = point.cast();
        let edge = end - previous;
        let length = edge.norm();
        let n = (length / interval).ceil() as usize;
        let step = length / n as f64;
        for i in 1..n {
            out.push((previous + edge * (i as f64 / n as f64)).trunc());
            along += step;
            samples.push(Sample { source, along });
        }
        out.push(point);
        along += step;
        samples.push(Sample { source, along });
        previous = end;
    }
    (out, samples)
}

/// An edge of the island, with its position along the resampled contour.
struct Edge {
    contour: usize,
    index: usize,
    a: Point,
    b: Point,
    /// Position of `a`, zero for the edge that closes the contour.
    along: f64,
}

struct Island<'a> {
    contours: Vec<&'a [Point]>,
    edges: Vec<Edge>,
}

impl Island<'_> {
    /// The corner at `i` faces `point` across material.
    fn inside_corner(&self, contour: usize, i: usize, point: Vec2d) -> bool {
        let points = self.contours[contour];
        let n = points.len();
        let (before, this, after) =
            (points[(i + n - 1) % n].cast(), points[i].cast(), points[(i + 1) % n].cast());
        let (v1, v2) = (this - before, after - this);
        let left_of_v1 = cross2(v1, point - before) > 0.;
        let left_of_v2 = cross2(v2, point - this) > 0.;
        if cross2(v1, v2) > 0. { left_of_v1 && left_of_v2 } else { left_of_v1 || left_of_v2 }
    }

    /// `contour_distance2()`: for each sample, the width of the material in front of it,
    /// at most `radius`.
    fn clearance(
        &self,
        contour: usize,
        points: &[Point],
        samples: &[Sample],
        compensation: f64,
        radius: f64,
    ) -> Vec<f32> {
        let accepted_from = 0.5 * compensation * PI;
        let end = samples[samples.len() - 1].along;
        let reach = radius.ceil() as i64;
        let n = points.len();
        let distance = |i: usize| {
            let origin = points[i];
            let point = origin.cast();
            let v1 = (origin - points[(i + n - 1) % n]).cast();
            let v2 = (points[(i + 1) % n] - origin).cast();
            let inside = Vec2d::new(-v1.y - v2.y, v1.x + v2.x);
            let mut best = radius;
            for edge in &self.edges {
                let apart = |p: i32, a: i32, b: i32| {
                    let p = i64::from(p);
                    p + reach < i64::from(a.min(b)) || p - reach > i64::from(a.max(b))
                };
                if apart(origin.x, edge.a.x, edge.b.x) || apart(origin.y, edge.a.y, edge.b.y) {
                    continue;
                }
                let v = (edge.b - edge.a).cast();
                let va = (origin - edge.a).cast();
                let l2 = v.squared_norm();
                let t = if l2 == 0. { 0. } else { (va.dot(v) / l2).clamp(0., 1.) };
                let bisector = edge.a.cast() + v * t - point;
                let dist = bisector.norm();
                if dist >= best || inside.dot(bisector) <= 0. {
                    continue;
                }
                if edge.contour == contour {
                    let mut low = samples[i].along;
                    let mut high = t * l2.sqrt();
                    high += edge.along;
                    if low > high {
                        std::mem::swap(&mut low, &mut high);
                    }
                    let along = (high - low).min(low + end - high);
                    if along < accepted_from {
                        continue;
                    }
                    if dist < radius + SCALED_EPSILON {
                        // The path along the contour must not bulge away from the bisector.
                        let faces = if t == 0. {
                            self.inside_corner(contour, edge.index, point)
                        } else if t == 1. {
                            let next = (edge.index + 1) % self.contours[contour].len();
                            self.inside_corner(contour, next, point)
                        } else {
                            cross2(v, va) > 0.
                        };
                        if !faces || along <= 0.6 * PI * dist {
                            continue;
                        }
                    }
                }
                best = dist;
            }
            best as f32
        };
        (0..n).map(distance).collect()
    }
}

/// `smooth_compensation_banded()`: a Laplacian over neighbours at least `band` away that
/// only ever reduces a compensation.
fn smooth(contour: &[Point], band: f32, compensation: &mut Vec<f32>, strength: f32, iterations: usize) {
    let n = contour.len();
    let points: Vec<_> = contour.iter().map(|p| [p.x as f32, p.y as f32]).collect();
    let squared = |a: [f32; 2], b: [f32; 2]| {
        let v = [a[0] - b[0], a[1] - b[1]];
        v[0] * v[0] + v[1] * v[1]
    };
    let mut out = compensation.clone();
    for _ in 0..iterations {
        for (i, out) in out.iter_mut().enumerate() {
            let neighbour = |step: usize| {
                let mut j = (i + step) % n;
                let mut from = points[j];
                let mut value = compensation[j];
                let l2 = squared(points[i], from);
                if l2 < band * band {
                    let mut length = l2.sqrt();
                    let mut last = j;
                    j = (j + step) % n;
                    while j != i {
                        let edge = squared(points[j], from).sqrt();
                        let next = length + edge;
                        if next > band {
                            let t = (band - length) / edge;
                            return (1. - t).mul_add(compensation[last], t * compensation[j]);
                        }
                        value = compensation[j];
                        from = points[j];
                        length = next;
                        last = j;
                        j = (j + step) % n;
                    }
                }
                value
            };
            let sum = neighbour(n - 1) + neighbour(1);
            let laplacian = compensation[i].mul_add(1. - strength, 0.5 * strength * sum);
            *out = if laplacian < compensation[i] { compensation[i] } else { laplacian };
        }
        std::mem::swap(&mut out, compensation);
    }
}

/// `elephant_foot_compensation()` for one island. Both lengths are in millimetres.
pub fn compensate_island(island: &ExPolygon, min_width: f64, compensation: f64) -> ExPolygon {
    let compensation = scale(compensation);
    let min_width = scale(min_width);
    let compensated = min_width + 2. * compensation;
    let radius = 0.5f64.mul_add(min_width, compensated);
    let size = island.contour.bounding_box().size();
    if f64::from(size.x) < compensated + SCALED_EPSILON
        || f64::from(size.y) < compensated + SCALED_EPSILON
        || island.area() < compensated * compensated * 5.
    {
        // The contour is tiny.
        return island.clone();
    }
    let interval = scale(0.5);
    let resampled: Vec<_> =
        island.contours().map(|contour| resample(&contour.points, interval)).collect();
    let mut edges = Vec::new();
    for (contour, ring) in island.contours().enumerate() {
        let points = &ring.points;
        let mut along = vec![0.; points.len()];
        for sample in &resampled[contour].1 {
            along[sample.source] = sample.along;
        }
        for index in 0..points.len() {
            let closing = index + 1 == points.len();
            edges.push(Edge {
                contour,
                index,
                a: points[index],
                b: points[if closing { 0 } else { index + 1 }],
                along: if closing { 0. } else { along[index] },
            });
        }
    }
    let source = Island { contours: island.contours().map(|c| &c.points[..]).collect(), edges };
    let mut deltas = Vec::with_capacity(resampled.len());
    for (contour, (points, samples)) in resampled.iter().enumerate() {
        let mut distances = source.clearance(contour, points, samples, compensation, radius);
        for d in &mut distances {
            *d = if f64::from(*d) < min_width {
                0.
            } else if f64::from(*d) > compensated {
                -(compensation as f32)
            } else {
                -(*d - min_width as f32) / 2.
            };
        }
        smooth(points, (0.8 * interval) as f32, &mut distances, 0.3, 3);
        deltas.push(distances);
    }
    let mut rings = resampled.into_iter().map(|(points, _)| points.into());
    let resampled = ExPolygon { contour: rings.next().unwrap_or_default(), holes: rings.collect() };
    let mut out = variable_offset_inner_ex(&resampled, &deltas, 2.);
    match out.pop() {
        Some(only) if out.is_empty() => only,
        // Something went wrong, don't compensate.
        _ => island.clone(),
    }
}

/// The slices of the first layer after `elefant_foot_compensation` millimetres, as
/// `PrintObject::slice_volumes()` computes them.
pub fn compensate(slices: &ExPolygons, external: Flow, compensation: f64) -> ExPolygons {
    let compensation = unscale(f64::from(scale(compensation) as f32));
    let min_width = f64::from(external.width + external.spacing);
    let compensated: ExPolygons = expolygons_simplify(slices, SCALED_EPSILON)
        .iter()
        .map(|island| compensate_island(island, min_width, compensation))
        .collect();
    union_ex(&compensated)
}
