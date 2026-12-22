// SPDX-License-Identifier: AGPL-3.0-only
//! Joins and simplifies the lines that come out of the skeleton: Bambu Studio v02.09.02.62,
//! Arachne/utils/{ExtrusionLine,PolylineStitcher} and the second half of
//! Arachne/WallToolPaths.cpp (Ultimaker, Prusa Research, Bambu Lab and contributors).
use super::grid::Grid;
use super::outline::{corner, shoelace, sqr, squared_height};
use super::{ExtrusionLine, Junction, MAX_AREA_DEVIATION, MAX_DEVIATION, MAX_RESOLUTION};
use super::{norm, scaled, squared_norm};
use crate::scale;
use clipper6::Line;

impl ExtrusionLine {
    fn length(&self) -> i64 {
        let open: i64 = self.junctions.windows(2).map(|w| norm(w[1].p - w[0].p)).sum();
        match (&self.junctions[..], self.is_closed) {
            ([first, .., last], true) => open + norm(first.p - last.p),
            _ => open,
        }
    }

    /// `shorterThan()`, which counts the way back too.
    fn is_shorter_than(&self, limit: i32) -> bool {
        let Some(mut before) = self.junctions.last() else { return true };
        let mut length = 0;
        for junction in &self.junctions {
            length += norm(before.p - junction.p);
            if length >= limit.into() {
                return false;
            }
            before = junction;
        }
        true
    }

    /// `simplify()`: like that of the outline, but both ends stay, and points on a straight
    /// line stay if the area would change too much.
    fn simplify(&mut self) {
        let old = &self.junctions;
        let n = old.len();
        if n <= if self.is_closed { 3 } else { 2 } {
            return;
        }
        let mut out = vec![old[0]];
        let mut before = [old[0]; 2];
        let mut removed = shoelace(old[0].p, old[1].p);
        for i in 1..n - 1 {
            let mut current = old[i];
            let next = old[i + 1];
            let previous = before[1];
            let removed_next = shoelace(current.p, next.p);
            removed += removed_next;
            let length2 = squared_norm(current.p - previous.p);
            if length2 < scaled(0.025).into() {
                continue;
            }
            let base2 = squared_norm(next.p - previous.p);
            if base2 == 0 {
                continue;
            }
            let height2 = squared_height(removed + shoelace(next.p, previous.p), base2);
            let off = || Line::new(previous.p, next.p).distance_to_infinite_squared(current.p).sqrt();
            if height2 <= scaled(0.001).into()
                && off() <= scale(0.001)
                && area_error(previous, current, next) <= MAX_AREA_DEVIATION
            {
                continue;
            }
            if length2 < sqr(MAX_RESOLUTION) && height2 <= sqr(MAX_DEVIATION) {
                if squared_norm(current.p - next.p) <= 4 * sqr(MAX_RESOLUTION) {
                    continue;
                }
                if let Some(p) = corner(before.map(|j| j.p), current.p, next.p) {
                    current.p = p;
                    if out.pop().is_some() {
                        before[1] = before[0];
                    }
                }
            }
            removed = removed_next;
            before = [before[1], current];
            out.push(current);
        }
        out.push(old[n - 1]);
        self.junctions = out;
    }
}

/// `calculateExtrusionAreaDeviationError()` of leaving out `b`.
fn area_error(a: Junction, b: Junction, c: Junction) -> i64 {
    let (ab, bc) = (norm(b.p - a.p), norm(c.p - b.p));
    let difference = (b.w - a.w).abs().max((c.w - b.w).abs());
    if difference > 1 {
        let (first, second) = (i64::from((a.w + b.w) / 2), i64::from((b.w + c.w) / 2));
        let width = (ab * first + bc * second).checked_div(norm(c.p - a.p)).unwrap_or(0) as i32;
        (first - i64::from(width)).abs() * ab + (second - i64::from(width)).abs() * bc
    } else {
        i64::from(difference) * if ab > bc { bc } else { ab }
    }
}

/// End of a line in the grid.
#[derive(Clone, Copy)]
struct End {
    line: usize,
    first: bool,
}

