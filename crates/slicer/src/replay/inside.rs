// SPDX-License-Identifier: AGPL-3.0-only
//! Whether a way without a retraction stays where Studio allows it: inside one internal area of
//! the layer, through no wall, and not for long beside one (`RetractWhenCrossingPerimeters` of
//! Bambu Studio v02.09.02.62). This does not use its algorithm, but asks for what follows from it.
//!
//! The listing rounds both ends of a way to a micrometre, so only what no rounding explains is a
//! fault. Lengths are in Studio's units.
use clipper6::{Point, Polygon};
use studio::extrusion::{Collection, Entity, Path};
use studio::surfaces::{Kind, Surface};

type Vec2 = [f64; 2];
pub(super) type Way = [Vec2; 2];
/// From one share of a way to another.
type Stretch = [f64; 2];

/// How far the way in the listing can be from the one that Studio decided on. Rounding moves its
/// ends by 0.71 µm, and an arc may end a unit away.
const TOLERANCE: f64 = 100.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    Outside,
    Through,
    Beside,
}

#[derive(Clone, Copy)]
struct Bounds {
    min: Vec2,
    max: Vec2,
}

impl Bounds {
    fn of(lines: &[Way]) -> Self {
        let mut out = Self { min: [f64::INFINITY; 2], max: [f64::NEG_INFINITY; 2] };
        for p in lines.iter().flatten() {
            for i in 0..2 {
                out.min[i] = out.min[i].min(p[i]);
                out.max[i] = out.max[i].max(p[i]);
            }
        }
        out
    }

    fn within(&self, distance: f64, other: &Self) -> bool {
        (0..2).all(|i| self.min[i] - distance <= other.max[i] && other.min[i] - distance <= self.max[i])
    }
}

/// Lines that follow each other, with the bounds of every few.
struct Outline {
    lines: Vec<Way>,
    bounds: Vec<Bounds>,
}

/// How many lines have common bounds.
const RUN: usize = 16;

impl Outline {
    fn new(lines: Vec<Way>) -> Self {
        let bounds = lines.chunks(RUN).map(Bounds::of).collect();
        Self { lines, bounds }
    }

    fn ring(polygon: &Polygon) -> Self {
        let next = polygon.points.iter().cycle().skip(1);
        Self::new(polygon.points.iter().zip(next).map(|(&a, &b)| line(a, b)).collect())
    }

    /// The parts of a path as one, also where one does not start at the end of the last.
    fn open(parts: &[Path]) -> Self {
        let first = parts.first().and_then(|path| path.polyline.points.first());
        let others = parts.iter().flat_map(|path| path.polyline.points.iter().skip(1));
        let points: Vec<_> = first.into_iter().chain(others).copied().collect();
        Self::new(points.windows(2).map(|p| line(p[0], p[1])).collect())
    }

    /// Lines that can be this close to a way.
    fn near(&self, way: Way, distance: f64) -> impl Iterator<Item = Way> {
        let around = Bounds::of(&[way]);
        let runs = self.bounds.iter().zip(self.lines.chunks(RUN));
        runs.filter(move |(bounds, _)| bounds.within(distance, &around)).flat_map(|(_, lines)| lines).copied()
    }
}

fn line(a: Point, b: Point) -> Way {
    [a, b].map(|p| [f64::from(p.x), f64::from(p.y)])
}

fn sub(a: Vec2, b: Vec2) -> Vec2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: Vec2, b: Vec2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: Vec2, b: Vec2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn length([a, b]: Way) -> f64 {
    let d = sub(b, a);
    d[0].hypot(d[1])
}

fn at([a, b]: Way, share: f64) -> Vec2 {
    let d = sub(b, a);
    [a[0] + d[0] * share, a[1] + d[1] * share]
}

