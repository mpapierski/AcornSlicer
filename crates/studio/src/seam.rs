// SPDX-License-Identifier: AGPL-3.0-only
//! Where loops start: Bambu Studio v02.09.02.62, src/libslic3r/GCode/SeamPlacer.{hpp,cpp}
//! (Prusa Research, Bambu Lab and contributors). Painted seams, scarf seams and joins of
//! several materials are left out.
//!
//! Positions are millimetres in single precision, as in Studio.
use crate::aabb_lines::LineTree;
use crate::extrusion::{Collection, Entity, Loop, Role};
use crate::{scale, unscale};
use clipper6::point::{Vec2d, cross2};
use clipper6::{EPSILON, ExPolygon, Point, Polygon};
use std::hash::{Hash, Hasher};

mod align;
mod spline;
mod tree;
mod visibility;

use tree::PointTree;
pub use visibility::{Sample, Visibility};

pub type Point3 = [f32; 3];

/// `overhang_angle_threshold`
const OVERHANG_ANGLE: f32 = 45. * std::f32::consts::PI / 180.;
/// `seam_align_score_tolerance`
const SCORE_TOLERANCE: f32 = 0.3;

/// `SeamPosition`: which start of a wall is best.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Position {
    /// Out of sight and in corners, lined up with those of the layers around.
    Aligned,
    /// As far back as possible, lined up as well.
    Rear,
    /// As for `Aligned`, but close to the nozzle, wherever it comes from.
    Nearest,
    /// Anywhere without an overhang.
    Random,
}

fn sub(a: Point3, b: Point3) -> Point3 {
    std::array::from_fn(|i| a[i] - b[i])
}

/// Eigen adds the products of three-vectors from the end.
fn dot(a: Point3, b: Point3) -> f32 {
    a[0] * b[0] + (a[1] * b[1] + a[2] * b[2])
}

fn norm(a: Point3) -> f32 {
    dot(a, a).sqrt()
}

fn normalized(a: Point3) -> Point3 {
    let squared = dot(a, a);
    if squared > 0. { a.map(|v| v / squared.sqrt()) } else { a }
}

/// A corner of an outer wall, or the middle of a long side: `SeamCandidate`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub position: Point3,
    /// Index into the walls of the layer.
    pub wall: usize,
    /// Turn to the left, in radians.
    pub angle: f32,
    /// From 0 for hidden to 1 for seen from everywhere.
    pub visibility: f32,
    /// In millimetres, zero if the wall is supported.
    pub overhang: f32,
    /// `extra_overhang_point`: how far a point within 1 mm hangs over, less with the distance.
    pub near_overhang: f32,
}

impl Hash for Candidate {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { position, wall, angle, visibility, overhang, near_overhang } = *self;
        (wall, position.map(f32::to_bits)).hash(h);
        [angle, visibility, overhang, near_overhang].map(f32::to_bits).hash(h);
    }
}

/// `Perimeter`: an outer wall, or an inner one if seams are random.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wall {
    /// Its candidates.
    pub start: usize,
    pub end: usize,
    /// The best of them.
    pub seam: usize,
    pub width: f32,
    /// Where it is aligned with the layers around, not always on the wall, or a random point.
    pub aligned: Option<Point3>,
}

impl Hash for Wall {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { start, end, seam, width, aligned } = self;
        (start, end, seam, width.to_bits()).hash(h);
        aligned.map(|at| at.map(f32::to_bits)).hash(h);
    }
}

/// `LayerSeams`
#[derive(Clone)]
pub struct LayerSeams {
    pub walls: Vec<Wall>,
    pub candidates: Vec<Candidate>,
    /// `slice_z`
    z: f32,
    tree: PointTree,
}

impl Hash for LayerSeams {
    fn hash<H: Hasher>(&self, h: &mut H) {
        // The tree is that of the candidates.
        let Self { walls, candidates, z, tree: _ } = self;
        (walls, candidates, z.to_bits()).hash(h);
    }
}

