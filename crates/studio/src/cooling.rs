// SPDX-License-Identifier: AGPL-3.0-only
//! Slows layers down that would not cool, and writes them: Bambu Studio v02.09.02.62,
//! src/libslic3r/GCode/GCodeEditor.cpp (`parse_layer_gcode()` and `write_layer_gcode()`) and
//! GCode/CoolingBuffer.cpp (`calculate_layer_slowdown()` for one extruder; Prusa Research, Bambu
//! Lab and contributors).
//!
//! Studio reads its own G-code back, so lengths and times are those of the rounded numbers, in
//! single precision.
use crate::labels::Label;
use crate::motion::{Axes, Command, Mark, Pace, Word};
use clipper6::EPSILON;
use clipper6::sort::std_sort;
use std::f64::consts::PI;
use std::fmt::Write;
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// `slow_down_layer_time`, in seconds. None without `slow_down_for_layer_cooling`.
    pub layer_time: Option<f32>,
    /// `slow_down_min_speed`, in mm/s. Zero for any.
    pub slowest: f32,
    /// `overhang_fan_threshold`, with `enable_overhang_bridge_fan`: the fan turns up for paths
    /// that overhang at least as much, and for bridges. Zero is for all outer walls.
    pub overhang_fan: Option<u8>,
}

/// The part fan: `change_extruder_set_fan()`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fan {
    /// `close_fan_the_first_x_layers` and `first_x_layer_part_fan_speed`. Speeds are in percent.
    pub first_layers: u32,
    pub first: u32,
    /// `full_fan_speed_layer`: the fan speeds up until then. Zero for at once.
    pub full_layer: u32,
    /// `fan_min_speed` and `fan_max_speed`
    pub slowest: u32,
    pub fastest: u32,
    /// `reduce_fan_stop_start_freq`: on slow layers the fan runs at its slowest, or not at all.
    pub keeps_running: bool,
    /// `slow_down_layer_time` and `fan_cooling_layer_time`, in seconds.
    pub short: f32,
    pub long: f32,
    /// `overhang_fan_speed`, where the fan turns up.
    pub overhang: u32,
    /// `pre_start_fan_time`: how much earlier it starts to do that, in seconds.
    pub lead: f32,
}

/// Part of the way from the speed on the first layers to the one that a layer asks for.
fn ramp(layer: u32, first_layers: u32, full_layer: u32) -> impl Fn(u32, u32) -> u32 {
    let factor = (layer + 1 - first_layers) as f32 / (full_layer - first_layers) as f32;
    move |first, percent| {
        ((first as f32).mul_add(1. - factor, percent as f32 * factor) + 0.5) as u32
    }
}

/// A fan besides that of the part: `calc_aux_fan_speed()`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AuxiliaryFan {
    /// `close_additional_fan_first_x_layers` and `first_x_layer_fan_speed`, in percent.
    pub first_layers: u32,
    pub first: u32,
    /// `additional_fan_full_speed_layer`
    pub full_layer: u32,
    /// `additional_cooling_fan_speed`
    pub percent: u32,
}

impl AuxiliaryFan {
    #[must_use]
    pub fn percent(&self, layer: u32) -> u32 {
        if layer < self.first_layers {
            self.first
        } else if layer + 1 < self.full_layer {
            ramp(layer, self.first_layers, self.full_layer)(self.first, self.percent)
        } else {
            self.percent
        }
    }
}

/// What `parse_layer_gcode()` understands in a line of the printer's procedures as if Studio
/// had written it. The words of the nozzle and the tool are not among it.
#[must_use]
pub fn mark(line: &str) -> Option<&'static str> {
    const STARTS: [&str; 10] = [
        "; Slow Down Start",
        ";_EXTRUDE_END",
        ";_OVERHANG_FAN_START",
        ";_OVERHANG_FAN_END",
        ";_IRONING_FAN_START",
        ";_IRONING_FAN_END",
        ";_FORCE_RESUME_FAN_SPEED",
        ";_SET_FAN_SPEED_CHANGING_LAYER",
        "M624",
        "M625",
    ];
    const ANYWHERE: [&str; 2] = [";set fan changing filament", ";not set fan changing filament"];
    let starts = STARTS.into_iter().find(|mark| line.starts_with(mark));
    starts.or_else(|| ANYWHERE.into_iter().find(|mark| line.contains(mark)))
}