/// Which part of a way is within a distance of a line. All points that are form a convex shape,
/// so there is only one: around the ends of the line, and beside it.
fn close(way: Way, [p, q]: Way, distance: f64) -> Option<Stretch> {
    let along = sub(way[1], way[0]);
    let square = dot(along, along);
    let mut out: Option<Stretch> = None;
    let mut add = |from: f64, to: f64| {
        let (from, to) = (from.max(0.), to.min(1.));
        if from <= to {
            let [a, b] = out.unwrap_or([from, to]);
            out = Some([a.min(from), b.max(to)]);
        }
    };
    for end in [p, q] {
        let to = sub(end, way[0]);
        let off = dot(to, to) - distance * distance;
        if square > 0. {
            let middle = dot(to, along) / square;
            let half = middle * middle - off / square;
            if half >= 0. {
                add(middle - half.sqrt(), middle + half.sqrt());
            }
        } else if off <= 0. {
            add(0., 1.);
        }
    }
    let edge = sub(q, p);
    let size = edge[0].hypot(edge[1]);
    if size > 0. {
        let start = sub(way[0], p);
        let (mut from, mut to) = (0_f64, 1_f64);
        // Between the ends of the line, and on neither side too far from it.
        for (value, slope, low, high) in [
            (dot(start, edge) / size, dot(along, edge) / size, 0., size),
            (cross(edge, start) / size, cross(edge, along) / size, -distance, distance),
        ] {
            if slope == 0. {
                if value < low || value > high {
                    return out;
                }
                continue;
            }
            let (a, b) = ((low - value) / slope, (high - value) / slope);
            (from, to) = (from.max(a.min(b)), to.min(a.max(b)));
        }
        add(from, to);
    }
    out
}

/// Which parts of a way are within a distance of these lines, from the first to the last.
fn stretches<'a>(outlines: impl IntoIterator<Item = &'a Outline>, way: Way, distance: f64) -> Vec<Stretch> {
    let near = outlines.into_iter().flat_map(|outline| outline.near(way, distance));
    let mut all: Vec<_> = near.filter_map(|line| close(way, line, distance)).collect();
    all.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut out: Vec<Stretch> = Vec::new();
    for [from, to] in all {
        match out.last_mut() {
            Some(last) if from <= last[1] => last[1] = last[1].max(to),
            _ => out.push([from, to]),
        }
    }
    out
}

/// Points of a way that are certainly on one side of these rings: one of each stretch that is
/// not too close to them.
fn certain(rings: &[Outline], way: Way) -> Vec<Vec2> {
    let close = stretches(rings, way, TOLERANCE);
    let starts = std::iter::once(0.).chain(close.iter().map(|s| s[1]));
    let ends = close.iter().map(|s| s[0]).chain([1.]);
    starts.zip(ends).filter(|(from, to)| from < to).map(|(from, to)| at(way, f64::midpoint(from, to))).collect()
}

/// Whether a point is inside an area, given its contour and holes.
fn contains(rings: &[Outline], [x, y]: Vec2) -> bool {
    let mut inside = false;
    for ring in rings {
        for (bounds, lines) in ring.bounds.iter().zip(ring.lines.chunks(RUN)) {
            if bounds.min[1] > y || bounds.max[1] < y || bounds.max[0] < x {
                continue;
            }
            for &[a, b] in lines {
                if (a[1] > y) != (b[1] > y) && x < a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
                    inside = !inside;
                }
            }
        }
    }
    inside
}

/// Whether two lines cross wherever the ends of the first are within the tolerance.
fn crosses([a, b]: Way, [p, q]: Way) -> bool {
    let side = |end: Vec2| {
        let (from, to) = (sub(a, end), sub(b, end));
        let area = cross(from, to);
        let doubt = TOLERANCE * (from[0].hypot(from[1]) + to[0].hypot(to[1]) + TOLERANCE);
        if area.abs() > doubt { area.signum() } else { 0. }
    };
    let across = |end: Vec2| {
        let area = cross(sub(p, end), sub(q, end));
        if area.abs() > TOLERANCE * length([p, q]) { area.signum() } else { 0. }
    };
    side(p) * side(q) < 0. && across(a) * across(b) < 0.
}

/// What an object has on a layer.
pub(super) struct Ground {
    /// The contour and the holes of each internal area.
    areas: Vec<Vec<Outline>>,
    /// Walls that are loops, and others.
    loops: Vec<Outline>,
    open: Vec<Outline>,
}