/// Where the loops of a layer start: what is left of `LayerSeams` when all seams are chosen. The
/// default is for a layer without loops.
#[derive(Clone, Default)]
pub struct Seams {
    walls: Vec<Chosen>,
    /// For each candidate, the index of its wall.
    wall_of: Vec<usize>,
    /// `slice_z`
    z: f32,
    /// Whether inner walls start in the corners of the outer ones.
    in_corners: bool,
    /// The positions of the candidates.
    tree: PointTree,
}

/// The seam of a wall.
#[derive(Clone, Copy)]
struct Chosen {
    seam: usize,
    /// The candidates of the wall before and after it.
    around: [usize; 2],
    angle: f32,
    /// Where it is aligned with the layers around, a random point or its own position.
    position: Point3,
}

impl Hash for Seams {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { walls, wall_of, z, tree, in_corners } = self;
        (walls.len(), wall_of, z.to_bits(), in_corners).hash(h);
        for Chosen { seam, around, angle, position } in walls {
            (seam, around, angle.to_bits(), position.map(f32::to_bits)).hash(h);
        }
        tree.points().iter().for_each(|p| p.map(f32::to_bits).hash(h));
    }
}

/// What the placement needs to know of a layer.
#[derive(Clone, Copy)]
pub struct Layer<'a> {
    pub walls: &'a [Collection],
    /// Middle of the layer in millimetres.
    pub slice_z: f32,
    /// Width of the outer walls.
    pub width: f32,
    pub nozzle: f32,
    /// Inner walls have seams of their own, for `Position::Random`.
    pub inner: bool,
}

impl LayerSeams {
    /// `gather_seam_candidates()` for one layer. `visibility` tells how well a position is seen,
    /// which only matters for `Position::Aligned` and `Position::Nearest`.
    pub fn new(layer: &Layer, visibility: impl Fn(Point3) -> f32) -> Self {
        let mut out = Self {
            walls: Vec::new(),
            candidates: Vec::new(),
            z: layer.slice_z,
            tree: PointTree::new(Vec::new()),
        };
        let outlines = outlines(layer.walls, layer.inner);
        for outline in &outlines {
            out.add(outline.clone(), layer.width, layer.nozzle);
        }
        if outlines.is_empty() {
            // A layer without walls has a point that is never used.
            out.add(vec![Point::default()].into(), 0., 0.5);
        }
        for candidate in &mut out.candidates {
            candidate.visibility = visibility(candidate.position);
        }
        out.tree = PointTree::new(out.candidates.iter().map(|c| c.position).collect());
        out
    }

    /// `process_perimeter_polygon()`
    fn add(&mut self, mut outline: Polygon, width: f32, nozzle: f32) {
        outline.make_counter_clockwise();
        let clockwise = !outline.is_counter_clockwise();
        let points = &outline.points;
        let millimetres = |p: Point| Vec2d::new(unscale(f64::from(p.x)), unscale(f64::from(p.y)));
        let length = |a, b| (millimetres(a) - millimetres(b)).norm();
        let mut lengths: Vec<_> =
            points.windows(2).map(|ends| length(ends[0], ends[1]) as f32).collect();
        lengths.push(length(points[0], points[points.len() - 1]).max(0.1) as f32);
        let angles = angles(points, &lengths, nozzle);
        let position = |p: Point| {
            let p = millimetres(p);
            [p.x as f32, p.y as f32, self.z]
        };
        let (start, wall) = (self.candidates.len(), self.walls.len());
        let candidate = |position, angle| {
            Candidate { position, wall, angle, visibility: 0., overhang: 0., near_overhang: 0. }
        };
        for (i, &point) in points.iter().enumerate() {
            let angle = if clockwise { -angles[i] } else { angles[i] };
            let at = position(point);
            self.candidates.push(candidate(at, angle));
            let next = position(points[(i + 1) % points.len()]);
            if norm(sub(at, next)) > width * width * 4. {
                let middle = std::array::from_fn(|i| (at[i] + next[i]) / 2.);
                self.candidates.push(candidate(middle, 0.));
            }
        }
        let end = self.candidates.len();
        self.walls.push(Wall { start, end, seam: start, width, aligned: None });
    }

