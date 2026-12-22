// SPDX-License-Identifier: AGPL-3.0-only
//! How many beads a thickness gets and how wide they are: Bambu Studio v02.09.02.62,
//! Arachne/BeadingStrategy (Ultimaker, Prusa Research, Bambu Lab and contributors). The
//! chain of `makeStrategy()`: limited, widening, redistributed, distributed.
use super::scaled;
use crate::unscale;

/// `Beading`: beads from one outline to the other.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Beading {
    pub thickness: i32,
    pub widths: Vec<i32>,
    /// Distances from the outline.
    pub locations: Vec<i32>,
    pub left_over: i32,
}

/// What `makeStrategy()` gets: units, except the extrusion width in millimetres and the
/// angle in radians.
#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// Of a full bead.
    pub width: i32,
    pub extrusion_width: f64,
    pub transition_length: i32,
    pub transitioning_angle: f64,
    pub min_feature: i32,
    pub min_bead: i32,
    pub max_count: i32,
}

pub struct Strategy {
    setup: Setup,
    /// Share of a width at which the middle bead becomes two, and at which one is added.
    split: f64,
    add: f64,
}

/// `minimum_variable_line_ratio`.
const MIN_LINE_RATIO: f64 = 0.5;

impl std::ops::Deref for Strategy {
    type Target = Setup;
    fn deref(&self) -> &Setup {
        &self.setup
    }
}

impl Strategy {
    pub fn new(setup: &Setup) -> Self {
        let min_width = unscale(setup.min_bead.into());
        Self {
            setup: *setup,
            split: (2. * min_width / setup.extrusion_width - 1.).clamp(0.01, 0.99),
            add: (min_width / setup.extrusion_width).clamp(0.01, 0.99),
        }
    }

    fn threshold(&self, lower: i32) -> f64 {
        if lower % 2 == 1 { self.split } else { self.add }
    }

    fn distributed_transition(&self, lower: i32) -> i32 {
        let (low, high) = (self.width * lower, self.width * (lower + 1));
        self.threshold(lower).mul_add(f64::from(high - low), f64::from(low)) as i32
    }

    fn distributed_count(&self, thickness: i32) -> i32 {
        let naive = thickness / self.width;
        let rest = thickness - naive * self.width;
        let needed = (f64::from(self.width) * self.threshold(naive)) as i32;
        naive + i32::from(rest >= needed)
    }

    /// Whatever the thickness is off goes to the middle beads.
    fn distributed(&self, thickness: i32, count: i32) -> Beading {
        let mut out = Beading { thickness, ..Beading::default() };
        match count {
            3.. => {
                let over = thickness - count * self.width;
                let middle = (count - 1) as f32 / 2.;
                let weights: Vec<f32> = (0..count)
                    .map(|i| {
                        let off = i as f32 - middle;
                        f32::max(0., (-off).mul_add(off, 1.))
                    })
                    .collect();
                let total: f32 = weights.iter().sum();
                let mut used = 0;
                for (i, weight) in weights.iter().enumerate() {
                    let extra = (over as f32 * (weight / total)) as i32;
                    let last = i + 1 == weights.len();
                    let width = if last { thickness - used } else { self.width + extra };
                    out.locations.push(match (out.locations.last(), out.widths.last()) {
                        (Some(at), Some(before)) => at + (before + width) / 2,
                        _ => width / 2,
                    });
                    out.widths.push(width);
                    used += width;
                }
            }
            2 => {
                let width = thickness / 2;
                out.widths = vec![width; 2];
                out.locations = vec![width / 2, thickness - width / 2];
            }
            1 => {
                out.widths = vec![thickness];
                out.locations = vec![thickness / 2];
            }
            _ => out.left_over = thickness,
        }
        out
    }

    fn redistributed_optimum(&self, count: i32) -> i32 {
        let inner = i32::max(0, count - 2);
        self.width * inner + self.width * (count - inner)
    }

    fn redistributed_transition(&self, lower: i32) -> i32 {
        let width = f64::from(self.width);
        match lower {
            ..=1 => ((1. + self.split) * width) as i32,
            _ => self.distributed_transition(lower - 2) + 2 * self.width,
        }
    }

    fn redistributed_count(&self, thickness: i32) -> i32 {
        let width = f64::from(self.width);
        if f64::from(thickness) < MIN_LINE_RATIO * width {
            0
        } else if thickness <= 2 * self.width {
            if f64::from(thickness) > (1. + self.split) * width { 2 } else { 1 }
        } else {
            self.distributed_count(thickness - 2 * self.width) + 2
        }
    }