/// `not_set_additional_fan`: after such a line anywhere in a layer, Studio does not set the
/// auxiliary fan for it.
#[must_use]
pub fn leaves_auxiliary_fan(line: &str) -> bool {
    let read_before = ["; OBJECT_ID: ", "; COOLING_NODE: "];
    line.contains(";not reset fan") && !read_before.iter().any(|start| line.starts_with(start))
}

/// How fast the fan is before a layer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Running {
    /// `m_fan_speed` of the last layer, and `m_current_fan_speed`.
    layer: Option<u32>,
    now: Option<u32>,
}

/// Sets the fan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Turn {
    /// The command that comes next, or the mark that this replaces.
    pub command: u32,
    pub percent: u32,
}

/// What a layer asks of the fan, with no more of its lines than that depends on.
#[derive(Clone, Debug, PartialEq)]
pub struct Wish {
    /// In percent, like `overhang`.
    pub usual: u32,
    /// Where the fan turns up, and how many seconds before.
    overhang: Option<(u32, f32)>,
    steps: Vec<Step>,
}

impl Hash for Wish {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { usual, overhang, steps } = self;
        (usual, overhang.map(|(percent, lead)| (percent, lead.to_bits())), steps).hash(h);
    }
}

impl Fan {
    /// For a layer that takes so long.
    #[must_use]
    pub fn wish(&self, layer: u32, layer_time: f32, steps: &[Step]) -> Wish {
        let (usual, overhang) = self.percent(layer, layer_time);
        let overhang = overhang.map(|percent| (percent, self.lead));
        // Without a turn for overhangs only the start of the layer matters, and without a lead
        // nobody asks how long the lines take.
        let needed = |step: &Step| match (step.fan, overhang) {
            (_, Some((_, lead))) if lead > 0. => Some(*step),
            (Some(FanMark::Layer), _) | (Some(FanMark::Up | FanMark::Down), Some(_)) => {
                Some(Step { seconds: 0., ..*step })
            }
            _ => None,
        };
        Wish { usual, overhang, steps: steps.iter().filter_map(needed).collect() }
    }

    /// On a layer that takes so long, and for its overhangs if the fan turns up for them.
    fn percent(&self, layer: u32, layer_time: f32) -> (u32, Option<u32>) {
        let first_layers = if self.full_layer > 0 { self.first_layers.max(1) } else { self.first_layers };
        if layer < first_layers {
            return (self.first, None);
        }
        let mut usual = if layer_time < self.short {
            self.fastest
        } else if layer_time < self.long {
            let t = f64::from((layer_time - self.short) / (self.long - self.short));
            let percent = t * f64::from(self.slowest) + (1. - t) * f64::from(self.fastest);
            (percent.floor() + 0.5) as u32
        } else if self.keeps_running {
            self.slowest
        } else {
            0
        };
        let mut overhang = self.overhang;
        if layer + 1 < self.full_layer {
            let ramp = ramp(layer, first_layers, self.full_layer);
            (usual, overhang) = (ramp(self.first, usual), ramp(self.first, overhang));
        }
        (usual, (overhang > usual).then_some(overhang))
    }
}

