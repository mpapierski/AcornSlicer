// SPDX-License-Identifier: AGPL-3.0-only
//! Parallel lines across an area: `FillRectilinear` and `FillMonotonic` of Bambu Studio
//! v02.09.02.62, src/libslic3r/Fill/{FillBase,FillRectilinear}.cpp (Prusa Research, Bambu Lab
//! and contributors).
use super::monotonic;
use super::scan::{self, Column, Failed, Kind, LEFT, Outlines, Quality, RIGHT, Way};
use crate::{scale, unscale};
use clipper6::multi_point::{remove_duplicate_points, rotate};
use clipper6::{EPSILON, ExPolygon, Point, Polyline, Polylines, SCALED_EPSILON};
use std::f64::consts::PI;

/// How far the ends of the lines overlap the outline, of their spacing.
const OVERLAP: f32 = 0.45;

#[derive(Clone, Copy, Debug)]
pub struct Lines {
    /// `_infill_direction()`, radians.
    pub angle: f32,
    /// A point that the pattern of every layer goes through.
    pub origin: Point,
    /// Millimetres between the lines at full density.
    pub spacing: f64,
    /// Of 1.
    pub density: f32,
    /// Joins neighbouring lines along the outline.
    pub connect: bool,
    /// From left to right only.
    pub monotonic: bool,
}

/// `Fill::_infill_direction()`: that of a bridge, or 90 degrees apart on successive layers.
pub fn direction(angle: f32, bridge_angle: f64, odd: bool) -> f32 {
    let angle = if bridge_angle >= 0. {
        bridge_angle as f32
    } else {
        angle + if odd { (PI / 2.) as f32 } else { 0. }
    };
    angle + (PI / 2.) as f32
}

/// `_adjust_solid_spacing()`: widens the spacing by up to 20% so that a whole number of
/// lines fills the width.
fn stretch(width: i32, distance: i32) -> i32 {
    let room = f64::from(width) - EPSILON;
    let intervals = (room / f64::from(distance)) as i32;
    let stretched = if intervals == 0 { distance } else { (room / f64::from(intervals)) as i32 };
    if f64::from(stretched) / f64::from(distance) > 1.2 {
        f64::from(distance).mul_add(1.2, 0.5).floor() as i32
    } else {
        stretched
    }
}

/// `align_to_grid()`: down to a multiple of `spacing` from `base`.
pub(super) fn align(coordinate: i32, spacing: i32, base: i32) -> i32 {
    let v = coordinate - base;
    base + if v < 0 { (v - spacing + 1) / spacing } else { v / spacing } * spacing
}

/// `fill_surface_by_lines()`: the lines, and their spacing if it was stretched.
pub fn fill(area: &ExPolygon, lines: &Lines) -> Result<(Polylines, f64), Failed> {
    let spacing = lines.spacing;
    let mut step = (scale(spacing) / f64::from(lines.density)) as i32;
    let outlines = Outlines::new(
        area,
        -lines.angle,
        scale(-(0.5 - f64::from(OVERLAP)) * spacing) as f32,
        scale(-0.5 * spacing) as f32,
    );
    if outlines.is_empty() {
        return Ok((Polylines::new(), spacing));
    }
    let bounds = outlines.bounding_box();
    let full = lines.density > 0.9999;
    let mut x0 = bounds.min.x;
    let mut stretched = spacing;
    if full {
        step = stretch(bounds.size().x, step);
        stretched = unscale(f64::from(step));
    } else {
        let angle = f64::from(-lines.angle);
        let origin = lines.origin.rotated(angle.cos(), angle.sin());
        x0 = x0.min(align(x0, step, origin.x));
    }
    let count = ((bounds.max.x - x0 + step - 1) / step) as usize;
    if full {
        x0 += (step + SCALED_EPSILON as i32) / 2;
    }
    // `coord_t += float`.
    let x0 = x0 as f32 as i32;
    let mut columns = scan::scan(&outlines, count, x0, step)?;
    scan::link(&outlines, &mut columns, lines.connect);
    let mut out = Polylines::new();
    if lines.monotonic {
        monotonic::sweep(&outlines, &mut columns, &mut out);
    } else {
        out = traverse(&outlines, &mut columns);
    }
    for line in &mut out {
        rotate(&mut line.points, f64::from(lines.angle));
        remove_duplicate_points(&mut line.points);
    }
    Ok((out, stretched))
}

/// Whether nothing is left of a line without its repeated points.
pub(super) fn is_dot(line: &mut Polyline) -> bool {
    remove_duplicate_points(&mut line.points);
    match line.points[..] {
        [] | [_] => true,
        [a, b] => [a.x - b.x, a.y - b.y].iter().all(|d| f64::from(d.abs()) < SCALED_EPSILON),
        _ => false,
    }
}

