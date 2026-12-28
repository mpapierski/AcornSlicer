// SPDX-License-Identifier: AGPL-3.0-only
//! How the nozzle moves along strokes and between them: Bambu Studio v02.09.02.62,
//! src/libslic3r/GCode.cpp (`change_layer()`, `travel_to()`, `needs_retraction()`, `retract()`,
//! `_extrude()` and `Wipe::wipe()`), GCodeWriter.cpp, Extruder.cpp,
//! GCode/RetractWhenCrossingPerimeters.cpp and `PrintObject::detect_overhangs_for_lift()`
//! (Prusa Research, Bambu Lab and contributors).
use crate::aabb_lines::LineTree;
use crate::extrusion::{Collection, Entity, Path, Role};
use crate::labels::{Label, LayerObjects, Objects};
use crate::order::Stroke;
use crate::surfaces::{Kind, Surface};
use crate::{scale, unscale};
use clipper6::clipper_utils::clip_clipper_polygons_with_subject_bbox;
use clipper6::ex_polygon::get_extents;
use clipper6::point::Vec2d;
use clipper6::{
    ApplySafetyOffset, BoundingBox, EPSILON, ExPolygon, ExPolygons, Line, Point, Polygon,
    Polyline, SCALED_EPSILON, diff_ex, diff_pl, intersection_pl, offset_ex, offset2_ex,
};
use std::cell::OnceCell;
use std::f64::consts::PI;
use std::fmt::{self, Display, Formatter};
use std::hash::{Hash, Hasher};

/// `GCodeWriter::slope_threshold`
const SLOPE: f64 = 3. * PI / 180.;
/// `g_min_overhang_percent_for_lift`
const SUPPORTED: f32 = 0.3;
/// `protect_z`, in millimetres: overhangs this far below still count.
const PROTECTED: f32 = 0.4;
/// Share of the retraction that a wipe spreads over its path.
const WIPED: f64 = 0.95;

/// `LiftType`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lift {
    Normal,
    Slope,
    Spiral,
}

/// In mm/s², zero if not set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Accelerations {
    pub default: u32,
    pub first_layer: u32,
    pub outer_wall: u32,
    pub inner_wall: u32,
    pub sparse: u32,
    pub top: u32,
    pub travel: u32,
    pub first_layer_travel: u32,
    /// To outer walls closer than the shortest travel with a retraction.
    pub short_travel: u32,
    /// Largest of the machine.
    pub limit: u32,
}

/// In millimetres and mm/s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// `extruder_offset`
    pub nozzle: [f64; 2],
    /// `retraction_length`
    pub retraction: f64,
    pub retract_speed: f64,
    pub unretract_speed: f64,
    /// `retraction_minimum_travel`
    pub min_travel: f64,
    pub on_layer_change: bool,
    /// `wipe_distance`, or None without `wipe`.
    pub wipe: Option<f64>,
    /// `retract_before_wipe`, as a fraction.
    pub before_wipe: f64,
    /// `z_hop` and the heights between which it applies.
    pub hop: f64,
    pub hop_above: f64,
    pub hop_below: f64,
    /// `z_hop_types`, or None for `zhtAuto`.
    pub lift: Option<Lift>,
    /// Corners of the bed, if a spiral has to stay on it.
    pub bed: Option<[[f64; 2]; 2]>,
    /// `reduce_infill_retraction_mode`, resolved for the material: how far travels between
    /// fills stay away from walls. None if every one of them retracts.
    pub wall_distance: Option<f64>,
    pub travel_speed: f64,
    pub accelerations: Accelerations,
}

/// What the cooling does with a line that only sets the speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pace {
    /// `;_EXTRUDE_SET_SPEED`: may slow down to let the layer cool.
    Adjustable,
    /// An outer wall that does not slow down.
    Fixed,
    /// `;_WIPE`
    Wipe,
    /// Bridges, which have no mark. An empty line stays where the speed is the same.
    Bridge,
    /// Between the marks of a slow path `;_EXTRUDE_SET_SPEED` means nothing, and stays.
    Marked,
}

/// What `process_layer()` writes besides the paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    /// `before_layer_change_gcode`
    BeforeLayerChange,
    /// `layer_change_gcode`
    LayerChange,
    /// `;_SET_FAN_SPEED_CHANGING_LAYER`
    Fans,
    /// The print can go on after a loss of power from here, and no longer from there.
    Recovery,
    Closed,
    /// The camera looks at the first layer.
    Scan,
    /// Those of the layers after the first.
    Temperatures,
    /// `time_lapse_gcode`
    Picture,
    /// Those of the first layer, for the next of the objects that are printed one after another.
    Restart,
}

/// One line of G-code. Coordinates are in millimetres on the plate, speeds in mm/min.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    /// `; CHANGE_LAYER`, with the top of the layer and its thickness.
    Layer { z: f64, height: f32 },
    Mark(Mark),
    /// `; OBJECT_ID`
    Object(u32),
    Label(Label),
    Role(Role),
    Width(f32),
    Height(f32),
    /// Around paths that are printed slowly for what is below them.
    SlowStart,
    SlowEnd,
    Acceleration(u32),
    /// In mm/min, for the lines that follow, with their `get_overhang_degree()` and whether they
    /// are an external perimeter.
    Speed { speed: f64, pace: Pace, overhang: i32, outer: bool },
    /// Moves along the given axes only.
    Travel { to: [f64; 3], axes: Axes, speed: f64 },
    /// One turn around the center, given from the start.
    Spiral { z: f64, center: [f64; 2], speed: f64 },
    /// Without filament between two lines that belong together.
    Line { to: [f64; 2], filament: Option<Material> },
    Arc { to: [f64; 2], center: [f64; 2], ccw: bool, filament: Option<Material> },
    Filament { amount: f64, speed: f64 },
    WipeStart,
    WipeEnd,
}

/// What goes through the nozzle along a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Material {
    /// Plastic of a path along a part of it, in mm. How much filament that takes comes from both
    /// numbers, since their product is rounded.
    Deposit { mm3_per_mm: f64, length: f64 },
    /// In mm, negative while wiping.
    Filament(f64),
}

impl Material {
    /// In mm³ for a deposit, or else in mm of filament.
    #[must_use]
    pub fn amount(self) -> f64 {
        match self {
            Self::Deposit { mm3_per_mm, length } => mm3_per_mm * length,
            Self::Filament(mm) => mm,
        }
    }
}

