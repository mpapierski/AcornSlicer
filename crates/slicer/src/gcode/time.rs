//! How long a print with Studio's moves takes, and the lines that tell the printer.
//! `GCodeProcessor` reads the finished listing: its commands, those of the procedures too,
//! decide on the times.
use super::{Emit, Gcode, ProgressUpdate};
use crate::{AxisLimits, ControllerLimits, ProcedureTimes};
use pipeline::{Artifact, Result, Stage};
use std::iter::once;
use studio::estimate::{self, At, FIRST_MARK, LAST_MARK, Machine};

#[derive(Default, Hash)]
pub struct PrintTime {
    pub updates: Artifact<Vec<ProgressUpdate>>,
    /// The line of the listing that each update stands before.
    lines: Vec<usize>,
    /// Bits of the seconds before the print and with it.
    seconds: [u64; 2],
}

impl PrintTime {
    /// Seconds that the printer prepares itself, and that it takes for everything.
    pub fn seconds(&self) -> [f64; 2] {
        self.seconds.map(f64::from_bits)
    }
}

#[derive(Hash)]
pub(crate) struct EstimateTime {
    pub controller: ControllerLimits,
    pub axes: AxisLimits,
    pub procedures: ProcedureTimes,
    pub first_layer_um: u32,
    pub tool_offset_um: [i64; 2],
}

impl EstimateTime {
    fn machine(&self) -> Machine {
        let c = &self.controller;
        let all = |[x, y, z]: [u32; 3], e| [x, y, z, e].map(|v| v as f32);
        let [print, retract] = [c.print_mm_s2, c.retract_mm_s2].map(|v| v as f32);
        let [load, unload, leveling] =
            [self.procedures.load_ms, self.procedures.unload_ms, self.procedures.leveling_ms]
                .map(|ms| (f64::from(ms) / 1000.) as f32);
        Machine {
            max_speeds: all(self.axes.velocity_mm_s, c.e_velocity_mm_s),
            max_accelerations: all(self.axes.acceleration_mm_s2, c.e_acceleration_mm_s2),
            jerks: c.jerk_hundredths.map(|v| (f64::from(v) / 100.) as f32),
            min_speeds: [0.; 2],
            accelerations: [print, retract, print],
            load_time: load,
            unload_time: unload,
            leveling_time: leveling,
            first_layer_height: (f64::from(self.first_layer_um) / 1000.) as f32,
            nozzle_offset: self.tool_offset_um.map(|um| (um as f64 / 1000.) as f32),
            filaments: 1,
            layers_by_tag: false,
        }
    }
}

fn update(text: &str, before_move: usize) -> Option<ProgressUpdate> {
    let (percent, minutes) = text.strip_prefix("M73 P")?.split_once(" R")?;
    Some(ProgressUpdate {
        before_move,
        percent: percent.parse().ok()?,
        remaining_minutes: minutes.parse().ok()?,
    })
}

impl Stage for EstimateTime {
    type Input = Gcode;
    type Output = PrintTime;
    const NAME: &'static str = "Print time";
    fn settings(&self) -> String {
        let s = |ms: u32| f64::from(ms) / 1000.;
        let p = &self.procedures;
        format!(
            "Studio's estimate · filament {} s in, {} s out · leveling {} s",
            s(p.load_ms),
            s(p.unload_ms),
            s(p.leveling_ms)
        )
    }
    fn run(&self, code: &Gcode) -> Result<PrintTime> {
        if !code.diagnostics.is_empty() || code.line_ends.is_empty() {
            return Ok(PrintTime::default());
        }
        // Studio reads the whole file with its first and last mark in place.
        let first = code.as_str().lines().take_while(|line| line.starts_with(';')).count();
        let (head, body) = (code.as_str().lines().take(first), code.as_str().lines().skip(first));
        let lines = head.chain(once(FIRST_MARK)).chain(body).chain(once(LAST_MARK));
        let time = estimate::estimate(lines, &self.machine());
        let last = code.line_count() + 1;
        let mut out = PrintTime {
            seconds: [time.prepare.into(), time.total].map(f64::to_bits),
            ..PrintTime::default()
        };
        let mut updates = Vec::with_capacity(time.marks.len());
        for mark in &time.marks {
            let expected = if [first, last].contains(&mark.line) { At::Instead } else { At::Before };
            let line = if mark.line > first { mark.line - 1 } else { mark.line };
            let done = line.checked_sub(1).map_or(0, |line| code.moves_until(line));
            let update = update(&mark.text, done).filter(|_| mark.at == expected);
            updates.push(update.ok_or_else(|| format!("Unexpected time mark {}", mark.text))?);
            out.lines.push(line);
        }
        out.updates = Artifact::new(updates);
        Ok(out)
    }
    fn bytes(out: &PrintTime) -> usize {
        out.updates.capacity() * size_of::<ProgressUpdate>() + out.lines.capacity() * size_of::<usize>()
    }
}

/// Puts the times into the listing.
#[derive(Hash)]
pub(crate) struct MarkTime;

impl Stage for MarkTime {
    type Input = (Artifact<Gcode>, Artifact<PrintTime>);
    type Output = Gcode;
    const NAME: &'static str = "G-code";
    fn settings(&self) -> String {
        "The listing with percent and remaining minutes".into()
    }
    fn run(&self, (code, time): &Self::Input) -> Result<Gcode> {
        Ok(code.marked(&time.lines, &time.updates))
    }
    fn bytes(out: &Gcode) -> usize {
        Emit::bytes(out)
    }
}

impl Gcode {
    /// The same listing with updates before some of its lines.
    fn marked(&self, before: &[usize], updates: &[ProgressUpdate]) -> Self {
        let shifted = |line: usize| line + before.partition_point(|&at| at <= line);
        let mut out = Self {
            text: String::with_capacity(self.text.len() + 16 * before.len()),
            line_ends: Vec::with_capacity(self.line_ends.len() + before.len()),
            widest: 0,
            motion_lines: self.motion_lines.iter().map(|&line| shifted(line)).collect(),
            body_start: shifted(self.body_start),
            event_lines: self.event_lines.iter().map(|&(line, i)| (shifted(line), i)).collect(),
            procedure_lines: self.procedure_lines.iter().map(|&(line, p)| (shifted(line), p)).collect(),
            frame_lines: self.frame_lines.iter().map(|&(line, frame)| (shifted(line), frame)).collect(),
            progress_lines: Vec::with_capacity(before.len()),
            diagnostics: self.diagnostics.clone(),
        };
        let mut next = 0_usize;
        let mut copy = |out: &mut Self, end: usize| {
            let start = next.checked_sub(1).map_or(0, |line| self.line_ends[line]);
            let added = out.text.len() - start;
            let ends = &self.line_ends[next..end];
            out.text.push_str(&self.text[start..ends.last().copied().unwrap_or(start)]);
            out.line_ends.extend(ends.iter().map(|end| end + added));
            next = end;
        };
        for (&line, update) in before.iter().zip(updates) {
            copy(&mut out, line);
            out.progress(update);
        }
        copy(&mut out, self.line_ends.len());
        out.widest = shifted(self.widest);
        out
    }
}
