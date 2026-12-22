// SPDX-License-Identifier: AGPL-3.0-only
//! Seeded random cases for the operation stream of `harness.cpp`, biased towards what is
//! hard for Clipper: collinear and coincident edges, duplicate points, contours that touch
//! or cross each other and themselves, horizontal edges and spikes.
use std::cell::Cell;

use clipper6::{Path, Paths, Point};

/// Name, operation code and a comment on the content of every family.
pub const FAMILIES: &[(&str, i32)] = &[
    ("clip_paths", 1),
    ("clip_tree", 2),
    ("clip_tree_z", 3),
    ("clipper_offset", 4),
    ("simplify_clean_pip", 5),
    ("std_sort", 6),
    ("offset", 20),
    ("offset2_closing_opening", 21),
    ("diff_intersection", 22),
    ("union", 23),
    ("simplify_union_paths", 24),
    ("union_pt", 25),
    ("open_paths", 26),
    ("closed_outlines", 27),
    ("offset_polylines", 28),
    ("variable_offset", 29),
    ("clip_with_bbox", 30),
    ("polygon", 40),
    ("polygon_lists", 41),
    ("line", 42),
    ("chain", 50),
    ("zpaths", 51),
];

/// `layer_chain`, whose cases come from `contours.rs`.
pub const LAYER_CHAIN: i32 = 60;

/// SplitMix64.
pub struct Rng(pub Cell<u64>);

