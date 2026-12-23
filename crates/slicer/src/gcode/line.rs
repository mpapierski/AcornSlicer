//! Lines of the motion body. A line covers one command, or all moves of an arc.
use super::{Emit, Gcode, GcodeStyle, xyz};
use crate::{Axes, Command, CommandStream, Curve, FilamentMapping, Position};
use pipeline::Result;
use std::fmt::Write;
use studio::motion::Word;

pub(super) struct Lines<'a> {
    emit: &'a Emit,
    stream: &'a CommandStream,
    mapping: &'a FilamentMapping,
    curves: std::iter::Peekable<std::slice::Iter<'a, Curve>>,
    /// The next command and move.
    step: usize,
    at: usize,
    position: Position,
    /// Deposition rounding error. Each retract/prime pair remains exactly balanced, even
    /// across many short segments.
    residual: f64,
    max_filament_s: Option<f64>,
    /// In whole mm/min, as last written. Studio does not look at the decimals.
    feed: Option<i64>,
    wiping: bool,
}

pub(super) struct Line<'a> {
    command: Command,
    /// Zero if only the filament moves.
    pub moves: usize,
    axes: Axes,
    curve: Option<&'a Curve>,
    /// Material of all its moves.
    filament_mm: f64,
}

impl Line<'_> {
    fn feed_mm_s(&self) -> f64 {
        match self.command {
            Command::Wipe { feed_mm_s, .. }
            | Command::Travel { feed_mm_s, .. }
            | Command::Extrude { feed_mm_s, .. } => feed_mm_s,
            Command::Retract { speed_mm_s, .. } | Command::Prime { speed_mm_s, .. } => {
                speed_mm_s.into()
            }
        }
    }

    fn label(&self) -> &'static str {
        match self.command {
            Command::Wipe { .. } => "wipe",
            Command::Travel { .. } => "travel",
            Command::Extrude { .. } => "extrude",
            Command::Retract { .. } => "retract",
            Command::Prime { .. } => "prime",
        }
    }
}

/// Millimetres of filament, with as many decimals as it takes.
fn filament(nm: u64) -> String {
    if nm.is_multiple_of(1000) {
        format!("{}.{:03}", nm / 1_000_000, nm / 1000 % 1000)
    } else {
        format!("{}.{:06}", nm / 1_000_000, nm % 1_000_000)
    }
}

fn destination(command: Command) -> Option<Position> {
    match command {
        Command::Wipe { to, .. } | Command::Travel { to, .. } | Command::Extrude { to, .. } => Some(to),
        Command::Retract { .. } | Command::Prime { .. } => None,
    }
}

impl<'a> Lines<'a> {
    pub fn new(
        emit: &'a Emit,
        stream: &'a CommandStream,
        mapping: &'a FilamentMapping,
        position: Position,
    ) -> Self {
        let max_filament_s = emit.max_flow_milli.map(|v| mapping.length_mm(f64::from(v) / 1000.));
        Self {
            emit,
            stream,
            mapping,
            curves: stream.notation.curves.iter().peekable(),
            step: 0,
            at: 0,
            position,
            residual: 0.,
            max_filament_s,
            feed: None,
            wiping: false,
        }
    }

