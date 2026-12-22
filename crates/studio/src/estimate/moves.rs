// SPDX-License-Identifier: AGPL-3.0-only
//! `GCodeProcessor`: where the commands of a listing take the machine, and how fast. Positions
//! are in double precision and speeds in single precision, as in Studio.
use super::Machine;
use super::planner::{Block, Planner, larger, reached, smaller};
use super::read::{Command, E, F, I, J, P, PER_MINUTE, Role, Tag, Words, X, Y, Z};
use crate::cooling::arc_length;
use clipper6::EPSILON;
use std::f64::consts::PI;

/// `DEFAULT_ACCELERATION`, `DEFAULT_RETRACT_ACCELERATION` and `DEFAULT_TRAVEL_ACCELERATION`:
/// for a machine without limits, in mm/s².
const ACCELERATIONS: [f32; 3] = [1500., 1500., 1250.];
/// `DEFAULT_TOOLPATH_HEIGHT`, in mm.
const HEIGHT: f32 = 0.2;
const INCH: f32 = 25.4;
/// `PREVIOUS_FEEDRATE_THRESHOLD`, in mm/s.
const STANDING: f32 = 0.0001;

type Vector = [f32; 3];

/// Eigen's `squaredNorm()`, in its order.
fn squared([x, y, z]: Vector) -> f32 {
    x * x + (y * y + z * z)
}

fn minus(a: Vector, b: Vector) -> Vector {
    std::array::from_fn(|i| a[i] - b[i])
}

/// Eigen's `normalized()`: zero stays zero.
fn unit(v: Vector) -> Vector {
    let square = squared(v);
    if square > 0. { v.map(|x| x / square.sqrt()) } else { v }
}

/// `EMoveType`
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Extrude,
    Travel,
    /// Retractions and wipes.
    Other,
}

/// `TimeMachine::State`
#[derive(Clone, Copy, Default)]
struct State {
    feed: f32,
    /// The speed from which it may stop. An arc leaves the one of the move before.
    safe: f32,
    /// `abs_axis_feedrate`. An arc leaves the speed of E, too.
    axes: [f64; 4],
    enter: Vector,
    exit: Vector,
}

/// `SeamsDetector`: whether an outer wall is under way, and its first point.
#[derive(Clone, Copy, Default)]
struct Seam {
    active: bool,
    first: Option<Vector>,
}

pub(super) struct Processor {
    limits: Machine,
    /// For printing, retracting and travelling, now and at most.
    accelerations: [f32; 3],
    fastest: [f32; 3],
    pub planner: Planner,
    inches: bool,
    relative: bool,
    relative_filament: bool,
    start: [f64; 4],
    end: [f64; 4],
    origin: [f64; 4],
    /// F, in mm/s.
    feed: f32,
    extrude_factor: f32,
    current: State,
    previous: State,
    role: Role,
    /// Before a flush.
    resumed: Role,
    wiping: bool,
    /// In the G-code that starts the machine.
    preparing: bool,
    leveling: bool,
    /// `m_g1_line_id`
    moves: u32,
    layers: u32,
    /// `LAYER_HEIGHT`, and of the line that prints.
    given_height: f32,
    height: f32,
    last_z: f32,
    seam: Seam,
    /// `m_result.moves.back().position`
    vertex: Vector,
    filament: Option<u8>,
    unloaded: bool,
}

impl Processor {
    pub fn new(machine: &Machine) -> Self {
        let fastest = machine.accelerations;
        let accelerations = [0, 1, 2]
            .map(|i| if fastest[i] > 0. { fastest[i] } else { ACCELERATIONS[i] });
        Self {
            limits: *machine,
            accelerations,
            fastest,
            planner: Planner::default(),
            inches: false,
            relative: false,
            relative_filament: false,
            start: [0.; 4],
            end: [0.; 4],
            origin: [0.; 4],
            feed: 0.,
            extrude_factor: 1.,
            current: State::default(),
            previous: State::default(),
            role: Role::default(),
            resumed: Role::default(),
            wiping: false,
            preparing: false,
            leveling: false,
            moves: 0,
            layers: 0,
            given_height: 0.,
            height: 0.,
            last_z: 0.,
            seam: Seam::default(),
            vertex: [0.; 3],
            filament: None,
            unloaded: true,
        }
    }

