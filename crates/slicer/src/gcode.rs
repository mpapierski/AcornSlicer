//! Inspection-only, Marlin-style motion body. Line and move indices are
//! zero-based. The first move assumes the nozzle is already at stream.start.
use crate::{Command, CommandStream, FilamentMapping, Position};
use pipeline::{Artifact, Result, Stage};
use std::fmt::Write;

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
        if !(self.body_start..self.line_count()).contains(&line) {
            return None;
        }
        let index = self.motion_lines.partition_point(|&i| i < line);
        (index < self.motion_lines.len()).then_some(index)
    }
    /// The XYZ line, skipping an optional retract or prime before the move.
    pub fn line_for_move(&self, index: usize) -> Option<usize> {
        self.motion_lines.get(index).copied()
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

impl Stage for GcodeStyle {
    type Input = (Artifact<CommandStream>, Artifact<FilamentMapping>);
    type Output = Gcode;
    const NAME: &'static str = "G-code";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!("Marlin · {self:?} · mm · absolute XYZ · relative linear E")
    }
    fn run(&self, (stream, mapping): &Self::Input) -> Result<Gcode> {
        self.emit(stream, mapping)
    }
    fn bytes(p: &Gcode) -> usize {
        p.text.capacity() + (p.line_ends.capacity() + p.motion_lines.capacity()) * size_of::<usize>()
    }
}

impl GcodeStyle {
    /// Convert deposited volumes to relative linear E at the dialect boundary.
    pub fn emit(&self, stream: &CommandStream, mapping: &FilamentMapping) -> Result<Gcode> {
        let mut code = Gcode::default();
        if stream.steps.is_empty() {
            return Ok(code);
        }
        let start = stream.start.ok_or("Missing motion body start position")?;
        let count = stream.steps.len();
        code.line_ends.reserve(count + 5);
        code.motion_lines.reserve(count);
        // Most motion lines have three coordinates, a feed and optional E.
        code.text
            .reserve(count * if *self == Self::Annotated { 60 } else { 50 });
        code.text.push_str("; Inspection only - incomplete print job");
        code.end_line();
        code.text.push_str("; Assumed start");
        xyz(&mut code.text, start);
        code.end_line();
        for mode in ["G21", "G90", "M83"] {
            code.text.push_str(mode);
            code.end_line();
        }
        code.body_start = code.line_count();
        // Carry only deposition rounding error. Each retract/prime pair
        // remains exactly balanced, even across many short segments.
        let mut residual = 0.;
        for &command in &stream.steps {
            let (feed, label) = match command {
                Command::Travel { to, feed_mm_s } | Command::Extrude { to, feed_mm_s, .. } => {
                    code.motion_lines.push(code.line_count());
                    code.text.push_str("G1");
                    xyz(&mut code.text, to);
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
            if *self == Self::Annotated {
                write!(code.text, " ; {label}").unwrap();
            }
            code.end_line();
        }
        Ok(code)
    }
}
