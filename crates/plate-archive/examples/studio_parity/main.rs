// SPDX-License-Identifier: AGPL-3.0-only
//! Slices the parity corpus and compares the executable part of each listing with Bambu
//! Studio's, byte for byte. See `docs/studio-parity.md`.
//!
//! `studio_parity CORPUS [--only a,b] [--write DIR]`
//! `studio_parity CORPUS --architecture [--every-setting | --undo] [--from START] [--by-object]
//! [--only a,b]`
//! `studio_parity [CORPUS] --settings STUDIO [--parts a,b|all [--spread] | --plates FILE]
//! [--edits FILE] [--only a,b] [--share I/N] [--explore] [--refused N] [--private] [--write DIR]`
//!
//! `CORPUS/cases/NAME` has the model `part.stl` and Studio's listing `reference.gcode`. Their
//! digests are in `docs/studio-corpus.sha256`. With `--write` both executable parts are saved
//! as `NAME.ours` and `NAME.studio`, for `diff`. Fails if a case differs, or if the listing of a
//! public part is another one than `studio-defined` writes on Linux: `references.txt` has its digest.
//!
//! With `--architecture` it checks what the graph of stages promises instead: see
//! `architecture.rs`. With `--by-object` it does so for the part and a small box, printed one after
//! the other. With `--settings` it compares other presets and settings with what
//! `studio-defined` writes: see `settings.rs`. `--edits` has other settings than `settings.txt`,
//! and `--plates` has plates of several parts, like `plates.txt`, `plates-by-object.txt` or those
//! of `scripts/random-studio-plates.py`. With `--spread` each setting gets one of the parts, and
//! `--share 2/3` takes the second third of the settings. `--explore` is for settings and parts that
//! nobody has seen before: it leaves out what Studio refuses. If it is known how many prints that
//! are, `--refused` fails for another number. `--private` does not quote G-code.
mod architecture;
mod settings;

use mesh::{Mesh, Plate, parse_stl};
use profiles::{Job, OptionKey, Registry, Resolved};
use slicer::{PrintOptions, Report, Sequence, Slicer};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::{env, fs};

type Result<T> = std::result::Result<T, String>;

/// The Bambu Studio that we compare with, as its listings and its presets name it.
/// `crates/studio/oracle/fetch-source.sh` has the commit.
const STUDIO: &str = "BambuStudio 02.09.02.62";
const PRESETS: &str = "02.09.00.89";
const BEGIN: &str = "; EXECUTABLE_BLOCK_START\n";
const END: &str = "; EXECUTABLE_BLOCK_END\n";

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|e| format!("{} · {e}", path.display()))
}

fn manifest() -> PathBuf {
    let installed = "/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json";
    env::var_os("SLICER_BBL_MANIFEST").map_or_else(|| installed.into(), PathBuf::from)
}

/// A listing of that Studio.
fn listing(path: &Path) -> Result<String> {
    let text = String::from_utf8(read(path)?).map_err(|e| e.to_string())?;
    let writer = text.lines().nth(1).unwrap_or_default().trim_start_matches("; ");
    if writer != STUDIO {
        return Err(format!("{} is from `{writer}`, not from {STUDIO}", path.display()));
    }
    Ok(text)
}

fn registry(manifest: &Path) -> Result<Registry> {
    let list: serde_json::Value = serde_json::from_slice(&read(manifest)?).map_err(|e| e.to_string())?;
    if list["version"] != PRESETS {
        let (path, version) = (manifest.display(), &list["version"]);
        return Err(format!("{path} has version {version}, but {STUDIO} comes with {PRESETS}"));
    }
    let mut registry = Registry::default();
    registry.import_manifest(manifest)?;
    Ok(registry)
}

/// The installed profiles of the reference. Studio always writes the time-lapse hook, and so do
/// they.
fn job() -> Result<(Registry, Job)> {
    let registry = registry(&manifest())?;
    let name = "Bambu Lab X1 Carbon 0.4 nozzle";
    let id = registry.printers.keys().find(|id| id.name.as_ref() == name);
    let job = registry.job_for(&id.ok_or("Missing X1C 0.4 preset")?.clone(), None)?;
    Ok((registry, job))
}

/// The references have lines along the axes, while the profile has a grid at 45 degrees.
fn along_the_axes(registry: &Registry, job: &mut Job) -> Result<()> {
    let mut options = registry.resolve(job)?.options;
    for key in [OptionKey::SparsePattern, OptionKey::InfillDirection] {
        key.set(&mut options, 0.);
        job.overrides.capture(key, &options);
    }
    Ok(())
}

/// The settings of the reference.
fn settings() -> Result<Resolved> {
    let (registry, mut job) = job()?;
    along_the_axes(&registry, &mut job)?;
    registry.resolve(&job)
}

/// The settings that the profiles have.
fn stock(by_object: bool) -> Result<Resolved> {
    let (registry, mut job) = job()?;
    job.overrides.sequence = by_object.then_some(Sequence::ByObject);
    registry.resolve(&job)
}

fn name(case: &Path) -> Result<&str> {
    case.file_name().and_then(|n| n.to_str()).ok_or("Unnamed case".into())
}

fn mesh(part: &Path) -> Result<Mesh> {
    parse_stl(&read(part)?).map_err(|e| e.to_string())
}