impl Wish {
    /// `write_layer_gcode()`: sets the fan for a layer and turns it up for overhangs.
    pub fn turns(&self, fan: &mut Running) -> Vec<Turn> {
        let Self { usual, overhang, ref steps } = *self;
        let lead = overhang.map_or(0., |(_, lead)| lead);
        let overhang = overhang.map(|(percent, _)| percent);
        let mut changes = fan.layer != Some(usual);
        if changes {
            *fan = Running { layer: Some(usual), now: Some(usual) };
        }
        let mut turns = Vec::new();
        let (mut elapsed, mut searched, mut next) = (0_f32, 0_f32, 0);
        for (i, step) in steps.iter().enumerate() {
            if let Some(percent) = overhang.filter(|_| lead > 0.) {
                elapsed += step.seconds;
                next = next.max(i);
                searched = searched.max(elapsed);
                while searched - elapsed < lead && next < steps.len() && fan.now < overhang {
                    searched += steps[next].seconds;
                    if steps[next].fan == Some(FanMark::Up) {
                        fan.now = overhang;
                        turns.push(Turn { command: i.checked_sub(1).map_or(0, |i| steps[i].end), percent });
                        break;
                    }
                    next += 1;
                }
            }
            match (step.fan, overhang) {
                (Some(FanMark::Up), Some(percent)) if fan.now < overhang => {
                    fan.now = overhang;
                    turns.push(Turn { command: step.end, percent });
                }
                (Some(FanMark::Down), Some(_)) => {
                    fan.now = Some(usual);
                    turns.push(Turn { command: step.end, percent: usual });
                }
                // The printer may leave the object before out, with where the fan turned up.
                (Some(FanMark::Object), Some(_)) if lead > 0. => {
                    turns.extend(fan.now.map(|percent| Turn { command: step.end, percent }));
                }
                (Some(FanMark::Layer), _) if std::mem::take(&mut changes) => {
                    turns.push(Turn { command: step.end - 1, percent: fan.now.unwrap_or(usual) });
                }
                _ => {}
            }
        }
        turns
    }
}

/// Where Studio may set the fan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FanMark {
    /// `;_SET_FAN_SPEED_CHANGING_LAYER`
    Layer,
    /// `;_OVERHANG_FAN_START` and `;_OVERHANG_FAN_END`
    Up,
    Down,
    /// `M624`, the start of a label
    Object,
}

/// A line, or a path with all its lines, for the fan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub fan: Option<FanMark>,
    pub seconds: f32,
    /// The command after the line. A path ends with the line that sets its speed.
    pub end: u32,
}

impl Hash for Step {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { fan, seconds, end } = self;
        (fan, seconds.to_bits(), end).hash(h);
    }
}

/// `CoolingLine`: a line, or a path that may slow down with all its lines.
#[derive(Clone, Copy)]
struct Timed {
    /// Which of the speeds, if this one may change.
    speed: Option<usize>,
    length: f32,
    feed: f32,
    time: f32,
    longest: f32,
    slowed: bool,
    fan: Option<FanMark>,
    /// The command after it.
    end: u32,
    /// Its place among the lines.
    order: u32,
}

impl Timed {
    const DEFAULT: Self = Self {
        speed: None,
        length: 0.,
        feed: 0.,
        time: 0.,
        longest: 0.,
        slowed: false,
        fan: None,
        end: 0,
        order: 0,
    };

    /// `;_EXTRUDE_END`, the marks for fans and the labels of objects. They take no time, but
    /// decide with the others how Studio's sort leaves paths of the same speed.
    fn mark(fan: Option<FanMark>, end: usize) -> Self {
        Self { fan, end: end as u32, ..Self::DEFAULT }
    }

    fn adjustable(&self) -> bool {
        self.speed.is_some() && self.time < self.longest
    }
}

/// `GCodeEditor`: where the lines before a layer left the nozzle, as text says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Editor {
    at: [f32; 3],
    /// Of the last line that moved it. Studio takes it for the length of lines without moves.
    filament: f32,
    feed: f32,
}

impl Hash for Editor {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { at: [x, y, z], filament, feed } = *self;
        [x, y, z, filament, feed].map(f32::to_bits).hash(h);
    }
}

/// A layer after the cooling.
#[derive(Clone, Debug, PartialEq)]
pub struct Cooled {
    /// The F of every `Command::Speed`, in mm/min.
    pub speeds: Vec<f64>,
    /// How long it takes, which decides on the fan.
    pub seconds: f32,
    /// All lines, if the fan turns up for some, and else only where it changes for the layer.
    pub steps: Vec<Step>,
    /// Commands with a speed that neither move the nozzle nor any filament.
    still: Vec<usize>,
}

/// `atof()` of a number that was written with the given count of decimals.
fn read(value: f64, digits: i32) -> f32 {
    let unit = 10_f64.powi(digits);
    ((value * unit).round() / unit) as f32
}