impl Hash for Command {
    fn hash<H: Hasher>(&self, h: &mut H) {
        std::mem::discriminant(self).hash(h);
        let bits = |v: &[f64], h: &mut H| v.iter().for_each(|v| v.to_bits().hash(h));
        match *self {
            Self::Layer { z, height } => (z.to_bits(), height.to_bits()).hash(h),
            Self::Mark(mark) => mark.hash(h),
            Self::Object(id) => id.hash(h),
            Self::Label(label) => label.hash(h),
            Self::Role(role) => role.hash(h),
            Self::Width(mm) | Self::Height(mm) => mm.to_bits().hash(h),
            Self::Acceleration(a) => a.hash(h),
            Self::Speed { speed, pace, overhang, outer } => {
                (speed.to_bits(), pace, overhang, outer).hash(h)
            }
            Self::Travel { to: [x, y, z], axes, speed } => {
                axes.hash(h);
                bits(&[x, y, z, speed], h);
            }
            Self::Spiral { z, center: [i, j], speed } => bits(&[z, i, j, speed], h),
            Self::Line { to: [x, y], filament } => (x.to_bits(), y.to_bits(), filament).hash(h),
            Self::Arc { to: [x, y], center: [i, j], ccw, filament } => {
                (ccw, filament).hash(h);
                bits(&[x, y, i, j], h);
            }
            Self::Filament { amount, speed } => bits(&[amount, speed], h),
            Self::SlowStart | Self::SlowEnd | Self::WipeStart | Self::WipeEnd => {}
        }
    }
}

impl Hash for Material {
    fn hash<H: Hasher>(&self, h: &mut H) {
        std::mem::discriminant(self).hash(h);
        match *self {
            Self::Deposit { mm3_per_mm, length } => (mm3_per_mm.to_bits(), length.to_bits()).hash(h),
            Self::Filament(mm) => mm.to_bits().hash(h),
        }
    }
}

impl Command {
    /// `_extrude()`: the filament for a deposit, of which a cubic millimetre takes `per_mm3`.
    pub fn feed(&mut self, per_mm3: f64) {
        if let Self::Line { filament: Some(material), .. } | Self::Arc { filament: Some(material), .. } = self
            && let Material::Deposit { mm3_per_mm, length } = *material
        {
            *material = Material::Filament(per_mm3 * mm3_per_mm * length);
        }
    }

    /// Whether the nozzle or the filament moves.
    #[must_use]
    pub fn moves(&self) -> bool {
        use Command::{Arc, Filament, Line, Spiral, Travel};
        matches!(self, Travel { .. } | Spiral { .. } | Line { .. } | Arc { .. } | Filament { .. })
    }
}

/// Which coordinates a line spells out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axes {
    Xy,
    Xyz,
    Z,
}

/// `GCodeFormatter::emit_axis()`: a letter and a number, rounded to the given count of
/// decimals and without zeros at both ends.
pub struct Word(pub char, pub f64, pub usize);

impl Display for Word {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let &Self(axis, value, digits) = self;
        let unit = 10_i64.pow(digits as u32);
        let v = (value * unit as f64).round() as i64;
        let (whole, part) = (v.unsigned_abs() / unit as u64, v.unsigned_abs() % unit as u64);
        write!(f, " {axis}{}", if v < 0 { "-" } else { "" })?;
        if whole > 0 || part == 0 {
            write!(f, "{whole}")?;
        }
        if part > 0 {
            write!(f, ".{}", format!("{part:0digits$}").trim_end_matches('0'))?;
        }
        Ok(())
    }
}

/// `%g`: six significant digits, without zeros at the end.
pub struct General(pub f64);

impl Display for General {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let scientific = format!("{:.5e}", self.0);
        let (digits, exponent) = scientific.split_once('e').ok_or(fmt::Error)?;
        let exponent: i32 = exponent.parse().map_err(|_| fmt::Error)?;
        let short = |s: &str| -> String {
            if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').into() } else { s.into() }
        };
        if (-4..6).contains(&exponent) {
            let places = (5 - exponent) as usize;
            f.write_str(&short(&format!("{:.places$}", self.0)))
        } else {
            write!(f, "{}e{exponent:+03}", short(digits))
        }
    }
}

impl Role {
    /// `ExtrusionEntity::role_to_string()`
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "Undefined",
            Self::Perimeter => "Inner wall",
            Self::ExternalPerimeter => "Outer wall",
            Self::OverhangPerimeter => "Overhang wall",
            Self::InternalInfill => "Sparse infill",
            Self::SolidInfill => "Internal solid infill",
            Self::FloatingVerticalShell => "Floating vertical shell",
            Self::TopSolidInfill => "Top surface",
            Self::BottomSurface => "Bottom surface",
            Self::Ironing => "Ironing",
            Self::BridgeInfill => "Bridge",
            Self::GapFill => "Gap infill",
            Self::Skirt => "Skirt",
            Self::Brim => "Brim",
        }
    }
}

