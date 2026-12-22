// SPDX-License-Identifier: AGPL-3.0-only
//! Joins infill lines along the outline of their area: Bambu Studio v02.09.02.62,
//! `Fill::connect_infill()` of src/libslic3r/Fill/FillBase.cpp (Prusa Research, Bambu Lab and
//! contributors).
use crate::edge_grid::{Closest, Grid};
use crate::scale;
use clipper6::point::Vec2d;
use clipper6::sort::std_sort;
use clipper6::{BoundingBox, Point, Polygon, Polyline, Polylines, SCALED_EPSILON};

/// How far a line goes on along the outline, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchors {
    /// `sparse_infill_anchor`: where it does not reach another one.
    pub length: f32,
    /// `sparse_infill_anchor_max`: up to another one.
    pub longest: f32,
}

impl Anchors {
    /// Those of all presets: 400% and 20 mm.
    pub fn usual(spacing: f64) -> Self {
        let longest = 20.;
        Self { length: ((400. * 0.01 * spacing) as f32).min(longest), longest }
    }
}

/// `ContourIntersectionPoint`: where a line ends on a contour.
#[derive(Clone, Copy, Debug)]
struct Joint {
    contour: usize,
    /// Its place among the points of the contour.
    point: usize,
    /// Length of the contour up to it.
    at: f64,
    /// Its neighbours on the contour, against and in its direction.
    prev: usize,
    next: usize,
    /// Free length of the contour on both sides.
    free_prev: f64,
    free_next: f64,
    /// Nothing more can start here.
    used: bool,
    trimmed_prev: bool,
    trimmed_next: bool,
}

impl Joint {
    fn use_prev(&mut self) {
        (self.free_prev, self.trimmed_prev, self.used) = (0., true, true);
    }

    fn use_next(&mut self) {
        (self.free_next, self.trimmed_next, self.used) = (0., true, true);
    }

    fn trim_prev(&mut self, length: f64) {
        if length < self.free_prev {
            (self.free_prev, self.trimmed_prev) = (length, true);
        }
    }

    fn trim_next(&mut self, length: f64) {
        if length < self.free_next {
            (self.free_next, self.trimmed_next) = (length, true);
        }
    }
}

/// `closed_contour_distance_ccw()`
fn ahead(from: f64, to: f64, length: f64) -> f64 {
    let d = to - from;
    if d < 0. { d + length } else { d }
}

/// `BoundaryInfillGraph`: the contours with the ends of lines among their points.
struct Outline {
    contours: Vec<Vec<Point>>,
    /// The length up to each point of a contour, and all of it.
    lengths: Vec<Vec<f64>>,
    /// Two for each line. None if it does not end on a contour.
    joints: Vec<Option<Joint>>,
}

/// Which way to go along a contour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Forward,
    Back,
}