impl Editor {
    /// `travel_speed` is in mm/s.
    #[must_use]
    pub fn new(travel_speed: f64) -> Self {
        Self::reset([0.; 3], travel_speed)
    }

    /// `GCodeEditor::reset()`: at a point in millimetres for the machine.
    #[must_use]
    pub fn reset(at: [f64; 3], travel_speed: f64) -> Self {
        Self { at: at.map(|v| v as f32), filament: 0., feed: travel_speed as f32 }
    }

    pub fn layer(&mut self, commands: &[Command], settings: &Settings) -> Cooled {
        let mut speeds = Vec::new();
        let mut still = Vec::new();
        let mut lines: Vec<Timed> = Vec::new();
        // The path that takes the times of its lines.
        let mut path: Option<usize> = None;
        // The marks after a path, and where it ends.
        let mut closing: Vec<Timed> = Vec::new();
        let mut path_end = 0;
        for (i, command) in commands.iter().enumerate() {
            if !matches!(command, Command::Line { .. } | Command::Arc { .. } | Command::Acceleration(_)) {
                lines.extend(closing.drain(..).map(|mark| Timed { end: path_end, ..mark }));
            }
            let from = self.at;
            let mut arc = None;
            let mut paced = None;
            let sets_speed = !matches!(command, Command::Line { .. } | Command::Arc { .. });
            match *command {
                Command::Mark(Mark::Fans) => {
                    lines.push(Timed::mark(Some(FanMark::Layer), i + 1));
                    continue;
                }
                Command::Label(label) => {
                    let fan = match label {
                        Label::Remaining(_) => continue,
                        Label::Start(_) | Label::LayerStart(..) => Some(FanMark::Object),
                        Label::Stop(_) | Label::LayerStop(..) => None,
                    };
                    lines.push(Timed::mark(fan, i + 1));
                    continue;
                }
                Command::Layer { .. }
                | Command::Mark(_)
                | Command::Object(_)
                | Command::Role(_)
                | Command::Width(_)
                | Command::Height(_)
                | Command::SlowStart
                | Command::SlowEnd
                | Command::Acceleration(_) => continue,
                Command::WipeStart | Command::WipeEnd => {
                    path = None;
                    continue;
                }
                Command::Speed { speed, pace, overhang, outer } => {
                    let fan = settings.turns_fan_up(pace, overhang, outer);
                    lines.extend(fan.then(|| Timed::mark(Some(FanMark::Up), i)));
                    let ends = !matches!(pace, Pace::Bridge | Pace::Wipe);
                    closing.extend(ends.then(|| Timed::mark(None, 0)));
                    closing.extend(fan.then(|| Timed::mark(Some(FanMark::Down), 0)));
                    self.feed = read(speed, 3) / 60.;
                    path = None;
                    paced = (pace == Pace::Adjustable).then_some(speeds.len());
                    speeds.push(speed);
                }
                Command::Travel { to, axes, speed } => {
                    path = None;
                    self.feed = read(speed, 3) / 60.;
                    let spelled = match axes {
                        Axes::Xy => 0..2,
                        Axes::Xyz => 0..3,
                        Axes::Z => 2..3,
                    };
                    spelled.for_each(|i| self.at[i] = read(to[i], 3));
                }
                Command::Spiral { z, center, speed } => {
                    path = None;
                    self.feed = read(speed, 3) / 60.;
                    self.at[2] = read(z, 3);
                    arc = Some((center, true));
                }
                Command::Line { to, filament } => {
                    [self.at[0], self.at[1]] = to.map(|v| read(v, 3));
                    self.filament = filament.map_or(self.filament, |e| read(e.amount(), 5));
                }
                Command::Arc { to, center, ccw, filament } => {
                    [self.at[0], self.at[1]] = to.map(|v| read(v, 3));
                    self.filament = filament.map_or(self.filament, |e| read(e.amount(), 5));
                    arc = Some((center, ccw));
                }
                Command::Filament { amount, speed } => {
                    path = None;
                    self.filament = read(amount, 5);
                    self.feed = read(speed, 3) / 60.;
                }
            }
            path_end = i as u32 + 1;
            let length = self.length(from, arc);
            if sets_speed && length == 0. {
                still.push(i);
            }
            let time = if length > 0. && self.feed != 0. { length / self.feed } else { 0. };
            let mut longest = time;
            if paced.is_some() || path.is_some() {
                let slowest = settings.slowest;
                longest = if slowest == 0. { f32::MAX } else { time.max(length / slowest) };
            }
            if let Some(path) = path {
                let path = &mut lines[path];
                path.length += length;
                path.time += time;
                if path.longest != f32::MAX {
                    path.longest = if longest == f32::MAX { longest } else { path.longest + longest };
                }
                continue;
            }
            path = paced.map(|_| lines.len());
            let feed = self.feed;
            lines.push(Timed { speed: paced, length, feed, time, longest, end: path_end, ..Timed::DEFAULT });
        }
        lines.extend(closing.into_iter().map(|mark| Timed { end: path_end, ..mark }));
        (0..).zip(&mut lines).for_each(|(order, line)| line.order = order);
        let seconds = settings.slow_down(&mut lines);
        let steps = steps(&lines);
        for line in lines.iter().filter(|line| line.slowed) {
            let feed = 60_f64.mul_add(line.feed.into(), 0.5).floor();
            speeds[line.speed.expect("only paths slow down")] = feed;
        }
        Cooled { speeds, seconds, steps, still }
    }

