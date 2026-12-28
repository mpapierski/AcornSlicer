//! The listing of a print with Studio's moves on an X1 Carbon: `GCode::_do_export()` around the
//! layers, whose text is ready. Only the places of the printer's procedures and of the job's
//! events are empty in it, so that no layer is written again for either of them.
use super::{Dialect, Emit, Firmware, Frame, Gcode, Place, PrinterLine, VendorMotion};
use crate::native::{Blown, Paced, Script};
use crate::procedures::{ComposedJob, Expansion, HookKind, Part, ScheduledCall};
use crate::{AccelerationPlan, AxisLimits, ControllerLimits, Heater, JobAction, JobEvent};
use pipeline::{Artifact, Result, Stage};
use std::collections::BTreeSet;
use std::iter::Peekable;
use studio::cooling::{self, Turn};
use studio::labels::Label;
use studio::motion::{Command, Mark};

/// What the printer does, and the lines for it.
#[derive(Hash)]
pub(crate) struct Written {
    pub script: Artifact<Script>,
    /// How many moves are complete after each command of each layer.
    pub done: Artifact<Vec<Vec<u32>>>,
    pub layers: Artifact<Vec<Artifact<Paced>>>,
    pub fan: Artifact<Vec<Artifact<Blown>>>,
}

#[derive(Hash)]
pub(crate) struct Listing {
    pub firmware: Firmware,
    /// The part fan before the first layer.
    pub first_fan: Option<u32>,
    pub controller: Option<(ControllerLimits, AxisLimits)>,
}

type Pair<A, B> = (Artifact<A>, Artifact<B>);

impl Stage for Listing {
    type Input = Pair<Pair<Vec<JobEvent>, ComposedJob>, Pair<Written, AccelerationPlan>>;
    type Output = Gcode;
    const NAME: &'static str = "Listing";
    const VERSION: u32 = 6;
    fn settings(&self) -> String {
        "X1 Carbon · procedures, fans and temperatures between the layers".into()
    }
    fn run(&self, (job, body): &Self::Input) -> Result<Gcode> {
        let ((events, composed), (written, rates)) = (&**job, &**body);
        let mut code = Gcode { diagnostics: composed.diagnostics.clone(), ..Gcode::default() };
        if !code.diagnostics.is_empty() || written.script.layers.is_empty() {
            return Ok(code);
        }
        let parts = &composed.parts;
        let Self { first_fan, controller, firmware } = *self;
        let auxiliary_fan = firmware.auxiliary_fan_p2;
        let vendor = VendorMotion {
            parts,
            rates,
            // Without the limits of a printer its listing says nothing about the layers.
            layers: controller.map_or(0, |_| written.script.layers.len()),
            max_z_um: written.script.top_um(),
            tags: &[],
            progress: &[],
            first_fan,
            auxiliary_fan,
            controller,
        };
        code.diagnostics = firmware.validate(events);
        code.diagnostics.extend(vendor.validate(written.script.fastest_filament()));
        if firmware.dialect != Dialect::Marlin {
            code.diagnostics.push(super::MARLIN_ONLY.into());
        }
        code.diagnostics.extend(parts.iter().find_map(changes_layer));
        if !code.diagnostics.is_empty() {
            return Ok(code);
        }
        let retained = composed.retained_events.iter().map(|&i| (i, events[i].before_move, events[i].action));
        let positions = |&(_, _, action): &_| matches!(action, JobAction::Position { .. });
        let approach = retained.clone().find(positions).map(|(i, ..)| i);
        let between = retained.filter(|event| !positions(event));
        let leave_fan = parts.iter().filter_map(rendered).filter(leaves_auxiliary_fan);
        let lines = parts.iter().filter_map(|part| match part {
            Part::Printer(line, _) => Some(line),
            _ => None,
        });
        let mut writer = Writer {
            code,
            leave_fan: leave_fan.map(|(call, _)| call.occurrence).collect(),
            calls: parts.iter().filter_map(rendered).collect::<Vec<_>>().into_iter().peekable(),
            events: between.collect::<Vec<_>>().into_iter().peekable(),
            approach: approach.ok_or("Missing move to the first path")?,
            lines: lines.collect::<Vec<_>>().into_iter().peekable(),
            complete: 0,
            all: written.done.iter().rev().find_map(|done| done.last()).map_or(0, |&done| done as usize),
        };
        writer.start(&vendor, written.script.start)?;
        writer.layers(written)?;
        writer.end()?;
        Ok(writer.code)
    }
    fn bytes(out: &Gcode) -> usize {
        Emit::bytes(out)
    }
}

