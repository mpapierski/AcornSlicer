// SPDX-License-Identifier: AGPL-3.0-only
//! Contours sorted into the cells of a grid, to find what is near a point or a line: Bambu
//! Studio v02.09.02.62, src/libslic3r/EdgeGrid.{hpp,cpp} (Prusa Research, Bambu Lab and
//! contributors).
use clipper6::{BoundingBox, Point};
use std::cmp::Ordering;

/// Cells of `size` that a line passes, relative to the origin of the grid.
pub(crate) fn passed(a: Point, b: Point, size: i32) -> Vec<(i32, i32)> {
    let (mut x, mut y) = (a.x / size, a.y / size);
    let last = (b.x / size, b.y / size);
    let mut out = vec![(x, y)];
    let (dx, dy) = (i64::from((b.x - a.x).abs()), i64::from((b.y - a.y).abs()));
    let (right, up) = (a.x < b.x, a.y < b.y);
    let to_side = |v: i32, cell: i32, onwards: bool| {
        i64::from(if onwards { (cell + 1) * size - v } else { v - cell * size })
    };
    let (step_x, step_y) = (dy * i64::from(size), dx * i64::from(size));
    let mut ex = to_side(a.x, x, right) * dy;
    let mut ey = to_side(a.y, y, up) * dx;
    while (x, y) != last {
        let (across, along) = match ex.cmp(&ey) {
            Ordering::Less => (true, false),
            Ordering::Greater => (false, true),
            // A corner. Lower edges belong to the cell.
            Ordering::Equal => match (right, up) {
                (true, true) => (true, true),
                (true, false) => (true, false),
                (false, true) => (false, true),
                (false, false) => (dx > 0, dy > 0),
            },
        };
        (ex, ey) = match (across, along) {
            (true, true) => (step_x, step_y),
            (true, false) => (step_x, ey - ex),
            _ => (ex - ey, step_y),
        };
        if across {
            x += if right { 1 } else { -1 };
        }
        if along {
            y += if up { 1 } else { -1 };
        }
        out.push((x, y));
    }
    out
}

/// `EdgeGrid::Grid` over closed contours.
pub(crate) struct Grid<'a> {
    contours: Vec<&'a [Point]>,
    min: Point,
    /// Size of a cell.
    size: i32,
    columns: i32,
    rows: i32,
    /// Contour and segment of the lines in each cell, row by row.
    cells: Vec<Vec<(usize, usize)>>,
}

/// `ClosestPointResult`
#[derive(Clone, Copy, Debug)]
pub(crate) struct Closest {
    pub contour: usize,
    /// The segment, by its first point.
    pub segment: usize,
    /// How far along the segment, of 1.
    pub t: f64,
}

fn dot(a: Point, b: Point) -> i64 {
    i64::from(a.x) * i64::from(b.x) + i64::from(a.y) * i64::from(b.y)
}

impl<'a> Grid<'a> {
    /// The contours have at least two points. `bounds` may be larger than they are.
    pub fn new(contours: Vec<&'a [Point]>, mut bounds: BoundingBox, size: i32) -> Self {
        contours.iter().flat_map(|c| c.iter()).for_each(|&p| bounds.merge_point(p));
        let margin = Point { x: 16, y: 16 };
        let (min, max) = (bounds.min - margin, bounds.max + margin);
        let extent = max - min;
        let [columns, rows] = [extent.x, extent.y].map(|length| (length + size - 1) / size);
        let cells = vec![Vec::new(); (columns * rows) as usize];
        let mut out = Self { contours, min, size, columns, rows, cells };
        for contour in 0..out.contours.len() {
            for segment in 0..out.contours[contour].len() {
                let (a, b) = out.segment((contour, segment));
                for cell in out.passed(a, b) {
                    out.cells[cell].push((contour, segment));
                }
            }
        }
        out
    }

    pub fn segment(&self, (contour, segment): (usize, usize)) -> (Point, Point) {
        let points = self.contours[contour];
        (points[segment], points[(segment + 1) % points.len()])
    }

    /// `visit_cells_intersecting_line()`
    fn passed(&self, a: Point, b: Point) -> impl Iterator<Item = usize> + use<> {
        let columns = self.columns;
        let cells = passed(a - self.min, b - self.min, self.size);
        cells.into_iter().map(move |(x, y)| (y * columns + x) as usize)
    }

    /// The segments in the cells that a line passes. They may come more than once.
    pub fn along(&self, a: Point, b: Point) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.passed(a, b).flat_map(|cell| self.cells[cell].iter().copied())
    }

    /// `closest_point_signed_distance()`, without the distance.
    pub fn closest(&self, point: Point, radius: i32) -> Option<Closest> {
        let at = point - self.min;
        let last = [at.x + radius, at.y + radius];
        if last.iter().any(|&v| v < 0) {
            return None;
        }
        let last = [last[0] / self.size, last[1] / self.size];
        let last = [last[0].min(self.columns - 1), last[1].min(self.rows - 1)];
        let first = [at.x - radius, at.y - radius].map(|v| v.max(0) / self.size);
        let mut nearest = f64::from(radius);
        let mut length = 1.;
        let mut found: Option<Closest> = None;
        let rows = first[1]..=last[1];
        let cells = rows.flat_map(|y| (first[0]..=last[0]).map(move |x| (x, y)));
        for (contour, segment) in cells.flat_map(|(x, y)| &self.cells[(y * self.columns + x) as usize]) {
            let (contour, segment) = (*contour, *segment);
            let (p1, p2) = self.segment((contour, segment));
            let (v, w) = (p2 - p1, point - p1);
            let (along, squared) = (dot(v, w), dot(v, v));
            if along < 0 {
                // Closest to the first point.
                let distance = (dot(w, w) as f64).sqrt();
                if distance < nearest {
                    let points = self.contours[contour];
                    let p0 = points[(segment + points.len() - 1) % points.len()];
                    if dot(p1 - p0, w) > 0 {
                        nearest = distance;
                        found = Some(Closest { contour, segment, t: 0. });
                    }
                }
            } else if along <= squared {
                let across = i64::from(v.y) * i64::from(w.x) - i64::from(v.x) * i64::from(w.y);
                let distance = (across as f64 / (squared as f64).sqrt()).abs();
                if distance < nearest {
                    nearest = distance;
                    length = squared as f64;
                    found = Some(Closest { contour, segment, t: along as f64 });
                }
            }
        }
        found.map(|closest| Closest { t: closest.t / length, ..closest })
    }
}