    fn length(&self, from: [f32; 3], arc: Option<([f64; 2], bool)>) -> f32 {
        let by: [f32; 3] = std::array::from_fn(|i| self.at[i] - from[i]);
        let flat = if let Some((center, ccw)) = arc {
            let center = std::array::from_fn(|i| read(center[i], 3) + from[i]);
            let length = arc_length([from[0], from[1]], [self.at[0], self.at[1]], center, ccw);
            length * length
        } else {
            by[0].mul_add(by[0], by[1] * by[1])
        };
        let squared = by[2].mul_add(by[2], flat);
        if squared > 0. { squared.sqrt() } else { self.filament.abs() }
    }
}

impl Settings {
    /// `_extrude()`: whether `;_OVERHANG_FAN_START` is before a path.
    fn turns_fan_up(&self, pace: Pace, overhang: i32, outer: bool) -> bool {
        self.overhang_fan.is_some_and(|least| match pace {
            Pace::Wipe => false,
            Pace::Bridge => true,
            _ => overhang >= i32::from(least).max(1) || (least == 0 && outer),
        })
    }

    /// `calculate_layer_slowdown()`: returns the time that the layer takes.
    fn slow_down(&self, lines: &mut [Timed]) -> f32 {
        let Self { layer_time, slowest, .. } = *self;
        let total: f32 = lines.iter().map(|line| line.time).sum();
        let Some(layer_time) = layer_time else { return total };
        let longest = |line: &Timed| if line.adjustable() { line.longest } else { line.time };
        let endless = lines.iter().any(|line| longest(line) == f32::MAX);
        let most = if endless { f32::MAX } else { lines.iter().map(longest).sum() };
        std_sort(lines, |a, b| match (a.adjustable(), b.adjustable()) {
            (x, y) if x == y => a.feed > b.feed,
            (x, _) => x,
        });
        let target = layer_time * 1.001;
        let elapsed = |lines: &[Timed]| lines.iter().map(|line| line.time).sum();
        if total > target {
            return elapsed(lines);
        }
        let count = lines.iter().take_while(|line| line.adjustable()).count();
        let paths = &mut lines[..count];
        if most > target {
            stretch(paths, target - total, slowest);
        } else {
            for path in paths {
                path.slowed = true;
                path.time = path.longest;
                path.feed = path.length / path.time;
            }
        }
        elapsed(lines)
    }
}