impl Outline {
    /// `create_boundary_infill_graph()`
    fn new(lines: &Polylines, contours: &[&Polygon], bounds: &BoundingBox, spacing: f64) -> Self {
        let source: Vec<_> = contours.iter().map(|c| c.points.as_slice()).collect();
        let mut ends: Vec<(Closest, usize)> = {
            let grid = Grid::new(source.clone(), bounds.inflated(SCALED_EPSILON), scale(10.) as i32);
            let ends = lines.iter().flat_map(|l| [l.points[0], l.points[l.points.len() - 1]]);
            let on_contour = |(i, end)| Some((grid.closest(end, SCALED_EPSILON as i32)?, i));
            ends.enumerate().filter_map(on_contour).collect()
        };
        std_sort(&mut ends, |(a, _), (b, _)| {
            let place = |c: &Closest| (c.contour, c.segment);
            place(a) < place(b) || (place(a) == place(b) && a.t < b.t)
        });
        let mut out = Self {
            contours: Vec::with_capacity(source.len()),
            lengths: Vec::with_capacity(source.len()),
            joints: vec![None; lines.len() * 2],
        };
        let mut found = vec![Vec::new(); source.len()];
        let mut ends = ends.into_iter().peekable();
        for (contour, source) in source.into_iter().enumerate() {
            let mut points: Vec<Point> = Vec::new();
            for (segment, &point) in source.iter().enumerate() {
                if points.last() != Some(&point) {
                    points.push(point);
                }
                let here = |(c, _): &(Closest, usize)| (c.contour, c.segment) == (contour, segment);
                while let Some((_, end)) = ends.next_if(here) {
                    let line = &lines[end / 2].points;
                    let at = if end & 1 == 1 { line[line.len() - 1] } else { line[0] };
                    let mut point = 0;
                    if segment + 1 < source.len() || at != points[0] {
                        if points[points.len() - 1] != at {
                            points.push(at);
                        }
                        point = points.len() - 1;
                    }
                    found[contour].push((end, point));
                }
            }
            let mut lengths = vec![0.];
            let mut length = 0.;
            for ends in points.windows(2) {
                length += (ends[1].cast() - ends[0].cast()).norm();
                lengths.push(length);
            }
            length += (points[points.len() - 1].cast() - points[0].cast()).norm();
            lengths.push(length);
            let joints = &found[contour];
            let count = joints.len();
            for (i, &(end, point)) in joints.iter().enumerate() {
                let (prev, before) = joints[(i + count - 1) % count];
                let (next, after) = joints[(i + 1) % count];
                let alone = count == 1;
                let at = lengths[point];
                let free = |from, to| if alone { length } else { ahead(from, to, length) };
                out.joints[end] = Some(Joint {
                    contour,
                    point,
                    at,
                    prev,
                    next,
                    free_prev: free(lengths[before], at),
                    free_next: free(at, lengths[after]),
                    used: false,
                    trimmed_prev: false,
                    trimmed_next: false,
                });
            }
            out.contours.push(points);
            out.lengths.push(lengths);
        }
        let on_contours: Vec<Vec<usize>> =
            found.into_iter().map(|found| found.into_iter().map(|(end, _)| end).collect()).collect();
        out.trim(lines, &on_contours, bounds, spacing);
        out
    }

    fn joint(&self, end: usize) -> &Joint {
        self.joints[end].as_ref().expect("a joint of a contour")
    }

    fn joint_mut(&mut self, end: usize) -> &mut Joint {
        self.joints[end].as_mut().expect("a joint of a contour")
    }

    fn point(&self, joint: &Joint) -> Point {
        self.contours[joint.contour][joint.point]
    }

    fn length(&self, contour: usize) -> f64 {
        *self.lengths[contour].last().expect("the length of a contour")
    }

    /// `mark_boundary_segments_touching_infill()`: lines cover the contours that they pass.
    /// `on_contours` are the joints of each one.
    fn trim(&mut self, lines: &Polylines, on_contours: &[Vec<usize>], bounds: &BoundingBox, spacing: f64) {
        let clipped = 1.7 * scale(spacing);
        let radius = 0.8 * scale(spacing);
        // Those without a segment are not part of the grid, which counts the others.
        let numbers: Vec<_> = (0..self.contours.len()).filter(|&i| self.contours[i].len() > 1).collect();
        let contours = std::mem::take(&mut self.contours);
        let grid = Grid::new(
            numbers.iter().map(|&i| contours[i].as_slice()).collect(),
            bounds.inflated(radius * 1.43),
            (clipped.max(radius) + scale(10.)) as i32,
        );
        for line in lines {
            let points = &line.points;
            let (Some(start), Some(end)) = (clip_start(points, clipped), clip_end(points, clipped)) else {
                continue;
            };
            if (start.segment, start.t) >= (end.segment, end.t) {
                continue;
            }
            for i in start.segment..=end.segment {
                let a = if i == start.segment { start.point } else { points[i].cast() };
                let b = if i == end.segment { end.point } else { points[i + 1].cast() };
                let v = (b - a).normalized() * radius;
                let side = Vec2d::new(-v.y, v.x);
                let sides = [(a - v - side, b + v - side), (a - v + side, b + v + side)];
                for (from, to) in sides {
                    for (contour, segment) in grid.along(from.trunc(), to.trunc()) {
                        let ends = grid.segment((contour, segment));
                        let ends = [ends.0.cast(), ends.1.cast()];
                        let joints = &on_contours[contour];
                        if joints.is_empty() || !near(ends, [a, b], radius + SCALED_EPSILON) {
                            continue;
                        }
                        if let Some(covered) = collision(ends, [a, b], radius) {
                            self.cover((contour, segment), covered, joints);
                        }
                    }
                }
            }
        }
        self.contours = contours;
    }