    /// `calculate_overhangs_and_layer_embedding()` over the islands of the layer below. With
    /// `around`, seams also stay away from overhangs: `seam_placement_away_from_overhangs`.
    pub fn add_overhangs(&mut self, below: &Outline, height: f64, around: bool) {
        let slope = f64::from(OVERHANG_ANGLE.tan());
        let positive = |v: f32| if v < 0. { 0. } else { v };
        let mut degrees = Vec::with_capacity(self.candidates.len());
        for candidate in &mut self.candidates {
            let width = self.walls[candidate.wall].width;
            let [x, y, _] = candidate.position.map(f64::from);
            let distance = f64::from(below.distance(Vec2d::new(x, y)));
            let reach = distance + f64::from(0.6 * width);
            candidate.overhang = positive((-slope).mul_add(height, reach) as f32);
            degrees.push(positive((reach / f64::from(width)) as f32));
        }
        for wall in self.walls.iter().filter(|_| around) {
            let own = wall.start..wall.end;
            spread(&mut self.candidates[own.clone()], &degrees[own]);
        }
    }

    /// `pick_seam_point()` for each wall.
    fn pick(&mut self, comparator: Comparator) {
        for wall in &mut self.walls {
            wall.seam = comparator.best(&self.candidates, wall);
        }
    }

    /// `pick_random_seam_point()` for each wall: somewhere on the sides that start at a good
    /// candidate. The first position of the wall decides, so that nothing has to be counted.
    pub fn pick_random(&mut self) {
        let comparator = Comparator::new(Position::Random);
        let candidates = &self.candidates;
        for wall in &mut self.walls {
            let noise = dot(candidates[wall.start].position, [12.9898, 78.233, 133.3333]).sin();
            let noise = (noise * 43_758.547).abs();
            let share = noise - (noise as i32) as f32;
            let holds = |a: usize, b: usize| {
                comparator.is_not_much_worse(&candidates[a], &candidates[b], wall.width)
            };
            let mut example = wall.start;
            let mut sides: Vec<(usize, Point3, f32)> = Vec::new();
            for i in wall.start..wall.end {
                if !(holds(i, example) && holds(example, i)) {
                    if holds(example, i) {
                        continue;
                    }
                    example = i;
                    sides.clear();
                }
                let next = if i + 1 == wall.end { wall.start } else { i + 1 };
                let side = sub(candidates[next].position, candidates[i].position);
                sides.push((i, side, norm(side)));
            }
            let mut left = sides.iter().fold(0., |sum, side| sum + side.2) * share;
            let mut sides = sides.into_iter().peekable();
            while let Some((seam, side, length)) = sides.next() {
                // The last side takes what rounding leaves.
                if left - length > 0. && sides.peek().is_some() {
                    left -= length;
                    continue;
                }
                let (from, along) = (candidates[seam].position, normalized(side));
                wall.seam = seam;
                wall.aligned = Some(std::array::from_fn(|i| from[i] + along[i] * left));
                break;
            }
        }
    }

    /// A seam of a wall, with its corner.
    fn choice(&self, wall: &Wall, seam: usize) -> Chosen {
        let last = wall.end - 1;
        let before = if seam == wall.start { last } else { seam - 1 };
        let after = if seam == last { wall.start } else { seam + 1 };
        let corner = &self.candidates[seam];
        Chosen {
            seam,
            around: [before, after],
            angle: corner.angle,
            position: wall.aligned.unwrap_or(corner.position),
        }
    }

    /// The seams, without what they were chosen by.
    pub fn chosen(self, position: Position) -> Seams {
        Seams {
            walls: self.walls.iter().map(|wall| self.choice(wall, wall.seam)).collect(),
            wall_of: self.candidates.iter().map(|c| c.wall).collect(),
            z: self.z,
            in_corners: position == Position::Aligned,
            tree: self.tree,
        }
    }

