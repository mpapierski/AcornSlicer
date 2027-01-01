//! Lines of the motion body. A line covers one command, or all moves of an arc.
use super::{Emit, Gcode};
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
}

fn destination(command: Command) -> Option<Position> {
    match command {
        Command::Wipe { to, .. } | Command::Travel { to, .. } | Command::Extrude { to, .. } => Some(to),
        Command::Retract { .. } | Command::Prime { .. } => None,
    }
}

impl<'a> Lines<'a> {
    pub fn new(emit: &'a Emit, stream: &'a CommandStream, mapping: &'a FilamentMapping) -> Self {
        Self {
            emit,
            stream,
            mapping,
            curves: stream.notation.curves.iter().peekable(),
            step: 0,
            at: 0,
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
        line.axes = *self.stream.notation.axes.get(self.at).ok_or("A move without a notation")?;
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

    /// As Studio writes it: what changes, without zeros at the ends.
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
        code.end_line();
        Ok(())
    }
}
