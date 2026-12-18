//! Inspection-only lowering. Body moves and sparse job events have
//! independent source maps, including events that lower to multiple lines.
use crate::{Command, CommandStream, FilamentMapping, Heater, JobAction, JobEvent, Position, PrintJob};
use pipeline::{Artifact, Result, Stage};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Dialect {
    #[default]
    Marlin,
    Klipper,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Firmware {
    pub dialect: Dialect,
    pub heated_bed: bool,
    pub part_fan: bool,
    pub relative_e: bool,
    /// Lower left of the local bed in machine coordinates. The active
    /// nozzle is assumed selected, with firmware-managed tool offsets.
    pub origin_um: [i64; 2],
}
impl Default for Firmware {
    fn default() -> Self {
        Self {
            dialect: Dialect::Marlin,
            heated_bed: true,
            part_fan: true,
            relative_e: true,
            origin_um: [0; 2],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GcodeStyle {
    #[default]
    Plain,
    Annotated,
}

#[derive(Default, Hash)]
pub struct Gcode {
    text: String,
    line_ends: Vec<usize>,
    widest: usize,
    // Sorted XYZ line numbers. An intervening E-only command belongs to
    // the following move. The header has no associated motion.
    motion_lines: Vec<usize>,
    body_start: usize,
    event_lines: Vec<(usize, usize)>,
    pub diagnostics: Vec<String>,
}

impl Gcode {
    pub fn as_str(&self) -> &str {
        &self.text
    }
    pub fn line_count(&self) -> usize {
        self.line_ends.len()
    }
    /// Measurement row for a virtualized monospace viewer.
    pub fn widest_line(&self) -> Option<usize> {
        (!self.line_ends.is_empty()).then_some(self.widest)
    }
    pub fn line(&self, index: usize) -> Option<&str> {
        let end = *self.line_ends.get(index)?;
        let start = if index == 0 { 0 } else { self.line_ends[index - 1] };
        Some(&self.text[start..end - 1])
    }
    pub fn move_for_line(&self, line: usize) -> Option<usize> {
        if !(self.body_start..self.line_count()).contains(&line) || self.event_for_line(line).is_some() {
            return None;
        }
        let index = self.motion_lines.partition_point(|&i| i < line);
        (index < self.motion_lines.len()).then_some(index)
    }
    /// The XYZ line, skipping an optional retract or prime before the move.
    pub fn line_for_move(&self, index: usize) -> Option<usize> {
        self.motion_lines.get(index).copied()
    }
    pub fn event_for_line(&self, line: usize) -> Option<usize> {
        self.event_lines
            .binary_search_by_key(&line, |&(l, _)| l)
            .ok()
            .map(|i| self.event_lines[i].1)
    }
    pub fn line_for_event(&self, event: usize) -> Option<usize> {
        let i = self.event_lines.partition_point(|&(_, e)| e < event);
        self.event_lines.get(i).filter(|(_, e)| *e == event).map(|p| p.0)
    }
    fn end_line(&mut self) {
        let length = self.text.len() - self.line_ends.last().copied().unwrap_or(0);
        if self.line(self.widest).is_none_or(|line| length > line.len()) {
            self.widest = self.line_count();
        }
        self.text.push('\n');
        self.line_ends.push(self.text.len());
    }
}

fn xyz(out: &mut String, position: Position) {
    for (axis, um) in ['X', 'Y', 'Z'].into_iter().zip(position) {
        let sign = if um < 0 { "-" } else { "" };
        let magnitude = um.unsigned_abs();
        write!(out, " {axis}{sign}{}.{:03}", magnitude / 1000, magnitude % 1000).unwrap();
    }
}

#[derive(Hash)]
pub(crate) struct Emit {
    pub style: GcodeStyle,
    pub firmware: Firmware,
}
impl Stage for Emit {
    type Input = (Artifact<PrintJob>, Artifact<FilamentMapping>);
    type Output = Gcode;
    const NAME: &'static str = "G-code";
    fn settings(&self) -> String {
        format!(
            "{:?} · {:?} · absolute XYZ · relative linear E",
            self.firmware.dialect, self.style
        )
    }
    fn run(&self, (job, mapping): &Self::Input) -> Result<Gcode> {
        self.firmware.emit(job, mapping, self.style)
    }
    fn bytes(p: &Gcode) -> usize {
        p.text.capacity()
            + (p.line_ends.capacity() + p.motion_lines.capacity()) * size_of::<usize>()
            + p.event_lines.capacity() * size_of::<(usize, usize)>()
            + p.diagnostics.iter().map(String::capacity).sum::<usize>()
    }
}

impl Firmware {
    /// Lower an existing job without evaluating any upstream stages.
    /// Unsupported jobs return diagnostics and an empty listing.
    pub fn emit(self, job: &PrintJob, mapping: &FilamentMapping, style: GcodeStyle) -> Result<Gcode> {
        Emit {
            firmware: self,
            style,
        }
        .lower(&job.body, &job.events, mapping)
    }
}

impl GcodeStyle {
    /// Low-level motion-body formatter for callers with an assumed start.
    pub fn emit(&self, stream: &CommandStream, mapping: &FilamentMapping) -> Result<Gcode> {
        Emit {
            style: *self,
            firmware: Firmware::default(),
        }
        .lower(stream, &[], mapping)
    }
}

impl Emit {
    fn machine_position(&self, mut p: Position) -> Result<Position> {
        for (axis, offset) in p.iter_mut().zip(self.firmware.origin_um) {
            *axis = axis.checked_add(offset).ok_or("Machine coordinate overflow")?;
        }
        Ok(p)
    }
    fn validate(&self, events: &[JobEvent]) -> Vec<String> {
        let mut issues = vec![];
        let f = self.firmware;
        if f.dialect == Dialect::Unsupported {
            issues.push("No emitter for this firmware dialect".into());
        }
        if !f.relative_e {
            issues.push("The emitter requires relative extrusion".into());
        }
        if !f.heated_bed
            && events.iter().any(|e| {
                matches!(
                    e.action,
                    JobAction::Temperature {
                        heater: Heater::Bed,
                        celsius: 1..,
                        ..
                    }
                )
            })
        {
            issues.push("This job requests a heated bed".into());
        }
        if !f.part_fan
            && events
                .iter()
                .any(|e| matches!(e.action, JobAction::Fan { percent: 1.. }))
        {
            issues.push("This job requests a part cooling fan".into());
        }
        if events.iter().any(|e| {
            matches!(
                e.action,
                JobAction::Temperature {
                    heater: Heater::Nozzle,
                    celsius: 0,
                    ..
                }
            )
        }) {
            issues.push("A positive nozzle target is required".into());
        }
        issues
    }
    fn event(
        &self,
        code: &mut Gcode,
        index: usize,
        event: &JobEvent,
        mapping: &FilamentMapping,
    ) -> Result<()> {
        let klipper = self.firmware.dialect == Dialect::Klipper;
        let mut line = |s: &str| {
            code.event_lines.push((code.line_count(), index));
            code.text.push_str(s);
            if self.style == GcodeStyle::Annotated {
                write!(code.text, " ; {:?} · {}", event.phase, event.action.description()).unwrap();
            }
            code.end_line();
        };
        use JobAction::*;
        match event.action {
            Home => line("G28"),
            Temperature {
                heater,
                celsius,
                wait,
            } => {
                if klipper && !wait {
                    let name = if heater == Heater::Bed {
                        "heater_bed"
                    } else {
                        "extruder"
                    };
                    line(&format!("SET_HEATER_TEMPERATURE HEATER={name} TARGET={celsius}"));
                } else {
                    let m = match (heater, wait) {
                        (Heater::Nozzle, true) => 109,
                        (Heater::Nozzle, false) => 104,
                        (Heater::Bed, true) => 190,
                        (Heater::Bed, false) => 140,
                    };
                    line(&format!("M{m} S{celsius}"));
                }
            }
            Fan { percent } => {
                if self.firmware.part_fan {
                    if percent == 0 {
                        line("M107");
                    } else {
                        line(&format!("M106 S{}", (percent * 255 + 50) / 100));
                    }
                } else {
                    line("; No part fan");
                }
            }
            Position { to } | Park { to } => {
                let mut s = String::from("G1");
                xyz(&mut s, self.machine_position(to)?);
                s.push_str(" F300");
                line(&s);
            }
            Prime { hundredths_mm3 } => {
                let length = mapping.length_mm(hundredths_mm3 as f64 / 100.);
                line(&format!("G1 E{length:.6} F60"));
            }
            Dwell { ms } => line(&format!("G4 P{ms}")),
            FinishMoves => line("M400"),
            HeatersOff if klipper => line("TURN_OFF_HEATERS"),
            HeatersOff => {
                line("M104 S0");
                if self.firmware.heated_bed {
                    line("M140 S0");
                }
            }
            MotorsOff => line("M84"),
        }
        Ok(())
    }
    fn lower(
        &self,
        stream: &CommandStream,
        events: &[JobEvent],
        mapping: &FilamentMapping,
    ) -> Result<Gcode> {
        let mut code = Gcode::default();
        if stream.steps.is_empty() {
            return Ok(code);
        }
        let start = stream.start.ok_or("Missing motion body start position")?;
        code.diagnostics = self.validate(events);
        if !code.diagnostics.is_empty() {
            return Ok(code);
        }
        let count = stream.steps.len();
        code.line_ends.reserve(count + 5);
        code.motion_lines.reserve(count);
        // Most motion lines have three coordinates, a feed and optional E.
        code.text.reserve(
            count
                * if self.style == GcodeStyle::Annotated {
                    60
                } else {
                    50
                },
        );
        if events.is_empty() {
            code.text.push_str("; Inspection only - incomplete print job");
            code.end_line();
            code.text.push_str("; Assumed start");
            xyz(&mut code.text, start);
        } else {
            write!(
                code.text,
                "; Inspection only - generic {:?} job, do not print",
                self.firmware.dialect
            )
            .unwrap();
        }
        code.end_line();
        if self.firmware.dialect == Dialect::Marlin {
            code.text.push_str("G21");
            code.end_line();
        }
        for mode in ["G90", "M83"] {
            code.text.push_str(mode);
            code.end_line();
        }
        code.body_start = code.line_count();
        let mut pending = events.iter().enumerate().peekable();
        // Carry only deposition rounding error. Each retract/prime pair
        // remains exactly balanced, even across many short segments.
        let mut residual = 0.;
        for &command in &stream.steps {
            let at = code.motion_lines.len();
            while let Some((index, event)) = pending.next_if(|(_, event)| event.before_move == at) {
                self.event(&mut code, index, event, mapping)?;
            }
            let (feed, label) = match command {
                Command::Travel { to, feed_mm_s } | Command::Extrude { to, feed_mm_s, .. } => {
                    code.motion_lines.push(code.line_count());
                    code.text.push_str("G1");
                    xyz(&mut code.text, self.machine_position(to)?);
                    if let Command::Extrude { volume_mm3, .. } = command {
                        let filament_mm = mapping.length_mm(volume_mm3);
                        let amount = filament_mm + residual;
                        let rounded = (amount * 1e6).round() / 1e6;
                        if !rounded.is_finite() || filament_mm <= 0. {
                            return Err("Extrusion requires positive finite filament length".into());
                        }
                        residual = amount - rounded;
                        // Avoid a negative zero when the previous segment rounded up.
                        write!(code.text, " E{:.6}", if rounded == 0. { 0. } else { rounded }).unwrap();
                        (feed_mm_s, "extrude")
                    } else {
                        (feed_mm_s, "travel")
                    }
                }
                Command::Retract {
                    distance_um,
                    speed_mm_s,
                }
                | Command::Prime {
                    distance_um,
                    speed_mm_s,
                } => {
                    let (sign, label) = if matches!(command, Command::Retract { .. }) {
                        ("-", "retract")
                    } else {
                        ("", "prime")
                    };
                    write!(
                        code.text,
                        "G1 E{sign}{}.{:03}",
                        distance_um / 1000,
                        distance_um % 1000
                    )
                    .unwrap();
                    (f64::from(speed_mm_s), label)
                }
            };
            // F is in mm/min. Round down so a decimal cannot raise a limit.
            let f = (feed * 60_000.).floor() / 1000.;
            if !f.is_finite() || f <= 0. {
                return Err("Feed outside G-code precision range".into());
            }
            write!(code.text, " F{f}").unwrap();
            if self.style == GcodeStyle::Annotated {
                write!(code.text, " ; {label}").unwrap();
            }
            code.end_line();
        }
        for (index, event) in pending {
            if event.before_move != code.motion_lines.len() {
                return Err("Job event outside motion body".into());
            }
            self.event(&mut code, index, event, mapping)?;
        }
        Ok(code)
    }
}