    /// `place_seam()` for `Position::Nearest`, with the nozzle in the coordinates of the object.
    pub fn place_near(&self, l: &mut Loop, nozzle: Point) {
        let Some(start) = l.paths.first().map(|path| path.first_point()) else { return };
        let closest = self.tree.closest(lifted(start, self.z));
        let wall = &self.walls[self.candidates[closest].wall];
        let comparator = Comparator { position: Position::Nearest, nozzle: flat(nozzle) };
        let seam = comparator.best(&self.candidates, wall);
        self.choice(wall, seam).start(l, self.tree.points(), true);
    }
}

/// Makes the candidates of a wall within 1 mm of an overhang worse, along the wall. `degrees` are
/// their overhangs by the width of the wall.
fn spread(wall: &mut [Candidate], degrees: &[f32]) {
    /// `lensLimit`
    const REACH: f32 = 1.;
    let count = wall.len();
    for (i, &degree) in degrees.iter().enumerate().filter(|&(_, &degree)| degree > 0. && count > 1) {
        // Also if a neighbour hangs over further.
        wall[i].near_overhang = degree;
        for step in [count - 1, 1] {
            let (mut last, mut distance) = (i, 0_f32);
            loop {
                let at = (last + step) % count;
                if at == i {
                    break;
                }
                let [x, y, _] = sub(wall[at].position, wall[last].position);
                distance += (x * x + y * y).sqrt();
                if distance > REACH {
                    break;
                }
                let near = f64::from(degree) * f64::from(bell(distance, 10.));
                if f64::from(wall[at].near_overhang) <= near {
                    wall[at].near_overhang = near as f32;
                }
                last = at;
            }
        }
    }
}

impl Seams {
    /// How many candidates there are.
    pub fn len(&self) -> usize {
        self.wall_of.len()
    }

    pub fn is_empty(&self) -> bool {
        self.wall_of.is_empty()
    }

    /// Where the outer walls start, and whether the layers around have moved it there.
    pub fn positions(&self) -> impl Iterator<Item = (Point3, bool)> + '_ {
        let points = self.tree.points();
        // The point of a layer without walls is alone.
        let walls = self.walls.iter().filter(|wall| wall.around != [wall.seam; 2]);
        walls.map(|wall| (wall.position, wall.position != points[wall.seam]))
    }

    /// `place_seam()`: starts a loop at the seam of its outer wall.
    pub fn place(&self, l: &mut Loop) {
        let Some(start) = l.paths.first().map(|path| path.first_point()) else { return };
        let closest = self.tree.closest(lifted(start, self.z));
        self.walls[self.wall_of[closest]].start(l, self.tree.points(), self.in_corners);
    }
}

impl Chosen {
    /// The end of `place_seam()`: opens a loop at the seam, or at a corner next to it.
    fn start(&self, l: &mut Loop, points: &[Point3], in_corners: bool) {
        let (corner, position) = (points[self.seam], self.position);
        let point = |x: f64, y: f64| Point { x: wrapped(scale(x)), y: wrapped(scale(y)) };
        let mut seam = point(position[0].into(), position[1].into());
        let offset = sub(position, corner);
        let inner = in_corners && l.paths[0].role == Role::Perimeter;
        if inner && dot(offset, offset) < 4. && f64::from(self.angle) < -EPSILON {
            // Into the corner, not to the closest point of a side.
            let from = |i: usize| {
                let [x, y, _] = sub(corner, points[i]);
                let squared = x * x + y * y;
                if squared > 0. { [x, y].map(|v| v / squared.sqrt()) } else { [x, y] }
            };
            let [a, b] = self.around.map(from);
            let middle = [0, 1].map(|i| (a[i] + b[i]) * 0.5);
            let (_, _, foot) = l.closest(seam, true);
            let away = (seam - foot).cast();
            let depth = Vec2d::new(unscale(away.x), unscale(away.y)).norm() as f32;
            let factor = (-self.angle / 2.).cos();
            #[allow(clippy::approx_constant)] // As in Studio.
            let overshoot = (1.4142 * f64::from(depth) / f64::from(factor)) as f32;
            let [x, y] = [0, 1].map(|i| corner[i] + overshoot * middle[i]);
            seam = point(x.into(), y.into());
        }
        if !l.split_at_vertex(seam, scale(0.0015)) {
            l.split_at(seam, true, scale(0.001));
        }
    }
}

