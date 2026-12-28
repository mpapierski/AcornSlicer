// SPDX-License-Identifier: AGPL-3.0-only
//! Printed paths and their nesting: Bambu Studio v02.09.02.62,
//! src/libslic3r/ExtrusionEntity*.{hpp,cpp} and the chaining of ShortestPath.cpp (Prusa
//! Research, Bambu Lab and contributors).
use crate::arcs::Fit;
use crate::track::{Track, find_near};
use crate::{Flow, scale};
use clipper6::shortest_path::{chain_segments_greedy, chain_segments_greedy_constrained_reversals};
use clipper6::{EPSILON, Line, Point, Polygon, Polygons, Polyline, Polylines, offset_polylines};
use std::hash::{Hash, Hasher};

/// `ExtrusionRole`, in Studio's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    #[default]
    None,
    Perimeter,
    ExternalPerimeter,
    OverhangPerimeter,
    InternalInfill,
    SolidInfill,
    FloatingVerticalShell,
    TopSolidInfill,
    BottomSurface,
    Ironing,
    BridgeInfill,
    GapFill,
    Skirt,
    Brim,
}

impl Role {
    pub fn is_perimeter(self) -> bool {
        matches!(self, Self::Perimeter | Self::ExternalPerimeter | Self::OverhangPerimeter)
    }

    pub fn is_bridge(self) -> bool {
        matches!(self, Self::BridgeInfill | Self::OverhangPerimeter)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub polyline: Polyline,
    pub role: Role,
    pub mm3_per_mm: f64,
    pub width: f32,
    pub height: f32,
    /// Position on the terraced scale of `overhang`: 0 is supported, 5 hangs free.
    pub overhang_degree: f64,
    /// A move between two lines that belong together.
    pub no_extrusion: bool,
    /// `cfFloatingVerticalShell`: hangs over sparse infill.
    pub floating: bool,
    /// Whether it is a bridge over sparse infill, where those over air can have another flow.
    pub over_infill: bool,
    /// Whether it may be printed from its end on.
    pub can_reverse: bool,
    /// In mm/s where `speed` has eased a jump, or zero.
    pub smooth_speed: f64,
    /// Arcs and straight parts; empty until they are fitted.
    pub fitting: Vec<Fit>,
}

impl Hash for Path {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self {
            ref polyline,
            role,
            mm3_per_mm,
            width,
            height,
            overhang_degree,
            no_extrusion,
            floating,
            over_infill,
            can_reverse,
            smooth_speed,
            ref fitting,
        } = *self;
        (polyline, role, fitting).hash(h);
        [no_extrusion, floating, over_infill, can_reverse].hash(h);
        [mm3_per_mm, overhang_degree, smooth_speed].map(f64::to_bits).hash(h);
        [width, height].map(f32::to_bits).hash(h);
    }
}

impl Path {
    pub fn new(role: Role, polyline: Polyline, mm3_per_mm: f64, width: f32, height: f32) -> Self {
        Self {
            polyline,
            role,
            mm3_per_mm,
            width,
            height,
            overhang_degree: 0.,
            no_extrusion: false,
            floating: false,
            over_infill: false,
            can_reverse: true,
            smooth_speed: 0.,
            fitting: Vec::new(),
        }
    }

    /// `path_touches_bed()`: whether it is as thick as everything up to the top of its layer.
    pub fn touches_bed(&self, print_z: f64) -> bool {
        print_z - f64::from(self.height) <= EPSILON
    }

    pub fn first_point(&self) -> Point {
        self.polyline.points[0]
    }

    pub fn last_point(&self) -> Point {
        self.polyline.points[self.polyline.points.len() - 1]
    }

    pub fn length(&self) -> f64 {
        self.polyline.length()
    }

    fn reverse(&mut self) {
        self.edit(Track::reverse);
    }

    /// Area covered by the path at its width and `epsilon` more on each side.
    pub fn covered_by_width(&self, out: &mut Polygons, epsilon: f32) {
        let half = scale(f64::from(self.width / 2.)) as f32;
        out.extend(offset_polylines(&self.polyline, half + epsilon));
    }

    /// Area covered by the path at the spacing of its neighbours.
    pub fn covered_by_spacing(&self, out: &mut Polygons, epsilon: f32) {
        let flow = if self.role.is_bridge() {
            Flow::bridging(self.width, 0.)
        } else {
            Flow::new(self.width, self.height, 0.)
        };
        let half = 0.5 * flow.scaled_spacing() as f32;
        out.extend(offset_polylines(&self.polyline, half + epsilon));
    }
}

/// `ExtrusionLoopRole` flags.
pub mod loop_role {
    pub const DEFAULT: u8 = 1;
    pub const CONTOUR_INTERNAL_PERIMETER: u8 = 1 << 1;
    pub const PERIMETER_HOLE: u8 = 1 << 3;
    pub const SECOND_PERIMETER: u8 = 1 << 4;
}

