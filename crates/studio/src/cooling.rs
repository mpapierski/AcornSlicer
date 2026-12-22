// SPDX-License-Identifier: AGPL-3.0-only
//! Slows layers down that would not cool: Bambu Studio v02.09.02.62,
//! src/libslic3r/GCode/GCodeEditor.cpp (`parse_layer_gcode()`) and GCode/CoolingBuffer.cpp
//! (`calculate_layer_slowdown()` for one extruder; Prusa Research, Bambu Lab and contributors).
//!
//! Studio reads its own G-code back, so lengths and times are those of the rounded numbers, in
//! single precision.
use crate::motion::{Axes, Command};
use clipper6::EPSILON;
use clipper6::sort::std_sort;
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// `slow_down_layer_time`, in seconds.
    pub layer_time: f32,
    /// `slow_down_min_speed`, in mm/s. Zero for any.
    pub slowest: f32,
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
}

impl Timed {
    fn adjustable(&self) -> bool {
        self.speed.is_some() && self.time < self.longest
    }
}

/// `GCodeEditor`: where the lines before a layer left the nozzle, as text says.
pub struct Editor {
    settings: Settings,
    at: [f32; 3],
    /// Of the last line that moved it. Studio takes it for the length of lines without moves.
    filament: f32,
    feed: f32,
}

/// `atof()` of a number that was written with the given count of decimals.
fn read(value: f64, digits: i32) -> f32 {
    let unit = 10_f64.powi(digits);
    ((value * unit).round() / unit) as f32
}

impl Editor {
    /// `travel_speed` is in mm/s.
    #[must_use]
    pub fn new(settings: Settings, travel_speed: f64) -> Self {
        Self { settings, at: [0.; 3], filament: 0., feed: travel_speed as f32 }
    }

    /// The F of every `Command::Speed` of a layer, in mm/min.
    pub fn layer(&mut self, commands: &[Command]) -> Vec<f64> {
        let mut speeds = Vec::new();
        let mut lines: Vec<Timed> = Vec::new();
        // The path that takes the times of its lines.
        let mut path: Option<usize> = None;
        for command in commands {
            let from = self.at;
            let mut arc = None;
            let mut paced = None;
            match *command {
                Command::Acceleration(_) => continue,
                Command::WipeStart | Command::WipeEnd => {
                    path = None;
                    continue;
                }
                Command::Speed { speed, paced: slows } => {
                    self.feed = read(speed, 3) / 60.;
                    path = None;
                    paced = slows.then_some(speeds.len());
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
                    self.filament = filament.map_or(self.filament, |e| read(e, 5));
                }
                Command::Arc { to, center, ccw, filament } => {
                    [self.at[0], self.at[1]] = to.map(|v| read(v, 3));
                    self.filament = filament.map_or(self.filament, |e| read(e, 5));
                    arc = Some((center, ccw));
                }
                Command::Filament { amount, speed } => {
                    path = None;
                    self.filament = read(amount, 5);
                    self.feed = read(speed, 3) / 60.;
                }
            }
            let length = self.length(from, arc);
            let time = if length > 0. && self.feed != 0. { length / self.feed } else { 0. };
            let mut longest = time;
            if paced.is_some() || path.is_some() {
                let slowest = self.settings.slowest;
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
            lines.push(Timed { speed: paced, length, feed: self.feed, time, longest, slowed: false });
        }
        self.slow_down(&mut lines);
        for line in lines.iter().filter(|line| line.slowed) {
            let feed = 60_f64.mul_add(line.feed.into(), 0.5).floor();
            speeds[line.speed.expect("only paths slow down")] = feed;
        }
        speeds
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

    /// `calculate_layer_slowdown()`
    fn slow_down(&self, lines: &mut [Timed]) {
        let Settings { layer_time, slowest } = self.settings;
        let total: f32 = lines.iter().map(|line| line.time).sum();
        let longest = |line: &Timed| if line.adjustable() { line.longest } else { line.time };
        let endless = lines.iter().any(|line| longest(line) == f32::MAX);
        let most = if endless { f32::MAX } else { lines.iter().map(longest).sum() };
        std_sort(lines, |a, b| match (a.adjustable(), b.adjustable()) {
            (x, y) if x == y => a.feed > b.feed,
            (x, _) => x,
        });
        let target = layer_time * 1.001;
        if total > target {
            return;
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
    }
}

/// `ArcSegment::calc_arc_length()`
fn arc_length(start: [f32; 2], end: [f32; 2], center: [f32; 2], ccw: bool) -> f32 {
    let norm = |[x, y]: [f32; 2]| (x * x + y * y).sqrt();
    let to_center = |p: [f32; 2]| [center[0] - p[0], center[1] - p[1]];
    let (a, b) = (to_center(start), to_center(end));
    let turn = if f64::from(norm([a[0] - b[0], a[1] - b[1]])) < 1e-6 {
        (2. * PI) as f32
    } else {
        let dot = a[0] * b[0] + a[1] * b[1];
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