impl Rng {
    fn next(&self) -> u64 {
        let mut z = self.0.get().wrapping_add(0x9e37_79b9_7f4a_7c15);
        self.0.set(z);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// In `0..n`.
    fn below(&self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// In `lo..=hi`.
    fn range(&self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % (hi - lo + 1) as u64) as i64
    }

    /// In `[0, 1)`.
    fn unit(&self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn chance(&self, percent: usize) -> bool {
        self.below(100) < percent
    }

    /// Log-uniform in `[lo, hi)`.
    fn log(&self, lo: f64, hi: f64) -> f64 {
        lo * (hi / lo).powf(self.unit())
    }

    fn pick<T: Copy>(&self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

/// Shapes of one case share a scale and an origin so that they interact.
struct Shapes<'a> {
    rng: &'a Rng,
    scale: f64,
    origin: Point,
    /// Everything generated so far, to be reused with small changes.
    seen: Paths,
}

fn pt(x: f64, y: f64) -> Point {
    Point {
        x: x.round() as i32,
        y: y.round() as i32,
    }
}

impl<'a> Shapes<'a> {
    fn new(rng: &'a Rng) -> Self {
        let scale = rng.log(1e2, 3e7);
        let limit = (4e7 - scale) as i64;
        let origin = if rng.chance(40) {
            Point::default()
        } else {
            let reach = rng.log(10.0, limit as f64) as i64;
            Point {
                x: rng.range(-reach, reach) as i32,
                y: rng.range(-reach, reach) as i32,
            }
        };
        Self {
            rng,
            scale,
            origin,
            seen: Vec::new(),
        }
    }

    fn offset(&self, p: Point) -> Point {
        p + self.origin
    }

    fn point(&mut self) -> Point {
        let s = self.scale;
        let p = pt(
            (self.rng.unit() * 2.0 - 1.0) * s,
            (self.rng.unit() * 2.0 - 1.0) * s,
        );
        self.offset(p)
    }

    /// A point of an earlier shape, or a random one.
    fn near_point(&mut self) -> Point {
        let points: usize = self.seen.iter().map(Vec::len).sum();
        if points == 0 || self.rng.chance(30) {
            return self.point();
        }
        let k = self.rng.below(points);
        let p = *self.seen.iter().flatten().nth(k).expect("in range");
        if self.rng.chance(60) {
            return p;
        }
        let near = pt(self.rng.range(-2, 2) as f64, self.rng.range(-2, 2) as f64);
        p + near
    }

    /// Points around a center in angular order: simple if every radius is positive.
    fn star(&mut self, center: Point, radius: f64, ccw: bool) -> Path {
        let n = 3 + self.rng.below(if self.rng.chance(10) { 90 } else { 14 });
        let rough = self.rng.pick(&[0.0, 0.0, 0.1, 0.6, 0.95]);
        let phase = self.rng.unit() * std::f64::consts::TAU;
        let mut out: Path = (0..n)
            .map(|k| {
                let a = phase + std::f64::consts::TAU * k as f64 / n as f64;
                let r = radius * (1.0 - rough * self.rng.unit());
                center + pt(a.cos() * r, a.sin() * r)
            })
            .collect();
        if !ccw {
            out.reverse();
        }
        out
    }

    /// Axis-parallel zigzag on a coarse grid; it often overlaps itself.
    fn rectilinear(&mut self) -> Path {
        let cells = 2 + self.rng.below(6) as i64;
        let step = (self.scale / cells as f64).max(1.0) as i64;
        let at = |rng: &Rng| (rng.range(-cells, cells) * step) as i32;
        let n = 2 + self.rng.below(6);
        let xs: Vec<i32> = (0..n).map(|_| at(self.rng)).collect();
        let ys: Vec<i32> = (0..n).map(|_| at(self.rng)).collect();
        let corners = (0..n).flat_map(|k| {
            [
                Point { x: xs[k], y: ys[k] },
                Point {
                    x: xs[(k + 1) % n],
                    y: ys[k],
                },
            ]
        });
        corners.map(|p| self.offset(p)).collect()
    }

    /// Random points on a coarse grid: many coincident and collinear ones.
    fn on_grid(&mut self) -> Path {
        let cells = 1 + self.rng.below(5) as i64;
        let step = (self.scale / cells as f64).max(1.0) as i64;
        let n = 3 + self.rng.below(10);
        (0..n)
            .map(|_| {
                let x = self.rng.range(-cells, cells) * step;
                let y = self.rng.range(-cells, cells) * step;
                self.offset(Point {
                    x: x as i32,
                    y: y as i32,
                })
            })
            .collect()
    }

    fn random(&mut self) -> Path {
        let n = 3 + self.rng.below(if self.rng.chance(10) { 40 } else { 9 });
        (0..n).map(|_| self.point()).collect()
    }

    fn rectangle(&mut self) -> Path {
        let (a, b) = (self.near_point(), self.near_point());
        vec![a, Point { x: b.x, y: a.y }, b, Point { x: a.x, y: b.y }]
    }

    /// An earlier shape moved a little, by its own size, or only partly.
    fn variation(&mut self) -> Option<Path> {
        if self.seen.is_empty() {
            return None;
        }
        let k = self.rng.below(self.seen.len());
        let mut out = self.seen[k].clone();
        match self.rng.below(5) {
            0 => {}
            1 => {
                let reach = self.rng.pick(&[1, 2, 10, 100]);
                for p in &mut out {
                    let (dx, dy) = (self.rng.range(-reach, reach), self.rng.range(-reach, reach));
                    *p = *p + pt(dx as f64, dy as f64);
                }
            }
            2 if out.len() > 1 => {
                // Edges of the copy coincide with those of the original.
                let v = out[self.rng.below(out.len())] - out[self.rng.below(out.len())];
                for p in &mut out {
                    *p = *p + v;
                }
            }
            3 => {
                let reach = self.scale * 0.1;
                let v = pt(
                    (self.rng.unit() - 0.5) * reach,
                    (self.rng.unit() - 0.5) * reach,
                );
                for p in &mut out {
                    *p = *p + v;
                }
            }
            _ => {
                let n = out.len();
                out.rotate_left(k % n);
            }
        }
        if self.rng.chance(30) {
            out.reverse();
        }
        Some(out)
    }

    /// Splits edges, repeats points, makes spikes and flattens edges.
    fn disturb(&mut self, path: &mut Path) {
        for _ in 0..1 + self.rng.below(4) {
            if path.is_empty() {
                return;
            }
            let k = self.rng.below(path.len());
            let (p, next) = (path[k], path[(k + 1) % path.len()]);
            match self.rng.below(6) {
                0 => path.insert(k, p),
                1 | 2 => {
                    let t = self.rng.pick(&[0.5, 0.25, 0.75, self.rng.unit()]);
                    let d = (next - p).cast();
                    path.insert(k + 1, p + pt(d.x * t, d.y * t));
                }
                3 => path[k].y = next.y,
                4 => {
                    let spike = self.near_point();
                    path.splice(k..k, [p, spike]);
                }
                _ => path[k].x = next.x,
            }
        }
    }

    fn path(&mut self) -> Path {
        let mut out = match self.rng.below(12) {
            0..=2 => {
                let (center, ccw) = (self.point(), self.rng.chance(70));
                let radius = self.scale * self.rng.log(0.02, 1.0);
                self.star(center, radius, ccw)
            }
            3 | 4 => self.rectilinear(),
            5 | 6 => self.on_grid(),
            7 => self.random(),
            8 => self.rectangle(),
            _ => self.variation().unwrap_or_else(|| self.random()),
        };
        if self.rng.chance(25) {
            self.disturb(&mut out);
        }
        self.seen.push(out.clone());
        out
    }

    fn paths(&mut self, min: usize, max: usize) -> Paths {
        (0..min + self.rng.below(max - min + 1))
            .map(|_| self.path())
            .collect()
    }

    /// Mostly valid: a star with star holes inside, sometimes with islands in them.
    fn ex(&mut self) -> Paths {
        if self.rng.chance(15) {
            return self.paths(1, 4);
        }
        let center = if self.rng.chance(50) {
            self.offset(Point::default())
        } else {
            self.point()
        };
        let radius = self.scale * self.rng.log(0.1, 1.0);
        let mut out = vec![self.star(center, radius, true)];
        if self.rng.chance(20) {
            out[0] = self.rectilinear();
        }
        for _ in 0..self.rng.below(4) {
            let a = self.rng.unit() * std::f64::consts::TAU;
            let d = radius * 0.6 * self.rng.unit();
            let hole_radius = radius * self.rng.log(0.01, 0.5);
            out.push(self.star(center + pt(a.cos() * d, a.sin() * d), hole_radius, false));
        }
        if self.rng.chance(15) {
            let k = self.rng.below(out.len());
            let mut path = std::mem::take(&mut out[k]);
            self.disturb(&mut path);
            out[k] = path;
        }
        self.seen.extend(out.iter().cloned());
        out
    }

    fn exs(&mut self, min: usize, max: usize) -> Vec<Paths> {
        (0..min + self.rng.below(max - min + 1))
            .map(|_| self.ex())
            .collect()
    }

    fn open_path(&mut self) -> Path {
        let n = if self.rng.chance(50) {
            2
        } else {
            2 + self.rng.below(12)
        };
        let mut out: Path = match self.rng.below(4) {
            0 => (0..n).map(|_| self.point()).collect(),
            1 => {
                // Hatching: vertical or horizontal line across everything.
                let (p, s) = (self.near_point(), self.scale as i32);
                let v = if self.rng.chance(50) {
                    Point { x: 0, y: s }
                } else {
                    Point { x: s, y: 0 }
                };
                vec![p - v, p + v]
            }
            2 => (0..n).map(|_| self.near_point()).collect(),
            _ => {
                let mut path = self.path();
                path.truncate(n);
                path
            }
        };
        if self.rng.chance(15) {
            self.disturb(&mut out);
        }
        out
    }

    fn open_paths(&mut self, min: usize, max: usize) -> Paths {
        (0..min + self.rng.below(max - min + 1))
            .map(|_| self.open_path())
            .collect()
    }

    fn distance(&mut self) -> f64 {
        match self.rng.below(8) {
            0 => self.rng.pick(&[0.0, 1.0, 10.0, 0.5, 42000.0]),
            1 => self.rng.log(1e-3, 10.0),
            _ => self.rng.log(1.0, self.scale * 0.7),
        }
    }

    fn delta(&mut self) -> f64 {
        let d = self.distance();
        if self.rng.chance(50) { d } else { -d }
    }

    /// Join type and miter limit, or the arc tolerance for round joins.
    fn join(&mut self) -> (i32, f64) {
        match self.rng.below(10) {
            0..=5 => (2, self.rng.pick(&[3.0, 3.0, 3.0, 1.2, 2.0, 10.0, 0.0])),
            6 | 7 => (0, self.rng.pick(&[3.0, 0.0])),
            _ => {
                let fine = self.scale * self.rng.log(1e-4, 0.1);
                (
                    1,
                    self.rng
                        .pick(&[1000.0, fine, 0.25, 3.0])
                        .max(self.scale * 1e-5),
                )
            }
        }
    }
}

#[derive(Default)]
struct Case(Vec<i32>);

impl Case {
    fn i(&mut self, v: usize) -> &mut Self {
        self.0.push(v as i32);
        self
    }

    fn b(&mut self, v: bool) -> &mut Self {
        self.i(usize::from(v))
    }

    fn f(&mut self, v: f64) -> &mut Self {
        self.0.push((v as f32).to_bits() as i32);
        self
    }

    fn d(&mut self, v: f64) -> &mut Self {
        self.0
            .extend([v.to_bits() as i32, (v.to_bits() >> 32) as i32]);
        self
    }

    fn p(&mut self, p: Point) -> &mut Self {
        self.0.extend([p.x, p.y]);
        self
    }

    fn path(&mut self, path: &[Point]) -> &mut Self {
        self.i(path.len());
        path.iter().for_each(|&p| {
            self.p(p);
        });
        self
    }

    fn paths(&mut self, paths: &[Path]) -> &mut Self {
        self.i(paths.len());
        paths.iter().for_each(|p| {
            self.path(p);
        });
        self
    }

    fn exs(&mut self, exs: &[Paths]) -> &mut Self {
        self.i(exs.len());
        exs.iter().for_each(|ex| {
            self.paths(ex);
        });
        self
    }

    fn zpaths(&mut self, rng: &Rng, paths: &[Path], base: i32) -> &mut Self {
        let per_point = rng.chance(20);
        self.i(paths.len());
        for (n, path) in paths.iter().enumerate() {
            self.i(path.len());
            for (k, p) in path.iter().enumerate() {
                self.0
                    .extend([p.x, p.y, base + if per_point { k } else { n } as i32]);
            }
        }
        self
    }
}

/// The words of a random case of the operation, starting with the operation.
pub fn case(rng: &Rng, op: i32) -> Vec<i32> {
    let mut c = Case(vec![op]);
    let mut s = Shapes::new(rng);
    match op {
        1 | 2 => {
            let fills = if s.rng.chance(50) {
                [1, 1]
            } else {
                [s.rng.below(4), s.rng.below(4)]
            };
            let (subject, clip) = (s.paths(1, 5), s.paths(0, 5));
            c.i(s.rng.below(4)).i(fills[0]).i(fills[1]);
            // Clipper leaves dangling pointers for strictly simple output with open paths.
            let open = if op == 2 && s.rng.chance(50) {
                s.open_paths(1, 4)
            } else {
                Vec::new()
            };
            let strictly_simple = open.is_empty() && s.rng.chance(30);
            c.b(s.rng.chance(25)).b(strictly_simple).b(s.rng.chance(25));
            c.paths(&subject).paths(&clip);
            if op == 2 {
                c.paths(&open);
            }
        }
        3 => {
            let fills = if s.rng.chance(70) {
                [1, 1]
            } else {
                [s.rng.below(4), s.rng.below(4)]
            };
            let subject = if s.rng.chance(60) {
                s.paths(1, 4)
            } else {
                Vec::new()
            };
            let clip = s.paths(1, 4);
            let open = if s.rng.chance(60) {
                s.open_paths(1, 4)
            } else {
                Vec::new()
            };
            let strictly_simple = open.is_empty() && s.rng.chance(40);
            c.i(s.rng.below(4)).i(fills[0]).i(fills[1]);
            c.b(s.rng.chance(20)).b(strictly_simple).b(s.rng.chance(50));
            c.zpaths(s.rng, &subject, 0)
                .zpaths(s.rng, &clip, 10)
                .zpaths(s.rng, &open, 20);
        }
        4 => {
            let (_, miter) = s.join();
            let arc = s.join().1;
            let delta = s.delta();
            let shortest = if s.rng.chance(60) {
                delta.abs() * 0.005
            } else {
                0.0
            };
            c.d(miter)
                .d(if arc == 0.0 { s.scale * 1e-3 } else { arc })
                .d(shortest);
            c.d(delta).d(s.delta());
            let closed = s.rng.chance(60);
            let n = 1 + s.rng.below(4);
            c.i(n);
            for _ in 0..n {
                let end = if closed { 0 } else { s.rng.below(5) };
                let path = if end < 2 { s.path() } else { s.open_path() };
                c.i(s.rng.below(3)).i(end).path(&path);
            }
        }
        5 => {
            let paths = s.paths(1, 4);
            let points: Path = (0..6).map(|_| s.near_point()).collect();
            let distance = s.rng.pick(&[1.415, 1.415, 0.5, 1e2, s.scale * 0.01]);
            c.i(s.rng.below(4)).d(distance).path(&points).paths(&paths);
        }
        6 => {
            let n = s.rng.below(if s.rng.chance(20) { 600 } else { 60 });
            c.i(n);
            let keys = 1 + s.rng.below(n + 2);
            let shape = s.rng.below(7);
            for k in 0..n {
                let k = match shape {
                    0..=2 => s.rng.below(keys),
                    3 => k * keys / (n + 1) + usize::from(s.rng.chance(4)),
                    4 => (n - k) * keys / (n + 1),
                    5 => k % (keys / 7 + 1),
                    _ => (k.min(n - k)) / 3,
                };
                c.i(k);
            }
        }
        20 => {
            let kind = s.rng.below(4);
            let (join, miter) = s.join();
            c.i(kind).f(s.delta()).i(join as usize).d(miter);
            match kind {
                0 => c.paths(&s.paths(1, 1)),
                1 => c.paths(&s.paths(1, 6)),
                2 => c.exs(&s.exs(1, 1)),
                _ => c.exs(&s.exs(0, 4)),
            };
        }
        21 => {
            let (join, miter) = s.join();
            let d1 = s.delta();
            let d2 = if s.rng.chance(60) { -d1 } else { s.delta() };
            c.f(d1).f(d2).i(join as usize).d(miter).exs(&s.exs(1, 4));
        }
        22 => {
            c.b(s.rng.chance(50))
                .b(s.rng.chance(50))
                .b(s.rng.chance(30));
            let (subject, clip) = (s.exs(1, 3), s.exs(0, 4));
            c.exs(&subject).exs(&clip);
        }
        23 => {
            c.i(s.rng.below(4));
            let (a, b) = (s.exs(1, 3), s.exs(0, 3));
            c.exs(&a).exs(&b);
        }
        24 => {
            c.paths(&s.paths(1, 6));
        }
        25 => {
            if s.rng.chance(40) {
                c.paths(&s.paths(1, 8));
            } else {
                // Many nested and separate loops, as in a fill made of offsets.
                let mut paths = Paths::new();
                for _ in 0..1 + s.rng.below(12) {
                    let (center, r) = (s.point(), s.scale * s.rng.log(0.02, 0.4));
                    let star = s.star(center, r, true);
                    for k in 0..1 + s.rng.below(4) {
                        let shrink = |p: &Point| {
                            let d = (*p - center).cast() * (1.0 - 0.2 * k as f64);
                            center + pt(d.x, d.y)
                        };
                        paths.push(star.iter().map(shrink).collect());
                    }
                }
                c.paths(&paths);
            }
        }
        26 => {
            let clip = s.exs(0, 3);
            c.paths(&s.open_paths(1, 8)).exs(&clip);
        }
        27 => {
            let subject = s.paths(1, 4);
            c.paths(&subject).paths(&s.paths(0, 4));
        }
        28 => {
            let (join, miter) = s.join();
            let delta = s.distance().max(1.0);
            c.f(delta)
                .i(join as usize)
                .d(miter)
                .i(s.rng.below(5))
                .paths(&s.open_paths(1, 5));
        }
        29 => {
            let outer = s.rng.chance(50);
            let ex = s.ex();
            c.d(s.rng.pick(&[2.0, 2.0, 3.0, 1.0, 5.0]))
                .b(outer)
                .paths(&ex);
            let limit = s.distance().min(1e7);
            let flat = s.rng.chance(20);
            for _ in ex.iter().flatten() {
                let d = if flat || s.rng.chance(20) {
                    limit
                } else {
                    limit * s.rng.unit()
                };
                let d = if s.rng.chance(10) { 0.0 } else { d };
                c.f(if outer { d } else { -d });
            }
        }
        30 => {
            let exs = s.exs(1, 3);
            let (a, b) = (s.near_point(), s.near_point());
            c.p(Point {
                x: a.x.min(b.x),
                y: a.y.min(b.y),
            });
            c.p(Point {
                x: a.x.max(b.x),
                y: a.y.max(b.y),
            })
            .b(s.rng.chance(30))
            .exs(&exs);
        }
        40 => {
            let path = s.path();
            let q = s.near_point();
            c.d(s.distance() * 0.1).d((s.rng.unit() - 0.5) * 12.0).p(q);
            c.i(s.rng.below(path.len())).path(&path);
        }
        41 => {
            let exs = s.exs(1, 3);
            let q = s.near_point();
            let min_area = (s.scale * s.rng.unit()).powi(2);
            c.d(s.distance() * 0.1).d(min_area).p(q).exs(&exs);
        }
        42 => {
            let n = 4 * (1 + s.rng.below(5));
            s.path();
            let points: Path = (0..n).map(|_| s.near_point()).collect();
            c.path(&points);
        }
        50 => {
            let near = s.rng.chance(50);
            let start = s.near_point();
            let max = if s.rng.chance(10) { 300 } else { 25 };
            let list = |s: &mut Shapes| -> Path {
                let grid = if s.rng.chance(40) {
                    s.on_grid()
                } else {
                    Vec::new()
                };
                s.seen.push(grid);
                (0..s.rng.below(max)).map(|_| s.near_point()).collect()
            };
            let (points, mut ends) = (list(&mut s), list(&mut s));
            ends.truncate(ends.len() / 2 * 2);
            c.b(near).p(start).path(&points).path(&ends);
            let reversible = s.rng.pick(&[100, 90, 50, 0]);
            for _ in 0..ends.len() / 2 {
                c.b(s.rng.chance(reversible));
            }
        }
        51 => {
            c.i(s.rng.below(100)).exs(&s.exs(0, 3));
        }
        _ => panic!("no generator for operation {op}"),
    }
    c.0
}