/// Closed sequence of paths: each starts where the one before it ends.
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Loop {
    pub paths: Vec<Path>,
    /// Flags of `loop_role`.
    pub role: u8,
}

impl Loop {
    pub fn polygon(&self) -> Polygon {
        let points = |p: &Path| p.polyline.points[..p.polyline.points.len() - 1].to_vec();
        self.paths.iter().flat_map(points).collect::<Vec<_>>().into()
    }

    pub fn length(&self) -> f64 {
        self.paths.iter().map(Path::length).sum()
    }

    fn reverse(&mut self) {
        self.paths.iter_mut().for_each(Path::reverse);
        self.paths.reverse();
    }

    /// `split_at_vertex()`: starts the loop at the first corner within the distance.
    pub fn split_at_vertex(&mut self, point: Point, distance: f64) -> bool {
        let find = |path: &Path| find_near(&path.polyline.points, point, distance);
        let found = self.paths.iter().enumerate().find_map(|(i, p)| Some((i, find(p)?)));
        let Some((at, index)) = found else { return false };
        let (before, mut after) = self.paths[at].track().split_at_index(index);
        if self.paths.len() == 1 {
            if before.has_segment() && after.has_segment() {
                after.append(before);
                self.paths[0].edit(|track| *track = after);
            }
            return true;
        }
        let path = self.paths[at].clone();
        self.paths.rotate_left(at);
        self.paths.remove(0);
        if after.has_segment() {
            self.paths.insert(0, path.clone().with_track(after));
        }
        if before.has_segment() {
            self.paths.push(path.with_track(before));
        }
        true
    }

    /// `get_closest_path_and_point()`: path, segment and point, if possible not over air.
    pub fn closest(&self, point: Point, supported: bool) -> (usize, usize, Point) {
        let mut best = (f64::MAX, (0, 0, Point::default()));
        let mut best_supported = best;
        for (i, path) in self.paths.iter().enumerate() {
            // `foot_pt()`
            let mut foot = (f64::MAX, (i, 0, Point::default()));
            for (segment, ends) in path.polyline.points.windows(2).enumerate() {
                let p = Line::new(ends[0], ends[1]).projection(point);
                let squared = (p - point).cast().squared_norm();
                if squared < foot.0 {
                    foot = (squared, (i, segment, p));
                }
            }
            if foot.0 < best.0 {
                best = foot;
            }
            if supported && !path.role.is_bridge() && foot.0 < best_supported.0 {
                best_supported = foot;
            }
        }
        if best_supported.0 < f64::MAX { best_supported.1 } else { best.1 }
    }

    /// `split_at()`: starts the loop at the closest place to a point, or at a corner within
    /// the distance.
    pub fn split_at(&mut self, point: Point, supported: bool, distance: f64) {
        if self.paths.is_empty() {
            return;
        }
        let (at, segment, mut p) = self.closest(point, supported);
        let path = &self.paths[at];
        let ends = [0, 1].map(|i| path.polyline.points[segment + i]);
        let squared = ends.map(|end| (point - end).cast().squared_norm());
        let near = usize::from(squared[0] >= squared[1]);
        if squared[near] < distance * distance {
            p = ends[near];
        }
        let (before, mut after) = path.track().split_at(&mut p);
        if self.paths.len() == 1 {
            let whole = if !before.has_segment() {
                after
            } else if !after.has_segment() {
                before
            } else {
                after.append(before);
                after
            };
            self.paths[0].edit(|track| *track = whole);
        } else {
            let like = Path::new(path.role, Polyline::default(), path.mm3_per_mm, path.width, path.height);
            let like = Path { overhang_degree: path.overhang_degree, ..like };
            let parts = [before, after].into_iter().filter(Track::has_segment);
            let parts: Vec<_> = parts.map(|track| like.clone().with_track(track)).collect();
            self.paths.splice(at..=at, parts);
        }
        self.split_at_vertex(p, scale(0.001));
    }

    /// `clip_end()`: the paths without a length at the end.
    pub fn clipped(mut self, mut distance: f64) -> Vec<Path> {
        while distance > 0.
            && let Some(last) = self.paths.last_mut()
        {
            let length = last.length();
            if length > distance {
                last.edit(|track| track.clip_end(distance));
                break;
            }
            self.paths.pop();
            distance -= length;
        }
        self.paths
    }

    /// Orients the loop and returns whether it had to be reversed.
    pub fn orient(&mut self, counter_clockwise: bool) -> bool {
        let reverse = self.polygon().is_counter_clockwise() != counter_clockwise;
        if reverse {
            self.reverse();
        }
        reverse
    }
}

#[derive(Clone, Debug, Default, PartialEq, Hash)]
pub struct Collection {
    pub entities: Vec<Entity>,
    /// The order is part of the pattern.
    pub no_sort: bool,
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub enum Entity {
    Path(Path),
    /// `ExtrusionMultiPath`: connected paths of different widths.
    Multi(Vec<Path>),
    Loop(Loop),
    Collection(Collection),
}

impl Entity {
    pub fn first_point(&self) -> Point {
        match self {
            Self::Path(path) => path.first_point(),
            Self::Multi(paths) => paths[0].first_point(),
            Self::Loop(l) => l.paths[0].first_point(),
            Self::Collection(c) => c.entities[0].first_point(),
        }
    }