/// What the fan needs of lines that Studio's sort has moved.
fn steps(lines: &[Timed]) -> Vec<Step> {
    let step = |line: &Timed| Step { fan: line.fan, seconds: line.time, end: line.end };
    if !lines.iter().any(|line| line.fan == Some(FanMark::Up)) {
        let mut marks: Vec<_> = lines.iter().filter(|line| line.fan.is_some()).collect();
        marks.sort_unstable_by_key(|line| line.order);
        return marks.into_iter().map(step).collect();
    }
    let mut steps = vec![step(&Timed::DEFAULT); lines.len()];
    for line in lines {
        steps[line.order as usize] = step(line);
    }
    steps
}

/// A layer as text. Marks that something else replaces are empty lines without an end.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Text {
    pub text: String,
    /// The command that wrote each line, and where the line ends.
    pub lines: Vec<(u32, u32)>,
}

impl Cooled {
    /// `write_layer_gcode()`: leaves speeds out that do not change, as far as Studio does.
    pub fn write(&self, commands: &[Command]) -> Text {
        let mut out = Text::default();
        let mut speeds = self.speeds.iter();
        let mut still = self.still.iter().copied().peekable();
        // Studio starts over on every layer, and looks at whole numbers only.
        let mut now = 0;
        let mut line = String::new();
        for (i, command) in commands.iter().enumerate() {
            let is_still = still.next_if_eq(&i).is_some();
            let mut command = *command;
            let speed = match &mut command {
                Command::Speed { speed, .. } => {
                    *speed = *speeds.next().expect("a speed for each command that sets one");
                    Some(*speed)
                }
                Command::Travel { speed, .. }
                | Command::Spiral { speed, .. }
                | Command::Filament { speed, .. } => Some(*speed),
                _ => None,
            };
            line.clear();
            write!(line, "{command}").expect("text");
            let mut written = true;
            if let Some(speed) = speed {
                let whole = (speed * 1000.).round() as i64 / 1000;
                let repeats = std::mem::replace(&mut now, whole) == whole;
                let pace = if let Command::Speed { pace, .. } = command { Some(pace) } else { None };
                if repeats {
                    written = !is_still && !matches!(pace, Some(Pace::Adjustable | Pace::Fixed | Pace::Wipe));
                    let word = Word('F', speed, 3).to_string();
                    line.truncate(line.len() - word.len());
                    line.truncate(line.trim_end().len());
                    if pace.is_some() {
                        line.clear();
                    }
                }
                if pace == Some(Pace::Marked) {
                    line.push_str(";_EXTRUDE_SET_SPEED");
                }
            }
            if !written {
                continue;
            }
            let replaced = matches!(command, Command::Mark(_)) && line.is_empty();
            if replaced {
                out.lines.push((i as u32, out.text.len() as u32));
                continue;
            }
            for line in line.split('\n') {
                out.text.push_str(line);
                out.text.push('\n');
                out.lines.push((i as u32, out.text.len() as u32));
            }
        }
        out
    }
}

/// `ArcSegment::calc_arc_length()`
pub(crate) fn arc_length(start: [f32; 2], end: [f32; 2], center: [f32; 2], ccw: bool) -> f32 {
    let norm = |[x, y]: [f32; 2]| (x * x + y * y).sqrt();
    let to_center = |p: [f32; 2]| [center[0] - p[0], center[1] - p[1]];
    let (a, b) = (to_center(start), to_center(end));
    let turn = if f64::from(norm([a[0] - b[0], a[1] - b[1]])) < 1e-6 {
        (2. * PI) as f32
    } else {
        // Eigen adds the zero of Z. So where an arc ends at its centre, no -0 turns it by 180°.
        let dot = a[0] * b[0] + (a[1] * b[1] + 0.);
        let [a, b] = [a, b].map(|v| v.map(f64::from));
        let cross = a[0].mul_add(b[1], -(a[1] * b[0]));
        let turn = cross.atan2(dot.into()) as f32;
        match (ccw, turn < 0.) {
            (true, true) => 2_f64.mul_add(PI, turn.into()) as f32,
            (true, false) => turn,
            (false, true) => turn.abs(),
            (false, false) => 2_f64.mul_add(PI, -f64::from(turn)) as f32,
        }
    };
    norm(a) * turn
}