    /// `process_gcode_line()`
    pub fn process(&mut self, command: &Command) {
        self.start = self.end;
        match *command {
            Command::Move(ref words) => self.straight(words),
            Command::Arc { ccw, ref words } => self.arc(words, ccw),
            Command::Wait { seconds, flush } => self.planner.wait(seconds, flush),
            Command::Level if self.leveling => self.planner.wait(self.limits.leveling_time, false),
            Command::Level => {}
            Command::Leveling(on) => self.leveling = on,
            Command::Inches(on) => self.inches = on,
            Command::Relative(on) => self.relative = on,
            Command::RelativeFilament(on) => self.relative_filament = on,
            Command::Position(ref words) => self.set_position(words),
            Command::Origin(axes) => {
                (0..4).filter(|&a| axes[a]).for_each(|a| self.origin[a] = 0.);
            }
            Command::MaxAcceleration(values) => {
                let unit = self.unit();
                set(&mut self.limits.max_accelerations, values.map(|v| v.map(|v| v * unit)));
            }
            Command::MaxSpeed(values) => set(&mut self.limits.max_speeds, values),
            Command::Jerk { axes, slowest } => {
                set(&mut self.limits.jerks, axes);
                set(&mut self.limits.min_speeds, slowest);
            }
            Command::Acceleration(values) => {
                let values = std::array::from_fn(|i| {
                    let most = self.fastest[i];
                    values[i].map(|v| if most == 0. { v } else { smaller(v, most) })
                });
                set(&mut self.accelerations, values);
            }
            Command::ExtrudeFactor(factor) => self.extrude_factor = factor,
            Command::Filament { id, nozzle } => self.change_filament(id, nozzle),
            Command::Unload => {
                self.unloaded = true;
                // `get_filament_unload_time()` of no filament.
                self.planner.wait(0., false);
            }
            Command::Stop { filament } => {
                if filament.is_none_or(|id| id == self.filament.unwrap_or(0)) {
                    self.store();
                    self.planner.stop(self.moves);
                }
            }
            Command::Vertex => self.store(),
            Command::Tag(tag) => self.tag(tag),
        }
    }

    /// `process_tags()`
    fn tag(&mut self, tag: Tag) {
        match tag {
            Tag::Role(role) => {
                self.role = role;
                if role == Role::OuterWall && !self.seam.active {
                    self.seam = Seam { active: true, first: None };
                }
                self.preparing = role == Role::Custom && self.moves == 0;
            }
            Tag::Wipe(on) => self.wiping = on,
            Tag::Flush(true) => {
                self.resumed = self.role;
                self.role = Role::Flush;
            }
            Tag::Flush(false) => self.role = self.resumed,
            Tag::Layer => self.layers += 1,
            Tag::Height(height) => self.given_height = height,
            Tag::PrintZ(z) => {
                let first = self.limits.first_layer_height;
                if self.layers == 1 && z > 0. && f64::from((z - first).abs()) > EPSILON {
                    self.limits.first_layer_height = z;
                    self.vertex[Z] = z;
                }
            }
        }
    }

    fn unit(&self) -> f32 {
        if self.inches { INCH } else { 1. }
    }

    /// `absolute_position()` for X to E.
    fn go_to(&mut self, words: &Words) {
        for axis in X..=E {
            let relative = self.relative || axis == E && self.relative_filament;
            let from = if relative { self.start[axis] } else { self.origin[axis] };
            self.end[axis] = words
                .get(axis)
                .map_or(self.start[axis], |value| from + f64::from(value * self.unit()));
        }
    }