/// Studio's cooling reads the lines of the layer's procedures as if they were its own. What it
/// understands would change the layer, which does not know them. The only line that it may
/// understand here is about the auxiliary fan, which the listing sets.
fn changes_layer(part: &Part) -> Option<String> {
    let (call, text) = rendered(part).filter(|(call, _)| call.kind.is_of_layer())?;
    let moves = |line: &str| {
        let word = line.split_whitespace().next().unwrap_or_default();
        matches!(word, "G0" | "G1" | "G2" | "G3" | "G4" | "G92") || word.starts_with('T')
    };
    let name = call.kind.name();
    if text.lines().any(moves) {
        return Some(format!("{name} moves the nozzle, waits or changes the tool between layers"));
    }
    let mark = text.lines().find_map(cooling::mark)?;
    Some(format!("{name} has a line that Studio's cooling takes for its own: {mark}"))
}

fn leaves_auxiliary_fan((call, text): &(ScheduledCall, &str)) -> bool {
    call.kind.is_of_layer() && text.lines().any(cooling::leaves_auxiliary_fan)
}

fn rendered(part: &Part) -> Option<(ScheduledCall, &str)> {
    match part {
        Part::Procedure(call, expansion) => match &**expansion {
            Expansion::Rendered(e) => Some((*call, &e.output)),
            _ => None,
        },
        _ => None,
    }
}

/// `set_additional_fan()` takes whole numbers, unlike the other.
fn event_text(action: JobAction) -> Option<String> {
    Some(match action {
        JobAction::Fan { percent } => super::part_fan(percent),
        JobAction::AuxiliaryFan { percent } => format!("M106 P2 S{}", 255 * percent / 100),
        JobAction::Temperature { heater: Heater::Bed, celsius, .. } => {
            format!("M140 S{celsius} ; set bed temperature")
        }
        JobAction::Temperature { heater: Heater::Nozzle, celsius, .. } => {
            format!("M104 M S{celsius} ; set nozzle temperature")
        }
        _ => return None,
    })
}

/// `GCodeWriter::set_temperature()`, as Studio calls it between two objects.
fn restart_text(action: JobAction) -> Option<String> {
    match action {
        JobAction::Temperature { heater: Heater::Nozzle, celsius, .. } => {
            Some(format!("M104 S{celsius} ; set nozzle temperature"))
        }
        action => event_text(action),
    }
}

struct Writer<'a> {
    code: Gcode,
    /// In the order of the listing.
    calls: Peekable<std::vec::IntoIter<(ScheduledCall, &'a str)>>,
    /// Layers that leave the auxiliary fan to the printer's procedures.
    leave_fan: BTreeSet<usize>,
    /// Fans and temperatures with their index and place in the job.
    events: Peekable<std::vec::IntoIter<(usize, usize, JobAction)>>,
    /// The event for the way to the first path.
    approach: usize,
    /// The printer's own, in the order of the listing.
    lines: Peekable<std::vec::IntoIter<&'a PrinterLine>>,
    /// How many moves of the plan are written, of so many.
    complete: usize,
    all: usize,
}

