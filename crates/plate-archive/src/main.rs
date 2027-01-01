//! Write an offline preview or explicitly export a checked local file. No printer I/O.
use mesh::{Plate, parse_stl};
use plate_archive::{Appearance, LocalGcode, check_gcode_path, check_preview_path, inspect};
use profiles::{Id, Registry};
use slicer::Slicer;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{env, fs, sync::atomic::AtomicBool};

const USAGE: &str = "\
Usage: plate-archive [--no-time-lapse] object.stl output.preview.gcode.3mf
       plate-archive [--no-time-lapse] --export-x1c object.stl output.gcode

Slices one STL for the Bambu Lab X1 Carbon with a 0.4 mm nozzle, 0.20 mm Standard, PLA Basic and a
textured PEI plate. Nothing is sent to a printer, and no file is replaced.

  --export-x1c     write checked G-code in place of a plate to look at
  --no-time-lapse  take no pictures of the layers
  --help           show this text

SLICER_BBL_MANIFEST names the BBL.json of Bambu Studio's presets, if it is not in /Applications.";

/// What to do, from the arguments.
#[derive(Debug, PartialEq)]
struct Task {
    input: PathBuf,
    output: PathBuf,
    export: bool,
    time_lapse: bool,
}

/// None asks for the help.
fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Option<Task>, String> {
    let (mut export, mut time_lapse, mut paths) = (false, true, Vec::new());
    for arg in args {
        match arg.to_str() {
            Some("--help" | "-h") => return Ok(None),
            Some("--export-x1c") => export = true,
            Some("--no-time-lapse") => time_lapse = false,
            Some(other) if other.starts_with('-') => return Err(format!("There is no option {other}\n\n{USAGE}")),
            _ => paths.push(PathBuf::from(arg)),
        }
    }
    let [input, output] = <[PathBuf; 2]>::try_from(paths)
        .map_err(|paths| format!("Expected an STL and an output, not {} paths\n\n{USAGE}", paths.len()))?;
    Ok(Some(Task { input, output, export, time_lapse }))
}

fn main() -> ExitCode {
    let done = parse(env::args_os().skip(1)).and_then(|task| match task {
        Some(task) => run(&task),
        None => {
            println!("{USAGE}");
            Ok(())
        }
    });
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("plate-archive: {reason}");
            ExitCode::FAILURE
        }
    }
}

fn load(input: &Path) -> Result<Plate, String> {
    let of_file = |e: String| format!("{} · {e}", input.display());
    let stl = fs::read(input).map_err(|e| of_file(e.to_string()))?;
    let name = input.file_name().and_then(|v| v.to_str()).ok_or("Expected a UTF-8 object name")?;
    let mesh = parse_stl(&stl).map_err(|e| of_file(e.to_string()))?;
    let mut plate = Plate::default();
    plate.add(name, mesh).ok_or_else(|| of_file("Empty mesh".into()))?;
    Ok(plate)
}

fn run(task: &Task) -> Result<(), String> {
    let Task { input, output, export, time_lapse } = task;
    // Slicing takes a while, so this comes first.
    if *export { check_gcode_path(output)? } else { check_preview_path(output)? }
    let manifest = env::var_os("SLICER_BBL_MANIFEST")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json".into());
    let mut registry = Registry::default();
    registry.import_manifest(&manifest)?;
    let mut job = registry.job_for(&Id::new("Bambulab", "Bambu Lab X1 Carbon 0.4 nozzle"), None)?;
    job.overrides.time_lapse = Some(*time_lapse);
    let mut plate = load(input)?;
    registry.resolve(&job)?.update_plate(&mut plate);
    let engine = Slicer::default();
    let cancel = AtomicBool::new(false);
    if *export {
        let file = plate_archive::export_x1c(&engine, &registry, &job, &plate, &cancel)?;
        file.save(output)?;
        report(&file, output);
        return Ok(());
    }
    let archive = inspect(&engine, &registry, &job, &plate, Appearance::default(), &cancel)?;
    archive.save_preview(output)?;
    println!(
        "Inspection only · {} bytes · {} model layers · {} unknown firmware effects · do not print",
        archive.byte_len(),
        archive.report.layer_times.len(),
        archive.report.checks().unwrap().unknowns()
    );
    if let Some(warning) = archive.warning {
        println!("Warning · {warning}");
    }
    Ok(())
}

fn report(file: &LocalGcode, output: &Path) {
    println!(
        "Saved {} · experimental X1C 0.4 mm · PLA Basic · textured PEI · {} bytes · {} layers · {} deposits",
        output.display(),
        file.byte_len(),
        file.layers,
        file.deposits
    );
    println!(
        "Offline checks only · {} vendor commands with opaque effects · printer acceptance and physical print unverified",
        file.opaque_commands
    );
    if let Some(warning) = &file.warning {
        println!("Warning · {warning}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_come_in_any_order_and_unknown_ones_are_named() {
        let parse = |line: &str| parse(line.split_whitespace().map(OsString::from));
        let task = |export, time_lapse| {
            let (input, output) = ("a.stl".into(), "b.gcode".into());
            Ok(Some(Task { input, output, export, time_lapse }))
        };
        assert_eq!(parse("--export-x1c a.stl b.gcode"), task(true, true));
        assert_eq!(parse("a.stl --no-time-lapse b.gcode --export-x1c"), task(true, false));
        assert_eq!(parse("a.stl b.gcode"), task(false, true));
        assert_eq!(parse("a.stl --help"), Ok(None));
        let refused = |line| parse(line).unwrap_err().lines().next().unwrap().to_owned();
        assert_eq!(refused("--no-time-laps a.stl b.gcode"), "There is no option --no-time-laps");
        assert_eq!(refused("a.stl"), "Expected an STL and an output, not 1 paths");
    }
}