    /// `process_G92()`
    fn set_position(&mut self, words: &Words) {
        let unit = self.unit();
        for axis in X..=Z {
            if let Some(value) = words.get(axis) {
                self.origin[axis] = self.end[axis] - f64::from(value * unit);
            }
        }
        match words.get(E) {
            Some(value) => self.end[E] = f64::from(value * unit),
            None => self.planner.wait(0., false),
        }
        if !words.other() && (X..=E).all(|axis| words.get(axis).is_none()) {
            self.origin = self.end;
        }
    }

    /// `process_filament_change()` for one nozzle.
    fn change_filament(&mut self, id: u8, nozzle: bool) {
        if usize::from(id) >= self.limits.filaments || self.filament == Some(id) && !nozzle {
            return;
        }
        let mut seconds = 0.;
        if self.filament != Some(id) {
            if self.filament.is_some() && !self.unloaded {
                seconds += self.limits.unload_time;
            }
            self.unloaded = false;
            seconds += self.limits.load_time;
        }
        self.filament = Some(id);
        self.store();
        self.planner.change_filament(self.moves, self.preparing, seconds);
    }

    /// `process_G1()`
    fn straight(&mut self, words: &Words) {
        self.moves += 1;
        self.go_to(words);
        if let Some(feed) = words.get(F) {
            self.feed = feed * PER_MINUTE;
        }
        let delta = self.delta();
        if delta.iter().all(|&d| d.abs() as f32 == 0.) {
            return;
        }
        let kind = self.kind(&delta);
        if kind == Kind::Extrude {
            self.lay();
        }
        let only_filament = delta[..E].iter().all(|&d| d == 0.);
        let square = (delta[X] * delta[X] + delta[Y] * delta[Y] + delta[Z] * delta[Z]) as f32;
        let distance = if square > 0. { square.sqrt() } else { delta[E].abs() as f32 };
        let mut state = self.current;
        state.feed = larger(self.feed, self.limits.min_speeds[usize::from(delta[E] == 0.)]);
        state.enter = [X, Y, Z].map(|axis| delta[axis] as f32);
        if !only_filament {
            let length = squared(state.enter).sqrt();
            state.enter = state.enter.map(|d| d / length);
        }
        state.exit = state.enter;
        let accelerations = self.accelerations;
        let mut acceleration = accelerations[match kind {
            Kind::Travel => 2,
            _ if only_filament => 1,
            _ => 0,
        }];
        if !only_filament {
            state.feed = self.bend(&state, &delta, acceleration);
        }
        let inverse = f64::from(1. / distance);
        for axis in X..=E {
            let speed = f64::from(state.feed) * delta[axis] * inverse;
            let factor = if axis == E { self.extrude_factor } else { 1. };
            state.axes[axis] = (speed * f64::from(factor)).abs();
        }
        self.limit_speed(&mut state);
        for axis in X..=E {
            let most = f64::from(self.limits.max_accelerations[axis]);
            if f64::from(acceleration) * delta[axis].abs() * inverse > most {
                acceleration = (most / (delta[axis].abs() * inverse)) as f32;
            }
        }
        state.safe = state.feed;
        self.queue(kind, state, distance, [acceleration; 2]);
    }

