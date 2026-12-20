// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, based on PrusaSlicer
//! and Slic3r. Geometry/Curves.hpp (fit_curve, fit_cubic_bspline,
//! PiecewiseFittedCurve) and Geometry/Bicubic.hpp (CubicBSplineKernel).
//! https://github.com/bambulab/BambuStudio/blob/v02.09.02.62/src/libslic3r/Geometry/Curves.hpp
use glam::{DVec2, Vec2};

pub(super) struct Observation {
    pub z: f32,
    pub xy: Vec2,
    pub weight: f32,
}

fn kernel(distance: f64) -> f64 {
    let x = distance.abs();
    if x <= 1. {
        2. / 3. - x * x + 0.5 * x * x * x
    } else if x < 2. {
        (2. - x).powi(3) / 6.
    } else {
        0.
    }
}

// Studio uses zero extra degrees of freedom at the ends. Fold the
// out-of-range coefficients into the nearest endpoint, including at z_max.
fn basis(t: f64, segments: usize) -> (usize, [f64; 4]) {
    let center = t.floor() as isize;
    let first = (center - 1).max(0) as usize;
    let mut values = [0.; 4];
    for i in center - 1..=center + 2 {
        let column = i.clamp(0, segments as isize) as usize;
        values[column - first] += kernel(i as f64 - t);
    }
    (first, values)
}

#[derive(Default, Clone, Copy)]
struct Row {
    coefficients: [f64; 4],
    xy: DVec2,
}

/// Weighted least squares over physical Z. Use double-precision Givens QR
/// in place of Eigen's dense pivoted Householder QR. In increasing Z order
/// earlier rows end no farther right than this observation, so rotations
/// stay inside its four-column band. Time and storage are linear in layers.
/// Leave the selected candidates in place if the fit is rank deficient.
pub(super) fn fit(samples: &[Observation], segments: usize) -> Option<Vec<Vec2>> {
    let start = f64::from(samples.first()?.z);
    let extent = f64::from(samples.last()?.z) - start;
    if extent <= 0. || segments == 0 || segments >= samples.len() {
        return None;
    }
    let row_at = |sample: &Observation| {
        let t = (f64::from(sample.z) - start) / extent * segments as f64;
        basis(t, segments)
    };
    let mut rows = vec![Row::default(); segments + 1];
    for sample in samples {
        let (first, values) = row_at(sample);
        let scale = f64::from(sample.weight).sqrt();
        let mut a = values.map(|v| v * scale);
        let mut xy = sample.xy.as_dvec2() * scale;
        for (i, row) in rows[first..].iter_mut().take(4).enumerate() {
            if a[i] == 0. {
                continue;
            }
            let diagonal = row.coefficients[0];
            let length = diagonal.hypot(a[i]);
            let (c, s) = (diagonal / length, a[i] / length);
            for (r, x) in row.coefficients.iter_mut().zip(&mut a[i..]) {
                (*r, *x) = (c * *r + s * *x, c * *x - s * *r);
            }
            (row.xy, xy) = (c * row.xy + s * xy, c * xy - s * row.xy);
        }
    }
    // Back substitute both coordinates with the same triangular factor.
    for i in (0..rows.len()).rev() {
        let Row {
            coefficients,
            mut xy,
        } = rows[i];
        if coefficients[0] <= f64::EPSILON.sqrt() {
            return None;
        }
        for (&v, next) in coefficients[1..].iter().zip(&rows[i + 1..]) {
            xy -= v * next.xy;
        }
        rows[i].xy = xy / coefficients[0];
    }
    samples
        .iter()
        .map(|sample| {
            let (first, values) = row_at(sample);
            let xy = values
                .iter()
                .zip(&rows[first..])
                .fold(DVec2::ZERO, |sum, (&v, row)| sum + v * row.xy)
                .as_vec2();
            xy.is_finite().then_some(xy)
        })
        .collect()
}

#[test]
fn weighted_fit_matches_dense_reference_at_uneven_heights() {
    // Independent rational normal-equation solution for four segments,
    // clamped endpoints, and the weights below. Y is constant.
    let z = [0., 1., 3., 4., 5., 8., 11., 12.];
    let x = [3., -1., 2., 5., -2., 4., 3., 1.];
    let weights = [1., 4., 1., 2., 1., 3., 1., 2.];
    let samples: Vec<_> = (0..z.len())
        .map(|i| Observation {
            z: z[i] + 8.,
            xy: Vec2::new(x[i], -7.),
            weight: weights[i],
        })
        .collect();
    let expected = [
        -1.0933932, 0.4191851, 2.731552, 2.2600658, 1.3443471, 3.958834, 2.749066, 1.097527,
    ];
    for (p, x) in fit(&samples, 4).unwrap().iter().zip(expected) {
        assert!(p.distance(Vec2::new(x, -7.)) < 1e-5);
    }
    let flat = [0., 0., 0., 0., 0., 1.].map(|z| Observation {
        z,
        xy: Vec2::ONE,
        weight: 1.,
    });
    assert!(fit(&flat, 4).is_none());
    assert!(fit(&flat[..5], 1).is_none());
    assert!(fit(&[], 1).is_none());
}