/// Marks that something else replaces are empty.
impl Display for Command {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let length = |axis, v| Word(axis, v, 3);
        let filament = |f: &mut Formatter, material: Option<Material>| match material {
            Some(material) => write!(f, "{}", Word('E', material.amount(), 5)),
            None => Ok(()),
        };
        match *self {
            Self::Layer { z, height } => {
                let (z, height) = (General(z), General(height.into()));
                write!(f, "; CHANGE_LAYER\n; Z_HEIGHT: {z}\n; LAYER_HEIGHT: {height}")
            }
            Self::Mark(Mark::Recovery) => write!(f, "; open powerlost recovery\nM1003 S1"),
            Self::Mark(Mark::Closed) => write!(f, "; close powerlost recovery\nM1003 S0"),
            Self::Mark(Mark::Scan) => {
                write!(f, "M976 S1 P1 ; scan model before printing 2nd layer\nM400 P100")
            }
            Self::Mark(_) => Ok(()),
            Self::Object(id) => write!(f, "; OBJECT_ID: {id}"),
            Self::Label(label) => write!(f, "{label}"),
            Self::Role(role) => write!(f, "; FEATURE: {}", role.name()),
            Self::Width(mm) => write!(f, "; LINE_WIDTH: {}", General(mm.into())),
            Self::Height(mm) => write!(f, "; LAYER_HEIGHT: {}", General(mm.into())),
            Self::SlowStart => write!(f, "; Slow Down Start"),
            Self::SlowEnd => write!(f, "; Slow Down End"),
            Self::Acceleration(a) => write!(f, "M204 S{a}"),
            Self::Speed { speed, .. } => write!(f, "G1{}", length('F', speed)),
            Self::Travel { to: [x, y, z], axes, speed } => {
                write!(f, "G1")?;
                if axes != Axes::Z {
                    write!(f, "{}{}", length('X', x), length('Y', y))?;
                }
                if axes != Axes::Xy {
                    write!(f, "{}", length('Z', z))?;
                }
                write!(f, "{}", length('F', speed))
            }
            Self::Spiral { z, center: [i, j], speed } => {
                let (z, i, j) = (length('Z', z), length('I', i), length('J', j));
                write!(f, "G17\nG3{z}{i}{j} P1 {}", length('F', speed))
            }
            Self::Line { to: [x, y], filament: e } => {
                write!(f, "G1{}{}", length('X', x), length('Y', y))?;
                filament(f, e)
            }
            Self::Arc { to: [x, y], center: [i, j], ccw, filament: e } => {
                write!(f, "G{}{}{}", if ccw { 3 } else { 2 }, length('X', x), length('Y', y))?;
                write!(f, "{}{}", length('I', i), length('J', j))?;
                filament(f, e)
            }
            Self::Filament { amount, speed } => {
                write!(f, "G1{}{}", Word('E', amount, 5), length('F', speed))
            }
            Self::WipeStart => write!(f, "; WIPE_START"),
            Self::WipeEnd => write!(f, "; WIPE_END"),
        }
    }
}

/// `loverhangs` of a layer: what may curl up, so that travels over it lift at once.
#[derive(Clone, Debug, PartialEq)]
pub struct Overhangs {
    pub areas: ExPolygons,
    bounds: BoundingBox,
}

impl std::hash::Hash for Overhangs {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        // The bounds are those of the areas.
        let Self { areas, bounds: _ } = self;
        areas.hash(h);
    }
}

impl Overhangs {
    /// `detect_overhangs_for_lift()`; `width` is the general line width. `islands` are the
    /// `lslices` of the layer, `below` those of the one below. The first layer has none.
    pub fn new(islands: &ExPolygons, below: Option<&ExPolygons>, width: f32) -> Self {
        let areas = below.map_or_else(ExPolygons::new, |below| {
            let supported = offset_ex(below, scale(f64::from(width * SUPPORTED)) as f32);
            let areas = diff_ex(islands, &supported, ApplySafetyOffset::No);
            let tenth = f64::from(0.1_f32) * scale(f64::from(width));
            offset2_ex(&areas, -tenth as f32, tenth as f32)
        });
        let bounds = get_extents(&areas);
        Self { areas, bounds }
    }

    fn crossed_by(&self, travel: &Polyline, bounds: &BoundingBox, shift: Point) -> bool {
        self.areas.iter().any(|area| {
            let moved = |ring: &Polygon| -> Polygon {
                ring.points.iter().map(|&p| p + shift).collect::<Vec<_>>().into()
            };
            let area = ExPolygon {
                contour: moved(&area.contour),
                holes: area.holes.iter().map(moved).collect(),
            };
            area.contour.bounding_box().overlap(bounds) && !intersection_pl(travel, &area).is_empty()
        })
    }
}

/// `get_certain_layers()`: whether travels at `print_z` could hit what curls up on a layer.
#[must_use]
pub fn is_near(layer_z: f64, print_z: f64) -> bool {
    let end = print_z as f32;
    let start = (end - PROTECTED).max(0.);
    layer_z >= f64::from(start) && layer_z <= f64::from(end) + EPSILON
}

/// One copy of an object on the plate.
#[derive(Clone)]
pub struct Instance<'a> {
    /// `shift_without_plate_offset()`
    pub shift: Point,
    /// Of the layers that are near.
    pub overhangs: Vec<&'a Overhangs>,
}

impl Instance<'_> {
    /// The loop over an instance in `needs_retraction()`.
    fn overhangs_under(&self, travel: &Polyline) -> bool {
        let mut bounds = BoundingBox::default();
        self.overhangs.iter().for_each(|o| bounds.merge(&o.bounds));
        if !bounds.defined {
            return false;
        }
        let bounds = bounds.inflated(scale(EPSILON));
        let corners = [bounds.min + self.shift, bounds.max + self.shift];
        let bounds = BoundingBox::new(corners[0], corners[1]);
        let travel_bounds = travel.bounding_box();
        let [min, max] = corners;
        let around = [min, Point { x: max.x, y: min.y }, max, Point { x: min.x, y: max.y }];
        bounds.overlap(&travel_bounds)
            && !intersection_pl(travel, &Polygon::from(around.to_vec())).is_empty()
            && self.overhangs.iter().any(|o| o.crossed_by(travel, &travel_bounds, self.shift))
    }
}

/// `RetractWhenCrossingPerimeters` for one layer.
pub struct Inside<'a> {
    islands: Vec<(&'a ExPolygon, BoundingBox)>,
    walls: &'a [Collection],
    lines: OnceCell<LineTree>,
}

impl<'a> Inside<'a> {
    /// The typed `slices` of the layer and its walls.
    pub fn new(slices: &'a [Surface], walls: &'a [Collection]) -> Self {
        let internal = |s: &&Surface| {
            use Kind::{Internal, InternalBridge, InternalSolid, InternalVoid};
            matches!(s.kind, Internal | InternalBridge | InternalSolid | InternalVoid)
        };
        let islands = slices.iter().filter(internal).map(|s| &s.expolygon);
        let islands = islands.map(|e| (e, e.contour.bounding_box())).collect();
        Self { islands, walls, lines: OnceCell::new() }
    }

    fn lines(&self) -> &LineTree {
        self.lines.get_or_init(|| {
            let mut lines = Vec::new();
            for (island, _) in &self.islands {
                lines.extend(island.contours().flat_map(Polygon::lines));
            }
            if !self.islands.is_empty() {
                self.walls.iter().for_each(|c| wall_lines(&c.entities, &mut lines));
            }
            LineTree::new(lines.iter().map(|l| [l.a, l.b].map(Point::cast)).collect())
        })
    }