    /// Takes a part of a segment from the joints around it.
    fn cover(&mut self, (contour, segment): (usize, usize), covered: [f64; 2], joints: &[usize]) {
        let lengths = &self.lengths[contour];
        let length = self.length(contour);
        let [from, to] = covered.map(|part| (lengths[segment] + part).min(lengths[segment + 1]));
        let (mut low, mut high) = (joints[0], joints[0]);
        if joints.len() > 1 {
            // `lower_bound_by_predicate()`. A joint at the end of the contour counts as one at its
            // start, so that the steps of the search matter.
            let first = |at: f64| {
                let (mut i, mut count) = (0, joints.len());
                while count > 0 {
                    let step = count / 2;
                    if self.joint(joints[i + step]).at < at {
                        i += step + 1;
                        count -= step + 1;
                    } else {
                        count = step;
                    }
                }
                joints.get(i).copied().unwrap_or(joints[0])
            };
            (low, high) = (first(from), first(to));
            if self.joint(low).at != from {
                low = self.joint(low).prev;
            }
        }
        let mut between = self.joint(low).next;
        while between != high {
            let joint = self.joint_mut(between);
            joint.use_prev();
            joint.use_next();
            between = joint.next;
        }
        let before = ahead(self.joint(low).at, from, length);
        self.joint_mut(low).trim_next(before);
        let after = ahead(to, self.joint(high).at, length);
        self.joint_mut(high).trim_prev(after);
    }

    /// `could_connect_prev()` and `could_connect_next()`: the length of the free part of the
    /// contour to the next joint in this direction.
    fn reach(&self, end: usize, way: Way) -> Option<f64> {
        let joint = self.joint(end);
        let (neighbour, trimmed) = match way {
            Way::Forward => (joint.next, joint.trimmed_next),
            Way::Back => (joint.prev, joint.trimmed_prev),
        };
        let other = self.joint(neighbour);
        let trimmed = trimmed || if way == Way::Forward { other.trimmed_prev } else { other.trimmed_next };
        let (from, to) = if way == Way::Forward { (joint, other) } else { (other, joint) };
        (!joint.used && neighbour != end && !other.used && !trimmed)
            .then(|| ahead(from.at, to.at, self.length(joint.contour)))
    }

    /// `take()`: goes on along the contour from joint `a` at the end of `line` to joint `b` at
    /// the start of `other`, and on to its end.
    fn join(&mut self, line: &mut Polyline, other: &Polyline, a: usize, b: usize, way: Way) {
        let [from, to] = [a, b].map(|end| self.joint(end).point);
        // Both may end at the same point.
        if from != to {
            self.trace(line, self.joint(a).contour, from, to, way);
        }
        line.points.extend_from_slice(&other.points[1..]);
        let (low, high) = if way == Way::Forward { (a, b) } else { (b, a) };
        let mut between = self.joint(low).next;
        if between != high {
            // The last one before `high` stays as it is.
            while self.joint(between).next != high {
                let joint = self.joint_mut(between);
                joint.use_prev();
                joint.use_next();
                between = joint.next;
            }
        }
        self.joint_mut(low).use_next();
        self.joint_mut(high).use_prev();
    }

    /// `take_cw_full()` and `take_ccw_full()`
    fn trace(&self, line: &mut Polyline, contour: usize, from: usize, to: usize, way: Way) {
        let points = &self.contours[contour];
        let mut i = step(from, points.len(), way);
        while i != to {
            line.points.push(points[i]);
            i = step(i, points.len(), way);
        }
        line.points.push(points[i]);
    }

