// SPDX-License-Identifier: AGPL-3.0-only
//! The time that a listing takes, and the lines that tell the printer: Bambu Studio
//! v02.09.02.62, src/libslic3r/GCode/GCodeProcessor.cpp and GCodeReader.cpp (Prusa Research,
//! Bambu Lab and contributors).
//!
//! Studio reads its finished listing back. `Listing::read()` keeps what lines mean, without
//! looking at other lines. `plan()` moves the machine through it, simulates the queue of the
//! firmware and places the marks.
//!
//! Ported for one nozzle and the Marlin flavour of G-code, as on the X1 Carbon. Left out are the
//! silent mode, changes of the nozzle, warming nozzles ahead of time, and `;VG1`: moves in the
//! filament change of newer printers such as the P2S, whose listings would be marked wrong.
mod marks;
mod moves;
mod planner;
mod read;
#[cfg(test)]
mod tests;

pub use read::Listing;

/// Stands where the first and the last mark go. Studio writes them itself, unlike the others.
pub const FIRST_MARK: &str = ";_GP_FIRST_LINE_M73_PLACEHOLDER";
pub const LAST_MARK: &str = ";_GP_LAST_LINE_M73_PLACEHOLDER";
/// Stands where the header says how long the print takes.
pub const DURATION: &str = ";_GP_ESTIMATED_PRINTING_TIME_PLACEHOLDER";

/// What Studio takes from the configuration, in mm and seconds. Of settings with several
/// values it is the first, for normal mode. Arrays are for X, Y, Z and E.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Machine {
    /// `machine_max_speed_x` to `_e`. M203 replaces them. Zero for any, like all limits but
    /// `jerks`.
    pub max_speeds: [f32; 4],
    /// `machine_max_acceleration_x` to `_e`. M201 replaces them.
    pub max_accelerations: [f32; 4],
    /// `machine_max_jerk_x` to `_e`. M205 replaces them.
    pub jerks: [f32; 4],
    /// `machine_min_extruding_rate` and `machine_min_travel_rate`.
    pub min_speeds: [f32; 2],
    /// `machine_max_acceleration_extruding`, `_retracting` and `_travel`. With the flavour
    /// `marlin`, Studio takes the first one for travel, too.
    pub accelerations: [f32; 3],
    /// `machine_load_filament_time` and `machine_unload_filament_time`, or those of the AMS
    /// that `default_ams_type` names.
    pub load_time: f32,
    pub unload_time: f32,
    /// `machine_prepare_compensation_time`: for G29.
    pub leveling_time: f32,
    /// `initial_layer_print_height`
    pub first_layer_height: f32,
    /// `extruder_offset`
    pub nozzle_offset: [f32; 2],
    /// How many the plate has. A listing cannot change to others.
    pub filaments: usize,
    /// `spiral_mode` or `has_scarf_joint_seam`: walls may rise.
    pub layers_by_tag: bool,
}

/// Where a mark goes in relation to its line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    Before,
    Instead,
    After,
}

/// A line that Studio adds. Several at one line stand in the order of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    /// Of the input, from 0.
    pub line: usize,
    pub at: At,
    /// Without a line end.
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Estimate {
    /// Seconds before the print, in the G-code that starts the machine.
    pub prepare: f32,
    /// Seconds with the preparation.
    pub total: f64,
    /// Sorted by line.
    pub marks: Vec<Mark>,
}

/// Reads and plans a whole listing: its lines, without line ends and without time marks.
pub fn estimate<'a>(lines: impl IntoIterator<Item = &'a str>, machine: &Machine) -> Estimate {
    plan(&Listing::read(lines), machine)
}

#[must_use]
pub fn plan(listing: &Listing, machine: &Machine) -> Estimate {
    let mut processor = moves::Processor::new(machine);
    for command in &listing.commands {
        processor.process(command);
    }
    let mut planner = processor.planner;
    planner.wait(0., false);
    let (total, prepare) = (planner.time, planner.prepare);
    let marker = marks::Marker::new(total, prepare, &planner.elapsed, &planner.stops);
    Estimate { prepare, total, marks: marker.run(&listing.places) }
}

impl Estimate {
    /// The line of the header.
    #[must_use]
    pub fn duration(&self) -> String {
        duration(self.total, self.prepare)
    }

    /// The listing with its marks, and with a line end after each line.
    #[must_use]
    pub fn apply<'a>(&self, lines: impl IntoIterator<Item = &'a str>) -> String {
        let mut out = String::new();
        let mut push = |line: &str| {
            out.push_str(line);
            out.push('\n');
        };
        let mut marks = self.marks.iter().peekable();
        for (i, line) in lines.into_iter().enumerate() {
            let mut kept = Some(line);
            while let Some(mark) = marks.next_if(|mark| mark.line == i) {
                match mark.at {
                    At::Before => {}
                    At::Instead => kept = None,
                    At::After => kept.take().into_iter().for_each(&mut push),
                }
                push(&mark.text);
            }
            kept.into_iter().for_each(&mut push);
        }
        out
    }
}

fn duration(total: f64, prepare: f32) -> String {
    let print = (total - f64::from(prepare)) as f32;
    let (print, total) = (clock(print), clock(total as f32));
    format!("; model printing time: {print}; total estimated time: {total}")
}

/// `get_time_dhms()`
fn clock(mut seconds: f32) -> String {
    let mut whole = |unit: f32| {
        let count = (seconds / unit) as i32;
        seconds = (-(count as f32)).mul_add(unit, seconds);
        count
    };
    let [days, hours, minutes] = [86_400., 3600., 60.].map(&mut whole);
    let rest = seconds as i32;
    match (days, hours, minutes) {
        (1.., ..) => format!("{days}d {hours}h {minutes}m {rest}s"),
        (_, 1.., _) => format!("{hours}h {minutes}m {rest}s"),
        (_, _, 1..) => format!("{minutes}m {rest}s"),
        _ if seconds > 1. => format!("{rest}s"),
        _ => format!("{seconds:.6}s"),
    }
}