/// `PolylineStitcher::stitch()`: the lines that stay open, then the closed ones. Only odd
/// lines may be reversed.
fn stitch(lines: &[ExtrusionLine], max: i32) -> [Vec<ExtrusionLine>; 2] {
    let snap = scaled(0.01);
    let snap2 = sqr(snap);
    let mut grid = Grid::new(max);
    for (line, l) in lines.iter().enumerate() {
        if let [first, .., last] = l.junctions[..] {
            grid.insert(first.p, End { line, first: true });
            grid.insert(last.p, End { line, first: false });
        }
    }
    let point = |end: End| {
        let junctions = &lines[end.line].junctions;
        junctions[if end.first { 0 } else { junctions.len() - 1 }].p
    };
    let mut done = vec![false; lines.len()];
    let [mut open, mut closed] = [Vec::new(), Vec::new()];
    for (i, line) in lines.iter().enumerate() {
        if done[i] || line.junctions.is_empty() {
            continue;
        }
        done[i] = true;
        let mut should_close = line.is_odd;
        let mut chain = line.clone();
        let mut closes = false;
        for backwards in [false, true] {
            if backwards {
                chain.junctions.reverse();
            }
            let mut length = chain.length();
            let mut joint = None;
            loop {
                let from = chain.junctions[chain.junctions.len() - 1].p;
                let start = chain.junctions[0].p;
                let joint_behind = joint.filter(|&j| squared_norm(from - j) >= snap2);
                let mut closest = None;
                let mut closest_distance = i32::MAX;
                for &end in grid.near(from, max) {
                    let p = point(end);
                    let mut distance = norm(p - from) as i32;
                    if distance > max {
                        continue;
                    }
                    let closing = squared_norm(p - start) < snap2;
                    if closing {
                        let too_small = length + i64::from(distance) < i64::from(3 * max);
                        if too_small || chain.junctions.len() <= 2 {
                            continue;
                        }
                        distance += if should_close { -scaled(0.01) } else { scaled(0.01) };
                    } else if done[end.line] {
                        continue;
                    }
                    if joint_behind.is_some_and(|j| squared_norm(p - j) < snap2) {
                        continue;
                    }
                    let other = &lines[end.line];
                    let reversed = end.first == backwards;
                    if (reversed && !other.is_odd) || other.is_odd != chain.is_odd {
                        continue;
                    }
                    if distance < closest_distance {
                        closest_distance = distance;
                        closest = Some(end);
                        closes = closing;
                    }
                    if distance < snap {
                        break;
                    }
                }
                let Some(end) = closest.filter(|_| !closes) else { break };
                let p = point(end);
                let skip = usize::from((norm(from - p) as i32) < snap);
                joint = Some(p);
                let old = chain.junctions.len();
                let other = &lines[end.line].junctions;
                if end.first {
                    chain.junctions.extend(other.iter().skip(skip));
                } else {
                    chain.junctions.extend(other.iter().rev().skip(skip));
                }
                length += chain.junctions[old - 1..]
                    .windows(2)
                    .map(|w| norm(w[1].p - w[0].p))
                    .sum::<i64>();
                should_close &= !lines[end.line].is_odd;
                done[end.line] = true;
            }
            if closes {
                if backwards {
                    chain.junctions.reverse();
                }
                break;
            }
        }
        if closes {
            closed.push(chain);
        } else {
            if !line.is_odd {
                chain.junctions.reverse();
            }
            open.push(chain);
        }
    }
    [open, closed]
}

/// `stitchToolPaths()`.
fn stitched(lines: &[ExtrusionLine], bead_width: i32) -> Vec<ExtrusionLine> {
    let max = bead_width - 1;
    let [mut out, closed] = stitch(lines, max);
    for mut line in closed {
        let (first, last) = (line.junctions[0], line.junctions[line.junctions.len() - 1]);
        if first.p != last.p && (last.p - first.p).cast().norm() < f64::from(max) {
            line.junctions.push(first);
        }
        line.is_closed = true;
        out.push(line);
    }
    out
}

/// `removeSmallLines()`: the last line takes the place of a removed one.
fn remove_small(lines: &mut Vec<ExtrusionLine>) {
    let mut i = 0;
    while let Some(line) = lines.get(i) {
        let width = line.junctions.iter().map(|j| j.w).min().unwrap_or(i32::MAX);
        if line.is_odd && !line.is_closed && line.is_shorter_than(width / 2) {
            lines.swap_remove(i);
        } else {
            i += 1;
        }
    }
}

/// The second half of `WallToolPaths::generate()`, for the lines of each inset.
pub(super) fn finish(insets: Vec<Vec<ExtrusionLine>>, bead_width: i32) -> Vec<Vec<ExtrusionLine>> {
    let mut out: Vec<_> = insets.iter().map(|lines| stitched(lines, bead_width)).collect();
    out.iter_mut().for_each(remove_small);
    // `separateOutInnerContour()`: beads of no width only mark a contour. The last line tells.
    let mut marker = false;
    out.retain(|lines| {
        if let Some(junction) = lines.iter().rev().find_map(|line| line.junctions.first()) {
            marker = matches!(junction.w, 0 | 1);
        }
        !lines.is_empty() && !marker
    });
    out.iter_mut().flatten().for_each(ExtrusionLine::simplify);
    out
}
