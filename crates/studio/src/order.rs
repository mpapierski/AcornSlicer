// SPDX-License-Identifier: AGPL-3.0-only
//! The order in which a layer is printed: Bambu Studio v02.09.02.62, src/libslic3r/GCode.cpp
//! (`process_layer()`, `extrude_perimeters()`, `extrude_infill()`, `extrude_loop()` and
//! `Wipe::wipe()`; Prusa Research, Bambu Lab and contributors).
use crate::extrusion::{Collection, Entity, Loop, Path, Role, chained};
use crate::scale;
use crate::speed::WallSpeeds;
use clipper6::sort::std_sort;
use clipper6::{ExPolygon, Point, Polyline};
use std::hash::{Hash, Hasher};

/// What a stroke belongs to: `description` of `_extrude()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Brim,
    Wall,
    Infill,
}

/// Paths printed without lifting the nozzle between them, in the direction of printing.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub part: Part,
    pub paths: Vec<Path>,
    /// How long the whole loop is, in units, if the paths are one that ends a gap before its
    /// start.
    pub loop_length: Option<f64>,
}

impl Hash for Stroke {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { part, paths, loop_length } = self;
        (part, paths, loop_length.map(f64::to_bits)).hash(h);
    }
}

impl Stroke {
    pub fn is_loop(&self) -> bool {
        self.loop_length.is_some()
    }
}

/// Nozzle position in object coordinates and what was printed there last.
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Head {
    pub at: Point,
    /// `m_wipe.path`: from the end of the last stroke.
    wipe: Vec<Point>,
}

pub struct Layer<'a> {
    /// `lslices`, in the order in which they are printed.
    pub islands: &'a [ExPolygon],
    /// Loops of each island, and all the fills.
    pub walls: &'a [Collection],
    pub fills: &'a [Collection],
}

/// How loops run, end and change speed.
#[derive(Clone, Copy)]
pub struct Loops<'a> {
    /// `print_in_clockwise`
    pub clockwise: bool,
    /// Left open at the end of a loop, in units.
    pub gap: f64,
    /// `smooth_speed_discontinuity_area`
    pub smooth: Option<&'a WallSpeeds>,
    /// `path_touches_bed()`, on the first layer.
    pub on_bed: bool,
    /// The same for walls over air, which can be thicker than their layer.
    pub bridges_on_bed: bool,
}

impl Loops<'_> {
    fn on_bed(&self, path: &Path) -> bool {
        self.on_bed || (self.bridges_on_bed && path.role == Role::OverhangPerimeter)
    }
}

/// The walls and fills that start on one island.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Island {
    pub walls: Vec<Entity>,
    pub fills: Vec<Entity>,
}

impl Head {
    pub fn new(at: Point) -> Self {
        Self { at, wipe: Vec::new() }
    }

    /// `Wipe::wipe()`: goes back over the last stroke, at most the distance in units. Returns
    /// where it passes, with the current position first; a second wipe does nothing.
    pub fn wipe(&mut self, distance: f64) -> Vec<Point> {
        let path = std::mem::take(&mut self.wipe);
        if path.is_empty() {
            return Vec::new();
        }
        let mut line = Polyline { points: vec![self.at] };
        let repeats = path.get(1) == Some(&self.at);
        line.points.extend(path.into_iter().skip(1 + usize::from(repeats)));
        line.clip_end(line.length() - distance);
        if let Some(&end) = line.points.last() {
            self.at = end;
        }
        line.points
    }

    /// `set_origin()`: the same place in coordinates whose origin is there.
    pub fn moved_to(self, origin: Point) -> Self {
        let wipe = self.wipe.into_iter().map(|p| p - origin).collect();
        Self { at: self.at - origin, wipe }
    }

    fn print(&mut self, stroke: Stroke, out: &mut Vec<Stroke>) {
        let Some(last) = stroke.paths.last() else { return };
        self.at = last.last_point();
        self.wipe.clear();
        for path in &stroke.paths {
            let points = &path.polyline.points;
            let repeats = !points.is_empty() && self.wipe.last() == points.first();
            self.wipe.extend_from_slice(&points[usize::from(repeats)..]);
        }
        if !stroke.is_loop() {
            self.wipe.reverse();
        }
        out.push(stroke);
    }
}