/// What `coord_t()` gives in Studio's binary, also for a point that is too far away: the sides of
/// a corner may lie on each other.
fn wrapped(v: f64) -> i32 {
    v as i64 as i32
}

/// `unscaled<float>()`
fn flat(p: Point) -> [f32; 2] {
    [p.x, p.y].map(|v| v as f32 * clipper6::SCALING_FACTOR as f32)
}

fn lifted(p: Point, z: f32) -> Point3 {
    let [x, y] = flat(p);
    [x, y, z]
}

/// `SeamPlacer::init()` after the candidates: picks and aligns the seams of an object, for
/// `Position::Aligned` and `Position::Rear`.
pub fn align(layers: &mut [LayerSeams], position: Position) {
    align::align(layers, Comparator::new(position));
}

/// `extract_perimeter_polygons()`: the outer walls or all, with the points where paths meet twice.
fn outlines(walls: &[Collection], inner: bool) -> Vec<Polygon> {
    let mut out: Vec<Polygon> = Vec::new();
    let points = |entity: &Entity| -> Vec<Point> {
        fn collect(entity: &Entity, out: &mut Vec<Point>) {
            match entity {
                Entity::Path(path) => out.extend(&path.polyline.points),
                Entity::Multi(paths) | Entity::Loop(Loop { paths, .. }) => {
                    paths.iter().for_each(|path| out.extend(&path.polyline.points));
                }
                Entity::Collection(c) => c.entities.iter().for_each(|e| collect(e, out)),
            }
        }
        let mut points = Vec::new();
        collect(entity, &mut points);
        points
    };
    for collection in walls {
        let wanted = |role: Role| role == Role::ExternalPerimeter || (inner && role.is_perimeter());
        let own = |entity: &&Entity| match entity {
            Entity::Path(path) => wanted(path.role),
            Entity::Multi(paths) => wanted(paths[0].role),
            Entity::Loop(l) => {
                let outer = l.paths.iter().any(|path| path.role == Role::ExternalPerimeter);
                outer || l.paths.first().is_some_and(|path| wanted(path.role))
            }
            Entity::Collection(_) => false,
        };
        out.extend(collection.entities.iter().filter(own).map(|e| points(e).into()));
        if out.is_empty() {
            let all = collection.entities.iter().flat_map(points);
            out.push(all.collect::<Vec<_>>().into());
        }
    }
    out.retain(|outline| !outline.points.is_empty());
    out
}

/// `calculate_polygon_angles_at_vertices()`: turns between the closest points that are at
/// least `arm` away on both sides.
fn angles(points: &[Point], lengths: &[f32], arm: f32) -> Vec<f32> {
    let count = points.len();
    let (mut before, mut after) = (0, 0);
    let (mut to_before, mut to_after) = (0_f32, 0_f32);
    while to_before < arm {
        before = (before + count - 1) % count;
        to_before += lengths[before];
    }
    let angle = |i: usize| {
        while to_before - lengths[before] > arm {
            to_before -= lengths[before];
            before = (before + 1) % count;
        }
        while to_after < arm {
            to_after += lengths[after];
            after = (after + 1) % count;
        }
        let (a, b) = ((points[i] - points[before]).cast(), (points[after] - points[i]).cast());
        to_before += lengths[i];
        to_after -= lengths[i];
        cross2(a, b).atan2(a.dot(b)) as f32
    };
    (0..count).map(angle).collect()
}

/// `gauss()` around zero: 1 there, and less with the distance.
fn bell(distance: f32, falloff: f32) -> f32 {
    let exponent = 1. / (falloff * distance).mul_add(distance, 1.);
    (exponent.exp() - 1.) / (1_f32.exp() - 1.)
}

impl Candidate {
    /// `compute_angle_penalty()`: concave corners are best, then sharp ones.
    fn angle_penalty(&self) -> f32 {
        bell(self.angle, 3.) + 1. / (2. + (-self.angle).exp())
    }
}

