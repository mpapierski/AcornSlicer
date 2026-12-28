// SPDX-License-Identifier: AGPL-3.0-only
//! Where loops start: Bambu Studio v02.09.02.62, src/libslic3r/GCode/SeamPlacer.{hpp,cpp}
//! (Prusa Research, Bambu Lab and contributors), for aligned seams. Painted seams, scarf
//! seams and joins of several materials are left out.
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
/// `angle_importance_aligned`
const ANGLE_IMPORTANCE: f32 = 0.6;
/// `seam_align_score_tolerance`
const SCORE_TOLERANCE: f32 = 0.3;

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
}

impl Hash for Candidate {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { position, wall, angle, visibility, overhang } = *self;
        (wall, position.map(f32::to_bits)).hash(h);
        [angle, visibility, overhang].map(f32::to_bits).hash(h);
    }
}

/// `Perimeter`: an outer wall.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wall {
    /// Its candidates.
    pub start: usize,
    pub end: usize,
    /// The best of them.
    pub seam: usize,
    pub width: f32,
    /// Where it is aligned with the layers around, not always on the wall.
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

/// Where the loops of a layer start: what is left of `LayerSeams` when all seams are chosen.
#[derive(Clone)]
pub struct Seams {
    walls: Vec<Chosen>,
    /// For each candidate, the index of its wall.
    wall_of: Vec<usize>,
    /// `slice_z`
    z: f32,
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
    /// Where it is aligned with the layers around, or its own position.
    position: Point3,
}

impl Hash for Seams {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { walls, wall_of, z, tree } = self;
        (walls.len(), wall_of, z.to_bits()).hash(h);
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
}

