// SPDX-License-Identifier: AGPL-3.0-only
//! Lines up the seams of neighbouring layers: `align_seam_points()` and `find_seam_string()`.
use super::{Comparator, LayerSeams, Point3, dot, norm, normalized, spline, sub};
use clipper6::sort::std_sort;
use std::cmp::Ordering;

/// `sharp_angle_snapping_threshold`: seams at sharper corners stay there.
const SHARP: f32 = 55. * std::f32::consts::PI / 180.;
/// `seam_align_tolerable_dist_factor`
const REACH: f32 = 4.;
/// `seam_align_minimum_string_seams`
const SHORTEST: usize = 6;
/// `seam_align_mm_per_segment`
const SEGMENT: f32 = 4.;

/// A candidate by its layer and index.
type Seam = (usize, usize);

struct Object<'a>(&'a mut [LayerSeams], Comparator);

pub(super) fn align(layers: &mut [LayerSeams], comparator: Comparator) {
    layers.iter_mut().for_each(|layer| layer.pick(comparator));
    let mut seams: Vec<Seam> = Vec::new();
    for (i, layer) in layers.iter().enumerate() {
        seams.extend(layer.walls.iter().map(|wall| (i, wall.seam)));
    }
    let object = Object(layers, comparator);
    seams.sort_by(|&a, &b| {
        let (a, b) = (object.candidate(a), object.candidate(b));
        match (comparator.is_better(a, b), comparator.is_better(b, a)) {
            (true, _) => Ordering::Less,
            (_, true) => Ordering::Greater,
            _ => Ordering::Equal,
        }
    });
    let mut next = 0;
    while let Some(&seam) = seams.get(next) {
        next += 1;
        if object.wall(seam).aligned.is_some() {
            continue;
        }
        let mut string = object.string(seam);
        let step = 1 + string.len() / 20;
        let mut start = 0;
        while start < string.len() {
            let layer = string[start].0;
            let other = object.string((layer, object.wall(string[start]).seam));
            if other.len() > string.len() {
                string = other;
            }
            start += step;
        }
        if string.len() < SHORTEST {
            continue;
        }
        std_sort(&mut string, |a, b| a.0 < b.0);
        // Another string may have been longer and passed by this seam.
        next -= 1;
        let aligned = object.fitted(&string);
        for (&(layer, index), position) in string.iter().zip(aligned) {
            let wall = object.0[layer].candidates[index].wall;
            let wall = &mut object.0[layer].walls[wall];
            wall.seam = index;
            wall.aligned = Some(position);
        }
    }
}

impl Object<'_> {
    fn candidate(&self, (layer, index): Seam) -> &super::Candidate {
        &self.0[layer].candidates[index]
    }

    fn wall(&self, seam: Seam) -> &super::Wall {
        &self.0[seam.0].walls[self.candidate(seam).wall]
    }

    /// `find_next_seam_in_layer()`: the closest candidate or the best one nearby, unless they
    /// are much worse than the seam of the wall.
    fn next(&self, position: Point3, layer: usize, distance: f32) -> Option<Seam> {
        let Self(layers, comparator) = self;
        let seams = &layers[layer];
        let open = |&i: &usize| seams.walls[seams.candidates[i].wall].aligned.is_none();
        let nearby = seams.tree.nearby(position, distance);
        let away = |i: usize| {
            let offset = sub(seams.candidates[i].position, position);
            dot(offset, offset)
        };
        let mut found: Option<(usize, usize)> = None;
        for i in nearby.into_iter().filter(open) {
            let Some((nearest, best)) = &mut found else {
                found = Some((i, i));
                continue;
            };
            if comparator.is_better(&seams.candidates[i], &seams.candidates[*best]) {
                *best = i;
            }
            if away(i) < away(*nearest) {
                *nearest = i;
            }
        }
        let (nearest, best) = found?;
        let seam = &seams.candidates[seams.walls[seams.candidates[nearest].wall].seam];
        let good = |i: usize| {
            let candidate = &seams.candidates[i];
            comparator.is_not_much_worse(candidate, seam, seams.walls[candidate.wall].width)
        };
        [nearest, best].into_iter().find(|&i| good(i)).map(|i| (layer, i))
    }

    /// `find_seam_string()`: upwards from a seam, then downwards from it. If the way up ends
    /// before the top, the layer right below the seam is left out.
    fn string(&self, start: Seam) -> Vec<Seam> {
        let distance = REACH * self.wall(start).width;
        let mut string = vec![start];
        let mut follow = |layers: &mut dyn Iterator<Item = usize>| {
            let mut last = start;
            for layer in layers {
                let [x, y, _] = self.candidate(last).position;
                let Some(seam) = self.next([x, y, self.0[layer].z], layer, distance) else {
                    return false;
                };
                string.push(seam);
                last = seam;
            }
            true
        };
        let top = follow(&mut (start.0 + 1..self.0.len()));
        let below = if top { start.0 } else { start.0.saturating_sub(1) };
        follow(&mut (0..below).rev());
        string
    }

    /// Positions of the seams of a string on a smooth curve, or closer to where they are if
    /// that is a sharp corner.
    fn fitted(&self, string: &[Seam]) -> Vec<Point3> {
        let at = |i: usize| self.candidate(string[i]).position;
        let mut length = 0_f32;
        let mut weights = Vec::with_capacity(string.len());
        for i in 0..string.len() {
            let candidate = self.candidate(string[i]);
            let turn = if i > 0 && i < string.len() - 1 {
                let (a, b) = (sub(at(i), at(i - 1)), sub(at(i + 1), at(i)));
                dot(normalized(a), normalized(b)).acos().abs()
            } else {
                0.
            };
            weights.push(1. / (0.1 + candidate.angle_penalty()));
            let sign = if f64::from(turn) > 2. * f64::from(candidate.angle.abs()) { -0.8 } else { 1. };
            length = norm(sub(at(i.saturating_sub(1)), at(i))).mul_add(sign, length);
        }
        let segments = ((length.max(0.) / SEGMENT) as usize).max(1);
        let points: Vec<_> = (0..string.len()).map(at).collect();
        let curve = spline::Curve::fit(&points, &weights, segments);
        let fitted = |&seam: &Seam| {
            let candidate = self.candidate(seam);
            let [x, y, z] = candidate.position;
            let t = (candidate.angle.abs() / SHARP).powf(3.).min(1.);
            let [fitted_x, fitted_y] = curve.at(z);
            let between = |a: f32, b: f32| t * a + (1. - t) * b;
            [between(x, fitted_x), between(y, fitted_y), between(z, z)]
        };
        string.iter().map(fitted).collect()
    }
}
