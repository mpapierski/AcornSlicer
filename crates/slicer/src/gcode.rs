//! Inspection-only lowering. Body moves and sparse job events have
//! independent source maps, including events that lower to multiple lines.
use crate::procedures::{ComposedJob, Expansion, Part, ScheduledCall};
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
    procedure_lines: Vec<(usize, ProcedureLine)>,
    pub diagnostics: Vec<String>,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ProcedureLine {
    pub call: ScheduledCall,
    /// Byte offset in this occurrence's unmodified expansion.
    pub output_byte: usize,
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
        if !(self.body_start..self.line_count()).contains(&line)
            || self.event_for_line(line).is_some()
            || self.procedure_for_line(line).is_some()
        {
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
    pub fn procedure_for_line(&self, line: usize) -> Option<ProcedureLine> {
        let i = self
            .procedure_lines
            .binary_search_by_key(&line, |&(l, _)| l)
            .ok()?;
        Some(self.procedure_lines[i].1)
    }
    pub fn procedure_lines(&self) -> impl Iterator<Item = (usize, ProcedureLine)> + '_ {
        self.procedure_lines.iter().copied()
    }

    fn procedure(&mut self, call: ScheduledCall, text: &str) {
        let mut offset = 0;
        for raw in text.split_inclusive('\n') {
            let line = raw.strip_suffix('\n').unwrap_or(raw);
            let line = line.strip_suffix('\r').unwrap_or(line);
            let content = line.trim_start();
            let output_byte = offset
                + if content.is_empty() {
                    0
                } else {
                    line.len() - content.len()
                };
            self.procedure_lines
                .push((self.line_count(), ProcedureLine { call, output_byte }));
            self.text.push_str(line);
            self.end_line();
            offset += raw.len();
        }
    }

    fn body_modes(&mut self, dialect: Dialect) {
        if dialect == Dialect::Marlin {
            self.text.push_str("G21");
            self.end_line();
        }
        for mode in ["G90", "M83"] {
            self.text.push_str(mode);
            self.end_line();
        }
        self.body_start = self.line_count();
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
            + p.procedure_lines.capacity() * size_of::<(usize, ProcedureLine)>()
            + p.diagnostics.iter().map(String::capacity).sum::<usize>()
    }
}

#[derive(Hash)]
pub(crate) struct EmitComposed(pub Emit);
impl Stage for EmitComposed {
    type Input = (
        Artifact<(Artifact<PrintJob>, Artifact<ComposedJob>)>,
        Artifact<FilamentMapping>,
    );
    type Output = Gcode;
    const NAME: &'static str = "G-code";
    fn settings(&self) -> String {
        format!("X1 Carbon · {}", self.0.settings())
    }
    fn run(&self, (pair, mapping): &Self::Input) -> Result<Gcode> {
        let (job, composed) = &**pair;
        if !composed.diagnostics.is_empty() {
            return Ok(Gcode {
                diagnostics: composed.diagnostics.clone(),
                ..Default::default()
            });
        }
        self.0
            .lower(&job.body, &job.events, mapping, Some(&composed.parts))
    }
    fn bytes(p: &Gcode) -> usize {
        Emit::bytes(p)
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
        .lower(&job.body, &job.events, mapping, None)
    }
}