/// `SeamComparator`
#[derive(Clone, Copy)]
struct Comparator {
    position: Position,
    /// Of `Position::Nearest`, in millimetres.
    nozzle: [f32; 2],
}

impl Comparator {
    fn new(position: Position) -> Self {
        Self { position, nozzle: [0.; 2] }
    }

    fn penalty(&self, of: &Candidate) -> f32 {
        // `angle_importance_nearest` and `angle_importance_aligned`
        let (corners, distance) = if self.position == Position::Nearest {
            let [x, y] = [0, 1].map(|i| of.position[i] - self.nozzle[i]);
            (1., 1. - bell((x * x + y * y).sqrt(), 0.005))
        } else {
            (0.6_f32, 0.)
        };
        let sum = corners.mul_add(of.angle_penalty(), of.overhang + of.visibility) + distance;
        (f64::from(sum) + f64::from(of.near_overhang)) as f32
    }

    /// `is_first_better()`
    fn is_better(&self, a: &Candidate, b: &Candidate) -> bool {
        if a.overhang > 0. || b.overhang > 0. {
            return a.overhang < b.overhang;
        }
        let [back, other] = [a, b].map(|c| c.position[1]);
        if self.position == Position::Rear && back != other {
            return back > other;
        }
        self.penalty(a) < self.penalty(b)
    }

    /// `is_first_not_much_worse()`, on a wall with this width.
    fn is_not_much_worse(&self, a: &Candidate, b: &Candidate, width: f32) -> bool {
        if (a.overhang > 0. || b.overhang > 0.) && (a.overhang - b.overhang).abs() > 0.1 * width {
            return a.overhang < b.overhang;
        }
        match self.position {
            Position::Random => true,
            Position::Rear => a.position[1] + SCORE_TOLERANCE * 5. > b.position[1],
            Position::Aligned | Position::Nearest => {
                let (a, b) = (self.penalty(a), self.penalty(b));
                a <= b || a - b < SCORE_TOLERANCE
            }
        }
    }

    /// `pick_seam_point()` and `pick_nearest_seam_point_index()`
    fn best(&self, candidates: &[Candidate], wall: &Wall) -> usize {
        let better = |best: usize, i: usize| {
            if self.is_better(&candidates[i], &candidates[best]) { i } else { best }
        };
        (wall.start..wall.end).fold(wall.start, better)
    }
}

/// `PerimeterDistancer`: distances to the outline of a layer.
pub struct Outline {
    lines: Vec<[Vec2d; 2]>,
    tree: LineTree,
}

impl Outline {
    pub fn new(islands: &[ExPolygon]) -> Self {
        let rings = islands.iter().flat_map(|i| std::iter::once(&i.contour).chain(&i.holes));
        let mut lines = Vec::new();
        for ring in rings {
            let ring = without_spikes(&ring.points);
            if ring.len() < 3 {
                continue;
            }
            let millimetres = |p: Point| {
                Vec2d::new(unscale(f64::from(p.x)), unscale(f64::from(p.y)))
            };
            let next = ring.iter().cycle().skip(1);
            lines.extend(ring.iter().zip(next).map(|(&a, &b)| [a, b].map(millimetres)));
        }
        Self { tree: LineTree::new(lines.clone()), lines }
    }

    /// Negative inside.
    fn distance(&self, point: Vec2d) -> f32 {
        let Some(hit) = self.tree.closest(point) else { return f32::MAX };
        let distance = hit.squared_distance.sqrt();
        let [a, b] = self.lines[hit.line];
        let inside = cross2(b - a, point - a) > 0.;
        (if inside { -distance } else { distance }) as f32
    }
}