    /// `take_cw_limited()` and `take_ccw_limited()`: the same for no more than `length`.
    fn trace_up_to(
        &self, line: &mut Polyline, contour: usize, from: usize, to: usize, way: Way, length: f64,
    ) {
        let (points, lengths) = (&self.contours[contour], &self.lengths[contour]);
        let whole = self.length(contour);
        let mut i = step(from, points.len(), way);
        let (mut last, mut taken) = (from, 0.);
        loop {
            let part = match way {
                Way::Forward => ahead(lengths[from], lengths[i], whole),
                Way::Back => ahead(lengths[i], lengths[from], whole),
            };
            if part >= length {
                let t = (length - taken) / (part - taken);
                line.points.push((points[last].cast() * (1. - t) + points[i].cast() * t).trunc());
                return;
            }
            line.points.push(points[i]);
            if i == to {
                return;
            }
            (last, taken) = (i, part);
            i = step(i, points.len(), way);
        }
    }

    /// `take_limited()`: goes on from joint `a` towards `b`, but only so far.
    fn anchor(&mut self, line: &mut Polyline, a: usize, b: usize, way: Way, length: f64, half_width: f64) {
        let start = *self.joint(a);
        let free = |joint: &Joint| if way == Way::Forward { joint.free_next } else { joint.free_prev };
        if start.used || free(&start) <= SCALED_EPSILON {
            return;
        }
        let at_start = line.points[0] == self.point(&start);
        let rest = if at_start { std::mem::take(&mut line.points) } else { Vec::new() };
        let whole = self.length(start.contour);
        self.joint_mut(a).used = true;
        if a == b {
            let length = length.min(whole - half_width).max(0.).min(free(&start));
            let joint = self.joint_mut(a);
            joint.use_prev();
            joint.use_next();
            if length > SCALED_EPSILON {
                self.trace_up_to(line, start.contour, start.point, start.point, way, length);
            }
        } else {
            let mut length = length;
            let mut end = a;
            while end != b {
                let joint = *self.joint(end);
                let next = if way == Way::Forward { joint.next } else { joint.prev };
                let other = *self.joint(next);
                let part = match way {
                    Way::Forward => ahead(joint.at, other.at, whole),
                    Way::Back => ahead(other.at, joint.at, whole),
                };
                length = length.min(free(&joint)).min(part - half_width).max(0.);
                match way {
                    Way::Forward => self.joint_mut(end).use_next(),
                    Way::Back => self.joint_mut(end).use_prev(),
                }
                let mut trim = |length| match way {
                    Way::Forward => self.joint_mut(next).trim_prev(length),
                    Way::Back => self.joint_mut(next).trim_next(length),
                };
                if part >= length {
                    if length > SCALED_EPSILON {
                        trim(part - length);
                        self.trace_up_to(line, start.contour, joint.point, other.point, way, length);
                    }
                    break;
                }
                trim(0.);
                self.trace(line, start.contour, joint.point, other.point, way);
                length -= part;
                end = next;
            }
        }
        if at_start {
            line.points.reverse();
            line.points.extend(rest);
        }
    }
}

fn step(i: usize, count: usize, way: Way) -> usize {
    match way {
        Way::Forward => (i + 1) % count,
        Way::Back => (i + count - 1) % count,
    }
}

/// `SegmentPoint`: a place on a line.
struct Clip {
    segment: usize,
    /// Of the segment, from its start.
    t: f64,
    point: Vec2d,
}

/// `clip_start_segment_and_point()`
fn clip_start(points: &[Point], mut distance: f64) -> Option<Clip> {
    for (segment, ends) in points.windows(2).enumerate() {
        let start = ends[0].cast();
        let v = ends[1].cast() - start;
        let length = v.norm();
        if length > distance {
            let t = distance / length;
            return Some(Clip { segment, t, point: start + v * t });
        }
        distance -= length;
    }
    None
}

/// `clip_end_segment_and_point()`
fn clip_end(points: &[Point], mut distance: f64) -> Option<Clip> {
    for (segment, ends) in points.windows(2).enumerate().rev() {
        let end = ends[1].cast();
        let v = ends[0].cast() - end;
        let length = v.norm();
        if length > distance {
            let t = distance / length;
            return Some(Clip { segment, t: 1. - t, point: end + v * t });
        }
        distance -= length;
    }
    None
}