impl Writer<'_> {
    fn line(&mut self, text: &str) {
        self.code.text.push_str(text);
        self.code.end_line();
    }

    /// The printer's lines for a place.
    fn printer(&mut self, place: Place) {
        while let Some(line) = self.lines.next_if(|line| line.place == place) {
            self.code.framed(line.frame, &line.text);
        }
    }

    /// `writeln()`: a procedure of the job ends its last line.
    fn of_job(&mut self, kind: HookKind) -> Result<()> {
        let next = self.calls.next_if(|(call, _)| call.kind == kind);
        let (call, text) = next.ok_or("The printer's procedures are out of order")?;
        self.code.procedure(call, text);
        Ok(())
    }

    /// Those of a layer get another line end.
    fn of_layer(&mut self, kind: HookKind, layer: usize) {
        if let Some((call, text)) =
            self.calls.next_if(|(call, _)| (call.kind, call.occurrence) == (kind, layer))
        {
            self.code.procedure(call, &format!("{text}\n"));
        }
    }

    /// The events of a kind before a move, as Studio writes them there.
    fn events(
        &mut self,
        before_move: usize,
        of: fn(JobAction) -> bool,
        text: fn(JobAction) -> Option<String>,
    ) {
        while let Some((i, _, action)) =
            self.events.next_if(|&(_, at, action)| at == before_move && of(action))
        {
            if let Some(text) = text(action) {
                self.code.event_lines.push((self.code.line_count(), i));
                self.line(&text);
            }
        }
    }

    /// The auxiliary fan before a move. Studio takes it for set where it leaves it alone.
    fn auxiliary_fan(&mut self, before_move: usize, layer: usize) {
        let sets = |action| matches!(action, JobAction::AuxiliaryFan { .. });
        if self.leave_fan.contains(&layer) {
            while self.events.next_if(|&(_, at, action)| at == before_move && sets(action)).is_some() {}
        } else {
            self.events(before_move, sets, event_text);
        }
    }

    /// The fan where the next line belongs to the given command.
    fn fan(&mut self, turns: &mut std::slice::Iter<Turn>, command: u32) -> Result<()> {
        while let Some(turn) = turns.as_slice().first().filter(|turn| turn.command <= command) {
            turns.next();
            let action = JobAction::Fan { percent: turn.percent };
            let event = self.events.next_if(|&(_, _, event)| event == action);
            let (i, ..) = event.ok_or("The fan of the listing is not that of the job")?;
            self.code.event_lines.push((self.code.line_count(), i));
            self.line(&event_text(action).expect("a line for the fan"));
        }
        Ok(())
    }

    fn start(&mut self, vendor: &VendorMotion, objects: Option<Label>) -> Result<()> {
        self.line(super::INSPECTION_ONLY);
        vendor.header(&mut self.code, None);
        self.of_job(HookKind::MachineStart)?;
        self.printer(Place::After(HookKind::MachineStart, 0));
        if let Some(objects) = objects {
            objects.to_string().lines().for_each(|line| self.code.framed(Frame::Label, line));
        }
        self.of_job(HookKind::FilamentStart)?;
        self.printer(Place::After(HookKind::FilamentStart, 0));
        Ok(())
    }

    fn layers(&mut self, written: &Written) -> Result<()> {
        let heats = |action| matches!(action, JobAction::Temperature { .. });
        let layers = written.script.layers.iter().zip(&**written.layers);
        let layers = layers.zip(&**written.fan).zip(&**written.done);
        for (ordinal, (((layer, paced), fan), done)) in layers.enumerate() {
            let mut from = 0;
            let mut turns = fan.turns.iter();
            let leaves = self.leaves();
            for &(command, end) in &paced.text.lines {
                let line = &paced.text.text[from as usize..end as usize];
                let line = line.strip_suffix('\n').unwrap_or(line);
                from = end;
                self.fan(&mut turns, command)?;
                let (of, done) = (&layer.commands[command as usize], done[command as usize] as usize);
                match of {
                    Command::Mark(Mark::BeforeLayerChange) => {
                        self.of_layer(HookKind::BeforeLayerChange, ordinal);
                    }
                    Command::Mark(Mark::LayerChange) => self.of_layer(HookKind::LayerChange, ordinal),
                    Command::Mark(Mark::Picture) => self.of_layer(HookKind::TimeLapse, ordinal),
                    Command::Mark(Mark::Fans) => self.auxiliary_fan(done, ordinal),
                    Command::Mark(Mark::Temperatures) => self.events(done, heats, event_text),
                    _ => self.command(of, line, (ordinal, done), leaves)?,
                }
            }
            self.fan(&mut turns, u32::MAX)?;
            let leaves = self.leaves();
            for (command, &done) in layer.after.iter().zip(&done[layer.commands.len()..]) {
                if *command == Command::Mark(Mark::Restart) {
                    self.events(done as usize, heats, restart_text);
                    continue;
                }
                let mut command = *command;
                // A wipe is as fast as the path before it, which the cooling does not slow down.
                if let Command::Speed { speed, .. } = &mut command {
                    *speed = paced.end.speed * 60.;
                }
                for line in command.to_string().split('\n') {
                    self.command(&command, line, (ordinal, done as usize), leaves)?;
                }
            }
        }
        if self.events.peek().is_some() {
            return Err("Job event outside the layers".into());
        }
        Ok(())
    }

    /// Whether nothing is printed from here on.
    fn leaves(&self) -> bool {
        self.complete == self.all && self.complete > 0
    }

    /// A line of a command of a layer. So many moves of the plan are complete after it.
    fn command(
        &mut self,
        of: &Command,
        line: &str,
        (ordinal, done): (usize, usize),
        leaves: bool,
    ) -> Result<()> {
        match of {
            // One line of the mark after the other, with what pulls the filament between.
            Command::Mark(mark) => {
                let place = match mark {
                    Mark::Closed => Place::Paths(ordinal + 1),
                    _ => Place::After(HookKind::LayerChange, ordinal),
                };
                let own = self.lines.next_if(|own| own.place == place && own.text == line);
                let own = own.ok_or("The printer's own lines are out of order")?;
                self.code.framed(own.frame, &own.text);
                return Ok(());
            }
            Command::Label(_) => {
                self.code.framed(Frame::Label, line);
                return Ok(());
            }
            _ => {}
        }
        let at = self.code.line_count();
        let moves = of.moves();
        // The first path can round to a point.
        let prints = matches!(of, Command::Line { filament: Some(material), .. }
            | Command::Arc { filament: Some(material), .. } if material.amount() > 0.);
        if moves && done == 0 && !prints {
            self.code.event_lines.push((at, self.approach));
            self.code.body_start = at + 1;
        } else if leaves {
            self.code.frame_lines.push((at, Frame::Departure));
        } else if moves && line != "G17" {
            self.code.motion_lines.extend(std::iter::repeat_n(at, done - self.complete));
            self.complete = done;
        }
        self.line(line);
        Ok(())
    }

    fn end(&mut self) -> Result<()> {
        self.printer(Place::Departure);
        if self.lines.next().is_some() {
            return Err("The printer's own lines are out of order".into());
        }
        self.of_job(HookKind::FilamentEnd)?;
        self.of_job(HookKind::MachineEnd)
    }
}
