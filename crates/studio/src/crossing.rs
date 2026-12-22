// SPDX-License-Identifier: AGPL-3.0-only
//! Whether a line crosses itself: Bambu Studio v02.09.02.62, `EdgeGrid::Grid` of
//! src/libslic3r/EdgeGrid.cpp and `segments_intersect()` of Geometry.hpp (Prusa Research,
//! Bambu Lab and contributors).
use crate::edge_grid::passed;
use clipper6::{BoundingBox, Line, Point};
use std::collections::HashMap;

/// Largest block, in bytes, that macOS fills with zeros when it is freed.
pub(crate) const CLEARED_WHEN_FREED: usize = 1024;

/// Points as `has_intersecting_edges()` sees them. `FillFloatingConcentric` gives the grid a
/// temporary, so the cells come from the real points, but the crossings are looked for in
/// freed memory: an encoded pointer and a counter, then zeros in a small block and the old
/// points in a larger one. The result depends on the pointer only in blocks of more than 128
/// points, where Studio itself varies from run to run; the one below is arbitrary.
fn after_free(points: &[Point]) -> Vec<Point> {
    let size = std::mem::size_of_val(points);
    let mut out = points.to_vec();
    if size <= 32768 {
        let header = [Point { x: -1236917409, y: 1550255233 }, Point { x: 512, y: 0 }];
        for (point, header) in out.iter_mut().zip(header) {
            *point = header;
        }
    }
    if size <= CLEARED_WHEN_FREED {
        out.iter_mut().skip(2).for_each(|point| *point = Point::default());
    }
    out
}

/// `segments_intersect()`. Segments that only share an end do not, unless they are in line.
fn intersect(i: &Line, j: &Line) -> bool {
    let sides = |i: &Line, j: &Line| {
        let side = |p: Point| {
            let (v, w) = (i.b - i.a, p - i.a);
            (i64::from(v.x) * i64::from(w.y) - i64::from(v.y) * i64::from(w.x)).signum()
        };
        [side(j.a), side(j.b)]
    };
    let (first, second) = (sides(i, j), sides(j, i));
    let tests = [first[0] * first[1], second[0] * second[1]];
    if tests.iter().any(|&test| test > 0) {
        return false;
    }
    if tests != [0, 0] {
        return true;
    }
    let v = i.b - i.a;
    let along = |p: Point| if v.x.abs() > v.y.abs() { p.x } else { p.y };
    let range = |l: &Line| (along(l.a).min(along(l.b)), along(l.a).max(along(l.b)));
    let (i, j) = (range(i), range(j));
    first == [0, 0] && i.0 <= j.1 && j.0 <= i.1
}

/// `has_intersecting_edges()` of a grid with cells of `size`, on the points that Studio finds
/// there. Those of a closed line include its first one twice, which adds a segment without
/// length.
pub fn crosses_itself(all: &[Point], is_closed: bool, size: i32) -> bool {
    let closed = is_closed || all.first() == all.last();
    let points = if is_closed || !closed { all } else { &all[..all.len() - 1] };
    let n = points.len();
    let segments = if closed { n } else { n - 1 };
    let freed = after_free(all);
    let line = |points: &[Point], i: usize| Line::new(points[i], points[(i + 1) % n]);
    let min = BoundingBox::from_points(points).min;
    let origin = Point { x: min.x - 16, y: min.y - 16 };
    let mut cells: HashMap<_, Vec<usize>> = HashMap::new();
    for i in 0..segments {
        let Line { a, b } = line(points, i);
        for cell in passed(a - origin, b - origin, size) {
            cells.entry(cell).or_default().push(i);
        }
    }
    let neighbours = |i: usize, j: usize| (i + 1) % n == j || (j + 1) % n == i;
    let crosses = |&i: &usize, &j: &usize| {
        !neighbours(i, j) && intersect(&line(&freed, i), &line(&freed, j))
    };
    cells.values().any(|cell| {
        cell.iter().enumerate().any(|(k, i)| cell[k + 1..].iter().any(|j| crosses(i, j)))
    })
}