impl LayerSeams {
    /// `gather_seam_candidates()` for one layer. `visibility` tells how well a position is seen.
    pub fn new(layer: &Layer, visibility: impl Fn(Point3) -> f32) -> Self {
        let mut out = Self {
            walls: Vec::new(),
            candidates: Vec::new(),
            z: layer.slice_z,
            tree: PointTree::new(Vec::new()),
        };
        let outlines = outlines(layer.walls);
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
            Candidate { position, wall, angle, visibility: 0., overhang: 0. }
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

    /// `calculate_overhangs_and_layer_embedding()` over the islands of the layer below.
    pub fn add_overhangs(&mut self, below: &Outline, height: f64) {
        let slope = f64::from(OVERHANG_ANGLE.tan());
        for candidate in &mut self.candidates {
            let [x, y, _] = candidate.position.map(f64::from);
            let distance = f64::from(below.distance(Vec2d::new(x, y)));
            let reach = distance + f64::from(0.6 * self.walls[candidate.wall].width);
            let overhang = (-slope).mul_add(height, reach) as f32;
            candidate.overhang = if overhang < 0. { 0. } else { overhang };
        }
    }

    /// `pick_seam_point()` for each wall.
    pub fn pick(&mut self) {
        for wall in &mut self.walls {
            for i in wall.start..wall.end {
                if self.candidates[i].is_better(&self.candidates[wall.seam]) {
                    wall.seam = i;
                }
            }
        }
    }

    /// The seams, without what they were chosen by.
    pub fn chosen(self) -> Seams {
        let chosen = |wall: &Wall| {
            let last = wall.end - 1;
            let before = if wall.seam == wall.start { last } else { wall.seam - 1 };
            let after = if wall.seam == last { wall.start } else { wall.seam + 1 };
            let corner = &self.candidates[wall.seam];
            Chosen {
                seam: wall.seam,
                around: [before, after],
                angle: corner.angle,
                position: wall.aligned.unwrap_or(corner.position),
            }
        };
        Seams {
            walls: self.walls.iter().map(chosen).collect(),
            wall_of: self.candidates.iter().map(|c| c.wall).collect(),
            z: self.z,
            tree: self.tree,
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
        let Some(first) = l.paths.first() else { return };
        let start = first.first_point();
        let role = first.role;
        let [x, y] = [start.x, start.y].map(unscaled);
        let points = self.tree.points();
        let wall = &self.walls[self.wall_of[self.tree.closest([x, y, self.z])]];
        let (corner, position) = (points[wall.seam], wall.position);
        let point = |x: f64, y: f64| Point { x: wrapped(scale(x)), y: wrapped(scale(y)) };
        let mut seam = point(position[0].into(), position[1].into());
        let offset = sub(position, corner);
        if role == Role::Perimeter && dot(offset, offset) < 4. && f64::from(wall.angle) < -EPSILON {
            // Into the corner, not to the closest point of a side.
            let from = |i: usize| {
                let [x, y, _] = sub(corner, points[i]);
                let squared = x * x + y * y;
                if squared > 0. { [x, y].map(|v| v / squared.sqrt()) } else { [x, y] }
            };
            let [a, b] = wall.around.map(from);
            let middle = [0, 1].map(|i| (a[i] + b[i]) * 0.5);
            let (_, _, foot) = l.closest(seam, true);
            let away = (seam - foot).cast();
            let depth = Vec2d::new(unscale(away.x), unscale(away.y)).norm() as f32;
            let factor = (-wall.angle / 2.).cos();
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
fn unscaled(v: i32) -> f32 {
    v as f32 * clipper6::SCALING_FACTOR as f32
}

/// `SeamPlacer::init()` after the candidates: picks and aligns the seams of an object.
pub fn align(layers: &mut [LayerSeams]) {
    align::align(layers);
}

/// `extract_perimeter_polygons()`: the outer walls, with the points where paths meet twice.
fn outlines(walls: &[Collection]) -> Vec<Polygon> {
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
        let outer = |entity: &&Entity| match entity {
            Entity::Path(path) => path.role == Role::ExternalPerimeter,
            Entity::Multi(paths) => paths[0].role == Role::ExternalPerimeter,
            Entity::Loop(l) => l.paths.iter().any(|path| path.role == Role::ExternalPerimeter),
            Entity::Collection(_) => false,
        };
        out.extend(collection.entities.iter().filter(outer).map(|e| points(e).into()));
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

impl Candidate {
    /// `compute_angle_penalty()`: concave corners are best, then sharp ones.
    fn angle_penalty(&self) -> f32 {
        let angle = self.angle;
        let exponent = 1. / (3. * angle).mul_add(angle, 1.);
        let bell = (exponent.exp() - 1.) / (1_f32.exp() - 1.);
        bell + 1. / (2. + (-angle).exp())
    }

    fn penalty(&self) -> f32 {
        ANGLE_IMPORTANCE.mul_add(self.angle_penalty(), self.overhang + self.visibility)
    }

    /// `is_first_better()`
    fn is_better(&self, than: &Self) -> bool {
        if self.overhang > 0. || than.overhang > 0. {
            return self.overhang < than.overhang;
        }
        self.penalty() < than.penalty()
    }

    /// `is_first_not_much_worse()`, on a wall with this width.
    fn is_not_much_worse(&self, than: &Self, width: f32) -> bool {
        if (self.overhang > 0. || than.overhang > 0.)
            && (self.overhang - than.overhang).abs() > 0.1 * width
        {
            return self.overhang < than.overhang;
        }
        let (a, b) = (self.penalty(), than.penalty());
        a <= b || a - b < SCORE_TOLERANCE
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

    /// The order of a print depends on where seams are, not on how they were found.
    #[test]
    fn chosen_seams_do_not_keep_their_scores() {
        use crate::extrusion::Path;
        use clipper6::Polyline;
        use std::hash::DefaultHasher;
        fn hash(value: &impl Hash) -> u64 {
            let mut hasher = DefaultHasher::new();
            value.hash(&mut hasher);
            hasher.finish()
        }
        let side = 1_000_000;
        let corners = [(0, 0), (side, 0), (side, side), (0, side), (0, 0)];
        let points = corners.map(|(x, y)| Point { x, y }).into();
        let wall = Path::new(Role::ExternalPerimeter, Polyline { points }, 0.08, 0.42, 0.2);
        let walls = [Collection { entities: vec![Entity::Path(wall)], no_sort: false }];
        let layer = Layer { walls: &walls, slice_z: 0.1, width: 0.42, nozzle: 0.4 };
        let [seen, hidden] = [1., 0.].map(|visibility| LayerSeams::new(&layer, |_| visibility));
        assert_ne!(hash(&seen), hash(&hidden));
        assert_eq!(hash(&seen.chosen()), hash(&hidden.chosen()));
    }

    #[test]
    fn points_too_far_away_wrap_around() {
        assert_eq!([4_294_967_297.9, -2_147_483_649.].map(wrapped), [1, i32::MAX]);
    }
}
