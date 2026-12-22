// SPDX-License-Identifier: AGPL-3.0-only
//! Order of lines from the outline inwards: Bambu Studio v02.09.02.62,
//! `WallToolPaths::getRegionOrder()` and `toplogic_sort_extruisons()` of
//! Fill/FillFloatingConcentric.cpp (Ultimaker, Prusa Research, Bambu Lab and contributors).
use super::grid::Grid;
use super::{ExtrusionLine, is_shorter};
use clipper6::Point;
use clipper6::sort::std_sort;
use std::collections::HashSet;

/// `diagonal_extension`: how much farther apart the points of neighbours may be.
const DIAGONAL: f32 = 1.9;

/// Pairs of neighbouring lines of which the first one has to come before the second.
fn constraints(lines: &[ExtrusionLine]) -> HashSet<(usize, usize)> {
    let mut out = HashSet::new();
    let widths = lines.iter().flat_map(|line| line.junctions.iter().map(|j| j.w));
    let max_width = widths.max().unwrap_or(0).max(0);
    if max_width == 0 {
        return out;
    }
    let radius = (max_width as f32 * DIAGONAL) as i32;
    let mut grid = Grid::new(radius);
    let points = || {
        lines.iter().enumerate().flat_map(|(i, line)| line.junctions.iter().map(move |&j| (i, j)))
    };
    points().for_each(|(i, junction)| grid.insert(junction.p, (i, junction)));
    for (i, here) in points() {
        for &(j, near) in grid.near(here.p, radius) {
            let (a, b) = (&lines[i], &lines[j]);
            if i == j || a.inset.abs_diff(b.inset) != 1 {
                continue;
            }
            let reach = (((here.w + near.w) / 2) as f32 * DIAGONAL) as i32;
            if !is_shorter(here.p - near.p, reach) {
                continue;
            }
            let (outer, inner) = if a.inset < b.inset { (i, j) } else { (j, i) };
            // Odd lines only wait for the even ones around them.
            if !lines[outer].is_odd {
                out.insert((outer, inner));
            }
        }
    }
    out
}

/// The next line is the closest one of those that do not have to wait.
pub fn outside_in(lines: &[ExtrusionLine]) -> Vec<usize> {
    let constraints = constraints(lines);
    let mut waiting = vec![0; lines.len()];
    constraints.iter().for_each(|&(_, after)| waiting[after] += 1);
    let mut left = vec![true; lines.len()];
    let start = lines.first().and_then(|line| line.junctions.first());
    let mut position = start.map_or(Point::default(), |junction| junction.p);
    let mut out = Vec::new();
    while out.len() < lines.len() {
        let mut candidates: Vec<_> =
            (0..lines.len()).filter(|&i| left[i] && waiting[i] == 0).collect();
        std_sort(&mut candidates, |&a, &b| !lines[a].is_closed && lines[b].is_closed);
        let mut best = 0;
        let mut best_distance = f64::MAX;
        let mut best_is_closed = false;
        for i in candidates {
            let line = &lines[i];
            let distance = line.junctions.first().map(|j| (position - j.p).cast().norm());
            let Some(distance) = distance else {
                if best_distance == f64::MAX {
                    best = i;
                    best_is_closed = line.is_closed;
                }
                continue;
            };
            let preferred = line.is_closed || best_distance != f64::MAX || !best_is_closed;
            if distance < best_distance && preferred {
                best = i;
                best_distance = distance;
                best_is_closed = line.is_closed;
            }
        }
        out.push(best);
        left[best] = false;
        for &(before, after) in &constraints {
            if before == best {
                waiting[after] -= 1;
            }
        }
        let line = &lines[best];
        let end = if line.is_closed { line.junctions.first() } else { line.junctions.last() };
        position = end.map_or(position, |junction| junction.p);
    }
    out
}
