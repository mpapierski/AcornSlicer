// SPDX-License-Identifier: AGPL-3.0-only
//! Takes the time marks out of Bambu Studio's listings, estimates the times and compares the
//! result with the listing, byte for byte. See `docs/studio-parity.md`.
//!
//! `estimate CORPUS [--only a,b] [--write DIR]`
//!
//! `CORPUS/cases/NAME/reference.gcode` is Studio's listing. It is read from the first line to
//! the last, as Studio does, and its own configuration block gives the limits of the machine.
//! With `--write` the result is saved as `NAME.gcode`. Fails if a case differs.
use std::path::{Path, PathBuf};
use std::{env, fs};
use studio::estimate::{self, DURATION, FIRST_MARK, LAST_MARK, Listing, Machine};

type Result<T> = std::result::Result<T, String>;

const DURATION_START: &str = "; model printing time: ";
const BEGIN: &str = "; EXECUTABLE_BLOCK_START";

/// One configuration block: `; name = value`.
struct Settings<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Settings<'a> {
    fn of(listing: &'a str) -> Self {
        let lines = listing.lines().skip_while(|line| *line != "; CONFIG_BLOCK_START");
        let lines = lines.take_while(|line| *line != "; CONFIG_BLOCK_END");
        Self(lines.filter_map(|line| line.strip_prefix("; ")?.split_once(" = ")).collect())
    }

    fn text(&self, name: &str) -> Result<&'a str> {
        let found = self.0.iter().find(|(key, _)| *key == name);
        found.map(|&(_, value)| value).ok_or(format!("No {name} in the configuration"))
    }

    /// The first of several values.
    fn number(&self, name: &str) -> Result<f32> {
        let text = self.text(name)?;
        let first = text.split(',').next().and_then(|first| first.parse::<f64>().ok());
        first.map(|value| value as f32).ok_or(format!("{name} = {text}"))
    }

    fn axes(&self, name: &str) -> Result<[f32; 4]> {
        let axis = |axis| self.number(&format!("{name}_{axis}"));
        Ok([axis("x")?, axis("y")?, axis("z")?, axis("e")?])
    }

    fn machine(&self) -> Result<Machine> {
        let is = |name, value| self.text(name).map(|text| text == value);
        // What the estimate does not cover.
        for (name, value) in [("gcode_flavor", "marlin"), ("silent_mode", "0"),
            ("enable_pre_heating", "0"), ("default_ams_type", "-1"), ("printer_extruder_id", "1")] {
            if !is(name, value)? {
                return Err(format!("{name} = {} is not supported", self.text(name)?));
            }
        }
        let printing = self.number("machine_max_acceleration_extruding")?;
        let retracting = self.number("machine_max_acceleration_retracting")?;
        let (x, y) = self.text("extruder_offset")?.split_once('x').ok_or("extruder_offset")?;
        let offset = |text: &str| text.parse::<f32>().map_err(|e| e.to_string());
        Ok(Machine {
            max_speeds: self.axes("machine_max_speed")?,
            max_accelerations: self.axes("machine_max_acceleration")?,
            jerks: self.axes("machine_max_jerk")?,
            min_speeds: [
                self.number("machine_min_extruding_rate")?,
                self.number("machine_min_travel_rate")?,
            ],
            accelerations: [printing, retracting, printing],
            load_time: self.number("machine_load_filament_time")?,
            unload_time: self.number("machine_unload_filament_time")?,
            leveling_time: self.number("machine_prepare_compensation_time")?,
            first_layer_height: self.number("initial_layer_print_height")?,
            nozzle_offset: [offset(x)?, offset(y)?],
            filaments: self.text("filament_diameter")?.split(',').count(),
            layers_by_tag: !(is("spiral_mode", "0")? && is("has_scarf_joint_seam", "0")?),
        })
    }
}

/// `M73 P1 R2`, unlike the `M73 L1` of the vendor's layer G-code.
fn is_mark(line: &str) -> bool {
    line.strip_prefix("M73 P").and_then(|rest| rest.split_once(" R")).is_some_and(|(p, r)| {
        p.parse::<u32>().is_ok() && r.parse::<u32>().is_ok()
    })
}