/// `clean_ring_for_distance()`: without points next to others and tips of spikes.
fn without_spikes(ring: &[Point]) -> Vec<Point> {
    let tolerance = scale(0.001) as i64;
    let together = |a: Point, b: Point| {
        let [dx, dy] = [a.x.wrapping_sub(b.x), a.y.wrapping_sub(b.y)].map(i64::from);
        dx * dx + dy * dy <= tolerance * tolerance
    };
    let mut points = ring.to_vec();
    while points.len() >= 3 {
        let count = points.len();
        let keep = |&i: &usize| {
            let (before, after) = (points[(i + count - 1) % count], points[(i + 1) % count]);
            !together(points[i], before) && !together(before, after)
        };
        let kept: Vec<_> = (0..count).filter(keep).map(|i| points[i]).collect();
        if kept.len() == count {
            return points;
        }
        points = kept;
    }
    ring.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extrusion::Path;
    use clipper6::Polyline;

    const UM: i32 = 100;

    /// The corners of a square with its middle at the origin, and the first one once more.
    fn corners(side_um: i32) -> [Point; 5] {
        let half = side_um / 2 * UM;
        let corners = [(-half, -half), (half, -half), (half, half), (-half, half), (-half, -half)];
        corners.map(|(x, y)| Point { x, y })
    }

    fn square(role: Role, side_um: i32) -> Loop {
        let points = corners(side_um).into();
        Loop { paths: vec![Path::new(role, Polyline { points }, 0.08, 0.42, 0.2)], role: 0 }
    }

    /// An outer wall of 10 mm with an inner one, at a height in millimetres.
    fn layer(slice_z: f32, inner: bool, visibility: impl Fn(Point3) -> f32) -> LayerSeams {
        let outer = square(Role::ExternalPerimeter, 10_000);
        let entities = [square(Role::Perimeter, 9_100), outer].map(Entity::Loop).into();
        let walls = [Collection { entities, no_sort: false }];
        LayerSeams::new(&Layer { walls: &walls, slice_z, width: 0.42, nozzle: 0.4, inner }, visibility)
    }

    /// Everything up to a place on the X axis.
    fn below(right_um: i32) -> Outline {
        let points = corners(20_000).map(|p| Point { x: p.x.min(right_um * UM), y: p.y });
        Outline::new(&[ExPolygon { contour: points[..4].to_vec().into(), holes: Vec::new() }])
    }

    fn start(place: impl Fn(&mut Loop), role: Role, side_um: i32) -> [f64; 2] {
        let mut wall = square(role, side_um);
        place(&mut wall);
        let start = wall.paths[0].first_point();
        [start.x, start.y].map(|v| f64::from(v) / f64::from(UM * 1000))
    }

    /// The order of a print depends on where seams are, not on how they were found.
    #[test]
    fn chosen_seams_do_not_keep_their_scores() {
        use std::hash::DefaultHasher;
        fn hash(value: &impl Hash) -> u64 {
            let mut hasher = DefaultHasher::new();
            value.hash(&mut hasher);
            hasher.finish()
        }
        let [seen, hidden] = [1., 0.].map(|visibility| layer(0.1, false, |_| visibility));
        assert_ne!(hash(&seen), hash(&hidden));
        let [seen, hidden] = [seen, hidden].map(|layer| layer.chosen(Position::Aligned));
        assert_eq!(hash(&seen), hash(&hidden));
    }

    #[test]
    fn seams_at_the_back_ignore_what_is_seen() {
        let seen = |[_, y, _]: Point3| if y > 0. { 1. } else { 0. };
        for (position, back) in [(Position::Rear, true), (Position::Aligned, false)] {
            let mut layers: Vec<_> = (0..8).map(|i| layer(0.1 + 0.2 * i as f32, false, seen)).collect();
            align(&mut layers, position);
            for layer in layers {
                let seams = layer.chosen(position);
                let [_, y] = start(|wall| seams.place(wall), Role::ExternalPerimeter, 10_000);
                assert_eq!(y > 0., back, "{position:?} {y}");
            }
        }
    }

    #[test]
    fn the_nearest_corner_follows_the_nozzle() {
        let layer = layer(0.1, false, |_| 0.5);
        for corner in &corners(10_000)[..4] {
            let from = Point { x: corner.x * 3, y: corner.y * 2 };
            let place = |wall: &mut Loop| layer.place_near(wall, from);
            let at = start(place, Role::ExternalPerimeter, 10_000);
            assert_eq!(at, [corner.x, corner.y].map(|v| f64::from(v) / 1e5));
        }
    }

    #[test]
    fn random_seams_depend_on_the_wall_and_the_layer() {
        let pick = |z| {
            let mut layer = layer(z, true, |_| 0.);
            assert_eq!(layer.walls.len(), 2);
            layer.pick_random();
            layer.chosen(Position::Random)
        };
        let at = |seams: &Seams, role, side_um| start(|wall| seams.place(wall), role, side_um);
        let mut found = Vec::new();
        for i in 0..20 {
            let z = 0.1 + 0.2 * i as f32;
            for (role, side_um) in [(Role::ExternalPerimeter, 10_000), (Role::Perimeter, 9_100)] {
                let place = at(&pick(z), role, side_um);
                assert_eq!(place, at(&pick(z), role, side_um));
                let out = place[0].abs().max(place[1].abs());
                assert!((out - f64::from(side_um) / 2000.).abs() < 1e-3, "{place:?} is on the wall");
                assert!(!found.contains(&place));
                found.push(place);
            }
        }
        for side in [0, 1] {
            let spread = |sign: f64| found.iter().any(|place| place[side] * sign > 4.);
            assert!(spread(1.) && spread(-1.));
        }
    }

    #[test]
    fn random_seams_start_on_sides_without_an_overhang() {
        for i in 0..20 {
            let mut layer = layer(0.3 + 0.2 * i as f32, true, |_| 0.);
            layer.add_overhangs(&below(2_000), 0.2, false);
            layer.pick_random();
            let seams = layer.walls.iter().map(|wall| layer.candidates[wall.seam].position);
            assert!(seams.into_iter().all(|[x, ..]| x < 2.), "layer {i}");
        }
    }

    /// Three neighbours within a millimetre, and one further away on both sides.
    #[test]
    fn overhangs_make_the_wall_around_them_worse() {
        let candidate = |x: f32| Candidate {
            position: [x, 0., 0.1],
            wall: 0,
            angle: 0.,
            visibility: 0.,
            overhang: 0.,
            near_overhang: 0.,
        };
        let near = |degrees: [f32; 4]| {
            let mut wall = [0., 0.5, 0.9, 2.5].map(candidate);
            spread(&mut wall, &degrees);
            wall.map(|c| c.near_overhang)
        };
        assert_eq!(near([1., 0., 0., 0.]), [1., bell(0.5, 10.), bell(0.9, 10.), 0.]);
        assert_eq!(near([0., 0.25, 0., 0.])[0], 0.25 * bell(0.5, 10.));
        // The later one keeps its own, but it adds nothing to the earlier one.
        assert_eq!(near([1., 0.01, 0., 0.])[..2], [1., 0.01]);
        assert!(bell(0.5, 10.) > bell(0.9, 10.) && bell(0.9, 10.) > 0.);
    }

    #[test]
    fn seams_can_keep_away_from_overhangs() {
        let candidate = |x: f32, near_overhang| Candidate {
            position: [x, 0., 0.1],
            wall: 0,
            angle: 0.,
            visibility: 0.,
            overhang: 0.,
            near_overhang,
        };
        for position in [Position::Aligned, Position::Nearest, Position::Rear] {
            let comparator = Comparator::new(position);
            assert!(comparator.is_better(&candidate(0., 0.), &candidate(0., 0.1)), "{position:?}");
        }
        let mut layer = layer(0.3, false, |_| 0.);
        layer.add_overhangs(&below(5_000), 0.2, false);
        assert!(layer.candidates.iter().all(|c| c.near_overhang == 0.));
        layer.add_overhangs(&below(5_000), 0.2, true);
        assert!(layer.candidates.iter().any(|c| c.near_overhang > 0.));
    }

    #[test]
    fn points_too_far_away_wrap_around() {
        assert_eq!([4_294_967_297.9, -2_147_483_649.].map(wrapped), [1, i32::MAX]);
    }
}