/// Whether the box around `line`, `margin` larger on all sides, meets that around `segment`.
fn near(segment: [Vec2d; 2], line: [Vec2d; 2], margin: f64) -> bool {
    let bounds = |[a, b]: [Vec2d; 2]| [a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)];
    let ([x0, y0, x1, y1], s) = (bounds(line), bounds(segment));
    let (x0, y0, x1, y1) = (x0 - margin, y0 - margin, x1 + margin, y1 + margin);
    !(x1 < s[0] || x0 > s[2] || y1 < s[1] || y0 > s[3])
}

/// `line_rounded_thick_segment_collision()`: from where to where, in units of length, a line
/// of the outline runs through one of the infill with this radius.
fn collision([a, b]: [Vec2d; 2], thick: [Vec2d; 2], radius: f64) -> Option<[f64; 2]> {
    let v = b - a;
    let squared = v.squared_norm();
    let along = thick[1] - thick[0];
    let length = along.norm();
    let radius2 = radius * radius;
    let middle = |a: Vec2d, b: Vec2d| (a + b) * 0.5;
    if squared < SCALED_EPSILON * SCALED_EPSILON {
        let point = middle(a, b);
        let distance2 = if length > SCALED_EPSILON {
            distance2(point, thick)
        } else {
            (middle(thick[0], thick[1]) - point).squared_norm()
        };
        return (distance2 < radius2).then(|| [0., squared.sqrt()]);
    }
    let mut covered = [f64::MAX, f64::MIN];
    let mut extend = |[from, to]: [f64; 2]| covered = [covered[0].min(from), covered[1].max(to)];
    // `ray_circle_intersections_r2_lv2_c()`
    let round = |end: Vec2d, radius2: f64| {
        let p = a - end;
        let c = (-v.y).mul_add(p.x, v.x * p.y);
        let (x, y) = (-v.y * c, v.x * c);
        let d2 = radius2.mul_add(squared, -(c * c));
        if d2 < 0. {
            return None;
        }
        let d = d2.sqrt();
        let first = Vec2d::new((-v.x).mul_add(d, x) / squared, (-v.y).mul_add(d, y) / squared);
        let second = Vec2d::new(v.x.mul_add(d, x) / squared, v.y.mul_add(d, y) / squared);
        let [from, to] = [first, second].map(|point| (point - p).dot(v) / squared);
        let [from, to] = [from.min(to).max(0.), from.max(to).min(1.)];
        (from <= to).then_some([from, to])
    };
    if length > SCALED_EPSILON {
        for end in thick {
            round(end, radius2).into_iter().for_each(&mut extend);
        }
        let x = Vec2d::new(along.x / length, along.y / length);
        let y = Vec2d::new(-x.y, x.x);
        let turned = |v: Vec2d| Vec2d::new(v.dot(x), v.dot(y));
        straight(turned(a - thick[0]), turned(v), length, radius).into_iter().for_each(&mut extend);
    } else {
        // Studio does not square the radius here.
        round(middle(thick[0], thick[1]), radius).into_iter().for_each(&mut extend);
    }
    let length = squared.sqrt();
    (covered[0] <= covered[1]).then(|| covered.map(|part| part * length))
}

/// `liang_barsky_line_clipping_interval()` with a box from (0, -radius) to (length, radius).
fn straight(start: Vec2d, v: Vec2d, length: f64, radius: f64) -> Option<[f64; 2]> {
    let [mut from, mut to] = [0., 1.];
    let sides = [(-v.x, start.x), (v.x, length - start.x), (-v.y, radius + start.y), (v.y, radius - start.y)];
    for (p, q) in sides {
        if p == 0. {
            if q < 0. {
                return None;
            }
            continue;
        }
        let r = q / p;
        if p < 0. {
            if r > to {
                return None;
            }
            from = r.max(from);
        } else {
            if r < from {
                return None;
            }
            to = r.min(to);
        }
    }
    Some([from, to])
}

/// `line_alg::distance_to_squared()`
fn distance2(point: Vec2d, [a, b]: [Vec2d; 2]) -> f64 {
    let (v, w) = (b - a, point - a);
    let squared = v.squared_norm();
    let t = w.dot(v) / squared;
    if squared == 0. || t <= 0. {
        w.squared_norm()
    } else if t >= 1. {
        (point - b).squared_norm()
    } else {
        (v * t - w).squared_norm()
    }
}