    /// `travel_inside_internal_regions_no_wall_crossing()`
    fn holds(&self, travel: &Polyline, distance: i32, longest: i32) -> bool {
        let touched = travel.bounding_box();
        let near = touched.inflated(SCALED_EPSILON);
        let holds = |(island, bounds): &(&ExPolygon, BoundingBox)| {
            bounds.overlap(&touched) && {
                let clipped = clip_clipper_polygons_with_subject_bbox(*island, &near, false);
                diff_pl(travel, &clipped).is_empty()
            }
        };
        self.islands.iter().any(holds)
            && !travel.lines().iter().any(|l| self.lines().is_crossed_by(l))
            && !self.follows_wall(travel, distance, longest)
    }

    /// `travel_near_perimeters_too_long()`
    fn follows_wall(&self, travel: &Polyline, distance: i32, longest: i32) -> bool {
        if distance <= 0 || longest <= 0 || travel.length() <= f64::from(longest) {
            return false;
        }
        let short = 0.5 * f64::from(longest);
        let points: Vec<_> = travel.points.iter().map(|p| p.cast()).collect();
        let (mut segment, mut offset, mut at) = (0, 0., points[0]);
        let mut advance = |mut distance: f64| -> Option<Vec2d> {
            while segment + 1 < points.len() {
                let start = points[segment];
                let along = points[segment + 1] - start;
                let length = along.norm();
                if length > 0. {
                    let available = length - offset;
                    if distance <= available {
                        offset += distance;
                        return Some(start + along * (offset / length));
                    }
                    distance -= available;
                }
                segment += 1;
                offset = 0.;
            }
            None
        };
        let (mut was_near, mut step, mut followed) = (false, 0., 0.);
        loop {
            let hit = self.lines().closest(at.trunc().cast());
            let to_wall = hit.map_or(f64::INFINITY, |hit| hit.squared_distance.sqrt());
            let near = to_wall <= f64::from(distance);
            if near {
                followed = if was_near { followed + step } else { 0. };
                if followed >= f64::from(longest) {
                    return true;
                }
            } else {
                followed = 0.;
            }
            step = if near { short } else { short.max(to_wall - f64::from(distance)) };
            was_near = near;
            match advance(step) {
                Some(next) => at = next,
                None => return false,
            }
        }
    }
}

/// Lines of `collect_polylines()`. It takes the paths of a loop as one, also where one does not
/// start at the end of the last.
fn wall_lines(entities: &[Entity], out: &mut Vec<Line>) {
    for entity in entities {
        match entity {
            Entity::Path(path) => out.extend(path.polyline.lines()),
            Entity::Multi(parts) => {
                let first = parts.first().and_then(|path| path.polyline.points.first());
                let others = parts.iter().flat_map(|path| path.polyline.points.iter().skip(1));
                let points = first.into_iter().chain(others).copied().collect();
                out.extend(Polyline { points }.lines());
            }
            Entity::Loop(l) => {
                let mut points = l.polygon().points;
                points.extend(points.first().copied());
                out.extend(Polyline { points }.lines());
            }
            Entity::Collection(c) => wall_lines(&c.entities, out),
        }
    }
}

/// The nozzle and the filament: `GCodeWriter`, `Extruder` and what `GCode` knows about them.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    at: [f64; 3],
    /// Whether custom G-code has not moved the nozzle since.
    known: bool,
    lifted: f64,
    /// A lift that waits for the next travel.
    pending: Option<(f64, Lift)>,
    retracted: f64,
    speed: f64,
    acceleration: u32,
    /// `m_acceleration`: of the next extrusion.
    next_acceleration: u32,
    /// `m_last_pos`, `m_origin` and `m_wipe.path`, in the coordinates of the object.
    last: Point,
    origin: [f64; 2],
    wipe: Vec<Point>,
    last_role: Role,
    first_layer: bool,
    /// `m_nominal_z`
    layer_z: f64,
    /// `m_need_change_layer_lift_z`
    layer_changed: bool,
    /// `m_last_layer_z` and `m_max_layer_z`
    top: f32,
    highest: f32,
    /// `m_second_layer_things_done`
    second_layer_done: bool,
    /// Role, width and height that the viewer knows.
    shown: (Option<Role>, f32, f32),
    /// `m_gcode_label_objects_end`: the object whose label ends before the next travel.
    labelled: Option<Objects>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            at: [0.; 3],
            known: false,
            lifted: 0.,
            pending: None,
            retracted: 0.,
            speed: 0.,
            acceleration: 0,
            next_acceleration: 0,
            last: Point { x: 0, y: 0 },
            origin: [0.; 2],
            wipe: Vec::new(),
            last_role: Role::None,
            first_layer: true,
            layer_z: 0.,
            layer_changed: false,
            top: 0.,
            highest: 0.,
            second_layer_done: false,
            shown: (None, 0., 0.),
            labelled: None,
        }
    }
}

impl Hash for State {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self {
            at: [x, y, z],
            known,
            lifted,
            pending,
            retracted,
            speed,
            acceleration,
            next_acceleration,
            last,
            origin: [i, j],
            ref wipe,
            last_role,
            first_layer,
            layer_z,
            layer_changed,
            top,
            highest,
            second_layer_done,
            shown: (role, width, height),
            labelled,
        } = *self;
        let pending = pending.map(|(hop, lift)| (hop.to_bits(), lift));
        [x, y, z, i, j, lifted, retracted, speed, layer_z].map(f64::to_bits).hash(h);
        [top, highest, width, height].map(f32::to_bits).hash(h);
        [known, first_layer, layer_changed, second_layer_done].hash(h);
        (pending, acceleration, next_acceleration, last).hash(h);
        (wipe, last_role, role, labelled).hash(h);
    }
}

impl State {
    /// `get_position()`, for the machine.
    #[must_use]
    pub fn position(&self) -> [f64; 3] {
        self.at
    }
}

/// Moves the nozzle through a layer.
pub struct Printer<'a> {
    settings: &'a Settings,
    /// Copies of objects that a travel could hit.
    instances: &'a [Instance<'a>],
    /// `m_gcode_label_objects_start`: the object whose label starts before the next travel.
    label: Option<Objects>,
    pub commands: Vec<Command>,
    pub now: State,
}

