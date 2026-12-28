use crate::{ArcMove, Axes, Heater, Instruction};
use std::hash::{Hash, Hasher};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    #[default]
    Marlin,
    Klipper,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    #[default]
    Absolute,
    Relative,
}

/// Last requested modal settings, independent of physical execution.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Controller {
    pub acceleration: Option<[u32; 4]>,
    pub velocity: Option<[u32; 4]>,
    pub jerk_hundredths: Option<[u32; 4]>,
    pub print: Option<u32>,
    pub travel: Option<u32>,
    pub retract: Option<u32>,
}
impl Controller {
    fn apply(&mut self, control: crate::Control) {
        use crate::Control::*;
        match control {
            AxisAcceleration(a) => self.acceleration = Some(a),
            AxisVelocity(v) => self.velocity = Some(v),
            JerkHundredths(j) => self.jerk_hundredths = Some(j),
            Acceleration {
                print,
                travel,
                retract,
            } => {
                self.print = Some(print);
                self.travel = Some(travel);
                self.retract = Some(retract);
            }
            SharedAcceleration(s) => {
                self.print = Some(s);
                self.travel = Some(s);
            }
        }
    }
}

/// Commanded state under a linear reading of the file. An unknown coordinate
/// is distinct from machine zero. Firmware conditionals are never executed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub dialect: Dialect,
    pub controller: Controller,
    pub millimetres: bool,
    /// G17 (XY), G18 (XZ) or G19 (YZ). Only XY arc lengths are supported.
    pub plane: u8,
    pub motors: Option<bool>,
    pub xyz_mode: Mode,
    pub e_mode: Mode,
    pub xyz: Axes,
    pub e: Option<f64>,
    pub feed: Option<f64>,
    pub nozzle: Option<f64>,
    pub bed: Option<f64>,
    /// A wait was commanded for the current target. Actual temperatures are unknown.
    pub nozzle_wait: bool,
    pub bed_wait: bool,
    pub fans: [Option<u8>; 4],
    pub tool: Option<u16>,
    pub homed: [bool; 3],
    // Physical position minus logical G-code position, including G92 shifts.
    pub offset: Axes,
}

