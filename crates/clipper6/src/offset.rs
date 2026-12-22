// SPDX-License-Identifier: AGPL-3.0-only
//! `ClipperOffset` of Clipper 6 as modified for libslic3r: Bambu Studio v02.09.02.62,
//! src/clipper/clipper.cpp (Angus Johnson, Boost Software License 1.0; Prusa Research;
//! Bambu Lab). `ShortestEdgeLength` is Studio's addition. Trigonometry goes through the
//! platform's libm, as in Studio.
use crate::clipper::{ClipType, Clipper, IntRect, Path, Paths, PolyFillType, PolyType};
use crate::clipper::{orientation, round};
use crate::point::Point;
use crate::polytree::PolyTree;
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JoinType {
    Square,
    Round,
    Miter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EndType {
    ClosedPolygon,
    ClosedLine,
    OpenButt,
    OpenSquare,
    OpenRound,
}

const TWO_PI: f64 = PI * 2.;
const DEF_ARC_TOLERANCE: f64 = 0.25;
const TOLERANCE: f64 = 1.0e-20;

struct OffsetNode {
    contour: Path,
    join_type: JoinType,
    end_type: EndType,
}

type DoublePoint = [f64; 2];

pub struct ClipperOffset {
    pub miter_limit: f64,
    pub arc_tolerance: f64,
    /// Input edges shorter than this are dropped, zero drops exact duplicates only.
    pub shortest_edge_length: f64,

    dest_polys: Paths,
    src_poly: Path,
    dest_poly: Path,
    normals: Vec<DoublePoint>,
    delta: f64,
    sin_a: f64,
    sin: f64,
    cos: f64,
    miter_lim: f64,
    steps_per_rad: f64,
    /// Indices of the lowest contour and of its lowest point.
    lowest: Option<(usize, usize)>,
    poly_nodes: Vec<OffsetNode>,
}

impl Default for ClipperOffset {
    fn default() -> Self {
        Self::new(2., 0.25, 0.)
    }
}

fn get_unit_normal(pt1: Point, pt2: Point) -> DoublePoint {
    if pt1 == pt2 {
        return [0., 0.];
    }
    let mut dx = f64::from(pt2.x.wrapping_sub(pt1.x));
    let mut dy = f64::from(pt2.y.wrapping_sub(pt1.y));
    let f = 1.0 / dx.mul_add(dx, dy * dy).sqrt();
    dx *= f;
    dy *= f;
    [dy, -dx]
}

/// `src + normal * delta`, rounded per coordinate. Past 32 bits the C++ is undefined.
/// clang converts both coordinates at once to 64 bits and keeps the low halves, so these
/// points wrap where `round` saturates.
#[inline]
fn shifted(src: Point, x: f64, y: f64, delta: f64) -> Point {
    let wrap = |v: f64| (if v < 0. { v - 0.5 } else { v + 0.5 }) as i64 as i32;
    Point {
        x: wrap(x.mul_add(delta, f64::from(src.x))),
        y: wrap(y.mul_add(delta, f64::from(src.y))),
    }
}

/// Whether `a` counts as a repetition of `b`.
fn same_point(a: Point, b: Point, shortest_edge_length2: Option<f64>) -> bool {
    match shortest_edge_length2 {
        None => a == b,
        Some(limit) => {
            let dx = f64::from(a.x.wrapping_sub(b.x));
            let dy = f64::from(a.y.wrapping_sub(b.y));
            dx.mul_add(dx, dy * dy) < limit
        }
    }
}

/// The rectangle that turns a negative offset into the holes of its complement.
pub(crate) fn outer_rectangle(r: IntRect) -> [Point; 4] {
    let (left, right) = (r.left.wrapping_sub(10), r.right.wrapping_add(10));
    let (top, bottom) = (r.top.wrapping_sub(10), r.bottom.wrapping_add(10));
    [
        Point { x: left, y: bottom },
        Point {
            x: right,
            y: bottom,
        },
        Point { x: right, y: top },
        Point { x: left, y: top },
    ]
}

impl ClipperOffset {
    pub fn new(miter_limit: f64, round_precision: f64, shortest_edge_length: f64) -> Self {
        Self {
            miter_limit,
            arc_tolerance: round_precision,
            shortest_edge_length,
            dest_polys: Vec::new(),
            src_poly: Vec::new(),
            dest_poly: Vec::new(),
            normals: Vec::new(),
            delta: 0.,
            sin_a: 0.,
            sin: 0.,
            cos: 0.,
            miter_lim: 0.,
            steps_per_rad: 0.,
            lowest: None,
            poly_nodes: Vec::new(),
        }
    }

    pub fn clear(&mut self) {
        self.poly_nodes.clear();
        self.lowest = None;
    }

    pub fn add_path(&mut self, path: &[Point], join_type: JoinType, end_type: EndType) {
        let Some(&first) = path.first() else { return };
        let mut cnt = path.len();
        // Strip duplicate points from path and also get index to the lowest point.
        let limit = (self.shortest_edge_length > 0.)
            .then_some(self.shortest_edge_length * self.shortest_edge_length);
        if matches!(end_type, EndType::ClosedLine | EndType::ClosedPolygon) {
            while cnt > 1 && same_point(path[cnt - 1], first, limit) {
                cnt -= 1;
            }
        }
        let mut contour = Vec::with_capacity(cnt);
        contour.push(first);
        let mut last = first;
        let mut k = 0;
        for &pt in &path[1..cnt] {
            if same_point(pt, last, limit) {
                continue;
            }
            last = pt;
            contour.push(pt);
            let low: Point = contour[k];
            if pt.y > low.y || (pt.y == low.y && pt.x < low.x) {
                k = contour.len() - 1;
            }
        }
        if end_type == EndType::ClosedPolygon && contour.len() < 3 {
            return;
        }
        let low = contour[k];
        self.poly_nodes.push(OffsetNode {
            contour,
            join_type,
            end_type,
        });

        // If this path's lowest pt is lower than all the others then update lowest.
        if end_type != EndType::ClosedPolygon {
            return;
        }
        let is_lowest = self.lowest.is_none_or(|(node, point)| {
            let ip = self.poly_nodes[node].contour[point];
            low.y > ip.y || (low.y == ip.y && low.x < ip.x)
        });
        if is_lowest {
            self.lowest = Some((self.poly_nodes.len() - 1, k));
        }
    }

    pub fn add_paths<'p>(
        &mut self,
        paths: impl IntoIterator<Item = &'p [Point]>,
        join_type: JoinType,
        end_type: EndType,
    ) {
        for path in paths {
            self.add_path(path, join_type, end_type);
        }
    }

    /// Fixes orientations of all closed paths if the orientation of the closed path with
    /// the lowermost vertex is wrong. The contours stay reversed, so a second `execute`
    /// sees them corrected.
    fn fix_orientations(&mut self) {
        let wrong = self
            .lowest
            .is_some_and(|(node, _)| !orientation(&self.poly_nodes[node].contour));
        for node in &mut self.poly_nodes {
            let reverse = match node.end_type {
                EndType::ClosedPolygon => wrong,
                EndType::ClosedLine => orientation(&node.contour) == wrong,
                _ => false,
            };
            if reverse {
                node.contour.reverse();
            }
        }
    }

    /// Cleans up the 'corners' of the raw offset with a union.
    fn clean_up(&mut self, delta: f64, run: impl FnOnce(&mut Clipper, PolyFillType)) {
        self.fix_orientations();
        self.do_offset(delta);
        let mut clpr = Clipper::new();
        clpr.add_paths(
            self.dest_polys.iter().map(Vec::as_slice),
            PolyType::Subject,
            true,
        );
        if delta > 0. {
            run(&mut clpr, PolyFillType::Positive);
        } else {
            let outer = outer_rectangle(clpr.get_bounds());
            clpr.add_path(&outer, PolyType::Subject, true);
            clpr.reverse_solution(true);
            run(&mut clpr, PolyFillType::Negative);
        }
    }

    pub fn execute(&mut self, solution: &mut Paths, delta: f64) {
        solution.clear();
        self.clean_up(delta, |clpr, fill| {
            clpr.execute(ClipType::Union, solution, fill, fill);
        });
        if delta <= 0. && !solution.is_empty() {
            solution.remove(0);
        }
    }

    pub fn execute_tree(&mut self, solution: &mut PolyTree, delta: f64) {
        solution.clear();
        self.clean_up(delta, |clpr, fill| {
            clpr.execute_tree(ClipType::Union, solution, fill, fill);
        });
        if delta <= 0. {
            solution.remove_outermost_polygon();
        }
    }

    fn do_offset(&mut self, delta: f64) {
        self.dest_polys.clear();
        self.delta = delta;

        // If zero offset, just copy any CLOSED polygons and return.
        if delta > -TOLERANCE && delta < TOLERANCE {
            let closed = self
                .poly_nodes
                .iter()
                .filter(|n| n.end_type == EndType::ClosedPolygon);
            self.dest_polys
                .extend(closed.map(|node| node.contour.clone()));
            return;
        }

        // See offset_triginometry3.svg in the documentation folder.
        self.miter_lim = if self.miter_limit > 2. {
            2. / (self.miter_limit * self.miter_limit)
        } else {
            0.5
        };
        let y = if self.arc_tolerance <= 0.0 {
            DEF_ARC_TOLERANCE
        } else if self.arc_tolerance > delta.abs() * DEF_ARC_TOLERANCE {
            delta.abs() * DEF_ARC_TOLERANCE
        } else {
            self.arc_tolerance
        };
        // See offset_triginometry2.svg in the documentation folder.
        let mut steps = PI / (1. - y / delta.abs()).acos();
        if steps > delta.abs() * PI {
            steps = delta.abs() * PI; // ie excessive precision check
        }
        self.sin = (TWO_PI / steps).sin();
        self.cos = (TWO_PI / steps).cos();
        self.steps_per_rad = steps / TWO_PI;
        if delta < 0.0 {
            self.sin = -self.sin;
        }

        self.dest_polys.reserve(self.poly_nodes.len() * 2);
        for i in 0..self.poly_nodes.len() {
            let OffsetNode {
                ref contour,
                join_type,
                end_type,
            } = self.poly_nodes[i];
            let len = contour.len();
            if len == 0 || (delta <= 0. && (len < 3 || end_type != EndType::ClosedPolygon)) {
                continue;
            }
            self.src_poly.clone_from(contour);
            self.dest_poly.clear();
            if len == 1 {
                self.offset_single_point(join_type, steps);
                self.dest_polys.push(self.dest_poly.clone());
                continue;
            }

            self.normals.clear();
            for pair in self.src_poly.windows(2) {
                self.normals.push(get_unit_normal(pair[0], pair[1]));
            }
            if matches!(end_type, EndType::ClosedLine | EndType::ClosedPolygon) {
                self.normals
                    .push(get_unit_normal(self.src_poly[len - 1], self.src_poly[0]));
            } else {
                self.normals.push(self.normals[len - 2]);
            }

            match end_type {
                EndType::ClosedPolygon => {
                    let mut k = len - 1;
                    for j in 0..len {
                        self.offset_point(j, &mut k, join_type);
                    }
                }
                EndType::ClosedLine => {
                    let mut k = len - 1;
                    for j in 0..len {
                        self.offset_point(j, &mut k, join_type);
                    }
                    self.dest_polys.push(self.dest_poly.clone());
                    self.dest_poly.clear();
                    let n = self.normals[len - 1];
                    self.reverse_normals(n);
                    k = 0;
                    for j in (0..len).rev() {
                        self.offset_point(j, &mut k, join_type);
                    }
                }
                _ => self.offset_open(join_type, end_type),
            }
            self.dest_polys.push(self.dest_poly.clone());
        }
    }

    fn offset_single_point(&mut self, join_type: JoinType, steps: f64) {
        let src = self.src_poly[0];
        if join_type == JoinType::Round {
            let (mut x, mut y) = (1.0, 0.0);
            let mut j = 1;
            while f64::from(j) <= steps {
                self.dest_poly.push(shifted(src, x, y, self.delta));
                (x, y) = self.rotated(x, y);
                j += 1;
            }
        } else {
            for [x, y] in [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]] {
                self.dest_poly.push(shifted(src, x, y, self.delta));
            }
        }
    }

    /// Normals for walking the source backwards; `first` is the old normal of point 0.
    fn reverse_normals(&mut self, first: DoublePoint) {
        for j in (1..self.normals.len()).rev() {
            let [x, y] = self.normals[j - 1];
            self.normals[j] = [-x, -y];
        }
        self.normals[0] = [-first[0], -first[1]];
    }

    fn offset_open(&mut self, join_type: JoinType, end_type: EndType) {
        let len = self.src_poly.len();
        let mut k = 0;
        for j in 1..len - 1 {
            self.offset_point(j, &mut k, join_type);
        }
        let j = len - 1;
        let [x, y] = self.normals[j];
        if end_type == EndType::OpenButt {
            self.dest_poly
                .push(shifted(self.src_poly[j], x, y, self.delta));
            self.dest_poly
                .push(shifted(self.src_poly[j], -x, -y, self.delta));
        } else {
            self.normals[j] = [-x, -y];
            self.cap(j, len - 2, end_type);
        }

        for j in (1..len).rev() {
            let [x, y] = self.normals[j - 1];
            self.normals[j] = [-x, -y];
        }
        let [x, y] = self.normals[1];
        self.normals[0] = [-x, -y];

        k = len - 1;
        for j in (1..len - 1).rev() {
            self.offset_point(j, &mut k, join_type);
        }
        if end_type == EndType::OpenButt {
            let [x, y] = self.normals[0];
            self.dest_poly
                .push(shifted(self.src_poly[0], -x, -y, self.delta));
            self.dest_poly
                .push(shifted(self.src_poly[0], x, y, self.delta));
        } else {
            self.cap(0, 1, end_type);
        }
    }

    fn cap(&mut self, j: usize, k: usize, end_type: EndType) {
        self.sin_a = 0.;
        if end_type == EndType::OpenSquare {
            self.do_square(j, k);
        } else {
            self.do_round(j, k);
        }
    }

    fn offset_point(&mut self, j: usize, k: &mut usize, join_type: JoinType) {
        let ([kx, ky], [jx, jy]) = (self.normals[*k], self.normals[j]);
        let src = self.src_poly[j];
        // cross product
        self.sin_a = kx.mul_add(jy, -(jx * ky));
        if (self.sin_a * self.delta).abs() < 1.0 {
            // dot product
            let cos_a = kx.mul_add(jx, jy * ky);
            if cos_a > 0. {
                // angle => 0 degrees; k stays where it was
                self.dest_poly.push(shifted(src, kx, ky, self.delta));
                return;
            }
            // else angle => 180 degrees
        } else {
            self.sin_a = self.sin_a.clamp(-1.0, 1.0);
        }

        if self.sin_a * self.delta < 0. {
            self.dest_poly.push(shifted(src, kx, ky, self.delta));
            self.dest_poly.push(src);
            self.dest_poly.push(shifted(src, jx, jy, self.delta));
        } else {
            match join_type {
                JoinType::Miter => {
                    let r = 1. + jx.mul_add(kx, jy * ky);
                    if r >= self.miter_lim {
                        self.do_miter(j, *k, r);
                    } else {
                        self.do_square(j, *k);
                    }
                }
                JoinType::Square => self.do_square(j, *k),
                JoinType::Round => self.do_round(j, *k),
            }
        }
        *k = j;
    }

    fn turn_angle(&self, j: usize, k: usize) -> f64 {
        let ([kx, ky], [jx, jy]) = (self.normals[k], self.normals[j]);
        self.sin_a.atan2(kx.mul_add(jx, ky * jy))
    }

    fn do_square(&mut self, j: usize, k: usize) {
        let dx = (self.turn_angle(j, k) / 4.).tan();
        let ([kx, ky], [jx, jy]) = (self.normals[k], self.normals[j]);
        let src = self.src_poly[j];
        let (x1, y1) = ((-ky).mul_add(dx, kx), kx.mul_add(dx, ky));
        let (x2, y2) = (jy.mul_add(dx, jx), (-jx).mul_add(dx, jy));
        self.dest_poly.push(shifted(src, x1, y1, self.delta));
        self.dest_poly.push(shifted(src, x2, y2, self.delta));
    }

    fn do_miter(&mut self, j: usize, k: usize, r: f64) {
        let q = self.delta / r;
        let ([kx, ky], [jx, jy]) = (self.normals[k], self.normals[j]);
        self.dest_poly
            .push(shifted(self.src_poly[j], kx + jx, ky + jy, q));
    }

    fn rotated(&self, x: f64, y: f64) -> (f64, f64) {
        (
            x.mul_add(self.cos, -(self.sin * y)),
            x.mul_add(self.sin, y * self.cos),
        )
    }

    fn do_round(&mut self, j: usize, k: usize) {
        let a = self.turn_angle(j, k);
        let steps = round(self.steps_per_rad * a.abs()).max(1);
        let src = self.src_poly[j];
        let [mut x, mut y] = self.normals[k];
        for _ in 0..steps {
            self.dest_poly.push(shifted(src, x, y, self.delta));
            (x, y) = self.rotated(x, y);
        }
        let [x, y] = self.normals[j];
        self.dest_poly.push(shifted(src, x, y, self.delta));
    }
}