impl GcodeStyle {
    /// Low-level motion-body formatter for callers with an assumed start.
    pub fn emit(&self, stream: &CommandStream, mapping: &FilamentMapping) -> Result<Gcode> {
        Emit {
            style: *self,
            firmware: Firmware::default(),
        }
        .lower(stream, &[], mapping, None)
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
    fn part(
        &self,
        code: &mut Gcode,
        part: Part,
        events: &[JobEvent],
        mapping: &FilamentMapping,
    ) -> Result<()> {
        match part {
            Part::Event(i) => self.event(code, i, &events[i], mapping)?,
            Part::BodyModes => code.body_modes(self.firmware.dialect),
            Part::Procedure(call, expansion) => {
                let Expansion::Rendered(e) = &*expansion else {
                    return Err("Invalid composition with unresolved procedure".into());
                };
                code.procedure(call, &e.output);
            }
        }
        Ok(())
    }
    fn lower(
        &self,
        stream: &CommandStream,
        events: &[JobEvent],
        mapping: &FilamentMapping,
        parts: Option<&[Part]>,
    ) -> Result<Gcode> {
        let mut code = Gcode::default();
        if stream.steps.is_empty() {
            return Ok(code);
        }
        let start = stream.start.ok_or("Missing motion body start position")?;
        code.diagnostics = self.validate(events);
        if parts.is_some() && self.firmware.dialect != Dialect::Marlin {
            code.diagnostics.push(
                "X1 Carbon procedures require Marlin motion. Choose generic output for other dialects."
                    .into(),
            );
        }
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
        if parts.is_some() {
            code.text
                .push_str("; Inspection only - X1 Carbon vendor preview, do not print");
        } else if events.is_empty() {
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
        let pending: Box<dyn Iterator<Item = Part> + '_> = match parts {
            Some(parts) => Box::new(parts.iter().cloned()),
            None => {
                code.body_modes(self.firmware.dialect);
                Box::new((0..events.len()).map(Part::Event))
            }
        };
        let mut pending = pending.peekable();
        // Carry only deposition rounding error. Each retract/prime pair
        // remains exactly balanced, even across many short segments.
        let mut residual = 0.;
        for &command in &stream.steps {
            let at = code.motion_lines.len();
            while let Some(part) = pending.next_if(|p| p.before_move(events) == at) {
                self.part(&mut code, part, events, mapping)?;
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
        for part in pending {
            if part.before_move(events) != code.motion_lines.len() {
                return Err("Job event outside motion body".into());
            }
            self.part(&mut code, part, events, mapping)?;
        }
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh::{Mesh, Plate};
    use pipeline::Port;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn replay_detects_corrupt_deposition_bytes_even_when_source_maps_are_intact() {
        let s = crate::Slicer::default();
        let mut plate = Plate::default();
        plate.add("test", Mesh::cuboid([0.; 3], [8., 8., 1.])).unwrap();
        let plan = || {
            s.plan(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
            )
        };
        let cancel = AtomicBool::new(false);
        let r = s.slice(plan(), &cancel).unwrap();
        for (field, message) in [(" X", "XYZ"), (" E", "Filament"), (" F", "Feed")] {
            let mut code = Firmware::default()
                .emit(&r.job, &r.machine.filament.mapping, GcodeStyle::Plain)
                .unwrap();
            let line = code
                .motion_lines
                .iter()
                .copied()
                .find(|&n| code.line(n).unwrap().contains(" E"))
                .unwrap();
            let digit = code.line_ends[line - 1] + code.line(line).unwrap().find(field).unwrap() + 2;
            let replacement = if code.text.as_bytes()[digit] == b'9' {
                "8"
            } else {
                "9"
            };
            code.text.replace_range(digit..digit + 1, replacement);
            let mut p = plan();
            p.gcode = Port::source("Altered listing", Artifact::new(code));
            let broken = s.slice(p.with_replay(), &cancel).unwrap();
            let checks = broken.checks().unwrap();
            assert!(
                checks
                    .issues
                    .iter()
                    .any(|issue| issue.line == line && issue.message.starts_with(message)),
                "{:?}",
                checks.issues
            );
        }
        let mut code = Firmware::default()
            .emit(&r.job, &r.machine.filament.mapping, GcodeStyle::Plain)
            .unwrap();
        code.text = code.text.replacen("G90\n", "G17\n", 1);
        let mut p = plan();
        p.gcode = Port::source("Missing G90", Artifact::new(code));
        let broken = s.slice(p.with_replay(), &cancel).unwrap();
        assert!(
            broken
                .checks()
                .unwrap()
                .issues
                .iter()
                .any(|issue| issue.message.contains("body mode setup"))
        );
    }
}