    pub fn last_point(&self) -> Point {
        match self {
            Self::Path(path) => path.last_point(),
            Self::Multi(paths) => paths[paths.len() - 1].last_point(),
            Self::Loop(l) => l.paths[0].first_point(),
            Self::Collection(c) => c.entities[c.entities.len() - 1].last_point(),
        }
    }

    fn can_reverse(&self) -> bool {
        match self {
            Self::Path(path) => path.can_reverse,
            Self::Collection(c) => !c.no_sort,
            Self::Multi(_) | Self::Loop(_) => true,
        }
    }

    fn reverse(&mut self) {
        match self {
            Self::Path(path) => path.reverse(),
            Self::Multi(paths) | Self::Loop(Loop { paths, .. }) => {
                paths.iter_mut().for_each(Path::reverse);
                paths.reverse();
            }
            Self::Collection(c) => {
                let open = |e: &&mut Self| !matches!(e, Self::Loop(_));
                c.entities.iter_mut().filter(open).for_each(Self::reverse);
                c.entities.reverse();
            }
        }
    }

    pub fn covered_by_width(&self, out: &mut Polygons, epsilon: f32) {
        match self {
            Self::Path(path) => path.covered_by_width(out, epsilon),
            Self::Multi(paths) => paths.iter().for_each(|p| p.covered_by_width(out, epsilon)),
            Self::Loop(l) => l.paths.iter().for_each(|p| p.covered_by_width(out, epsilon)),
            Self::Collection(c) => c.entities.iter().for_each(|e| e.covered_by_width(out, epsilon)),
        }
    }

    pub fn covered_by_spacing(&self, out: &mut Polygons, epsilon: f32) {
        match self {
            Self::Path(path) => path.covered_by_spacing(out, epsilon),
            Self::Multi(paths) | Self::Loop(Loop { paths, .. }) => {
                paths.iter().for_each(|p| p.covered_by_spacing(out, epsilon));
            }
            Self::Collection(c) => {
                c.entities.iter().for_each(|e| e.covered_by_spacing(out, epsilon));
            }
        }
    }
}

/// `extrusion_paths_append()`: leaves out polylines without a segment.
pub fn append_paths(out: &mut Vec<Path>, polylines: Polylines, like: &Path) {
    let valid = polylines.into_iter().filter(|p| p.points.len() >= 2);
    out.extend(valid.map(|polyline| Path { polyline, ..like.clone() }));
}

/// `chain_and_reorder_extrusion_paths()` from the first point of the first path.
pub fn chain_paths(paths: Vec<Path>) -> Vec<Path> {
    let ends = |i: usize, first| if first { paths[i].first_point() } else { paths[i].last_point() };
    let chain = chain_segments_greedy(ends, paths.len(), Some(paths[0].first_point()));
    let mut paths: Vec<_> = paths.into_iter().map(Some).collect();
    let take = |(i, reverse): (usize, bool)| {
        let mut path = paths[i].take().expect("each path is visited once");
        if reverse {
            path.reverse();
        }
        path
    };
    chain.into_iter().map(take).collect()
}

/// `chain_and_reorder_extrusion_entities()`: without empty collections.
pub fn chained(entities: Vec<Entity>, near: Point) -> Vec<Entity> {
    let empty = |e: &Entity| matches!(e, Entity::Collection(c) if c.entities.is_empty());
    let mut entities: Vec<_> = entities.into_iter().filter(|e| !empty(e)).collect();
    let chain = chain_entities(&entities, near);
    let mut take = |(i, reverse): (usize, bool)| {
        let none = Entity::Collection(Collection::default());
        let mut entity = std::mem::replace(&mut entities[i], none);
        if reverse {
            entity.reverse();
        }
        entity
    };
    chain.into_iter().map(&mut take).collect()
}

/// `chain_extrusion_entities()`: indices and whether to reverse. Loops are never reversed.
pub fn chain_entities(entities: &[Entity], near: Point) -> Vec<(usize, bool)> {
    let ends = |i: usize, first| {
        if first { entities[i].first_point() } else { entities[i].last_point() }
    };
    let can_reverse = |i: usize| entities[i].can_reverse();
    let chain =
        chain_segments_greedy_constrained_reversals(ends, can_reverse, entities.len(), Some(near));
    let is_loop = |i: usize| matches!(entities[i], Entity::Loop(_));
    chain.into_iter().map(|(i, reverse)| (i, reverse && !is_loop(i))).collect()
}

impl Path {
    pub(crate) fn reversed(mut self, reverse: bool) -> Self {
        if reverse {
            self.reverse();
        }
        self
    }
}