fn plate(resolved: &Resolved, case: &Path) -> Result<Plate> {
    let mut plate = Plate::default();
    resolved.update_plate(&mut plate);
    plate.add("part", mesh(&case.join("part.stl"))?).ok_or("Empty mesh")?;
    Ok(plate)
}

fn slice(engine: &Slicer, plate: &Plate, resolved: &Resolved, o: &PrintOptions) -> Result<Report> {
    let area = resolved.area.clone();
    let mut plate = plate.clone();
    plate.bed_size = o.bed_size;
    let plan = engine
        .plan_in_area(&plate, o.slice, o.strength, &Default::default(), o.planning, area)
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

fn difference(ours: &str, theirs: &str, quote: bool) -> String {
    let [a, b] = Extra::between(ours, theirs);
    // The progress follows from the rest.
    let numbered = |text| {
        let lines = str::lines(text).enumerate();
        lines.filter(|(_, line)| !line.starts_with("M73 P"))
    };
    let first = numbered(ours).zip(numbered(theirs)).find(|((_, a), (_, b))| a != b);
    let first = first.map_or("only in length or progress".into(), |((i, a), (_, b))| {
        let cut = |line: &str| line.chars().take(60).collect::<String>();
        let quoted = if quote { format!(": `{}` for `{}`", cut(a), cut(b)) } else { String::new() };
        format!("line {}{quoted}", i + 1)
    });
    format!(
        "commands +{} -{} · progress +{} -{} · comments +{} -{} · {first}",
        a.commands, b.commands, a.progress, b.progress, a.comments, b.comments
    )
}

fn compare(resolved: &Resolved, case: &Path, write: Option<&Path>) -> Result<Option<String>> {
    let name = name(case)?;
    let plate = plate(resolved, case)?;
    let report = slice(&Slicer::default(), &plate, resolved, &resolved.options)?;
    if !report.gcode.diagnostics.is_empty() {
        return Err(report.gcode.diagnostics.join(" · "));
    }
    let reference = listing(&case.join("reference.gcode"))?;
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
    if ours != theirs {
        return Ok(Some(difference(ours, theirs, true)));
    }
    let other = settings::is_another_reference(name, &reference)?;
    Ok(other.then(|| "the reference is not the listing of references.txt".into()))
}

/// What another process compares with its own result.
fn digest(corpus: &Path, resolved: &Resolved, name: &str, from: Option<&str>) -> Result<()> {
    println!("{}", architecture::digest(resolved, &corpus.join("cases").join(name), from)?);
    Ok(())
}

/// `2/3`
fn shares(text: &str) -> Result<[usize; 2]> {
    let numbers = text.split_once('/').and_then(|(share, of)| Some([share.parse().ok()?, of.parse().ok()?]));
    numbers.filter(|[share, of]| (1..=*of).contains(share)).ok_or(format!("No share {text}"))
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1).peekable();
    let corpus = args.next_if(|arg| !arg.starts_with("--")).map(PathBuf::from);
    let needed = || corpus.clone().ok_or("Pass the corpus directory");
    let (mut only, mut write) = (None, None);
    let (mut architecture, mut by_object) = (false, false);
    let mut extent = architecture::Extent::Promises;
    let (mut studio, mut parts, mut plates, mut edits) = (None, None, None, None);
    let (mut spread, mut share, mut private) = (false, None, false);
    let (mut explore, mut refused) = (false, None);
    let (mut other, mut from) = (None, None);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--architecture" => architecture = true,
            "--every-setting" => extent = architecture::Extent::EverySetting,
            "--undo" => extent = architecture::Extent::Undo,
            "--from" => from = Some(value()?),
            "--by-object" => by_object = true,
            "--digest" => other = Some(value()?),
            "--settings" => studio = Some(PathBuf::from(value()?)),
            "--parts" => parts = Some(value()?),
            "--plates" => plates = Some(PathBuf::from(value()?)),
            "--edits" => edits = Some(PathBuf::from(value()?)),
            "--spread" => spread = true,
            "--share" => share = Some(shares(&value()?)?),
            "--explore" => explore = true,
            "--refused" => refused = Some(value()?.parse().map_err(|e| format!("--refused: {e}"))?),
            "--private" => private = true,
            "--only" => only = Some(value()?),
            "--write" => write = Some(PathBuf::from(value()?)),
            _ => return Err(format!("Unknown option {flag}")),
        }
    }
    if let Some(dir) = &write {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    if let Some(studio) = studio {
        let (parts, only, write) = (parts.as_deref(), only.as_deref(), write.as_deref());
        let (corpus, plates, edits) = (corpus.as_deref(), plates.as_deref(), edits.as_deref());
        let studio = &studio;
        let sweep = settings::Sweep {
            corpus,
            studio,
            parts,
            plates,
            only,
            edits,
            spread,
            share,
            explore,
            refused,
            private,
            write,
        };
        return sweep.run();
    }
    let corpus = needed()?;
    let from = from.as_deref();
    if let Some(name) = other {
        return digest(&corpus, &stock(by_object)?, &name, from);
    }
    let wanted = |name: &str| only.as_ref().is_none_or(|list| list.split(',').any(|w| name.contains(w)));
    let entries = fs::read_dir(corpus.join("cases")).map_err(|e| e.to_string())?;
    let mut cases: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
    cases.retain(|case| case.file_name().and_then(|n| n.to_str()).is_some_and(wanted));
    cases.sort();
    if architecture {
        return architecture::check(&corpus, &stock(by_object)?, &cases, extent, from);
    }
    let resolved = settings()?;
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