impl Hash for State {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self {
            dialect,
            ref controller,
            millimetres,
            plane,
            motors,
            xyz_mode,
            e_mode,
            xyz,
            e,
            feed,
            nozzle,
            bed,
            nozzle_wait,
            bed_wait,
            fans,
            tool,
            homed,
            offset,
        } = *self;
        controller.hash(h);
        (dialect, millimetres, plane, motors, nozzle_wait, bed_wait).hash(h);
        (xyz_mode, e_mode, fans, tool, homed).hash(h);
        for value in xyz.into_iter().chain(offset).chain([e, feed, nozzle, bed]) {
            value.map(|v| if v == 0. { 0 } else { v.to_bits() }).hash(h);
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            dialect: Dialect::Marlin,
            controller: Controller::default(),
            millimetres: true,
            plane: 17,
            motors: None,
            xyz_mode: Mode::Absolute,
            e_mode: Mode::Absolute,
            xyz: [None; 3],
            e: None,
            feed: None,
            nozzle: None,
            bed: None,
            nozzle_wait: false,
            bed_wait: false,
            fans: [None; 4],
            tool: None,
            homed: [false; 3],
            offset: [Some(0.); 3],
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub before: State,
    pub after: State,
    /// Signed filament displacement. Unknown for absolute E with no prior value.
    pub delta_e: Option<f64>,
    /// None when an endpoint or the arc geometry cannot be reconstructed.
    pub distance: Option<f64>,
}

fn length(before: Axes, after: Axes, arc: Option<ArcMove>) -> Option<f64> {
    let [Some(x), Some(y), Some(z)] = before else {
        return None;
    };
    let [Some(u), Some(v), Some(w)] = after else {
        return None;
    };
    let planar = if let Some(arc) = arc {
        let [i, j] = arc.center_offset;
        let radius = i.hypot(j);
        let (a, b) = (u - x - i, v - y - j);
        if radius == 0. || (radius - a.hypot(b)).abs() > 0.05 {
            return None;
        }
        let angle = b.atan2(a) - (-j).atan2(-i);
        let tau = std::f64::consts::TAU;
        let sweep = if x == u && y == v {
            tau
        } else {
            (if arc.clockwise { -angle } else { angle }).rem_euclid(tau)
        };
        radius * (sweep + f64::from(arc.turns.saturating_sub(1)) * tau)
    } else {
        (u - x).hypot(v - y)
    };
    Some(planar.hypot(w - z))
}

impl State {
    pub fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            ..Self::default()
        }
    }

    pub fn extrusion_mode(&self) -> Mode {
        if self.dialect == Dialect::Klipper && self.xyz_mode == Mode::Relative {
            Mode::Relative
        } else {
            self.e_mode
        }
    }

    pub fn apply(&mut self, instruction: &Instruction) -> Step {
        use Instruction::*;
        let before = *self;
        let scale = if self.millimetres { 1. } else { 25.4 };
        let mut delta_e = Some(0.);
        let mut distance = Some(0.);
        match *instruction {
            Empty | Finish | Progress | DwellMs(_) | Objects(_) => {}
            Control(c) => self.controller.apply(c),
            Invalid(_) | Unknown(_) => {
                distance = None;
                delta_e = None;
            }
            Plane(plane) => self.plane = plane,
            Motors(enabled) => {
                self.motors = Some(enabled);
                if !enabled {
                    self.homed = [false; 3]
                }
            }
            AbsoluteXyz(absolute) => {
                self.xyz_mode = if absolute { Mode::Absolute } else { Mode::Relative };
                if self.dialect == Dialect::Marlin {
                    self.e_mode = self.xyz_mode
                }
            }
            AbsoluteE(absolute) => self.e_mode = if absolute { Mode::Absolute } else { Mode::Relative },
            Millimetres(metric) => self.millimetres = metric,
            Home(axes) => {
                self.motors = Some(true);
                for (i, home) in axes.into_iter().enumerate() {
                    if home {
                        self.homed[i] = true;
                        self.xyz[i] = None;
                        self.offset[i] = Some(0.);
                    }
                }
                distance = None;
            }
            SetPosition { xyz, e } => {
                for (i, value) in xyz.into_iter().enumerate() {
                    if let Some(v) = value {
                        self.offset[i] = self.xyz[i].map(|x| x - v * scale)
                    }
                }
                if let Some(v) = e {
                    self.e = Some(v * scale)
                }
            }
            Temperature { heater, target, wait } => {
                let (set, waited) = match heater {
                    Heater::Bed => (&mut self.bed, &mut self.bed_wait),
                    Heater::Nozzle => (&mut self.nozzle, &mut self.nozzle_wait),
                };
                *waited = wait || (*set == Some(target) && *waited);
                *set = Some(target);
            }
            HeatersOff => {
                self.nozzle = Some(0.);
                self.bed = Some(0.);
                self.nozzle_wait = false;
                self.bed_wait = false;
            }
            Fan { channel, pwm } => {
                if let Some(fan) = self.fans.get_mut(channel as usize) {
                    *fan = Some(pwm);
                }
            }
            Tool(t) => self.tool = Some(t),
            Linear { motion, .. } | Arc { motion, .. } => {
                for (i, value) in motion.xyz.into_iter().enumerate() {
                    if let Some(v) = value {
                        let base = if self.xyz_mode == Mode::Absolute {
                            self.offset[i]
                        } else {
                            self.xyz[i]
                        };
                        self.xyz[i] = base.map(|x| x + v * scale);
                    }
                }
                if let Some(f) = motion.feed {
                    self.feed = Some(f * scale);
                }
                if let Some(e) = motion.e {
                    let e = e * scale;
                    if self.extrusion_mode() == Mode::Relative {
                        delta_e = Some(e);
                        self.e = self.e.map(|old| old + e);
                    } else {
                        delta_e = self.e.map(|old| e - old);
                        self.e = Some(e);
                    }
                }
                let arc = if let Arc { mut arc, .. } = *instruction {
                    arc.center_offset = arc.center_offset.map(|v| v * scale);
                    Some(arc)
                } else {
                    None
                };
                if arc.is_some() || motion.xyz.iter().any(Option::is_some) {
                    distance = if arc.is_some() && self.plane != 17 {
                        None
                    } else {
                        length(before.xyz, self.xyz, arc)
                    };
                }
            }
        }
        Step {
            before,
            after: *self,
            delta_e,
            distance,
        }
    }
}