    /// The outer two beads keep their width.
    fn redistributed(&self, thickness: i32, count: i32) -> Beading {
        if count == 0 || f64::from(thickness) < MIN_LINE_RATIO * f64::from(self.width) {
            return Beading { thickness, left_over: thickness, ..Beading::default() };
        }
        let mut out = Beading::default();
        let inside = thickness - 2 * self.width;
        if count > 2 && inside > 0 {
            out = self.distributed(inside, count - 2);
            out.locations.iter_mut().for_each(|at| *at += self.width);
        }
        let outer = if count > 2 { (thickness / 2).min(self.width) } else { thickness / count };
        out.widths.insert(0, outer);
        out.locations.insert(0, outer / 2);
        if count > 1 {
            out.widths.push(outer);
            out.locations.push(thickness - outer / 2);
        }
        out.thickness = thickness;
        out.left_over = thickness - out.widths.iter().sum::<i32>();
        out
    }

    /// Thin features get a bead that is at least `min_bead` wide.
    fn widened(&self, thickness: i32, count: i32) -> Beading {
        if thickness >= self.width {
            self.redistributed(thickness, count)
        } else if thickness >= self.min_feature {
            Beading {
                thickness,
                widths: vec![thickness.max(self.min_bead)],
                locations: vec![thickness / 2],
                left_over: 0,
            }
        } else {
            Beading { thickness, left_over: thickness, ..Beading::default() }
        }
    }

    fn widened_count(&self, thickness: i32) -> i32 {
        if thickness < self.min_feature { 0 } else { self.redistributed_count(thickness).max(1) }
    }

    /// `compute()`. Beads of no width mark the inner contour of the outermost beads.
    pub fn compute(&self, thickness: i32, count: i32) -> Beading {
        fn mark(out: &mut Beading, at: usize, location: i32) {
            out.locations.insert(at, location);
            out.widths.insert(at, 0);
        }
        let max = self.max_count as usize;
        if count <= self.max_count {
            let mut out = self.widened(thickness, count);
            if out.locations.len() == max && max.is_multiple_of(2) {
                let inner = max / 2 - 1;
                let location = out.locations[inner] + out.widths[inner] / 2;
                mark(&mut out, max / 2, location);
            }
            return out;
        }
        let optimum = self.redistributed_optimum(self.max_count);
        let mut out = self.widened(optimum, self.max_count);
        let count = out.locations.len();
        out.left_over += thickness - out.thickness;
        out.thickness = thickness;
        if count % 2 == 1 {
            out.locations[count / 2] = thickness / 2;
            out.widths[count / 2] = thickness - optimum;
        }
        for i in 0..count.div_ceil(2) {
            out.locations[count - 1 - i] = thickness - out.locations[i];
        }
        let inner = max / 2 - 1;
        let location = out.locations[inner] + out.widths[inner] / 2;
        mark(&mut out, max / 2, location);
        let opposite = count - inner;
        let location = out.locations[opposite] - out.widths[opposite] / 2;
        mark(&mut out, opposite, location);
        out
    }

    /// `getTransitionThickness()`: where `lower` beads become one more.
    pub fn transition_thickness(&self, lower: i32) -> i32 {
        if lower == self.max_count {
            self.redistributed_optimum(lower + 1) - scaled(0.01)
        } else if lower > self.max_count {
            scaled(900.)
        } else if lower == 0 {
            self.min_feature
        } else {
            self.redistributed_transition(lower)
        }
    }

    /// `getOptimalBeadCount()`.
    pub fn count(&self, thickness: i32) -> i32 {
        let count = self.widened_count(thickness);
        let next = self.max_count + 1;
        if count == next && thickness < self.redistributed_optimum(next) - scaled(0.01) {
            self.max_count
        } else {
            count.min(next)
        }
    }

    /// `getTransitioningLength()`.
    pub fn transitioning_length(&self, lower: i32) -> i32 {
        if lower == 0 { scaled(0.01) } else { self.transition_length }
    }

    /// `getTransitionAnchorPos()`: share of the transition that comes before its middle.
    pub fn transition_anchor(&self, lower: i32) -> f32 {
        let low = self.width * lower;
        let at = self.distributed_transition(lower);
        let high = self.width * (lower + 1);
        (1. - f64::from((at - low) as f32 / (high - low) as f32)) as f32
    }
}
