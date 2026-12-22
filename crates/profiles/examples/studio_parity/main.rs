// SPDX-License-Identifier: AGPL-3.0-only
//! Slices the parity corpus and compares the executable part of each listing with Bambu
//! Studio's, byte for byte. See `docs/studio-parity.md`.
//!
//! `studio_parity CORPUS [--only a,b] [--write DIR]`
//! `studio_parity CORPUS --architecture [--only a,b]`
//!
//! `CORPUS/cases/NAME` has the model `part.stl` and Studio's listing `reference.gcode`. Their
//! digests are in `docs/studio-corpus.sha256`. With `--write` both executable parts are saved
//! as `NAME.ours` and `NAME.studio`, for `diff`. Fails if a case differs.
//!
//! With `--architecture` it checks what the graph of stages promises instead: see
//! `architecture.rs`.
mod architecture;

use mesh::{Plate, parse_stl};
use profiles::{Registry, Resolved};
use slicer::{PrintOptions, Report, Slicer};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::{env, fs};

type Result<T> = std::result::Result<T, String>;

const BEGIN: &str = "; EXECUTABLE_BLOCK_START\n";
const END: &str = "; EXECUTABLE_BLOCK_END\n";

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|e| format!("{} · {e}", path.display()))
}

/// Those of the reference, from the installed profiles.
fn settings() -> Result<Resolved> {
    let mut registry = Registry::default();
    let manifest = env::var_os("SLICER_BBL_MANIFEST").map_or_else(
        || "/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json".into(),
        PathBuf::from,
    );
    registry.import_manifest(&manifest)?;
    let name = "Bambu Lab X1 Carbon 0.4 nozzle";
    let id = registry.printers.keys().find(|id| id.name.as_ref() == name);
    let mut job = registry.job_for(&id.ok_or("Missing X1C 0.4 preset")?.clone(), None)?;
    // Studio always writes the hook. The printer skips it unless it records.
    job.overrides.time_lapse = true;
    registry.resolve(&job)
}

fn name(case: &Path) -> Result<&str> {
    case.file_name().and_then(|n| n.to_str()).ok_or("Unnamed case".into())
}

fn plate(resolved: &Resolved, case: &Path) -> Result<Plate> {
    let mut plate = Plate::default();
    resolved.update_plate(&mut plate);
    let mesh = parse_stl(&read(&case.join("part.stl"))?).map_err(|e| e.to_string())?;
    plate.add("part", mesh).ok_or("Empty mesh")?;
    Ok(plate)
}

fn slice(engine: &Slicer, plate: &Plate, resolved: &Resolved, o: &PrintOptions) -> Result<Report> {
    let area = resolved.area.clone();
    let plan = engine
        .plan_in_area(plate, o.slice, o.strength, &Default::default(), o.planning, area)
        .with_procedures(resolved.procedures.clone())
        .with_replay();
    engine.slice(plan, &AtomicBool::new(false))
}

/// From the first progress line on, as the exported file has it.
fn executable(listing: &str) -> Result<&str> {
    if let Some((_, rest)) = listing.split_once(BEGIN) {
        return Ok(rest.split_once(END).ok_or("Unfinished executable block")?.0);
    }
    let start = listing.find("M73 P0 ").ok_or("No progress in the listing")?;
    Ok(&listing[start..])
}

/// Lines that only one side has, regardless of their order.
#[derive(Default)]
struct Extra {
    comments: usize,
    progress: usize,
    commands: usize,
}

impl Extra {
    fn between(ours: &str, theirs: &str) -> [Self; 2] {
        let mut lines: BTreeMap<&str, i64> = BTreeMap::new();
        ours.lines().for_each(|line| *lines.entry(line).or_default() += 1);
        theirs.lines().for_each(|line| *lines.entry(line).or_default() -= 1);
        let mut extra = [Self::default(), Self::default()];
        for (line, count) in lines {
            let side = &mut extra[usize::from(count < 0)];
            let text = line.trim_start();
            let kind = if text.is_empty() || text.starts_with(';') {
                &mut side.comments
            } else if text.starts_with("M73 P") {
                &mut side.progress
            } else {
                &mut side.commands
            };
            *kind += count.unsigned_abs() as usize;
        }
        extra
    }
}

fn compare(resolved: &Resolved, case: &Path, write: Option<&Path>) -> Result<Option<String>> {
    let name = name(case)?;
    let plate = plate(resolved, case)?;
    let report = slice(&Slicer::default(), &plate, resolved, &resolved.options)?;
    if !report.gcode.diagnostics.is_empty() {
        return Err(report.gcode.diagnostics.join(" · "));
    }
    let reference = String::from_utf8(read(&case.join("reference.gcode"))?).map_err(|e| e.to_string())?;
    let (ours, theirs) = (executable(report.gcode.as_str())?, executable(&reference)?);
    if let Some(dir) = write {
        for (side, text) in [("ours", ours), ("studio", theirs)] {
            fs::write(dir.join(format!("{name}.{side}")), text).map_err(|e| e.to_string())?;
        }
    }
    let checks = report.checks().ok_or("Missing replay")?;
    if checks.errors() != 0 {
        return Err(format!("{} replay errors, first {:?}", checks.errors(), checks.issues.first()));
    }
    if ours == theirs {
        return Ok(None);
    }
    let [a, b] = Extra::between(ours, theirs);
    let mut pairs = ours.lines().zip(theirs.lines()).enumerate();
    let first = pairs.find(|(_, (a, b))| a != b);
    let first = first.map_or("one is longer".into(), |(i, (a, b))| {
        let cut = |line: &str| line.chars().take(60).collect::<String>();
        format!("line {}: `{}` for `{}`", i + 1, cut(a), cut(b))
    });
    Ok(Some(format!(
        "commands +{} -{} · progress +{} -{} · comments +{} -{} · {first}",
        a.commands, b.commands, a.progress, b.progress, a.comments, b.comments
    )))
}

/// What another process compares with its own result.
fn digest(corpus: &Path, name: &str) -> Result<()> {
    println!("{}", architecture::digest(&settings()?, &corpus.join("cases").join(name))?);
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let corpus = PathBuf::from(args.next().ok_or("Pass the corpus directory")?);
    let (mut only, mut write, mut architecture) = (None, None, false);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--architecture" => architecture = true,
            "--digest" => return digest(&corpus, &value()?),
            "--only" => only = Some(value()?),
            "--write" => write = Some(PathBuf::from(value()?)),
            _ => return Err(format!("Unknown option {flag}")),
        }
    }
    if let Some(dir) = &write {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let wanted = |name: &str| only.as_ref().is_none_or(|list| list.split(',').any(|w| name.contains(w)));
    let entries = fs::read_dir(corpus.join("cases")).map_err(|e| e.to_string())?;
    let mut cases: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
    cases.retain(|case| case.file_name().and_then(|n| n.to_str()).is_some_and(wanted));
    cases.sort();
    let resolved = settings()?;
    if architecture {
        return architecture::check(&corpus, &resolved, &cases);
    }
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(BTreeMap::new());
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let outcome = compare(&resolved, case, write.as_deref());
                    let problem = outcome.unwrap_or_else(|e| Some(format!("failed: {e}")));
                    if let Some(problem) = problem {
                        failures.lock().unwrap().insert(case.clone(), problem);
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    for (case, problem) in &failures {
        println!("{} · {problem}", case.file_name().unwrap().to_string_lossy());
    }
    println!("{} of {} cases equal Bambu Studio byte for byte", cases.len() - failures.len(), cases.len());
    if cases.is_empty() || !failures.is_empty() {
        return Err("The corpus does not match".into());
    }
    Ok(())
}