/// Assigns walls and fills to the smallest island that holds their first point; the last
/// island takes what starts on none.
pub fn islands(layer: &Layer) -> Vec<Island> {
    let count = layer.islands.len();
    let boxes: Vec<_> = layer.islands.iter().map(|i| i.contour.bounding_box()).collect();
    let mut order: Vec<_> = (0..count).collect();
    let area = |i: usize| {
        let size = boxes[i].size().cast();
        size.x * size.y
    };
    std_sort(&mut order, |&a, &b| area(a) < area(b));
    let holds = |i: usize, p: Point| {
        let b = &boxes[i];
        (b.min.x..b.max.x).contains(&p.x)
            && (b.min.y..b.max.y).contains(&p.y)
            && layer.islands[i].contour.contains(p, true)
    };
    let mut out = vec![Island::default(); count + 1];
    let mut assign = |from: &[Collection], list: fn(&mut Island) -> &mut Vec<Entity>| {
        for collection in from.iter().filter(|c| !c.entities.is_empty()) {
            let first = collection.entities[0].first_point();
            let island = order.iter().copied().find(|&i| holds(i, first)).unwrap_or(count);
            let list = list(&mut out[island]);
            if collection.no_sort {
                list.push(Entity::Collection(collection.clone()));
            } else {
                list.extend_from_slice(&collection.entities);
            }
        }
    };
    assign(layer.fills, |island| &mut island.fills);
    assign(layer.walls, |island| &mut island.walls);
    out
}

/// `extrude_entity()`; `start` chooses where a loop starts.
fn print(
    head: &mut Head,
    entity: Entity,
    part: Part,
    loops: Loops,
    start: &mut impl FnMut(&mut Loop, Point),
    out: &mut Vec<Stroke>,
) {
    let (paths, loop_length) = match entity {
        Entity::Path(path) => (vec![path], None),
        Entity::Multi(paths) => (paths, None),
        Entity::Loop(mut l) => {
            l.orient(!loops.clockwise);
            start(&mut l, head.at);
            let length = l.length();
            let wall = l.paths.first().is_some_and(|path| path.role.is_perimeter());
            let paths = l.clipped(loops.gap);
            let paths = match loops.smooth {
                Some(speeds) if wall => speeds.smooth(paths, |path| loops.on_bed(path)),
                _ => paths,
            };
            (paths, Some(length))
        }
        Entity::Collection(_) => unreachable!("Studio does not print nested collections"),
    };
    head.print(Stroke { part, paths, loop_length }, out);
}

/// Loops of the brim, each started next to the current position.
pub fn brim(head: &mut Head, brim: Vec<Entity>, loops: Loops) -> Vec<Stroke> {
    let mut out = Vec::new();
    for entity in brim {
        print(head, entity, Part::Brim, loops, &mut start_near, &mut out);
    }
    out
}

fn start_near(l: &mut Loop, at: Point) {
    l.split_at(at, false, scale(0.001));
}

/// Walls in their own order, then the fills chained from the end of the walls.
/// `place_seam` starts a loop at its seam, given the current position.
pub fn island(
    head: &mut Head,
    island: Island,
    loops: Loops,
    mut place_seam: impl FnMut(&mut Loop, Point),
) -> Vec<Stroke> {
    let mut out = Vec::new();
    for wall in island.walls {
        print(head, wall, Part::Wall, loops, &mut place_seam, &mut out);
    }
    for fill in chained(island.fills, head.at) {
        let parts = match fill {
            Entity::Collection(c) if c.no_sort => c.entities,
            Entity::Collection(c) => chained(c.entities, head.at),
            entity => vec![entity],
        };
        for entity in parts {
            print(head, entity, Part::Infill, loops, &mut start_near, &mut out);
        }
    }
    out
}
