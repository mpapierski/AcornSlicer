// SPDX-License-Identifier: AGPL-3.0-only
//! Speeds of paths, and of walls over overhangs: Bambu Studio v02.09.02.62, src/libslic3r/GCode.cpp
//! (`get_path_speed()`, `get_overhang_degree_corr_speed()` and
//! `smooth_speed_discontinuity_area()`; Bambu Lab and contributors).
use crate::extrusion::{Path, Role};
use crate::track::Track;
use crate::{scale, unscale};
use clipper6::{Line, Point};
use std::f64::consts::PI;
use std::hash::{Hash, Hasher};

/// `smooth_speed_step`, in mm/s: smaller jumps stay.
const JUMP: f64 = 10.;

/// Speeds of walls and bridges, in mm/s.
#[derive(Clone, Debug, PartialEq)]
pub struct WallSpeeds {
    pub inner_wall: f64,
    pub outer_wall: f64,
    /// `overhang_1_4_speed` to `overhang_4_4_speed` and `overhang_totally_speed`; zero is the
    /// speed of the wall. None without `enable_overhang_speed`.
    pub overhangs: Option<[f64; 5]>,
    pub bridge: f64,
    /// Studio always has one. Without it, the first layer prints like the others.
    pub first_layer: Option<f64>,
    /// `filament_max_volumetric_speed`, in mm³/s.
    pub flow: f64,
}

impl Hash for WallSpeeds {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { inner_wall, outer_wall, overhangs, bridge, first_layer, flow } = *self;
        [inner_wall, outer_wall, bridge, flow].map(f64::to_bits).hash(h);
        overhangs.map(|speeds| speeds.map(f64::to_bits)).hash(h);
        first_layer.map(f64::to_bits).hash(h);
    }
}

/// What decides how the speed of a loop changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Easing {
    pub speeds: WallSpeeds,
    /// `smooth_coefficient` times `filament_velocity_adaptation_factor`, more than zero: speeds
    /// rise with this times the square of the distance in mm.
    pub rate: f32,
}

impl Hash for Easing {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { speeds, rate } = self;
        (speeds, rate.to_bits()).hash(h);
    }
}

/// In mm/s.
#[derive(Clone, Debug, PartialEq)]
pub struct Speeds {
    pub walls: WallSpeeds,
    pub sparse: f64,
    pub solid: f64,
    /// Narrow solid infill that thickens walls.
    pub vertical_shell: f64,
    pub top: f64,
    pub gap: f64,
    /// Of the bottom on the bed.
    pub first_layer_infill: f64,
    /// `small_perimeter_speed`: walls of small loops are not faster. Zero is no limit.
    pub small_loop: f64,
    /// `small_perimeter_threshold`: the radius of the largest circle that is a small loop, in mm.
    pub small_radius: f64,
    /// Of the bottom of an object that starts above the bed.
    pub base: f64,
}

impl Hash for Speeds {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self {
            walls,
            sparse,
            solid,
            vertical_shell,
            top,
            gap,
            first_layer_infill,
            small_loop,
            small_radius,
            base,
        } = self;
        walls.hash(h);
        let first = [sparse, solid, vertical_shell, top, gap, first_layer_infill];
        for speed in first.into_iter().chain([small_loop, small_radius, base]) {
            speed.to_bits().hash(h);
        }
    }
}

impl WallSpeeds {
    /// `get_overhang_degree_corr_speed()`
    fn overhang(&self, normal: f64, degree: f64) -> f64 {
        let Some(overhangs) = &self.overhangs else { return normal };
        // Studio passes the speed on as a `float`, but the caller keeps its own if there is none.
        let float = f64::from(normal as f32);
        if degree <= 0. {
            return float;
        }
        let lower = degree as usize;
        let or = |speed: f64, other: f64| if speed == 0. { other } else { speed };
        if degree >= 4. || degree == lower as f64 {
            return or(overhangs[lower - 1], normal);
        }
        let low = if lower == 0 { float } else { or(overhangs[lower - 1], float) };
        let high = or(overhangs[lower], float);
        or((high - low).mul_add(degree - lower as f64, low), normal)
    }