impl Ground {
    pub fn new(slices: &[Surface], walls: &[Collection]) -> Self {
        use Kind::{Internal, InternalBridge, InternalSolid, InternalVoid};
        let internal = |s: &&Surface| {
            matches!(s.kind, Internal | InternalBridge | InternalSolid | InternalVoid)
        };
        let rings = |s: &Surface| s.expolygon.contours().map(Outline::ring).collect();
        let areas = slices.iter().filter(internal).map(rings).collect();
        let mut out = Self { areas, loops: Vec::new(), open: Vec::new() };
        walls.iter().for_each(|c| out.add(&c.entities));
        out
    }

    fn add(&mut self, walls: &[Entity]) {
        for wall in walls {
            match wall {
                Entity::Path(path) => self.open.push(Outline::open(std::slice::from_ref(path))),
                Entity::Multi(parts) => self.open.push(Outline::open(parts)),
                Entity::Loop(ring) => self.loops.push(Outline::ring(&ring.polygon())),
                Entity::Collection(c) => self.add(&c.entities),
            }
        }
    }

    /// What Studio would have retracted for on a way. It may not follow a wall within `beside`
    /// for the length `longest`. As it looks at two points in this length, the way is certain to
    /// be too long only after half as much again.
    pub fn fault(&self, way: Way, beside: f64, longest: f64) -> Option<Fault> {
        let within = |rings: &Vec<Outline>| certain(rings, way).iter().all(|&p| contains(rings, p));
        if !self.areas.iter().any(within) {
            return Some(Fault::Outside);
        }
        let through = |ring: &Outline| {
            let ring = std::slice::from_ref(ring);
            let mut sides = certain(ring, way).into_iter().map(|p| contains(ring, p));
            let first = sides.next();
            sides.any(|side| Some(side) != first)
        };
        let cut = |wall: &Outline| wall.near(way, 0.).any(|line| crosses(way, line));
        if self.loops.iter().any(through) || self.open.iter().any(cut) {
            return Some(Fault::Through);
        }
        let all = self.areas.iter().flatten().chain(&self.loops).chain(&self.open);
        let followed = stretches(all, way, beside - TOLERANCE).into_iter().map(|[from, to]| to - from);
        let too_long = 1.5 * longest + 2. * TOLERANCE;
        let beside = longest > 0. && beside > TOLERANCE && followed.fold(0., f64::max) * length(way) > too_long;
        beside.then_some(Fault::Beside)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipper6::ExPolygon;
    use studio::extrusion::{Loop, Role};

    const MM: f64 = 100_000.;

    fn square(at: [f64; 2], half: f64) -> Polygon {
        let corner = |[x, y]: [f64; 2]| Point { x: (x * MM) as i32, y: (y * MM) as i32 };
        let [x, y] = at;
        let all = [[x - half, y - half], [x + half, y - half], [x + half, y + half], [x - half, y + half]];
        Polygon::from(all.map(corner).to_vec())
    }

    fn path(points: &[[f64; 2]]) -> Path {
        let point = |&[x, y]: &[f64; 2]| Point { x: (x * MM) as i32, y: (y * MM) as i32 };
        let points: Vec<_> = points.iter().map(point).collect();
        Path::new(Role::Perimeter, points.into(), 0.08, 0.45, 0.2)
    }

    fn wall(ring: &Polygon) -> Entity {
        let mut points = ring.points.clone();
        points.push(points[0]);
        let path = Path { polyline: points.into(), ..path(&[]) };
        Entity::Loop(Loop { paths: vec![path], role: Default::default() })
    }

    /// A part of 20 mm around a hole of 4 mm, with a wall along each contour, and a thin wall.
    fn ground(kind: Kind) -> Ground {
        let hole = square([0., 0.], 2.);
        let area = ExPolygon { contour: square([0., 0.], 10.), holes: vec![hole] };
        let walls = [square([0., 0.], 9.5), square([0., 0.], 2.5)];
        let mut entities: Vec<_> = walls.iter().map(wall).collect();
        entities.push(Entity::Multi(vec![path(&[[5., -9.], [5., -7.]]), path(&[[5., -7.], [5., -5.]])]));
        let walls = Collection { entities, ..Default::default() };
        Ground::new(&[Surface::new(kind, area)], &[walls])
    }

    fn fault(ground: &Ground, a: [f64; 2], b: [f64; 2]) -> Option<Fault> {
        ground.fault([a, b].map(|p| p.map(|mm| mm * MM)), 0.45 * MM, MM)
    }

    #[test]
    fn a_way_stays_inside_and_crosses_no_wall() {
        let part = ground(Kind::Internal);
        // Through the fill, also beside the end of the thin wall and past its corner.
        assert_eq!(fault(&part, [-8., -8.], [8., -4.]), None);
        assert_eq!(fault(&part, [-8., 5.], [8., 5.]), None);
        // Out of the part, through its hole, and through one wall only.
        assert_eq!(fault(&part, [-8., 5.], [12., 5.]), Some(Fault::Outside));
        assert_eq!(fault(&part, [-8., 1.], [8., 1.]), Some(Fault::Outside));
        assert_eq!(fault(&part, [-8., 5.], [9.8, 6.]), Some(Fault::Through));
        assert_eq!(fault(&part, [-8., 2.3], [8., 2.4]), Some(Fault::Through));
        assert_eq!(fault(&part, [2., -8.], [8., -7.]), Some(Fault::Through));
        // To another part, and over one that has only skins on this layer.
        assert_eq!(fault(&part, [20., 0.], [25., 0.]), Some(Fault::Outside));
        assert_eq!(fault(&ground(Kind::Top), [-8., 5.], [8., 5.]), Some(Fault::Outside));
    }

    #[test]
    fn a_way_does_not_follow_a_wall() {
        let part = ground(Kind::InternalSolid);
        assert_eq!(fault(&part, [-8., 9.2], [8., 9.2]), Some(Fault::Beside));
        assert_eq!(fault(&part, [-8., 9.], [8., 9.]), None);
        // Not even for a part of it, but Studio may not notice less than half as much again.
        assert_eq!(fault(&part, [-8., 8.], [8., 9.4]), Some(Fault::Beside));
        assert_eq!(fault(&part, [-8., 9.2], [-6.6, 9.2]), None);
        assert_eq!(fault(&part, [-8., 9.2], [-6.4, 9.2]), Some(Fault::Beside));
        assert_eq!(fault(&part, [-3.4, 2.7], [3.4, 2.7]), Some(Fault::Beside));
    }

    /// Past the ends of short walls, each of which is near for 0.67 mm.
    #[test]
    fn short_stretches_beside_walls_do_not_add_up() {
        let fault = |walls: &[f64]| {
            let ends = walls.iter().map(|&x| Entity::Path(path(&[[x, 0.3], [x, 1.]]))).collect();
            let walls = Collection { entities: ends, ..Default::default() };
            let area = ExPolygon { contour: square([0., 0.], 10.), holes: vec![] };
            let ground = Ground::new(&[Surface::new(Kind::Internal, area)], &[walls]);
            ground.fault([[-MM, 0.], [3. * MM, 0.]], 0.45 * MM, 0.6 * MM)
        };
        assert_eq!(fault(&[0., 1., 2.]), None);
        assert_eq!(fault(&[0., 0.6, 2.]), Some(Fault::Beside));
    }

    #[test]
    fn rounding_is_no_fault() {
        let part = ground(Kind::Internal);
        // Along a contour or a wall, a micrometre to either side of it.
        let way = |a: [f64; 2], b: [f64; 2]| part.fault([a, b].map(|p| p.map(|mm| mm * MM)), 0., MM);
        for off in [-0.0009, 0., 0.0009] {
            assert_eq!(way([-8., 10. + off], [8., 10.]), None);
            assert_eq!(way([-8., 9.5 + off], [8., 9.5]), None);
            assert_eq!(way([5. + off, -9.], [5., -4.]), None);
        }
        assert_eq!(way([-8., 10.002], [8., 10.]), Some(Fault::Outside));
        assert_eq!(way([-8., 9.502], [8., 9.498]), Some(Fault::Through));
        // Through the corner of a wall and between two lines of an open one.
        assert_eq!(way([9.499, 9.6], [9.6, 9.499]), None);
        assert_eq!(way([9.4, 9.6], [9.6, 9.4]), None);
        assert_eq!(way([9.4, 9.59], [9.59, 9.4]), Some(Fault::Through));
    }
}