impl<'a> Printer<'a> {
    pub fn new(settings: &'a Settings, instances: &'a [Instance<'a>], now: State) -> Self {
        Self { settings, instances, label: None, commands: Vec::new(), now }
    }

    /// `set_origin()`, with the shift of the instance.
    pub fn set_origin(&mut self, shift: Point) {
        let origin = [shift.x, shift.y].map(|v| unscale(v.into()));
        let [x, y] = std::array::from_fn(|i| scale(self.now.origin[i] - origin[i]));
        let by = Point::lrint(x, y);
        self.now.last = self.now.last + by;
        self.now.wipe.iter_mut().for_each(|p| *p = *p + by);
        self.now.origin = origin;
    }

    /// `point_to_gcode()`
    fn place(&self, p: Point) -> [f64; 2] {
        let p = [p.x, p.y].map(|v| unscale(v.into()));
        std::array::from_fn(|i| p[i] + self.now.origin[i] - self.settings.nozzle[i])
    }

    /// `process_layer()` until the first object: retracts, wipes and lifts. With `scan` the printer
    /// inspects the first layer before the next, so the filament goes back and forth. `objects` is
    /// for a plate with labels.
    pub fn change_layer(&mut self, print_z: f64, first: bool, scan: bool, objects: Option<LayerObjects>) {
        let top = print_z as f32;
        let height = if first { top } else { top - self.now.top };
        self.commands.push(Command::Layer { z: print_z, height });
        self.mark(Mark::BeforeLayerChange);
        self.now.top = top;
        self.now.highest = self.now.highest.max(top);
        self.now.shown.2 = height;
        if self.settings.on_layer_change && self.moves_z(print_z) {
            self.retract(self.settings.lift.unwrap_or(Lift::Spiral), false);
        }
        self.change_labels();
        if let Some(remaining) = objects.and_then(|objects| objects.remaining) {
            self.commands.push(Command::Label(Label::Remaining(remaining)));
        }
        self.now.layer_changed = true;
        self.now.layer_z = print_z;
        self.now.first_layer = first;
        self.mark(Mark::LayerChange);
        self.mark(Mark::Fans);
        let accelerations = &self.settings.accelerations;
        let first_layer = if accelerations.default > 0 { accelerations.first_layer } else { 0 };
        if first && first_layer > 0 {
            self.now.next_acceleration = first_layer;
        }
        if !first && !std::mem::replace(&mut self.now.second_layer_done, true) {
            self.mark(Mark::Recovery);
            if scan {
                self.retract(Lift::Normal, false);
                self.mark(Mark::Scan);
                self.unlift();
                self.unretract();
            }
            if first_layer > 0 {
                self.now.next_acceleration = self.settings.accelerations.default;
            }
            self.mark(Mark::Temperatures);
        }
        if self.settings.on_layer_change {
            let straight = self.settings.lift == Some(Lift::Normal);
            self.retract(if straight { Lift::Normal } else { Lift::Spiral }, true);
        }
        let around = objects.map(|LayerObjects { number, printed, .. }| {
            [Label::LayerStart(number, printed), Label::LayerStop(number, printed)].map(Command::Label)
        });
        self.commands.extend(around.map(|[start, _]| start));
        self.mark(Mark::Picture);
        self.commands.extend(around.map(|[_, stop]| stop));
        // The camera may need the nozzle elsewhere.
        self.now.known = false;
    }

    fn mark(&mut self, mark: Mark) {
        self.commands.push(Command::Mark(mark));
    }

    /// After the last layer, or after that of each object that is printed by itself.
    pub fn close_recovery(&mut self) {
        if std::mem::take(&mut self.now.second_layer_done) {
            self.mark(Mark::Closed);
        }
    }

    /// `_do_export()` after an object that is printed by itself: its label ends, and only those
    /// that are left can still be skipped.
    pub fn finish_object(&mut self, left: Option<Objects>) {
        self.change_labels();
        self.commands.extend(left.map(|left| Command::Label(Label::Remaining(left))));
        self.close_recovery();
    }

    /// `_do_export()` from a finished object to the origin of the next, above all that is printed.
    /// `inside` is the last layer of the one that is finished.
    pub fn next_object(&mut self, shift: Point, inside: &Inside) {
        self.set_origin(shift);
        self.retract(Lift::Spiral, false);
        self.travel_to_z(f64::from(self.now.highest) + self.settings.hop);
        self.travel_to(Point::default(), Role::None, inside);
        self.mark(Mark::Restart);
    }

    /// What `_do_export()` moves after the last layer, and that no object is left to skip.
    pub fn finish(&mut self, objects: Option<Objects>) {
        self.retract(Lift::Spiral, true);
        self.change_labels();
        let none = objects.map(|objects| Command::Label(Label::Remaining(objects.none())));
        self.commands.extend(none);
    }

    /// An object of `process_layer()` at its place on the plate, whose paths `print` adds. It
    /// has no label without them.
    pub fn object(&mut self, id: u32, label: Option<Objects>, shift: Point, print: impl FnOnce(&mut Self)) {
        self.commands.push(Command::Object(id));
        self.label = label;
        self.set_origin(shift);
        print(self);
        if self.label.take().is_none() {
            self.now.labelled = label;
        }
    }

    /// `add_object_change_labels()`
    fn change_labels(&mut self) {
        let stop = self.now.labelled.take().map(Label::Stop);
        let start = self.label.take().map(Label::Start);
        self.commands.extend([stop, start].into_iter().flatten().map(Command::Label));
    }

    /// Paths of a stroke after the move to its start. `speed` is in mm/s.
    pub fn stroke(&mut self, stroke: &Stroke, inside: &Inside, speed: impl Fn(&Path) -> f64) {
        for path in &stroke.paths {
            self.path(path, inside, speed(path));
        }
        if !stroke.paths.first().is_some_and(|path| path.touches_bed(self.now.layer_z)) {
            self.now.next_acceleration = self.settings.accelerations.default;
        }
        self.now.wipe.clear();
        for path in &stroke.paths {
            let points = &path.polyline.points;
            let repeats = !points.is_empty() && self.now.wipe.last() == points.first();
            self.now.wipe.extend_from_slice(&points[usize::from(repeats)..]);
        }
        if !stroke.is_loop() {
            self.now.wipe.reverse();
        }
    }

    /// `_extrude()`
    fn path(&mut self, path: &Path, inside: &Inside, speed: f64) {
        let first = path.first_point();
        if self.now.last != first || self.now.layer_changed {
            self.travel_to(first, path.role, inside);
            self.now.layer_changed = false;
        }
        self.change_labels();
        self.unlift();
        self.unretract();
        self.now.next_acceleration = self.path_acceleration(path);
        self.now.last_role = path.role;
        self.now.speed = speed * 60.;
        if path.floating {
            self.commands.push(Command::SlowStart);
        }
        self.show(path);
        // `overhang_threshold_participating_cooling` leaves out bridges only.
        let pace = match path.role {
            role if role.is_bridge() => Pace::Bridge,
            _ if !path.floating => Pace::Adjustable,
            Role::ExternalPerimeter => Pace::Fixed,
            _ => Pace::Marked,
        };
        let overhang = if path.role.is_perimeter() { path.overhang_degree as i32 } else { 0 };
        let outer = path.role == Role::ExternalPerimeter;
        self.commands.push(Command::Speed { speed: self.now.speed, pace, overhang, outer });
        let points = &path.polyline.points;
        let straight = |from: usize, to: usize| (from + 1..=to).map(|i| (i, None));
        let steps: Vec<_> = if path.fitting.is_empty() {
            straight(0, points.len().saturating_sub(1)).collect()
        } else {
            let of = |fit: &crate::arcs::Fit| -> Vec<_> {
                match fit.arc {
                    Some(arc) => vec![(fit.end, Some(arc))],
                    None => straight(fit.start, fit.end).collect(),
                }
            };
            path.fitting.iter().flat_map(of).collect()
        };
        for (i, arc) in steps {
            let length = arc.map_or_else(|| Line::new(points[i - 1], points[i]).length(), |a| a.length);
            let length = unscale(length);
            if length < EPSILON {
                continue;
            }
            let deposit = Material::Deposit { mm3_per_mm: path.mm3_per_mm, length };
            let filament = (!path.no_extrusion).then_some(deposit);
            let end = arc.map_or(points[i], |arc| arc.end);
            let to = self.place(end);
            let command = match arc {
                None => Command::Line { to, filament },
                Some(arc) => {
                    let (center, start) = (self.place(arc.center), self.place(arc.start));
                    let center = std::array::from_fn(|i| center[i] - start[i]);
                    Command::Arc { to, center, ccw: arc.ccw, filament }
                }
            };
            self.accelerate(self.now.next_acceleration);
            self.commands.push(command);
            [self.now.at[0], self.now.at[1]] = to;
        }
        if path.floating {
            self.commands.push(Command::SlowEnd);
        }
        self.now.last = path.last_point();
    }

    /// Tells the viewer what changes.
    fn show(&mut self, path: &Path) {
        let (role, width, height) = self.now.shown;
        if role != Some(path.role) {
            self.commands.push(Command::Role(path.role));
        }
        if width != path.width {
            self.commands.push(Command::Width(path.width));
        }
        let mut now = (Some(path.role), path.width, height);
        if f64::from((height - path.height).abs()) > EPSILON {
            self.commands.push(Command::Height(path.height));
            now.2 = path.height;
        }
        self.now.shown = now;
    }

    fn path_acceleration(&self, path: &Path) -> u32 {
        let of = &self.settings.accelerations;
        let own = match path.role {
            _ if path.touches_bed(self.now.layer_z) && of.first_layer > 0 => of.first_layer,
            Role::ExternalPerimeter | Role::OverhangPerimeter => of.outer_wall,
            Role::TopSolidInfill => of.top,
            Role::Perimeter => of.inner_wall,
            Role::InternalInfill => of.sparse,
            _ => 0,
        };
        match of.default {
            0 => self.now.next_acceleration,
            default => if own > 0 { own } else { default },
        }
    }

    /// `set_acceleration_impl()`
    fn accelerate(&mut self, acceleration: u32) {
        let limit = self.settings.accelerations.limit;
        let acceleration = if limit > 0 { acceleration.min(limit) } else { acceleration };
        if acceleration != 0 && acceleration != self.now.acceleration {
            self.now.acceleration = acceleration;
            self.commands.push(Command::Acceleration(acceleration));
        }
    }

    fn accelerate_travel(&mut self, short: bool) {
        let of = &self.settings.accelerations;
        self.accelerate(if self.now.first_layer {
            of.first_layer_travel
        } else if short && of.short_travel > 0 {
            of.short_travel
        } else {
            of.travel
        });
    }

    fn travel_to(&mut self, point: Point, role: Role, inside: &Inside) {
        let travel = Polyline { points: vec![self.now.last, point] };
        match self.lift_for(&travel, role, inside) {
            Some(lift) => self.retract(lift, false),
            None => self.now.wipe.clear(),
        }
        // The length before the wipe decides.
        let outer = matches!(role, Role::ExternalPerimeter | Role::OverhangPerimeter);
        let short = outer && !self.now.first_layer && unscale(travel.length()) < self.settings.min_travel;
        let [x, y] = self.place(point);
        self.change_labels();
        self.travel([x, y, self.now.layer_z], short);
        self.now.last = point;
    }

    /// `needs_retraction()`: how to lift, or None to travel without a retraction.
    fn lift_for(&self, travel: &Polyline, role: Role, inside: &Inside) -> Option<Lift> {
        let settings = &self.settings;
        if travel.length() < scale(settings.min_travel) {
            return None;
        }
        // Long moves away from outer walls always retract.
        let from_outer = self.now.last_role.is_perimeter() && self.now.last_role != Role::Perimeter;
        if !from_outer
            && !role.is_perimeter()
            && settings.wall_distance.is_some_and(|distance| {
                let longest = scale(settings.min_travel) as i32;
                inside.holds(travel, scale(distance) as i32, longest)
            })
        {
            return None;
        }
        Some(settings.lift.unwrap_or_else(|| {
            let hop = f64::from(settings.hop as f32);
            let reach = scale(hop / SLOPE.tan()) as f32;
            let (start, mut end) = (travel.points[0], travel.points[1]);
            let length = travel.length();
            if length > f64::from(reach) {
                end = start + ((end - start).cast() * (f64::from(reach) / length)).trunc();
            }
            let by = self.now.origin.map(|v| scale(v) as i32);
            let by = Point { x: by[0], y: by[1] };
            let travel = Polyline { points: vec![start + by, end + by] };
            let over = |i: &Instance| i.overhangs_under(&travel);
            if self.instances.iter().any(over) { Lift::Spiral } else { Lift::Slope }
        }))
    }

    /// `retract()`. `now` lifts at once instead of with the next travel.
    pub fn retract(&mut self, lift: Lift, now: bool) {
        if let Some(distance) = self.settings.wipe
            && !self.now.wipe.is_empty()
            && scale(distance) > SCALED_EPSILON
        {
            self.pull(self.settings.before_wipe * self.settings.retraction);
            self.wipe(distance);
        }
        self.pull(self.settings.retraction);
        if self.settings.retraction > 0. {
            if now {
                self.lift_now(lift);
            } else {
                let hop = self.hop();
                if self.now.lifted == 0. && self.now.pending.is_none() && hop > 0. {
                    self.now.pending = Some((hop, lift));
                }
            }
        }
    }

    fn hop(&self) -> f64 {
        let (above, below) = (self.settings.hop_above, self.settings.hop_below);
        if (above..=below).contains(&self.now.at[2]) { self.settings.hop } else { 0. }
    }

    /// `Extruder::retract()`: only what is missing to the length.
    fn pull(&mut self, length: f64) {
        let missing = (length - self.now.retracted).max(0.);
        if missing > 0. {
            self.now.retracted += missing;
            let speed = self.settings.retract_speed * 60.;
            self.commands.push(Command::Filament { amount: -missing, speed });
        }
    }

    fn unretract(&mut self) {
        if self.now.retracted != 0. {
            let speed = self.settings.unretract_speed * 60.;
            self.commands.push(Command::Filament { amount: self.now.retracted, speed });
            self.now.retracted = 0.;
        }
    }

    fn unlift(&mut self) {
        if self.now.lifted > 0. {
            self.move_z(self.now.at[2] - self.now.lifted);
            self.now.lifted = 0.;
        }
        self.now.pending = None;
    }

    /// `Wipe::wipe()`
    fn wipe(&mut self, distance: f64) {
        let length = self.settings.retraction * (1. - self.settings.before_wipe);
        let mut distance = scale(distance);
        let last = self.now.last;
        let mut line = Polyline { points: vec![last] };
        let path = std::mem::take(&mut self.now.wipe);
        let repeats = path.get(1) == Some(&last);
        line.points.extend(path.into_iter().skip(1 + usize::from(repeats)));
        line.clip_end(line.length() - distance);
        let Some(&end) = line.points.last() else { return };
        if line.length() < distance {
            distance = line.length();
            distance = if distance < EPSILON { EPSILON } else { distance };
        }
        self.commands.push(Command::WipeStart);
        let speed = self.now.speed;
        self.commands.push(Command::Speed { speed, pace: Pace::Wipe, overhang: 0, outer: false });
        for l in line.lines() {
            let amount = length * (l.length() / distance) * WIPED;
            let to = self.place(l.b);
            self.accelerate(self.now.next_acceleration);
            self.commands.push(Command::Line { to, filament: Some(Material::Filament(-amount)) });
            self.now.retracted += amount;
            [self.now.at[0], self.now.at[1]] = to;
        }
        self.commands.push(Command::WipeEnd);
        self.now.last = end;
    }

    /// `will_move_z()`
    fn moves_z(&self, z: f64) -> bool {
        if self.now.lifted > 0. {
            z < self.now.at[2] - self.now.lifted - EPSILON || z > self.now.at[2] + EPSILON
        } else {
            (self.now.at[2] - z).abs() >= EPSILON
        }
    }

    /// `GCodeWriter::travel_to_z()`
    fn travel_to_z(&mut self, z: f64) {
        if self.moves_z(z) {
            self.now.lifted = 0.;
            self.move_z(z);
        } else {
            self.stay_lifted(z);
        }
    }

    /// Above the point the nozzle needs no other height, only another lift.
    fn stay_lifted(&mut self, z: f64) {
        self.now.lifted -= z - (self.now.at[2] - self.now.lifted);
        if self.now.lifted.abs() < EPSILON {
            self.now.lifted = 0.;
        }
    }

    fn move_z(&mut self, z: f64) {
        self.now.at[2] = z;
        self.accelerate_travel(false);
        let speed = self.settings.travel_speed * 60.;
        self.commands.push(Command::Travel { to: self.now.at, axes: Axes::Z, speed });
    }

    /// `_spiral_travel_to_z()`
    fn spiral(&mut self, z: f64, center: [f64; 2]) {
        self.now.at[2] = z;
        self.accelerate_travel(false);
        let speed = self.settings.travel_speed * 60.;
        self.commands.push(Command::Spiral { z, center, speed });
    }

    /// Whether a turn around the center stays on the bed.
    fn fits(&self, center: [f64; 2], radius: f64) -> bool {
        self.settings.bed.is_none_or(|[min, max]| {
            (0..2).all(|i| {
                let at = self.now.at[i] + center[i];
                at - radius >= min[i] && at + radius <= max[i]
            })
        })
    }

    /// `eager_lift()`
    fn lift_now(&mut self, lift: Lift) {
        let hop = self.hop();
        let rise = hop - self.now.lifted;
        if rise < EPSILON {
            return;
        }
        let z = self.now.at[2] + rise;
        let radius = rise / (2. * PI * SLOPE.atan());
        let around = [[1., 0.], [-1., 0.], [0., 1.], [0., -1.]].map(|d| d.map(|d| radius * d));
        let turn = lift == Lift::Spiral && self.now.known;
        match around.into_iter().find(|&center| turn && self.fits(center, radius)) {
            Some(center) => self.spiral(z, center),
            None => self.move_z(z),
        }
        self.now.lifted = hop;
        self.now.pending = None;
    }

    /// `travel_to_xyz()`
    fn travel(&mut self, point: [f64; 3], short: bool) {
        let start = self.commands.len();
        self.move_to(point);
        // Studio puts this in front of the moves, but those along Z have set theirs by then.
        let moves = self.commands.split_off(start);
        self.accelerate_travel(short);
        self.commands.extend(moves);
    }

    fn move_to(&mut self, point: [f64; 3]) {
        let speed = self.settings.travel_speed * 60.;
        let mut to = point;
        let Some((hop, lift)) = self.now.pending.take() else {
            if self.moves_z(point[2]) {
                self.now.lifted = 0.;
            } else {
                self.stay_lifted(point[2]);
                to[2] = self.now.at[2];
                self.now.at = to;
                self.now.known = true;
                self.commands.push(Command::Travel { to, axes: Axes::Xy, speed });
                return;
            }
            self.go(to);
            return;
        };
        let top = hop + self.now.at[2];
        if (!self.now.known || self.now.at != to) && top > point[2] {
            self.now.lifted = top - point[2];
            to[2] = top;
        }
        let delta: [f64; 3] = std::array::from_fn(|i| to[i] - self.now.at[i]);
        let across = Vec2d::new(delta[0], delta[1]);
        if delta[2] > 0. && across.norm() != 0. {
            match lift {
                Lift::Spiral if self.now.known => {
                    let radius = delta[2] / (2. * PI * SLOPE.atan());
                    let side = across.normalized() * radius;
                    let turns = [[-side.y, side.x], [side.y, -side.x]];
                    match turns.into_iter().find(|&center| self.fits(center, radius)) {
                        Some(center) => self.spiral(to[2], center),
                        None => self.move_z(to[2]),
                    }
                }
                Lift::Slope if self.now.known && delta[2].atan2(across.norm()) < SLOPE => {
                    let run = across.normalized() * delta[2];
                    let run = [run.x, run.y].map(|v| v / SLOPE.tan());
                    let [x, y, z] = self.now.at;
                    let to = [run[0] + x, run[1] + y, delta[2] + z];
                    self.commands.push(Command::Travel { to, axes: Axes::Xyz, speed });
                }
                Lift::Normal => self.move_z(to[2]),
                _ => {}
            }
        }
        self.go(to);
    }

    /// In a straight line, or first above the point if the nozzle is anywhere.
    fn go(&mut self, to: [f64; 3]) {
        let speed = self.settings.travel_speed * 60.;
        if std::mem::replace(&mut self.now.known, true) {
            self.now.at = to;
            self.commands.push(Command::Travel { to, axes: Axes::Xyz, speed });
        } else {
            [self.now.at[0], self.now.at[1], _] = to;
            self.commands.push(Command::Travel { to: self.now.at, axes: Axes::Xy, speed });
            self.move_z(to[2]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extrusion::Loop;

    /// The section comes before the length, or the last digit would be a 2.
    #[test]
    fn the_order_of_the_product_decides_on_halves() {
        let deposit = Material::Deposit { mm3_per_mm: 0.0843, length: 0.02984256811545019 };
        let mut line = Command::Line { to: [1., 2.], filament: Some(deposit) };
        line.feed(0.98 / (1.75 * 1.75 * 0.25 * std::f64::consts::PI));
        assert_eq!(line.to_string(), "G1 X1 Y2 E.00103");
    }

    /// Bambu Studio wrote these lines between two of the parts in the slicer's tests.
    #[test]
    fn the_next_object_is_reached_above_all_that_is_printed() {
        let settings = Settings {
            nozzle: [0.; 2],
            retraction: 0.8,
            retract_speed: 30.,
            unretract_speed: 30.,
            min_travel: 1.,
            on_layer_change: true,
            wipe: None,
            before_wipe: 0.,
            hop: 0.4,
            hop_above: 0.,
            hop_below: 249.,
            lift: None,
            bed: Some([[0.; 2], [256.; 2]]),
            wall_distance: None,
            travel_speed: 500.,
            accelerations: Accelerations {
                default: 0,
                first_layer: 0,
                outer_wall: 0,
                inner_wall: 0,
                sparse: 0,
                top: 0,
                travel: 0,
                first_layer_travel: 0,
                short_travel: 0,
                limit: 0,
            },
        };
        let lines = |highest| {
            let now = State {
                at: [55.323, 62.135, 6.],
                known: true,
                last: Point { x: 5_532_300, y: 6_213_500 },
                layer_z: 6.,
                top: 6.,
                highest,
                second_layer_done: true,
                ..Default::default()
            };
            let mut printer = Printer::new(&settings, &[], now);
            printer.finish_object(None);
            printer.next_object(Point { x: 19_075_000, y: 6_510_000 }, &Inside::new(&[], &[]));
            assert!(!printer.now.second_layer_done);
            let lines: Vec<_> = printer.commands.iter().map(ToString::to_string).collect();
            lines.join("\n")
        };
        let same = "; close powerlost recovery\nM1003 S0\nG1 E-.8 F1800\nG1 Z6.4 F30000\nG17\n\
            G3 Z6.8 I-.027 J1.217 P1  F30000\nG1 X190.75 Y65.1 Z6.8 F30000\n";
        assert_eq!(lines(6.), same);
        // The last object is not the highest one.
        assert_eq!(lines(12.), same.replace("Z6.4", "Z12.4").replace("Z6.8", "Z12.8"));
    }

    /// Studio drops the last point of each path of a loop, although the next may start elsewhere.
    #[test]
    fn walls_of_a_loop_with_a_jump() {
        let path = |points: &[[i32; 2]]| Path {
            polyline: Polyline { points: points.iter().map(|&[x, y]| Point { x, y }).collect() },
            role: Role::Perimeter,
            mm3_per_mm: 0.1,
            width: 0.4,
            height: 0.2,
            overhang_degree: 0.,
            no_extrusion: false,
            floating: false,
            over_infill: false,
            can_reverse: false,
            smooth_speed: 0.,
            fitting: vec![],
        };
        let paths = vec![path(&[[0, 0], [9, 0], [9, 9]]), path(&[[5, 9], [0, 9], [0, 0]])];
        let ends = |entity| {
            let mut lines = vec![];
            wall_lines(&[entity], &mut lines);
            lines.iter().map(|line| [line.a.x, line.a.y, line.b.x, line.b.y]).collect::<Vec<_>>()
        };
        let looped = [[0, 0, 9, 0], [9, 0, 5, 9], [5, 9, 0, 9], [0, 9, 0, 0]];
        assert_eq!(ends(Entity::Loop(Loop { paths: paths.clone(), role: 0 })), looped);
        let several = [[0, 0, 9, 0], [9, 0, 9, 9], [9, 9, 0, 9], [0, 9, 0, 0]];
        assert_eq!(ends(Entity::Multi(paths)), several);
    }
}