    /// `get_path_speed()`: walls and bridges have their own, the rest prints as fast as the
    /// filament melts.
    pub fn of(&self, path: &Path, on_bed: bool) -> f64 {
        self.at(path.role, path.overhang_degree, path.mm3_per_mm, on_bed)
    }

    /// Zero is as fast as the filament melts.
    fn by_role(&self, role: Role, overhang_degree: f64) -> f64 {
        match role {
            Role::Perimeter => self.overhang(self.inner_wall, overhang_degree),
            Role::ExternalPerimeter => self.overhang(self.outer_wall, overhang_degree),
            Role::OverhangPerimeter => match &self.overhangs {
                Some(overhangs) if overhang_degree == 5. => overhangs[4],
                _ => self.bridge,
            },
            Role::BridgeInfill => self.bridge,
            _ => 0.,
        }
    }

    pub fn at(&self, role: Role, overhang_degree: f64, mm3_per_mm: f64, on_bed: bool) -> f64 {
        let mut speed = self.by_role(role, overhang_degree);
        let fastest = self.flow / mm3_per_mm;
        if speed == 0. && mm3_per_mm > 0. {
            speed = fastest;
        }
        if on_bed && role != Role::BottomSurface {
            speed = self.first_layer.unwrap_or(speed);
        }
        if self.flow > 0. { speed.min(fastest) } else { speed }
    }
}

impl Easing {
    /// `smooth_speed_discontinuity_area()`: cuts the paths of a loop where the speed has to
    /// change by more than a step, into parts whose `smooth_speed` rises gradually. `on_bed` is
    /// `path_touches_bed()`.
    pub fn smooth(&self, paths: Vec<Path>, on_bed: impl Fn(&Path) -> bool) -> Vec<Path> {
        if paths.len() <= 1 {
            return paths;
        }
        self.transitions(self.merged(paths, on_bed))
    }

    /// `merge_same_speed_paths()`
    fn merged(&self, paths: Vec<Path>, on_bed: impl Fn(&Path) -> bool) -> Vec<Vec<Path>> {
        let alike = |a: &Path, b: &Path| {
            a.role != Role::OverhangPerimeter
                && (a.role, a.mm3_per_mm, a.width, a.height, a.no_extrusion, a.smooth_speed)
                    == (b.role, b.mm3_per_mm, b.width, b.height, b.no_extrusion, b.smooth_speed)
        };
        let mut out: Vec<Vec<Path>> = Vec::new();
        for mut path in paths {
            path.smooth_speed = self.speeds.of(&path, on_bed(&path));
            match out.last_mut() {
                Some(group) if alike(&group[group.len() - 1], &path) => group.push(path),
                _ => out.push(vec![path]),
            }
        }
        out
    }

    /// `set_speed_transition()`
    fn transitions(&self, mut groups: Vec<Vec<Path>>) -> Vec<Path> {
        let over_air = |group: &[Path]| group[0].role == Role::OverhangPerimeter;
        let rises = |from: &Path, to: &Path| to.smooth_speed - from.smooth_speed > JUMP;
        let length = |group: &[Path]| group.iter().map(Path::length).sum::<f64>();
        let mut out: Vec<Path> = Vec::new();
        let last = groups.len() - 1;
        let mut i = 0;
        while i <= last {
            let at = i;
            i += 1;
            if over_air(&groups[at]) {
                out.append(&mut groups[at]);
                continue;
            }
            let after_slow = out.last().filter(|before| rises(before, &groups[at][0]));
            let before_slow = at < last && rises(&groups[at + 1][0], &groups[at][0]);
            if let Some(from) = after_slow.map(|path| path.smooth_speed) {
                let mut most = length(&groups[at]);
                if before_slow {
                    most /= 2.;
                }
                let to = groups[at][0].smooth_speed;
                self.ramp(from, to, &mut groups[at], most, &mut out, true);
                if groups[at].is_empty() {
                    continue;
                }
            }
            if !before_slow {
                out.append(&mut groups[at]);
                continue;
            }
            // Slows down over as many groups as it takes, from the end back.
            let mut end = at + 1;
            while end < last && !over_air(&groups[end]) {
                end += 1;
                if !rises(&groups[end][0], &groups[end - 1][0]) {
                    break;
                }
            }
            i = end;
            let mut from = groups[end][0].smooth_speed;
            let mut slowing: Vec<Path> = Vec::new();
            for group in groups[at..end].iter_mut().rev() {
                group.reverse();
                if let Some(path) = slowing.last() {
                    from = path.smooth_speed;
                }
                let (to, most) = (group[0].smooth_speed, length(group));
                self.ramp(from, to, group, most, &mut slowing, false);
                slowing.append(group);
            }
            out.extend(slowing.into_iter().rev());
        }
        out
    }

