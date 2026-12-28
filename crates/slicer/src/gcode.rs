//! Lowering for inspection and checked export. Moves, job events, printer
//! procedures and display updates have independent source maps.
use crate::procedures::{Approach, ComposedJob, Expansion, Part, ScheduledCall};
use crate::reads::Reads;
use crate::{Command, CommandStream, FilamentMapping, Heater, JobAction, JobEvent, OptionKey, Position, PrintJob};
use pipeline::{Artifact, Port, Result, Stage};
use std::fmt::Write;
mod frame;
pub use frame::PrinterLine;
pub(crate) use frame::{Place, PrinterCommands};
mod line;
use line::Lines;
mod progress;
pub(crate) use progress::PlanProgress;
pub use progress::ProgressUpdate;
mod studio;
pub(crate) use studio::{Listing, Written};
mod time;
pub use time::PrintTime;
pub(crate) use time::{EstimateTime, MarkTime};
mod viewer;
pub(crate) use viewer::{Annotate, ReadTags};
pub use viewer::ViewerTags;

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
    /// Explicit channel mapping, independent of the selected procedure set.
    pub auxiliary_fan_p2: bool,
    /// The X1 Carbon looks at the first layer before it prints the second.
    pub scan_first_layer: bool,
    /// How fast the air is filtered while the job prints, if the printer has the means and the
    /// filament needs it.
    pub exhaust_percent: Option<u32>,
    pub relative_e: bool,
    /// Lower left of the local bed in machine coordinates.
    pub origin_um: [i64; 2],
    /// Subtract only for planned model motion and its approach. Profiles
    /// with firmware-managed offsets leave this zero. Vendor macros, bed
    /// probing and plate metadata stay in their original coordinate frames.
    pub tool_offset_um: [i64; 2],
}
impl Firmware {
    /// Without what is only for the printer's own lines, which `PrinterCommands` writes.
    pub(crate) fn of_paths(self) -> Self {
        Self { scan_first_layer: false, exhaust_percent: None, ..self }
    }