    pub fn next(&mut self) -> Result<Option<Line<'a>>> {
        let Some(&command) = self.stream.steps.get(self.step) else { return Ok(None) };
        let mut line = Line { command, moves: 0, axes: Axes::Xyz, curve: None, filament_mm: 0. };
        self.step += 1;
        if destination(command).is_none() {
            return Ok(Some(line));
        }
        if let Some(&axes) = self.stream.notation.axes.get(self.at) {
            line.axes = axes;
        }
        line.curve = self.curves.next_if(|curve| curve.moves.start == self.at);
        line.moves = line.curve.map_or(1, |curve| curve.moves.len());
        self.at += line.moves;
        let first = self.step - 1;
        let steps = first..first + line.moves;
        for &step in self.stream.steps.get(steps.clone()).ok_or("An arc beyond the last move")? {
            line.filament_mm += match (step, command) {
                (Command::Extrude { volume_mm3, .. }, Command::Extrude { .. }) => {
                    self.mapping.length_mm(volume_mm3)
                }
                (Command::Travel { .. }, Command::Travel { .. })
                | (Command::Wipe { .. }, Command::Wipe { .. }) => 0.,
                _ => return Err("An arc covers different kinds of moves".into()),
            };
        }
        self.step = steps.end;
        line.command = self.stream.steps[steps.end - 1];
        Ok(Some(line))
    }

    pub fn forget_feed(&mut self) {
        self.feed = None;
    }

    /// The feed if it has to be written.
    fn new_feed(&mut self, line: &Line) -> Option<Word> {
        let feed = line.feed_mm_s() * 60.;
        let whole = Some((feed * 1000.).round() as i64 / 1000);
        (std::mem::replace(&mut self.feed, whole) != whole).then_some(Word('F', feed, 3))
    }

    /// What stands before an extrusion, and before its acceleration.
    pub fn introduce(&mut self, line: &Line, code: &mut Gcode) {
        if !self.stream.notation.is_terse() {
            return;
        }
        let wipes = matches!(line.command, Command::Wipe { .. });
        if std::mem::replace(&mut self.wiping, wipes) != wipes {
            let mark = if wipes { "; WIPE_START" } else { "; WIPE_END" };
            code.text.push_str(mark);
            code.end_line();
        }
        if (wipes || matches!(line.command, Command::Extrude { .. }))
            && let Some(feed) = self.new_feed(line)
        {
            write!(code.text, "G1{feed}").unwrap();
            code.end_line();
        }
    }

    pub fn write(&mut self, line: &Line, code: &mut Gcode) -> Result<()> {
        let feed = line.feed_mm_s();
        if !feed.is_finite() || feed <= 0. {
            return Err("Feed outside G-code precision range".into());
        }
        if matches!(line.command, Command::Extrude { .. })
            && !(line.filament_mm.is_finite() && line.filament_mm > 0.)
        {
            return Err("Extrusion requires positive finite filament length".into());
        }
        if self.stream.notation.is_terse() {
            self.terse(line, code)?;
        } else {
            self.full(line, code)?;
        }
        if self.emit.style == GcodeStyle::Annotated {
            write!(code.text, " ; {}", line.label()).unwrap();
        }
        code.end_line();
        self.position = destination(line.command).unwrap_or(self.position);
        Ok(())
    }

    /// As Studio writes it: what changes, without zeros at the ends.
    fn terse(&mut self, line: &Line, code: &mut Gcode) -> Result<()> {
        let mm = |um: i64| um as f64 / 1000.;
        let length = |axis, um: i64| Word(axis, mm(um), 3);
        if let Some(to) = destination(line.command) {
            let [x, y, z] = self.emit.machine_position(to)?;
            let spiral = line.curve.is_some() && matches!(line.command, Command::Travel { .. });
            if spiral {
                code.text.push_str("G17");
                code.end_line();
            }
            let index = code.line_count();
            code.motion_lines.extend(std::iter::repeat_n(index, line.moves));
            let word = line.curve.map_or("G1", |c| if c.counterclockwise { "G3" } else { "G2" });
            code.text.push_str(word);
            if line.axes != Axes::Z && !spiral {
                write!(code.text, "{}{}", length('X', x), length('Y', y)).unwrap();
            }
            if line.axes != Axes::Xy {
                write!(code.text, "{}", length('Z', z)).unwrap();
            }
            if let Some(Curve { center_um: [i, j], .. }) = line.curve {
                write!(code.text, "{}{}", length('I', *i), length('J', *j)).unwrap();
            }
            if spiral {
                code.text.push_str(" P1 ");
            }
        } else {
            code.text.push_str("G1");
        }
        let amount = match line.command {
            Command::Extrude { .. } => line.filament_mm,
            Command::Wipe { distance_nm, .. } | Command::Retract { distance_nm, .. } => {
                -(distance_nm as f64) / 1e6
            }
            Command::Prime { distance_nm, .. } => distance_nm as f64 / 1e6,
            Command::Travel { .. } => 0.,
        };
        if !matches!(line.command, Command::Travel { .. }) {
            write!(code.text, "{}", Word('E', amount, 5)).unwrap();
        }
        if let Some(feed) = self.new_feed(line) {
            write!(code.text, "{feed}").unwrap();
        }
        Ok(())
    }

    fn full(&mut self, line: &Line, code: &mut Gcode) -> Result<()> {
        let mut feed = line.feed_mm_s();
        code.text.push_str("G1");
        if let Some(to) = destination(line.command) {
            code.motion_lines.push(code.line_count());
            xyz(&mut code.text, self.emit.machine_position(to)?);
            if matches!(line.command, Command::Extrude { .. }) {
                let amount = line.filament_mm + self.residual;
                let rounded = (amount * 1e6).round() / 1e6;
                self.residual = amount - rounded;
                // Avoid a negative zero when the previous segment rounded up.
                write!(code.text, " E{:.6}", if rounded == 0. { 0. } else { rounded }).unwrap();
                // Quantizing E can raise flow above the material
                // ceiling, particularly on very short segments.
                if let Some(max_e) = self.max_filament_s
                    && rounded > 0.
                {
                    let from = self.position;
                    let length = (0..3)
                        .map(|k| (to[k].abs_diff(from[k]) as f64).powi(2))
                        .sum::<f64>()
                        .sqrt()
                        / 1000.;
                    feed = feed.min(max_e * length / rounded);
                }
            }
        }
        match line.command {
            Command::Wipe { distance_nm, .. } | Command::Retract { distance_nm, .. } => {
                write!(code.text, " E-{}", filament(distance_nm)).unwrap();
            }
            Command::Prime { distance_nm, .. } => {
                write!(code.text, " E{}", filament(distance_nm)).unwrap();
            }
            Command::Travel { .. } | Command::Extrude { .. } => {}
        }
        // F is in mm/min. Round down so a decimal cannot raise a limit.
        let f = (feed * 60_000.).floor() / 1000.;
        if !f.is_finite() || f <= 0. {
            return Err("Feed outside G-code precision range".into());
        }
        write!(code.text, " F{f}").unwrap();
        Ok(())
    }
}