    /// `mapping_speed()`: reached after a distance in units from a stop.
    fn after(&self, distance: f64) -> f64 {
        let distance = unscale(distance);
        if distance <= 0. { 0. } else { f64::from(self.rate) * (distance * distance) }
    }

    /// `split_and_mapping_speed()`: moves the start of the group to `out` in steps between
    /// the speeds, over at most a length in units. What is left has the final speed.
    fn ramp(
        &self,
        from: f64,
        mut to: f64,
        group: &mut Vec<Path>,
        most: f64,
        out: &mut Vec<Path>,
        forward: bool,
    ) {
        /// `min_step_length`, in millimetres.
        const STEP: f64 = 0.4;
        if group.is_empty() || most == 0. {
            return;
        }
        let step = scale(STEP);
        let divisible = |length: f64| !(length < step || length - step < step / 2.);
        let reached = |speed: f64| scale((speed / f64::from(self.rate)).sqrt());
        let mut x = reached(from);
        let mut total = reached(to) - x;
        if total > most {
            total = most;
            to = self.after(x + most);
        }
        let mut covered = 0.;
        let mut advance = |length: f64, covered: &mut f64| {
            x += length;
            *covered += length;
            let speed = self.after(x);
            if speed > to { to } else { speed }
        };
        let mut speed = 0.;
        let mut index = 0;
        // Which paths are left, with the cut one first.
        let mut rest = None;
        while index < group.len() {
            let path = &group[index];
            index += 1;
            if path.polyline.points.len() < 2 {
                continue;
            }
            if covered >= total {
                rest = Some((None, index - 1));
                break;
            }
            if !divisible(path.length()) {
                speed = advance(path.length(), &mut covered);
                out.push(Path { smooth_speed: speed, ..path.clone() });
                if index == group.len() {
                    rest = Some((None, index));
                }
                continue;
            }
            let mut points = path.polyline.points.clone();
            if !forward {
                points.reverse();
            }
            let mut start = points[0];
            let mut next = 1;
            while speed < to && next < points.len() {
                let line = Line::new(start, points[next]);
                let end = if divisible(line.length()) {
                    speed = advance(step, &mut covered);
                    line.a + scaled(line.b - line.a, step / line.length())
                } else {
                    speed = advance(line.length(), &mut covered);
                    next += 1;
                    line.b
                };
                let mut track = Track { points: vec![start], fitting: Vec::new() };
                track.push(end);
                if !forward {
                    track.points.reverse();
                }
                out.push(Path { smooth_speed: speed, ..path.clone() }.with_track(track));
                start = end;
            }
            if start == points[points.len() - 1] {
                if index == group.len() {
                    rest = Some((None, index));
                }
                continue;
            }
            let (before, after) = path.track().split_at(&mut start);
            let last = out.last_mut().expect("the speed was not reached");
            let (left, joint) = if forward {
                (after, last.polyline.points.last_mut())
            } else {
                (before, last.polyline.points.first_mut())
            };
            *joint.expect("a step has points") = start;
            rest = Some((Some(path.clone().with_track(left)), index));
            break;
        }
        if let Some((cut, index)) = rest {
            group.splice(..index, cut);
        }
        if group.first().is_some_and(|path| path.smooth_speed != to) {
            group.iter_mut().for_each(|path| path.smooth_speed = to);
        }
    }
}