/// `extruder_range_slow_down_non_proportional()`: the fastest first, down to the speed of the
/// next. The paths are sorted by their speed.
fn stretch(paths: &mut [Timed], mut by: f32, slowest: f32) {
    let count = paths.len();
    let mut feed = paths.first().map_or(0., |path| path.feed);
    let mut start = 0;
    loop {
        let as_fast = |path: &&Timed| f64::from(path.feed) > f64::from(feed) - EPSILON;
        let end = start + paths[start..count].iter().take_while(as_fast).count();
        let next = paths.get(end).map_or(0., |path| path.feed);
        if slowest == 0. {
            let time: f32 = paths.iter().filter(|p| p.adjustable()).map(|p| p.time).sum();
            let factor = (time + by) / time;
            for path in paths.iter_mut().filter(|p| p.adjustable()) {
                path.slowed = true;
                path.time = path.longest.min(path.time * factor);
                path.feed = path.length / path.time;
            }
            return;
        }
        let mut limit = next.max(slowest);
        let most = paths.iter().filter(|path| path.feed > limit).fold(0., |sum, path| {
            path.time.mul_add(path.feed / limit - 1., sum)
        });
        let enough = most >= by;
        if enough {
            limit = feed_to_stretch(paths, limit, by);
        } else {
            by -= most;
        }
        for path in paths.iter_mut().filter(|path| path.feed > limit) {
            path.time *= (path.feed / limit).max(1.);
            path.feed = limit;
            path.slowed = true;
        }
        if enough || next == 0. {
            return;
        }
        (start, feed) = (end, next);
    }
}

/// `new_feedrate_to_reach_time_stretch()`
fn feed_to_stretch(paths: &[Timed], mut slowest: f32, by: f32) -> f32 {
    let mut feed = slowest;
    for _ in 0..20 {
        let (mut length, mut time) = (0., f64::from(by));
        for path in paths.iter().filter(|path| path.feed > slowest) {
            length = f64::from(path.time).mul_add(path.feed.into(), length);
            time += f64::from(path.time);
        }
        if time < 0. {
            return slowest;
        }
        feed = (length / time) as f32;
        let reached = f64::from(feed) < f64::from(slowest) + EPSILON;
        if reached || !paths.iter().any(|path| path.feed > slowest && path.feed < feed) {
            return feed;
        }
        slowest = feed;
    }
    feed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Studio looks at the start of a line for most of its marks, and anywhere for a few.
    #[test]
    fn some_lines_of_procedures_are_marks() {
        assert_eq!(mark(";_EXTRUDE_END; wall"), Some(";_EXTRUDE_END"));
        assert_eq!(mark("M106 S0 ;set fan changing filament"), Some(";set fan changing filament"));
        assert_eq!(mark("M625"), Some("M625"));
        for line in [" ;_EXTRUDE_END", "; Slow Down End", "M106 P2 S0", "M622 J1", "; OBJECT_ID: 5"] {
            assert_eq!(mark(line), None, "{line}");
        }
        assert!(leaves_auxiliary_fan("    ;not reset fan"));
        assert!(!leaves_auxiliary_fan("; not reset fan"));
        assert!(!leaves_auxiliary_fan(";not reset filter fan in first layer"));
        assert!(!leaves_auxiliary_fan("; OBJECT_ID: 5 ;not reset fan"));
    }

    #[test]
    fn the_fan_turns_up_from_the_threshold() {
        let up = |overhang_fan, pace, overhang, outer| {
            Settings { layer_time: Some(4.), slowest: 20., overhang_fan }.turns_fan_up(pace, overhang, outer)
        };
        for pace in [Pace::Adjustable, Pace::Fixed, Pace::Marked] {
            assert!(up(Some(3), pace, 3, false));
            assert!(!up(Some(3), pace, 2, true));
            assert!(!up(None, pace, 5, true));
            // 0% is for outer walls, and otherwise like 10%.
            assert!(up(Some(0), pace, 0, true));
            assert!(!up(Some(0), pace, 0, false));
            assert!(up(Some(0), pace, 1, false));
        }
        assert!(up(Some(5), Pace::Bridge, 0, false));
        assert!(!up(None, Pace::Bridge, 0, false));
        assert!(!up(Some(0), Pace::Wipe, 5, true));
    }
}