    /// `process_G2_G3()`
    fn arc(&mut self, words: &Words, ccw: bool) {
        self.moves += 1;
        self.go_to(words);
        let (i, j, turns) = (words.get(I), words.get(J), words.get(P));
        let moved = self.start[..Z] != self.end[..Z];
        if i.is_none() && j.is_none() || turns.is_some_and(|p| moved || p as i32 != 1) {
            return;
        }
        let unit = self.unit();
        let center = |axis: usize, offset: Option<f32>| {
            offset.map_or(self.start[axis], |v| self.start[axis] + f64::from(v * unit)) as f32
        };
        let center = [center(X, i), center(Y, j)];
        let [from, to] = [self.start, self.end].map(|p| [p[X] as f32, p[Y] as f32]);
        let [enter, exit] = [from, to].map(|p| tangent(p, center, ccw));
        let radius = squared([center[X] - from[X], center[Y] - from[Y], 0.]).sqrt();
        let length = match turns {
            Some(_) => (2. * PI * f64::from(radius)) as f32,
            None => arc_length(from, to, center, ccw),
        };
        if let Some(feed) = words.get(F) {
            self.feed = feed * PER_MINUTE;
        }
        let delta = self.delta();
        if length == 0. && delta[Z] == 0. {
            return;
        }
        let kind = if delta[E] as f32 == 0. { Kind::Travel } else { Kind::Extrude };
        let distance = (f64::from(length * length) + delta[Z] * delta[Z]).sqrt() as f32;
        if kind == Kind::Extrude {
            self.lay();
        }
        let inverse = 1. / distance;
        let mut state = State { enter, exit, ..self.current };
        state.feed = larger(self.feed, self.limits.min_speeds[usize::from(kind == Kind::Travel)]);
        let pulled = (self.accelerations[0] * radius).sqrt() / (length * inverse);
        state.feed = smaller(state.feed, pulled);
        // Studio takes the speed of the whole plane for X and for Y.
        let plane = f64::from(state.feed * length * inverse);
        let rise = f64::from(state.feed) * delta[Z] * f64::from(inverse);
        let filament = state.axes[E] * f64::from(self.extrude_factor);
        state.axes = [plane, plane, rise, filament].map(f64::abs);
        self.limit_speed(&mut state);
        let acceleration = self.accelerations[if kind == Kind::Travel { 2 } else { 0 }];
        let plane = f64::from(acceleration * length * inverse);
        let rise = f64::from(acceleration) * delta[Z].abs() * f64::from(inverse);
        let mut factor = 1.;
        for (axis, needed) in [plane, plane, rise].into_iter().enumerate() {
            let most = f64::from(self.limits.max_accelerations[axis]);
            if needed != 0. && most != 0. && needed > most {
                factor = smaller(factor, (most / needed) as f32);
            }
        }
        self.queue(kind, state, distance, [acceleration, acceleration * factor]);
    }

    fn delta(&self) -> [f64; 4] {
        std::array::from_fn(|axis| self.end[axis] - self.start[axis])
    }

    /// `move_type()`
    fn kind(&self, &[x, y, z, e]: &[f64; 4]) -> Kind {
        let flat = x == 0. && y == 0.;
        if self.wiping || e != 0. && flat && z == 0. {
            Kind::Other
        } else if e > 0. && !flat {
            Kind::Extrude
        } else {
            Kind::Travel
        }
    }

    /// The height of a line that prints. One at zero lies on the bed.
    fn lay(&mut self) {
        let last = f64::from(self.last_z);
        if self.given_height > 0. {
            self.height = self.given_height;
        } else if self.end[Z] > last + EPSILON {
            self.height = (self.end[Z] - last) as f32;
        }
        if self.height == 0. {
            self.height = HEIGHT;
        }
        if self.end[Z] == 0. {
            self.end[Z] = self.height.into();
        }
        self.last_z = self.end[Z] as f32;
    }

    /// The centripetal acceleration limits the speed where a line continues another one at an
    /// angle of up to 29°.
    fn bend(&self, state: &State, delta: &[f64; 4], acceleration: f32) -> f32 {
        let flat = |[x, y, _]: Vector| (x != 0. || y != 0.).then(|| unit([x, y, 0.]));
        let (Some(a), Some(b)) = (flat(self.previous.exit), flat(state.enter)) else {
            return state.feed;
        };
        let turn = squared(minus(b, a)).sqrt();
        if !(turn < 0.5 && turn > 0.00001) {
            return state.feed;
        }
        let dot = a[X].mul_add(b[X], a[Y] * b[Y]);
        let cross = a[X].mul_add(b[Y], -(a[Y] * b[X]));
        let angle = f64::from(cross).atan2(dot.into()) as f32;
        let half_sine = ((1. - angle.cos()) * 0.5).sqrt();
        let length = (delta[X] * delta[X] + delta[Y] * delta[Y]).sqrt();
        let radius = (length * 0.5 / f64::from(half_sine)) as f32;
        smaller(state.feed, (acceleration * radius).sqrt())
    }