impl Speeds {
    /// `SMALL_PERIMETER_LENGTH`: up to this many units a loop is small.
    fn small_length(&self) -> f64 {
        scale(self.small_radius) * 2. * PI
    }

    /// `_extrude()`: the speed of any path, with the length of its loop as in `Stroke`.
    pub fn printed(&self, path: &Path, on_bed: bool, loop_length: Option<f64>) -> f64 {
        let speed = self.before_limit(path, path.smooth_speed, on_bed, loop_length);
        self.fastest(path).map_or(speed, |fastest| speed.min(fastest))
    }

    /// The speed that the settings ask for, if the filament could melt as fast. The steps between
    /// two speeds of a loop ask for no more than they have.
    pub fn asked(&self, path: &Path, on_bed: bool, loop_length: Option<f64>) -> f64 {
        // `smooth_speed_discontinuity_area()` starts from speeds that the filament limits.
        let limited = self.fastest(path).is_some_and(|fastest| path.smooth_speed >= fastest);
        let eased = if limited { 0. } else { path.smooth_speed };
        self.before_limit(path, eased, on_bed, loop_length)
    }

    /// How fast the filament melts for a path, if that has a limit.
    fn fastest(&self, path: &Path) -> Option<f64> {
        let flow = self.walls.flow;
        (flow > 0.).then(|| flow / path.mm3_per_mm)
    }

    /// `eased` is the speed of a wall that changes gradually, or zero.
    fn before_limit(&self, path: &Path, eased: f64, on_bed: bool, loop_length: Option<f64>) -> f64 {
        let mut speed = match path.role {
            Role::Perimeter | Role::ExternalPerimeter if eased != 0. => eased,
            Role::InternalInfill => self.sparse,
            Role::FloatingVerticalShell if path.floating => self.walls.bridge,
            Role::FloatingVerticalShell => self.vertical_shell,
            Role::TopSolidInfill => self.top,
            Role::BottomSurface if on_bed => self.first_layer_infill,
            // Any other bottom above the bed is a bridge.
            Role::BottomSurface => self.base,
            Role::SolidInfill => self.solid,
            Role::GapFill => self.gap,
            role => self.walls.by_role(role, path.overhang_degree),
        };
        // `extrude_loop()`. A wall as fast as the filament melts keeps its zero.
        let wall = path.role.is_perimeter() && !path.role.is_bridge();
        let small = loop_length.is_some_and(|length| length <= self.small_length());
        if wall && small && self.small_loop > 0. {
            speed = speed.min(self.small_loop);
        }
        let WallSpeeds { flow, first_layer, .. } = self.walls;
        if speed == 0. {
            speed = flow / path.mm3_per_mm;
        }
        if on_bed && path.role != Role::BottomSurface {
            speed = first_layer.unwrap_or(speed);
        }
        speed
    }
}