    /// What of a job it cannot do.
    fn validate(&self, events: &[JobEvent]) -> Vec<String> {
        let mut issues = vec![];
        let f = self;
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
        if (!f.auxiliary_fan_p2 || f.dialect != Dialect::Marlin)
            && events
                .iter()
                .any(|e| matches!(e.action, JobAction::AuxiliaryFan { .. }))
        {
            issues.push("Auxiliary cooling requires a configured Marlin P2 channel".into());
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
}
impl Default for Firmware {
    fn default() -> Self {
        Self {
            dialect: Dialect::Marlin,
            heated_bed: true,
            part_fan: true,
            auxiliary_fan_p2: false,
            scan_first_layer: false,
            exhaust_percent: None,
            relative_e: true,
            origin_um: [0; 2],
            tool_offset_um: [0; 2],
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
    frame_lines: Vec<(usize, Frame)>,
    progress_lines: Vec<usize>,
    pub diagnostics: Vec<String>,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ProcedureLine {
    pub call: ScheduledCall,
    /// Byte offset in this occurrence's unmodified expansion.
    pub output_byte: usize,
}

/// Lines around the layers that belong to neither a procedure nor the plan.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Frame {
    /// The printer's own, which move nothing.
    Fixed,
    /// Pulls the filament or gives it back, around the scan of the first layer.
    Filament,
    /// Away from the last path.
    Departure,
    /// Tells the printer which object the next lines print, and which are left.
    Label,
}

/// The first line of listings that nobody should print.
const INSPECTION_ONLY: &str = "; Inspection only - X1 Carbon vendor preview, do not print";
const MARLIN_ONLY: &str =
    "X1 Carbon procedures require Marlin motion. Choose generic output for other dialects.";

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
            || self.progress_for_line(line).is_some()
            || self.frame_for_line(line).is_some()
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
    /// How many moves are complete after a line.
    pub(crate) fn moves_until(&self, line: usize) -> usize {
        self.motion_lines.partition_point(|&i| i <= line)
    }
    pub fn event_for_line(&self, line: usize) -> Option<usize> {
        self.event_lines
            .binary_search_by_key(&line, |&(l, _)| l)
            .ok()
            .map(|i| self.event_lines[i].1)
    }
    pub fn line_for_event(&self, event: usize) -> Option<usize> {
        // Fans may change on the way to the first path.
        self.event_lines.iter().find(|(_, e)| *e == event).map(|p| p.0)
    }
    pub fn frame_for_line(&self, line: usize) -> Option<Frame> {
        let i = self.frame_lines.binary_search_by_key(&line, |&(l, _)| l).ok()?;
        Some(self.frame_lines[i].1)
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

    /// Index in the X1C progress plan. Layer notifications remain hook lines.
    pub fn progress_for_line(&self, line: usize) -> Option<usize> {
        self.progress_lines.binary_search(&line).ok()
    }
    pub fn line_for_progress(&self, update: usize) -> Option<usize> {
        self.progress_lines.get(update).copied()
    }

    fn progress(&mut self, update: &ProgressUpdate) {
        self.progress_lines.push(self.line_count());
        write!(
            self.text,
            "M73 P{} R{}",
            update.percent, update.remaining_minutes
        )
        .unwrap();
        self.end_line();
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

    fn framed(&mut self, frame: Frame, line: &str) {
        self.frame_lines.push((self.line_count(), frame));
        self.text.push_str(line);
        self.end_line();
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

#[derive(Clone, Copy, Hash)]
pub(crate) struct Emit {
    pub style: GcodeStyle,
    pub firmware: Firmware,
    max_flow_milli: Option<u32>,
}

impl Emit {
    pub fn planned(p: &crate::Planning, heights: crate::Heights) -> Self {
        // A deposited segment has at least one micrometre of length. Use
        // that lower bound and one E quantum to omit a provably inactive
        // flow limit from the listing key. No pass over the paths is needed.
        let w = p.widths;
        let width = w
            .outer_um
            .max(w.inner_um)
            .max(w.sparse_um)
            .max(w.solid_um)
            .max(w.first_um.unwrap_or(0));
        let height = heights.first_um.max(heights.normal_um);
        let s = p.machine.speed;
        let own = [s.inner_wall_mm_s.or(s.wall_mm_s), s.top_mm_s.or(s.skin_mm_s)];
        // Zero is as fast as the filament flows.
        let own = own.map(|speed| if speed == 0. { f64::INFINITY } else { speed });
        let speed = s
            .wall_mm_s
            .max(s.infill_mm_s)
            .max(s.skin_mm_s)
            .max(s.first_layer_mm_s.unwrap_or_default())
            .max(s.first_fill_mm_s.unwrap_or_default())
            .mm_s()
            .max(own[0])
            .max(own[1]);
        let m = p.machine.extrusion;
        let area = f64::from(width) * f64::from(height) * m.multiplier() / 1e6;
        let radius = f64::from(m.filament_diameter_nm) / 2e6;
        let quantum = std::f64::consts::PI * radius.powi(2) * 1e-6;
        let upper = speed * (area + quantum / 0.001);
        Self {
            style: p.gcode,
            firmware: p.job.firmware.of_paths(),
            // Bridges and variable-width beads can exceed the nominal
            // dimensions. Always retain the encoded flow limit for them.
            max_flow_milli: (p.bridges.enabled
                || p.classic.is_some()
                || upper >= s.max_flow_mm3_s())
            .then_some(s.max_flow_milli),
        }
    }

    /// The settings in its key.
    pub fn keys(&self) -> Vec<OptionKey> {
        self.max_flow_milli.map(|_| OptionKey::MaxFlow).into_iter().collect()
    }

    /// The listing without procedures.
    pub fn plain(self, job: &Port<PrintJob>, mapping: &Port<FilamentMapping>, reads: &mut Reads) -> Port<Gcode> {
        let listing = job.zip(mapping).then(self);
        reads.bind(&listing.node, self.keys());
        listing
    }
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
        self.lower(&job.body, &job.events, mapping, None)
    }
    fn bytes(p: &Gcode) -> usize {
        p.text.capacity()
            + (p.line_ends.capacity() + p.motion_lines.capacity()) * size_of::<usize>()
            + p.event_lines.capacity() * size_of::<(usize, usize)>()
            + p.procedure_lines.capacity() * size_of::<(usize, ProcedureLine)>()
            + p.frame_lines.capacity() * size_of::<(usize, Frame)>()
            + p.progress_lines.capacity() * size_of::<usize>()
            + p.diagnostics.iter().map(String::capacity).sum::<usize>()
    }
}

#[derive(Hash)]
pub(crate) struct EmitComposed {
    pub emit: Emit,
    /// The part fan before the first layer. The auxiliary fan rests then.
    pub first_fan: Option<u32>,
    pub controller: Option<(crate::ControllerLimits, crate::AxisLimits)>,
}

struct VendorMotion<'a> {
    parts: &'a [Part],
    rates: &'a crate::AccelerationPlan,
    /// Without any the header says nothing about them.
    layers: usize,
    max_z_um: i64,
    tags: &'a [(usize, viewer::Tag)],
    progress: &'a [ProgressUpdate],
    first_fan: Option<u32>,
    auxiliary_fan: bool,
    controller: Option<(crate::ControllerLimits, crate::AxisLimits)>,
}

pub(crate) const AUXILIARY_OFF: &str = "M106 P2 S0";

/// `set_fan()`, which takes fractions.
fn part_fan(percent: u32) -> String {
    format!("M106 S{}", ::studio::motion::General(255. * f64::from(percent) / 100.))
}

/// `set_exhaust_fan()`, which truncates.
pub(crate) fn exhaust_fan(percent: u32) -> String {
    format!("M106 P3 S{}", (f64::from(percent) / 100. * 255.) as i32)
}

impl VendorMotion<'_> {
    /// `filament_mm_s` is the fastest that the filament moves alone.
    fn validate(&self, filament_mm_s: f64) -> Option<String> {
        let (c, axes) = self.controller?;
        if c.axes
            .velocity_mm_s
            .iter()
            .zip(axes.velocity_mm_s)
            .any(|(max, v)| v > *max)
            || c.axes
                .acceleration_mm_s2
                .iter()
                .zip(axes.acceleration_mm_s2)
                .any(|(max, a)| a > *max)
        {
            return Some("XYZ override exceeds the X1C machine profile".into());
        }
        let fast_approach = self
            .parts
            .iter()
            .any(|part| matches!(part, Part::Approach(_, a) if a.retract_mm_s.max(a.deretract_mm_s) > c.e_velocity_mm_s));
        if fast_approach || filament_mm_s > c.e_velocity_mm_s.into() {
            return Some("Retraction exceeds the X1C extruder speed limit".into());
        }
        if self.rates.mm_s2.is_empty() || self.rates.approach_mm_s2 == 0 {
            return Some("X1C motion requires positive default acceleration".into());
        }
        None
    }

    fn header(&self, code: &mut Gcode, start: Option<&ProgressUpdate>) {
        if self.layers != 0 {
            code.text.push_str("; Generated by experimental_slicer");
            code.end_line();
            write!(code.text, "; total layer number: {}", self.layers).unwrap();
            code.end_line();
            write!(
                code.text,
                "; max_z_height: {}",
                self.max_z_um as f64 / 1000.
            )
            .unwrap();
            code.end_line();
        }
        if let Some(start) = start {
            code.progress(start);
        }
        let Some((c, axes)) = self.controller else {
            return;
        };
        let [ax, ay, az] = axes.acceleration_mm_s2;
        let [vx, vy, vz] = axes.velocity_mm_s;
        let [jx, jy, jz, je] = c.jerk_hundredths.map(|v| f64::from(v) / 100.);
        // X1C uses legacy Marlin M204 S, where P and T start equal.
        let print = c.print_mm_s2;
        let limits = [
            format!("M201 X{ax} Y{ay} Z{az} E{}", c.e_acceleration_mm_s2),
            format!("M203 X{vx} Y{vy} Z{vz} E{}", c.e_velocity_mm_s),
            format!("M204 P{print} R{} T{print}", c.retract_mm_s2),
            format!("M205 X{jx:.2} Y{jy:.2} Z{jz:.2} E{je:.2}"),
        ];
        let auxiliary = self.first_fan.filter(|_| self.auxiliary_fan).map(|_| AUXILIARY_OFF.into());
        let fans = self.first_fan.map(part_fan).into_iter().chain(auxiliary);
        for line in limits.into_iter().chain(fans).chain(["; FEATURE: Custom".into()]) {
            code.text.push_str(&line);
            code.end_line();
        }
    }
}
impl Stage for EmitComposed {
    type Input = (
        Artifact<(Artifact<PrintJob>, Artifact<ComposedJob>)>,
        Artifact<(
            Artifact<(Artifact<FilamentMapping>, Artifact<crate::AccelerationPlan>)>,
            Artifact<(Artifact<ViewerTags>, Artifact<Vec<ProgressUpdate>>)>,
        )>,
    );
    type Output = Gcode;
    const NAME: &'static str = "G-code";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        let [x, y] = self
            .emit
            .firmware
            .tool_offset_um
            .map(|value| value as f64 / 1000.);
        format!(
            "X1 Carbon · {} · tool offset {x:.3} × {y:.3} mm",
            self.emit.settings()
        )
    }
    fn run(&self, (pair, inputs): &Self::Input) -> Result<Gcode> {
        let (motion, overlays) = &**inputs;
        let (viewer, progress) = &**overlays;
        let (mapping, rates) = &**motion;
        let (job, composed) = &**pair;
        if !composed.diagnostics.is_empty() {
            return Ok(Gcode {
                diagnostics: composed.diagnostics.clone(),
                ..Default::default()
            });
        }
        self.emit.lower(
            &job.body,
            &job.events,
            mapping,
            Some(VendorMotion {
                parts: &composed.parts,
                rates,
                layers: viewer.layers,
                max_z_um: viewer.max_z_um,
                tags: &viewer.tags,
                progress,
                first_fan: self.first_fan,
                auxiliary_fan: self.emit.firmware.auxiliary_fan_p2,
                controller: self.controller,
            }),
        )
    }
    fn bytes(p: &Gcode) -> usize {
        Emit::bytes(p)
    }
}

impl Firmware {
    /// Lower an existing job without evaluating any upstream stages.
    /// Unsupported jobs return diagnostics and an empty listing.
    pub fn emit(
        self,
        job: &PrintJob,
        mapping: &FilamentMapping,
        style: GcodeStyle,
        speed: &crate::SpeedSettings,
    ) -> Result<Gcode> {
        Emit {
            firmware: self,
            style,
            max_flow_milli: Some(speed.max_flow_milli),
        }
        .lower(&job.body, &job.events, mapping, None)
    }
}

impl GcodeStyle {
    /// Low-level motion-body formatter for callers with an assumed start.
    pub fn emit(
        &self,
        stream: &CommandStream,
        mapping: &FilamentMapping,
        speed: &crate::SpeedSettings,
    ) -> Result<Gcode> {
        Emit {
            style: *self,
            firmware: Firmware::default(),
            max_flow_milli: Some(speed.max_flow_milli),
        }
        .lower(stream, &[], mapping, None)
    }
}

impl Emit {
    fn machine_position(&self, mut p: Position) -> Result<Position> {
        for (i, axis) in p[..2].iter_mut().enumerate() {
            *axis = axis
                .checked_add(self.firmware.origin_um[i])
                .and_then(|v| v.checked_sub(self.firmware.tool_offset_um[i]))
                .ok_or("Machine coordinate overflow")?;
        }
        Ok(p)
    }
    fn event(
        &self,
        code: &mut Gcode,
        index: usize,
        event: &JobEvent,
        mapping: &FilamentMapping,
        approach: Option<Approach>,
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
            AuxiliaryFan { percent } => {
                // Studio's X1C P2 command uses truncation (70% is S178).
                line(&format!("M106 P2 S{}", percent * 255 / 100));
            }
            Position { to } if let Some(a) = approach => {
                let [x, y, z] = self.machine_position(to)?;
                let clear = z + i64::from(a.lift_um);
                let retract = a.retract_um as f64 / 1000.;
                let feed = |speed: crate::Speed| (60_000. * speed.mm_s()).round() / 1000.;
                let z_feed = feed(a.z_mm_s);
                if a.retract_um > 0 {
                    line(&format!("G1 E-{retract:.3} F{}", 60 * a.retract_mm_s));
                }
                line(&format!("G1 Z{:.3} F{z_feed}", clear as f64 / 1000.));
                line(&format!(
                    "G1 X{:.3} Y{:.3} F{}",
                    x as f64 / 1000.,
                    y as f64 / 1000.,
                    feed(a.xy_mm_s)
                ));
                line(&format!("G1 Z{:.3} F{z_feed}", z as f64 / 1000.));
                if a.retract_um > 0 {
                    line(&format!("G1 E{retract:.3} F{}", 60 * a.deretract_mm_s));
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
            Part::Event(i) => self.event(code, i, &events[i], mapping, None)?,
            Part::Approach(i, a) => self.event(code, i, &events[i], mapping, Some(a))?,
            Part::Printer(line, _) => code.framed(line.frame, &line.text),
            // The printer's own lines have set the modes.
            Part::Body => code.body_start = code.line_count(),
            Part::Procedure(call, expansion) => {
                let Expansion::Rendered(e) = &*expansion else {
                    return Err("Invalid composition with unresolved procedure".into());
                };
                // `writeln()` ends the last line, `process_layer()` always adds a line end.
                if call.kind.is_of_layer() {
                    code.procedure(call, &format!("{}\n", e.output));
                } else {
                    code.procedure(call, &e.output);
                }
            }
        }
        Ok(())
    }
    fn lower(
        &self,
        stream: &CommandStream,
        events: &[JobEvent],
        mapping: &FilamentMapping,
        vendor: Option<VendorMotion<'_>>,
    ) -> Result<Gcode> {
        let parts = vendor.as_ref().map(|v| v.parts);
        let mut code = Gcode::default();
        if stream.steps.is_empty() {
            return Ok(code);
        }
        let start = stream.start.ok_or("Missing motion body start position")?;
        if self.max_flow_milli == Some(0) {
            return Err("Maximum volumetric flow must be positive".into());
        }
        code.diagnostics = self.firmware.validate(events);
        if let Some(vendor) = &vendor {
            let speed = |step: &Command| match *step {
                Command::Retract { speed_mm_s, .. } | Command::Prime { speed_mm_s, .. } => speed_mm_s,
                _ => 0,
            };
            let fastest = stream.steps.iter().map(speed).max().unwrap_or(0);
            code.diagnostics.extend(vendor.validate(fastest.into()));
        }
        if parts.is_some() && self.firmware.dialect != Dialect::Marlin {
            code.diagnostics.push(MARLIN_ONLY.into());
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
            code.text.push_str(INSPECTION_ONLY);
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
        let (updates, finish) = if let Some(v) = &vendor {
            let [initial, updates @ .., finish] = v.progress else {
                return Err("Missing X1C progress boundaries".into());
            };
            v.header(&mut code, Some(initial));
            (updates, Some(finish))
        } else {
            (&[][..], None)
        };
        let mut updates = updates.iter().peekable();
        let rates = vendor
            .as_ref()
            .map(|v| v.rates)
            .filter(|a| !a.mm_s2.is_empty());
        let mut tags = vendor
            .as_ref()
            .into_iter()
            .flat_map(|v| v.tags)
            .peekable();
        let pending: Box<dyn Iterator<Item = Part> + '_> = match parts {
            Some(parts) => Box::new(parts.iter().cloned()),
            None => {
                code.body_modes(self.firmware.dialect);
                Box::new((0..events.len()).map(Part::Event))
            }
        };
        let mut pending = pending.peekable();
        let mut lines = Lines::new(self, stream, mapping, start);
        let mut last_acceleration = 0;
        while let Some(line) = lines.next()? {
            let at = code.motion_lines.len();
            while let Some(part) = pending.next_if(|p| p.before_move(events) == at) {
                if matches!(part, Part::Body)
                    && let Some(a) = rates
                {
                    last_acceleration = a.approach_mm_s2;
                    write!(code.text, "M204 S{last_acceleration}").unwrap();
                    code.end_line();
                }
                let from = code.text.len();
                self.part(&mut code, part, events, mapping)?;
                // Procedures leave their own feed behind.
                if !stream.notation.is_terse() || moves(&code.text[from..]) {
                    lines.forget_feed();
                }
            }
            if let Some(update) = updates.next_if(|update| update.before_move == at) {
                code.progress(update);
            }
            while let Some((_, tag)) = tags.next_if(|(i, _)| *i == at) {
                tag.write(&mut code);
                // Studio starts over on every layer.
                if matches!(tag, viewer::Tag::Layer { .. }) {
                    lines.forget_feed();
                }
            }
            lines.introduce(&line, &mut code);
            if let Some(a) = rates {
                let rate = *a.mm_s2.get(at).ok_or("Missing motion acceleration")?;
                // Only what moves the nozzle needs it. A plain listing sets it at once.
                let due = !stream.notation.is_terse() || line.moves > 0;
                if rate != last_acceleration && due {
                    write!(code.text, "M204 S{rate}").unwrap();
                    code.end_line();
                    last_acceleration = rate;
                }
            }
            lines.write(&line, &mut code)?;
        }
        if tags.next().is_some() {
            return Err("Viewer metadata outside motion body".into());
        }
        for part in pending {
            if part.before_move(events) != code.motion_lines.len() {
                return Err("Job event outside motion body".into());
            }
            self.part(&mut code, part, events, mapping)?;
        }
        if let Some(finish) = finish {
            if updates.next().is_some() || finish.before_move != code.motion_lines.len() {
                return Err("X1C progress and motion disagree".into());
            }
            code.progress(finish);
        }
        Ok(code)
    }
}

/// Whether a listing has lines that could change the feed.
fn moves(text: &str) -> bool {
    text.lines().any(|line| ["G0 ", "G1 ", "G2 ", "G3 "].iter().any(|word| line.starts_with(word)))
}

#[cfg(test)]
mod altered;
#[cfg(test)]
mod tests {
    use super::*;
    use mesh::{Mesh, Plate};
    use pipeline::Port;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn independent_checks_detect_rounded_overflow_and_inconsistent_material() {
        let s = crate::Slicer::default();
        let mut plate = Plate::default();
        plate.add("block", Mesh::cuboid([0.; 3], [15., 12., 1.])).unwrap();
        let mut o = crate::Planning::default();
        o.machine.speed.max_flow_milli = 3010;
        let plan = || {
            s.plan_with(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
                o,
            )
        };
        let cancel = AtomicBool::new(false);
        let r = s.slice(plan().with_replay(), &cancel).unwrap();
        assert_eq!(r.checks().unwrap().errors(), 0);
        let audit = r.flow_audit().unwrap();
        assert!(audit.peak_encoded_flow_micros <= 3_010_000 && audit.peak_encoded_flow_micros > 3_000_000);
        let direct = o
            .job
            .firmware
            .emit(&r.job, &r.machine.filament.mapping, o.gcode, &o.machine.speed)
            .unwrap();
        assert_eq!(direct.as_str(), r.gcode.as_str());

        // Simulate the original formatter, which only limited nominal flow.
        let unguarded = Emit {
            max_flow_milli: None,
            ..r.plan.emit
        }
        .lower(&r.job.body, &r.job.events, &r.machine.filament.mapping, None)
        .unwrap();
        let mut unsafe_plan = plan();
        unsafe_plan.gcode = Port::source("Missing flow correction", Artifact::new(unguarded));
        let over = s.slice(unsafe_plan.with_replay(), &cancel).unwrap();
        let audit = over.flow_audit().unwrap();
        assert!(audit.peak_encoded_flow_micros > 3_010_000);
        assert!(audit.issues.iter().any(|e| e.message.contains("volumetric flow")));

        // Commands, E mapping and emitted bytes all agree with each other.
        // Only the independent check knows the intended material settings.
        let mut drift = plan();
        drift.planning.machine.extrusion.multiplier_bp = 9900;
        drift.planning.profile.axes.velocity_mm_s = [10, 10, 5];
        let bad = s.slice(drift.with_replay(), &cancel).unwrap();
        assert_eq!(r.gcode.fingerprint(), bad.gcode.fingerprint());
        let issues = &bad.flow_audit().unwrap().issues;
        assert!(issues.iter().any(|e| e.message.contains("Cumulative E")));
        assert!(issues.iter().any(|e| e.message.contains("axis velocity")));
        assert!(bad.checks().unwrap().errors() > 0);
    }

    #[test]
    fn replay_rejects_tampered_controller_and_progress_bytes_with_unchanged_paths_and_feeds() {
        use crate::procedures::{FirmwarePolicy, Procedure, Procedures};
        let s = crate::Slicer::default();
        let mut plate = Plate::default();
        plate.add("test", Mesh::cuboid([0.; 3], [8., 8., 1.])).unwrap();
        let mut spec = Procedures {
            policy: FirmwarePolicy::X1Carbon { time_lapse: false },
            ..Default::default()
        };
        for (name, src) in [
            (
                "machine_start_gcode",
                "G28\nM190 S55\nM109 S210\nG1 X239 Y12 Z0.2",
            ),
            ("layer_change_gcode", "; layer"),
            ("filament_start_gcode", "; load"),
            ("filament_end_gcode", "; unload"),
            ("machine_end_gcode", "M104 S0\nM140 S0"),
        ] {
            spec.hooks.push(Procedure::new(name, "test", src));
        }
        let mut o = crate::Planning::default();
        o.acceleration.default = 10000;
        o.acceleration.outer = 5000;
        o.acceleration.first = 500;
        o.acceleration.first_travel = 6000;
        o.profile.controller = Some(crate::ControllerLimits {
            axes: o.profile.axes,
            e_velocity_mm_s: 30,
            e_acceleration_mm_s2: 5000,
            print_mm_s2: 20000,
            retract_mm_s2: 5000,
            jerk_hundredths: [900, 900, 300, 250],
        });
        let plan = || {
            s.plan_with(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
                o,
            )
            .with_procedures(spec.clone())
        };
        let cancel = AtomicBool::new(false);
        let r = s.slice(plan().with_replay(), &cancel).unwrap();
        assert_eq!(r.checks().unwrap().errors(), 0);
        let overlay = r
            .run
            .output(&r.plan.composition.as_ref().unwrap().compose)
            .unwrap();
        let rates = r.run.output(&r.plan.acceleration.as_ref().unwrap().plan).unwrap();
        for (before, after, reason) in [
            ("M73 P0 R", "M73 P9 R", "X1C progress"),
            ("M73 P100 R0", "M73 P100 R1", "X1C progress"),
            ("M203 X300", "M203 X900", "preamble"),
            ("M204 P20000 R5000", "M204 P20000 R9000", "preamble"),
            ("M205 X9.00", "M205 X9.99", "preamble"),
            ("M204 S6000", "M204 S9000", "approach acceleration"),
            ("M204 S500\n", "M204 S600\n", "planned move"),
            ("M204 S10000", "M204 S90000", "machine maximum"),
            ("M204 S5000", "M204 P5000", "misplaced"),
        ] {
            let viewer = r.plan.composition.as_ref().unwrap().viewer.as_ref().unwrap();
            let viewer = r.run.output(viewer).unwrap();
            let mut code = r
                .plan
                .emit
                .lower(
                    &r.job.body,
                    &r.job.events,
                    &r.machine.filament.mapping,
                    Some(VendorMotion {
                        parts: &overlay.parts,
                        rates,
                        progress: r.x1c_progress().unwrap(),
                        first_fan: Some(0),
                        auxiliary_fan: false,
                        layers: viewer.layers,
                        max_z_um: viewer.max_z_um,
                        tags: &viewer.tags,
                        controller: o.profile.controller.map(|c| (c, o.profile.axes)),
                    }),
                )
                .unwrap();
            assert_eq!(before.len(), after.len());
            let i = code.text.find(before).unwrap();
            code.text.replace_range(i..i + before.len(), after);
            let mut corrupted = plan();
            corrupted.gcode = Port::source("Modified control", Artifact::new(code));
            let bad = s.slice(corrupted.with_replay(), &cancel).unwrap();
            let audit = bad.checks().unwrap();
            assert!(
                audit.issues.iter().any(|e| e.message.contains(reason)),
                "{before} {:?}",
                audit.issues
            );
            if reason == "planned move" {
                assert_eq!(audit.errors(), 1);
            }
            assert!(audit.errors() > 0);
        }
    }

    #[test]
    fn replay_catches_a_missing_lift_even_with_correct_endpoint_and_balanced_e() {
        use crate::procedures::{FirmwarePolicy, Procedure, Procedures};
        let s = crate::Slicer::default();
        let mut plate = Plate::default();
        plate.add("test", Mesh::cuboid([0.; 3], [8., 8., 1.])).unwrap();
        let mut spec = Procedures {
            policy: FirmwarePolicy::X1Carbon { time_lapse: false },
            ..Default::default()
        };
        for (hook, body) in [
            (
                "machine_start_gcode",
                "G28\nM190 S55\nM109 S210\nG1 X239 Y12 Z0.2",
            ),
            ("filament_start_gcode", "; start"),
            ("layer_change_gcode", "; layer"),
            ("filament_end_gcode", "; end"),
            ("machine_end_gcode", "M104 S0\nM140 S0"),
        ] {
            spec.hooks.push(Procedure::new(hook, "test", body));
        }
        let plan = || {
            s.plan(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
            )
            .with_procedures(spec.clone())
        };
        let cancel = AtomicBool::new(false);
        let r = s.slice(plan().with_replay(), &cancel).unwrap();
        assert_eq!(r.checks().unwrap().errors(), 0);
        let overlay = r
            .run
            .output(&r.plan.composition.as_ref().unwrap().compose)
            .unwrap();
        let mut code = r
            .plan
            .emit
            .lower(
                &r.job.body,
                &r.job.events,
                &r.machine.filament.mapping,
                Some(VendorMotion {
                    parts: &overlay.parts,
                    rates: &Default::default(),
                    progress: r.x1c_progress().unwrap(),
                    first_fan: Some(0),
                    auxiliary_fan: false,
                    layers: 0,
                    max_z_um: 0,
                    tags: &[],
                    controller: None,
                }),
            )
            .unwrap();
        let lift = code.text.find("G1 Z0.400 ").unwrap();
        code.text.replace_range(lift..lift + 9, "G1 Z0.200");
        let mut p = plan();
        p.gcode = Port::source("Missing lift", Artifact::new(code));
        let bad = s.slice(p.with_replay(), &cancel).unwrap();
        assert!(
            bad.checks()
                .unwrap()
                .issues
                .iter()
                .any(|i| i.message.contains("Approach axes"))
        );
    }

    #[test]
    fn travel_audit_rejects_tampered_wipe_and_lift_even_with_intact_source_maps() {
        let s = crate::Slicer::default();
        let mut plate = Plate::default();
        plate.add("test", Mesh::cuboid([0.; 3], [8., 8., 1.])).unwrap();
        let mut settings = crate::Planning::default();
        settings.hop.height_um = 400;
        settings.wipe.enabled = true;
        settings.machine.retraction.on_layer_change = true;
        let plan = || {
            s.plan_with(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
                settings,
            )
        };
        let cancel = AtomicBool::new(false);
        let r = s.slice(plan().with_replay(), &cancel).unwrap();
        assert_eq!(r.checks().unwrap().errors(), 0);
        let route = r
            .run
            .output(&r.plan.transfers)
            .unwrap()
            .iter()
            .find(|t| t.wipe_count > 0 && t.lift_um > 0)
            .unwrap();
        for (index, word) in [
            (route.moves.start, " E-0."),
            (route.moves.start + route.wipe_count, " Z0."),
        ] {
            let mut code = Firmware::default()
                .emit(
                    &r.job,
                    &r.machine.filament.mapping,
                    GcodeStyle::Plain,
                    &settings.machine.speed,
                )
                .unwrap();
            let at = code.line_for_move(index).unwrap();
            let digit = code.line_ends[at - 1] + code.line(at).unwrap().find(word).unwrap() + word.len();
            let replacement = if code.text.as_bytes()[digit] == b'9' {
                "8"
            } else {
                "9"
            };
            code.text.replace_range(digit..digit + 1, replacement);
            let mut bad = plan();
            bad.gcode = Port::source("Altered transfer", Artifact::new(code));
            let broken = s.slice(bad.with_replay(), &cancel).unwrap();
            assert!(!broken.transfer_audit().unwrap().issues.is_empty());
            assert!(broken.checks().unwrap().errors() > 0);
        }
    }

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
                .emit(
                    &r.job,
                    &r.machine.filament.mapping,
                    GcodeStyle::Plain,
                    &r.plan.planning.machine.speed,
                )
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
            .emit(
                &r.job,
                &r.machine.filament.mapping,
                GcodeStyle::Plain,
                &r.plan.planning.machine.speed,
            )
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
