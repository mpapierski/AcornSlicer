// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-22, of the search with which Bambu Studio v02.09.02.62's arranger moves
//! a part along an outline: `LN_SBPLX` of NLopt 2.5.0 (Copyright (c) 2007-2014 Massachusetts
//! Institute of Technology, MIT): `sbplx_minimize` in sbplx.c, `nldrmd_minimize_` in nldrmd.c,
//! `nlopt_set_default_initial_step` in options.c.
//!
//! For one variable between 0 and 1. The simplex then has two points, and the centroid of all
//! points but the worst is the best one. Studio's score has steps, so many positions are
//! equally good, and the order of the evaluations decides which of them wins.

/// `max_iterations` for an accuracy of 1. It counts evaluations.
const EVALUATIONS: u32 = 1000;
/// `psi`: how much a simplex shrinks before the next one starts, with steps shorter by as much.
const PSI: f64 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub x: f64,
    pub value: f64,
}

pub fn minimize(f: impl Fn(f64) -> f64, start: f64) -> Sample {
    let best = Sample { x: start, value: f(start) };
    let mut search = Search { f, best, evaluations: 1 };
    let mut step = first_step(start);
    loop {
        let Sample { x, .. } = search.best;
        let Some(spread) = search.simplex(step) else { return search.best };
        let Sample { x: reached, value } = search.best;
        // `nlopt_stop_ftol()`: a tolerance of 1e-20 only lets equal values stop the search.
        if value + spread == value {
            return search.best;
        }
        step *= PSI;
        step = if reached == x { -step } else { step.copysign(reached - x) };
    }
}

fn first_step(x: f64) -> f64 {
    let mut step = 0.25;
    if 1. - x < step && x < 1. {
        step = (1. - x) * 0.75;
    }
    if x < step && x > 0. {
        step = x * 0.75;
    }
    step
}

struct Search<F> {
    f: F,
    best: Sample,
    evaluations: u32,
}

impl<F: Fn(f64) -> f64> Search<F> {
    /// Of equal values the last one is the best. `None` ends the search.
    fn evaluate(&mut self, x: f64) -> Option<Sample> {
        let sample = Sample { x, value: (self.f)(x) };
        self.evaluations += 1;
        if sample.value <= self.best.value {
            self.best = sample;
        }
        (self.evaluations < EVALUATIONS).then_some(sample)
    }

    /// Returns by how much the values of the last simplex differ.
    fn simplex(&mut self, step: f64) -> Option<f64> {
        let x = self.best.x;
        let other = second_point(x, step);
        if close(other, x) {
            return None;
        }
        let mut points = [self.best, self.evaluate(other)?];
        let mut width = 0.;
        loop {
            let worst = usize::from(points[0].value <= points[1].value);
            let [low, high] = [points[1 - worst], points[worst]];
            let spread = high.value - low.value;
            let now = (low.x - high.x).abs();
            if width == 0. {
                width = now;
            }
            if now < PSI * width {
                return Some(spread);
            }
            let Some(x) = reflect(low.x, 1., high.x) else { return Some(spread) };
            let mirrored = self.evaluate(x)?;
            if mirrored.value < low.value {
                let Some(x) = reflect(low.x, 2., high.x) else { return Some(spread) };
                let far = self.evaluate(x)?;
                points[worst] = if far.value >= mirrored.value { mirrored } else { far };
                continue;
            }
            // Studio would keep a mirrored point that is better than the second worst one,
            // but of two points that is the best one.
            let side = if high.value <= mirrored.value { -0.5 } else { 0.5 };
            let Some(x) = reflect(low.x, side, high.x) else { return Some(spread) };
            let near = self.evaluate(x)?;
            points[worst] = if near.value < mirrored.value && near.value < high.value {
                near
            } else {
                let Some(x) = reflect(low.x, -0.5, high.x) else { return Some(spread) };
                self.evaluate(x)?
            };
        }
    }
}

fn second_point(x: f64, step: f64) -> f64 {
    let size = step.abs();
    let mut other = x + step;
    if other > 1. {
        other = if 1. - x > size * 0.1 { 1. } else { x - size };
    }
    if other < 0. {
        other = if x > size * 0.1 { 0. } else { x + size };
        if other > 1. {
            other = 0.5 * (if 1. - x > x { 1. } else { 0. } + x);
        }
    }
    other
}

/// `reflectpt()`: `None` if the new point is one of the two that make it.
fn reflect(center: f64, scale: f64, from: f64) -> Option<f64> {
    let x = scale.mul_add(center - from, center).clamp(0., 1.);
    (!close(x, center) && !close(x, from)).then_some(x)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-13 * (a.abs() + b.abs())
}