/// `intersection_on_prev_next_vertical_line_valid()`: the crossing on the neighbouring
/// column to go on from, if the outline to it and its column are unused.
fn next_column(columns: &[Column], column: usize, at: usize, side: usize) -> Option<usize> {
    let this = &columns[column].crossings[at];
    let to = this.across(side)?;
    let others = &columns[if side == RIGHT { column + 1 } else { column - 1 }].crossings;
    let other = &others[to];
    let beyond = &others[if other.is_low() { to - 1 } else { to + 1 }];
    if beyond.is_inner() || this.links[side].quality != Quality::Valid {
        return None;
    }
    let outline_used = if side == RIGHT { this.used_right } else { other.used_right };
    let column_used = if other.is_low() { other.used_up } else { others[to - 1].used_up };
    (!outline_used && !column_used).then_some(to)
}

/// The first column with an unused part, from the left, and its end at the bottom.
fn unused(columns: &[Column]) -> Option<(usize, usize)> {
    let end = |column: &Column| {
        let crossings = &column.crossings;
        (0..crossings.len()).find(|&i| {
            let crossing = &crossings[i];
            let low = if crossing.is_low() { i } else { i.wrapping_sub(1) };
            !crossing.is_inner() && !crossings[low].used_up
        })
    };
    columns.iter().enumerate().find_map(|(i, column)| Some((i, end(column)?)))
}

/// `traverse_graph_generate_polylines()`: goes up and down the columns, and on to the next
/// one along the outline as long as that is unused.
fn traverse(outlines: &Outlines, columns: &mut [Column]) -> Polylines {
    // Chords too short to reach the inner outline are not drawn.
    for column in &mut *columns {
        for i in 1..column.crossings.len() {
            let pair = [i - 1, i].map(|i| column.crossings[i].kind);
            if pair == [Kind::OuterLow, Kind::OuterHigh] {
                column.crossings[i - 1].used_up = true;
            }
        }
    }
    let mut out = Polylines::new();
    let mut position = None;
    loop {
        let (c, mut i) = match position.take() {
            Some(position) => position,
            None => {
                let Some((c, i)) = unused(columns) else { return out };
                out.push(vec![columns[c].point(i)].into());
                (c, i)
            }
        };
        let crossings = &mut columns[c].crossings;
        let up = crossings[i].is_low();
        // Use up the column to the outer outline.
        if up {
            if crossings[i].is_inner() {
                i -= 1;
            }
            loop {
                crossings[i].used_up = true;
                i += 1;
                if crossings[i].kind == Kind::OuterHigh {
                    break;
                }
            }
        } else {
            if crossings[i].is_inner() {
                crossings[i].used_up = true;
            }
            loop {
                i -= 1;
                crossings[i].used_up = true;
                if crossings[i].kind == Kind::OuterLow {
                    break;
                }
            }
        }
        let line = |out: &mut Polylines| out.len() - 1;
        let inner = if up { i - 1 } else { i + 1 };
        if columns[c].crossings[inner].is_inner() {
            let at = columns[c].point(inner);
            let previous = next_column(columns, c, inner, LEFT);
            let next = next_column(columns, c, inner, RIGHT);
            if let Some(left) = columns[c].crossings[inner].across(LEFT) {
                columns[c - 1].crossings[left].used_right = true;
            }
            if columns[c].crossings[inner].across(RIGHT).is_some() {
                columns[c].crossings[inner].used_right = true;
            }
            let shorter = |previous: usize, next: usize| {
                outlines.length_across(columns, c, inner, next)
                    < outlines.length_across(columns, c - 1, previous, inner)
            };
            let step = match (previous, next) {
                (Some(previous), Some(next)) if shorter(previous, next) => Some((RIGHT, next)),
                (Some(previous), _) => Some((LEFT, previous)),
                (None, next) => next.map(|next| (RIGHT, next)),
            };
            if let Some((side, to)) = step {
                let i = line(&mut out);
                out[i].points.push(at);
                outlines.trace_across(&mut out[i].points, columns, [c, inner, to], side);
                position = Some((if side == RIGHT { c + 1 } else { c - 1 }, to));
                continue;
            }
            let way = if up { Way::Up } else { Way::Down };
            let crossings = &mut columns[c].crossings;
            let unused = |to: usize| !crossings[if up { to } else { to - 1 }].used_up;
            let along = crossings[inner].along(way);
            if let Some((to, quality)) = along
                && quality != Quality::Invalid
                && unused(to)
            {
                let i = line(&mut out);
                out[i].points.push(at);
                if quality == Quality::Valid {
                    let forward = crossings[inner].links[if up { LEFT } else { RIGHT }].way == way;
                    let (from, end) = (crossings[inner], crossings[to]);
                    outlines.trace(&mut out[i].points, &from, &end, at.x, forward);
                } else {
                    out.push(vec![Point { x: at.x, y: crossings[to].y }].into());
                }
                for skipped in &mut crossings[inner.min(to)..inner.max(to)] {
                    skipped.used_up = true;
                }
                crossings[inner].used_right = true;
                crossings[i_beyond(inner, up)].used_right = true;
                position = Some((c, to));
                continue;
            }
        }
        // The line ends at the outer outline.
        let last = line(&mut out);
        out[last].points.push(columns[c].point(i));
        if is_dot(&mut out[last]) {
            out.pop();
        }
    }
}

fn i_beyond(inner: usize, up: bool) -> usize {
    if up { inner + 1 } else { inner - 1 }
}