    fn limit_speed(&self, state: &mut State) {
        let mut factor = 1.;
        for (speed, most) in state.axes.into_iter().zip(self.limits.max_speeds) {
            if speed != 0. && most != 0. {
                factor = smaller(factor, (f64::from(most) / speed) as f32);
            }
        }
        state.feed *= factor;
        if factor < 1. {
            state.axes = state.axes.map(|speed| speed * f64::from(factor));
        }
    }

    /// The junction with the move before, and the block. The two accelerations differ for
    /// arcs: Studio leaves the limits of the axes out where it looks at the entry.
    fn queue(&mut self, kind: Kind, mut state: State, distance: f32, accelerations: [f32; 2]) {
        for (speed, jerk) in state.axes.into_iter().zip(self.limits.jerks) {
            if speed > f64::from(jerk) {
                state.safe = smaller(state.safe, jerk);
            }
        }
        let max_entry = self.junction(&state);
        let reachable = reached(state.safe, distance, accelerations[0]);
        let mut block = Block {
            id: self.moves,
            preparing: self.preparing,
            // A travel has the role of its surroundings only in custom G-code.
            flush: kind != Kind::Travel && self.role == Role::Flush,
            distance,
            acceleration: accelerations[1],
            max_entry,
            safe: state.safe,
            nominal: state.feed <= reachable,
            stale: true,
            entry: smaller(max_entry, reachable),
            cruise: state.feed,
            exit: state.safe,
            ..Block::default()
        };
        block.shape();
        self.current = state;
        self.previous = state;
        self.planner.push(block);
        self.follow_seam(kind);
        self.store();
    }

    fn junction(&self, state: &State) -> f32 {
        let previous = &self.previous;
        if self.planner.is_empty() || previous.feed <= STANDING {
            return state.safe;
        }
        let change = minus(unit(state.enter), unit(previous.exit)).map(f32::abs);
        let mut limit = None;
        for (change, jerk) in change.into_iter().zip(self.limits.jerks) {
            if change > 0. {
                limit = Some(smaller(limit.unwrap_or(10_000.), jerk / change));
            }
        }
        let fastest = limit.unwrap_or(smaller(previous.feed, state.feed));
        let nearly = fastest * 0.99;
        if previous.safe > nearly && state.safe > nearly { state.safe } else { fastest }
    }

    /// `SeamsDetector`. Where an outer wall closes, Studio marks the seam and takes the position
    /// back in single precision.
    fn follow_seam(&mut self, kind: Kind) {
        let [x, y] = self.limits.nozzle_offset;
        let at = minus(self.vertex, [x, y, 0.]);
        let prints = kind == Kind::Extrude;
        if prints && self.role == Role::OuterWall {
            let rises = |first: Vector| self.limits.layers_by_tag && at[Z] > first[Z];
            if !self.seam.active || self.seam.first.is_none_or(rises) {
                self.seam = Seam { active: true, first: Some(at) };
            }
        } else if let Some(first) = self.seam.first
            && self.seam.active
            && !(prints && self.role == Role::OverhangWall)
        {
            if squared(minus(at, first)) < 0.0625 {
                self.end[..E].iter_mut().for_each(|end| *end = f64::from(*end as f32));
            }
            self.seam.active = false;
        }
    }

    /// `store_move_vertex()`
    fn store(&mut self) {
        let [x, y] = self.limits.nozzle_offset;
        let z = if self.preparing { self.limits.first_layer_height } else { self.end[Z] as f32 };
        self.vertex = [self.end[X] as f32 + x, self.end[Y] as f32 + y, z];
    }
}

fn set<const N: usize>(limits: &mut [f32; N], values: [Option<f32>; N]) {
    for (limit, value) in limits.iter_mut().zip(values) {
        *limit = value.unwrap_or(*limit);
    }
}

/// `Circle::calc_tangential_vector()`
fn tangent(at: [f32; 2], center: [f32; 2], ccw: bool) -> Vector {
    let [x, y, _] = unit([center[X] - at[X], center[Y] - at[Y], 0.]);
    if ccw { [y, -x, 0.] } else { [-y, x, 0.] }
}