/// Lines that became parts of others.
struct Merged(Vec<usize>);

impl Merged {
    /// The line that a joint is now an end of.
    fn line(&mut self, joint: usize) -> usize {
        let line = joint / 2;
        let mut last = line;
        while self.0[last] != last {
            last = self.0[last];
        }
        self.0[line] = last;
        last
    }
}

/// Turns the line around if it does not end, or start, at the point.
fn turn(line: &mut Polyline, point: Point, ends: bool) {
    let points = &mut line.points;
    let wrong = if ends { points[0] } else { points[points.len() - 1] };
    if wrong == point {
        points.reverse();
    }
}

/// `connect_infill()`: `contours` are the outline of the area, `bounds` the box around it.
pub fn connect(
    mut lines: Polylines,
    contours: &[&Polygon],
    bounds: &BoundingBox,
    spacing: f64,
    anchors: Anchors,
) -> Polylines {
    let [length, longest] = [anchors.length, anchors.longest].map(|mm| scale(f64::from(mm)));
    let half_width = 0.5 * scale(spacing);
    let mut outline = Outline::new(&lines, contours, bounds, spacing);
    let mut merged = Merged((0..lines.len()).collect());
    let ends: Vec<_> = (0..outline.joints.len()).filter(|&end| outline.joints[end].is_some()).collect();

    // The shortest connections first.
    let arc = |&end: &usize| Some((end, outline.reach(end, Way::Forward)?));
    let mut arcs: Vec<_> = ends.iter().filter_map(arc).collect();
    std_sort(&mut arcs, |a, b| a.1 < b.1);
    for (a, arc) in arcs {
        let (joint, b) = (*outline.joint(a), outline.joint(a).next);
        let other = *outline.joint(b);
        if joint.used || other.used {
            continue;
        }
        let (i, j) = (merged.line(a), merged.line(b));
        if i == j {
            continue;
        }
        if arc < longest {
            let mut first = std::mem::take(&mut lines[i]);
            let mut second = std::mem::take(&mut lines[j]);
            turn(&mut first, outline.point(&joint), true);
            turn(&mut second, outline.point(&other), false);
            outline.join(&mut first, &second, a, b, Way::Forward);
            lines[i.min(j)] = first;
            merged.0[i.max(j)] = i.min(j);
        } else if length > SCALED_EPSILON {
            outline.anchor(&mut lines[i], a, b, Way::Forward, length, half_width);
            outline.anchor(&mut lines[j], b, a, Way::Back, length, half_width);
        }
    }

    // What is left may only go on along the outline.
    for end in ends {
        let joint = *outline.joint(end);
        if joint.used {
            continue;
        }
        let ways = [(Way::Back, joint.prev), (Way::Forward, joint.next)];
        let mut near = ways.map(|(way, other)| (outline.reach(end, way).unwrap_or(f64::MAX), way, other));
        if near[1].0 < near[0].0 {
            near.reverse();
        }
        // Of two that are as far, Studio takes the same one twice.
        if near[0].0 == near[1].0 {
            near[1] = near[0];
        }
        let i = merged.line(end);
        let mut connected = false;
        for (arc, way, b) in near {
            if arc == f64::MAX || arc > longest {
                break;
            }
            let j = merged.line(b);
            if i == j {
                continue;
            }
            let mut first = std::mem::take(&mut lines[i]);
            let mut second = std::mem::take(&mut lines[j]);
            turn(&mut first, outline.point(&joint), true);
            turn(&mut second, outline.point(outline.joint(b)), false);
            outline.join(&mut first, &second, end, b, way);
            lines[i.min(j)] = first;
            merged.0[i.max(j)] = i.min(j);
            connected = true;
            break;
        }
        if !connected && length > SCALED_EPSILON && joint.free_prev.max(joint.free_next) > SCALED_EPSILON {
            let (way, b) = if joint.free_prev > joint.free_next { ways[0] } else { ways[1] };
            outline.anchor(&mut lines[i], end, b, way, length, half_width);
        }
    }
    lines.retain(|line| !line.points.is_empty());
    lines
}