/// `Point * double`
fn scaled(point: Point, by: f64) -> Point {
    (point.cast() * by).trunc()
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipper6::Polyline;

    fn speeds(small_loop: f64, small_radius: f64) -> Speeds {
        let walls = WallSpeeds {
            inner_wall: 0.,
            outer_wall: 200.,
            overhangs: Some([0., 50., 30., 10., 10.]),
            bridge: 50.,
            first_layer: Some(40.),
            flow: 20.,
        };
        Speeds {
            walls,
            sparse: 270.,
            solid: 250.,
            vertical_shell: 200.,
            top: 200.,
            gap: 250.,
            first_layer_infill: 105.,
            small_loop,
            small_radius,
            base: 50.,
        }
    }

    fn path(role: Role) -> Path {
        Path::new(role, Polyline::default(), 0.08, 0.42, 0.2)
    }

    #[test]
    fn walls_of_small_loops_are_limited_before_the_first_layer_and_the_flow() {
        let limited = speeds(60., 1.);
        let outer = path(Role::ExternalPerimeter);
        let printed = |path: &Path, length| limited.printed(path, false, length);
        let turn = scale(1.) * 2. * PI;
        assert_eq!(printed(&outer, Some(turn)), 60.);
        assert_eq!(printed(&outer, Some(turn + 0.1)), 200.);
        assert_eq!(printed(&outer, None), 200., "an open line");
        assert_eq!(printed(&path(Role::GapFill), Some(0.)), 250.);
        assert_eq!(printed(&path(Role::OverhangPerimeter), Some(0.)), 50.);
        // An overhang can be slower, and the speed of a smooth one is not above the limit either.
        assert_eq!(printed(&Path { overhang_degree: 2., ..outer.clone() }, Some(0.)), 50.);
        assert_eq!(printed(&Path { smooth_speed: 70., ..outer.clone() }, Some(0.)), 60.);
        // As fast as the filament melts, which Studio writes as zero.
        assert_eq!(printed(&path(Role::Perimeter), Some(0.)), 20. / 0.08);
        assert_eq!(limited.printed(&outer, true, Some(0.)), 40.);
        assert_eq!(speeds(60., 0.).printed(&outer, false, Some(0.)), 60.);
        assert_eq!(speeds(0., 1.).printed(&outer, false, Some(0.)), 200., "no limit");
    }

    #[test]
    fn the_speed_that_is_asked_for_does_not_know_the_filament() {
        let all = Speeds { walls: WallSpeeds { flow: 8., ..speeds(0., 0.).walls }, ..speeds(0., 0.) };
        let both = |path: &Path, on_bed| [all.asked(path, on_bed, None), all.printed(path, on_bed, None)];
        let outer = path(Role::ExternalPerimeter);
        assert_eq!(both(&outer, false), [200., 100.]);
        assert_eq!(both(&Path { overhang_degree: 2., ..outer.clone() }, false), [50.; 2]);
        assert_eq!(both(&outer, true), [40.; 2]);
        // A wall that changes its speed gradually has steps of its own, up to the limit.
        let eased = |smooth_speed| Path { smooth_speed, ..outer.clone() };
        assert_eq!(both(&eased(70.), false), [70.; 2]);
        assert_eq!(both(&eased(100.), false), [200., 100.]);
        let over_air = Path { overhang_degree: 5., smooth_speed: 10., ..path(Role::OverhangPerimeter) };
        assert_eq!(both(&over_air, false), [10.; 2]);
        // Inner walls are as fast as the filament melts.
        assert_eq!(both(&path(Role::Perimeter), false), [100.; 2]);
    }

    #[test]
    fn a_wall_speeds_up_from_a_bridge_that_touches_the_bed() {
        let walls = Easing { speeds: speeds(0., 0.).walls, rate: 150. };
        let line = |role, from: f64, to: f64| {
            let points = [from, to].map(|x| Point { x: scale(x) as i32, y: 0 }).to_vec();
            Path { polyline: Polyline { points }, ..path(role) }
        };
        let after = |on_bed: bool| {
            let bridge = Path { overhang_degree: 5., ..line(Role::OverhangPerimeter, 0., 5.) };
            let paths = vec![bridge, line(Role::ExternalPerimeter, 5., 25.)];
            let paths = walls.smooth(paths, |path| on_bed && path.role == Role::OverhangPerimeter);
            assert!(paths.windows(2).all(|p| p[0].smooth_speed <= p[1].smooth_speed));
            assert_eq!(paths[paths.len() - 1].smooth_speed, 200.);
            [paths[0].smooth_speed, paths[1].smooth_speed]
        };
        let [bridge, wall] = after(false);
        assert!(bridge == 10. && (60. ..70.).contains(&wall), "{bridge} {wall}");
        let [bridge, wall] = after(true);
        assert!(bridge == 40. && (120. ..130.).contains(&wall), "{bridge} {wall}");
    }
}