/// The listing as Studio had it before it knew the times.
fn unmarked(listing: &str) -> Result<Vec<&str>> {
    let lines: Vec<&str> = listing.lines().collect();
    let first = lines.iter().position(|line| is_mark(line)).ok_or("No mark")?;
    let last = lines.iter().rposition(|line| is_mark(line)).ok_or("No mark")?;
    let ends = lines[first].starts_with("M73 P0 R") && lines[last] == "M73 P100 R0";
    if lines[..first].last() != Some(&BEGIN) || !ends {
        return Err("The marks do not stand where Studio puts them".into());
    }
    let mut out = Vec::with_capacity(lines.len());
    for (i, line) in lines.into_iter().enumerate() {
        match line {
            _ if i == first => out.push(FIRST_MARK),
            _ if i == last => out.push(LAST_MARK),
            _ if line.starts_with(DURATION_START) => out.push(DURATION),
            _ if is_mark(line) => {}
            _ => out.push(line),
        }
    }
    Ok(out)
}

/// The marks and the first line that differs, if any does.
fn compare(case: &Path, write: Option<&Path>) -> Result<(usize, Option<String>)> {
    let name = case.file_name().and_then(|n| n.to_str()).ok_or("Unnamed case")?;
    let path = case.join("reference.gcode");
    let reference = fs::read_to_string(&path).map_err(|e| format!("{} · {e}", path.display()))?;
    let machine = Settings::of(&reference).machine()?;
    let lines = unmarked(&reference)?;
    let whole = Listing::read(lines.iter().copied());
    // Parts that are read apart have to give the same.
    let mut joined = Listing::default();
    lines.chunks(1000).for_each(|part| joined.extend(&Listing::read(part.iter().copied())));
    if joined != whole {
        return Err("The listing reads differently in parts".into());
    }
    let estimate = estimate::plan(&whole, &machine);
    let ours = estimate.apply(lines.iter().copied());
    if let Some(dir) = write {
        fs::write(dir.join(format!("{name}.gcode")), &ours).map_err(|e| e.to_string())?;
    }
    if ours == reference {
        return Ok((estimate.marks.len() - 1, None));
    }
    let theirs = reference.lines().find(|line| line.starts_with(DURATION_START));
    let theirs = theirs.unwrap_or_default();
    if estimate.duration() != theirs {
        println!("{name} · `{}` for `{theirs}`", estimate.duration());
    }
    let mut pairs = ours.lines().zip(reference.lines()).enumerate();
    let first = pairs.find(|(_, (a, b))| a != b);
    Ok((0, Some(first.map_or("one is longer".into(), |(i, (a, b))| {
        format!("line {}: `{a}` for `{b}`", i + 1)
    }))))
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let corpus = PathBuf::from(args.next().ok_or("Pass the corpus directory")?);
    let (mut only, mut write) = (None, None);
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--only" => only = Some(value),
            "--write" => write = Some(PathBuf::from(value)),
            _ => return Err(format!("Unknown option {flag}")),
        }
    }
    let only: Option<Vec<&str>> = only.as_ref().map(|list| list.split(',').collect());
    let wanted =
        |name: &str| only.as_ref().is_none_or(|only| only.iter().any(|w| name.contains(w)));
    let entries = fs::read_dir(corpus.join("cases")).map_err(|e| e.to_string())?;
    let mut cases: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
    cases.retain(|case| case.file_name().and_then(|n| n.to_str()).is_some_and(wanted));
    cases.sort();
    let (mut equal, mut marks) = (0, 0);
    for case in &cases {
        let (count, problem) = compare(case, write.as_deref()).unwrap_or_else(|e| (0, Some(e)));
        marks += count;
        match problem {
            None => equal += 1,
            Some(problem) => println!("{} · {problem}", case.display()),
        }
    }
    println!("{equal} of {} listings equal, with {marks} time marks", cases.len());
    if cases.is_empty() || equal != cases.len() {
        return Err("The times do not match".into());
    }
    Ok(())
}
