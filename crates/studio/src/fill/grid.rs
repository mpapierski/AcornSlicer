// SPDX-License-Identifier: AGPL-3.0-only
//! Lines in two directions on every layer: `FillGrid` of Bambu Studio v02.09.02.62,
//! src/libslic3r/Fill/FillRectilinear.cpp (Prusa Research, Bambu Lab and contributors).
use super::connect::{Anchors, connect};
use super::rectilinear::align;
use super::scan::{self, Failed, Outlines};
use crate::scale;
use clipper6::{ExPolygon, Point, Polyline, Polylines, SCALED_EPSILON};
use std::f64::consts::FRAC_PI_2;

#[derive(Clone, Copy, Debug)]
pub struct Lines {
    /// `_infill_direction()` of the first ones, radians.
    pub angle: f32,
    /// A point that the pattern of every layer goes through.
    pub origin: Point,
    /// Millimetres between lines at full density.
    pub spacing: f64,
    /// Of 1, for both directions.
    pub density: f32,
    pub anchors: Anchors,
}

/// `fill_surface_by_multilines()` for lines at right angles.
pub fn fill(area: &ExPolygon, lines: &Lines) -> Result<Polylines, Failed> {
    let Lines { angle, origin, spacing, density, anchors } = *lines;
    let outlines = Outlines::new(area, 0., scale(-0.5 * spacing) as f32, 0.);
    let mut out = Polylines::new();
    if outlines.contours().is_empty() {
        return Ok(out);
    }
    let step = (scale(spacing) / f64::from(density / 2.)) as i32;
    let margin = scale(spacing) as i32 + SCALED_EPSILON as i32;
    for turn in [0., FRAC_PI_2 as f32] {
        let angle = angle + turn;
        let origin = {
            let angle = f64::from(-angle);
            origin.rotated(angle.cos(), angle.sin())
        };
        // `make_fill_lines()`
        let outlines = outlines.rotated(-angle);
        let mut bounds = outlines.bounding_box();
        // Lines along the edge would only repeat it.
        let within = bounds.min.x + margin..=bounds.max.x - margin;
        let first = |v: i32, origin: i32| align(v, step, origin);
        bounds.merge_point(Point {
            x: first(bounds.min.x, origin.x),
            y: first(bounds.min.y, origin.y),
        });
        let count = ((bounds.max.x - bounds.min.x + step - 1) / step) as usize;
        let columns = scan::scan(&outlines, count, bounds.min.x, step)?;
        let (sin, cos) = (f64::from(angle).sin(), f64::from(angle).cos());
        for column in columns.iter().filter(|column| within.contains(&column.x)) {
            for low in (0..column.crossings.len()).step_by(2) {
                let ends = [low, low + 1].map(|end| column.point(end).rotated(cos, sin));
                out.push(Polyline { points: ends.into() });
            }
        }
    }
    if out.len() > 1 {
        let contours: Vec<_> = outlines.contours().iter().collect();
        out = connect(out, &contours, &area.contour.bounding_box(), spacing, anchors);
    }
    Ok(out)
}
