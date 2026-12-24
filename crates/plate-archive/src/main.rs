//! Write an offline preview or explicitly export a checked local file. No printer I/O.
use mesh::{Plate, parse_stl};
use plate_archive::{Appearance, inspect};
use profiles::{Id, Registry};
use slicer::{Routing, Slicer};
use std::{env, fs, path::PathBuf, sync::atomic::AtomicBool};

fn main() -> Result<(), String> {
    let mut args: Vec<_> = env::args_os().skip(1).map(PathBuf::from).collect();
    let mut flag = |name| {
        let at = args.iter().position(|arg| arg.as_os_str() == name);
        at.map(|i| args.remove(i)).is_some()
    };
    let shorter = flag("--shorter");
    let time_lapse = !flag("--no-time-lapse");
    let (input,output,export) = match args.as_slice() {
        [input,output] => (input,output,false),
        [flag,input,output] if flag.as_os_str() == "--export-x1c" => (input,output,true),
        _ => return Err("Usage · plate-archive [--shorter] [--no-time-lapse] object.stl output.preview.gcode.3mf or plate-archive [--shorter] [--no-time-lapse] --export-x1c object.stl output.gcode".into()),
    };
    let manifest = env::var_os("SLICER_BBL_MANIFEST")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json".into());
    let mut registry = Registry::default();
    registry.import_manifest(&manifest)?;
    let mut job = registry.job_for(&Id::new("Bambulab", "Bambu Lab X1 Carbon 0.4 nozzle"), None)?;
    job.overrides.routing = shorter.then_some(Routing::Shorter);
    job.overrides.time_lapse = Some(time_lapse);
    let mut plate = Plate::default();
    registry.resolve(&job)?.update_plate(&mut plate);
    let stl = fs::read(input).map_err(|e| e.to_string())?;
    let name = input
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("Expected a UTF-8 object name")?;
    plate
        .add(name, parse_stl(&stl).map_err(|e| e.to_string())?)
        .ok_or("Empty mesh")?;
    let engine = Slicer::default();
    if export {
        let file = plate_archive::export_x1c(&engine, &registry, &job, &plate, &AtomicBool::new(false))?;
        file.save(output)?;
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
        if let Some(warning) = file.warning {
            println!("Warning · {warning}");
        }
        return Ok(());
    }
    let archive = inspect(
        &engine,
        &registry,
        &job,
        &plate,
        Appearance::default(),
        &AtomicBool::new(false),
    )?;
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
