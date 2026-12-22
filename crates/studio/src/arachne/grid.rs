// SPDX-License-Identifier: AGPL-3.0-only
//! Hashed square cells: Bambu Studio v02.09.02.62, Arachne/utils/{SquareGrid,Sparse*Grid}
//! (Ultimaker, Prusa Research, Bambu Lab and contributors).
use clipper6::Point;
use std::collections::HashMap;

/// `SparseGrid`: elements of a cell keep the order of their insertion.
pub struct Grid<T> {
    size: i32,
    cells: HashMap<Point, Vec<T>>,
}

fn sign(v: i64) -> i32 {
    if v >= 0 { 1 } else { -1 }
}

impl<T: Copy> Grid<T> {
    pub fn new(size: i32) -> Self {
        Self { size, cells: HashMap::new() }
    }

    /// Truncates, which makes the cells at zero twice as large.
    fn coordinate(&self, v: i64) -> i32 {
        (v / i64::from(self.size)) as i32
    }

    fn cell(&self, p: Point) -> Point {
        Point { x: self.coordinate(p.x.into()), y: self.coordinate(p.y.into()) }
    }

    fn put(&mut self, cell: Point, element: T) {
        self.cells.entry(cell).or_default().push(element);
    }

    /// `SparsePointGrid::insert()`.
    pub fn insert(&mut self, at: Point, element: T) {
        self.put(self.cell(at), element);
    }

    /// `SparseLineGrid::insert()`: into all cells that the line crosses, and some more.
    pub fn insert_line(&mut self, a: Point, b: Point, element: T) {
        let (a, b) = if b.x < a.x { (b, a) } else { (a, b) };
        let (first, last) = (self.cell(a), self.cell(b));
        let dy = i64::from(b.y - a.y);
        let step = sign(dy);
        let mut from = first.x;
        let mut y = first.y;
        while y * step <= last.y * step {
            let onwards = sign(y.into()) == step || y == 0;
            let next_y = (y + if onwards { step } else { 0 }) * self.size;
            let to = if dy == 0 {
                last.x
            } else {
                let area = i64::from(b.x - a.x) * i64::from(next_y - a.y);
                let x = i64::from(a.x) + area / dy;
                let to = self.coordinate(x + i64::from(x < 0 && area % dy != 0));
                if to < first.x { from } else { to }
            };
            for x in from..=to {
                let cell = Point { x, y };
                self.put(cell, element);
                if cell == last {
                    return;
                }
            }
            from = to;
            y += step;
        }
    }

    /// `processNearby()`: all elements of the cells within `radius`.
    pub fn near(&self, p: Point, radius: i32) -> impl Iterator<Item = &T> {
        let min = self.cell(Point { x: p.x - radius, y: p.y - radius });
        let max = self.cell(Point { x: p.x + radius, y: p.y + radius });
        (min.y..=max.y)
            .flat_map(move |y| (min.x..=max.x).map(move |x| Point { x, y }))
            .filter_map(|cell| self.cells.get(&cell))
            .flatten()
    }
}
