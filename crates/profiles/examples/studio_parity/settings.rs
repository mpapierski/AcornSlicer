// SPDX-License-Identifier: AGPL-3.0-only
//! Compares listings with other presets and settings than those of the corpus.
//!
//! Needs `studio-defined`, see `crates/studio/oracle/README.md`. The parts are those of the
//! slicer's tests, or cases of the corpus. Each is sliced with every process and material for
//! the X1 Carbon, and with the edits in `settings.txt`: of our options, or of Studio's presets
//! to import. A plate can have several parts at given places instead.
use super::{Result, executable, mesh, read, registry, slice};
use mesh::Plate;
use profiles::{BedSurface, Id, Job, OptionKey, Registry, Resolved};
use serde_json::{Value, json};
use slicer::replay::Severity;
use slicer::{HopStrategy, Slicer};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::{env, fs, process::Command};

/// The settings that all listings of the corpus have.
const PRINTER: &str = "Bambu Lab X1 Carbon 0.4 nozzle";
const PROCESS: &str = "0.20mm Standard @BBL X1C";
const MATERIAL: &str = "Bambu PLA Basic @BBL X1C";
const EDITS: &str = include_str!("settings.txt");
/// The corpus has lines along the axes, unlike the preset that it comes from.
const INFILL: [&str; 2] = ["sparse_infill_pattern", "infill_direction"];
/// Before the reasons why there is no listing of ours.
const REFUSED: &str = "refused: ";
/// Before the reasons why Studio does not print something.
const UNPRINTABLE: &str = "Studio · ";
/// Before what the reference program says when it ends with an error of its own or Studio's.
const PROGRAM: &str = "studio-oracle: ";
const UNREADABLE: &str = "the configuration block";

/// The settings of a material that go before those of the printer.
const OVERRIDES: [&str; 15] = [
    "retraction_length",
    "retraction_speed",
    "deretraction_speed",
    "retraction_minimum_travel",
    "retract_before_wipe",
    "retract_restart_extra",
    "retract_when_changing_layer",
    "retract_lift_above",
    "retract_lift_below",
    "z_hop",
    "z_hop_types",
    "wipe",
    "wipe_distance",
    "long_retractions_when_cut",
    "retraction_distances_when_cut",
];

type Config = BTreeMap<String, Vec<String>>;

/// The vendor's documents by kind and name, as Studio reads them.
struct Vendor(BTreeMap<(&'static str, String), Value>);

impl Vendor {
    fn load(manifest: &Path) -> Result<Self> {
        let parse = |path: &Path| serde_json::from_slice::<Value>(&read(path)?).map_err(|e| e.to_string());
        let list = parse(manifest)?;
        let mut docs = BTreeMap::new();
        for kind in ["machine", "process", "filament"] {
            for entry in list[format!("{kind}_list")].as_array().ok_or("No presets")? {
                let [name, path] = ["name", "sub_path"].map(|key| entry[key].as_str().unwrap_or_default());
                docs.insert((kind, name.to_owned()), parse(&manifest.with_extension("").join(path))?);
            }
        }
        Ok(Self(docs))
    }

    /// A copy of the installed presets with those of each edit. Which setting belongs to which kind
    /// does not matter, since readers pass over the others.
    fn edited(manifest: &Path, edits: &[Variation], dir: &Path) -> Result<PathBuf> {
        let error = |e: std::io::Error| e.to_string();
        let mut list: Value = serde_json::from_slice(&read(manifest)?).map_err(|e| e.to_string())?;
        let (from, to) = (manifest.with_extension(""), dir.join("BBL"));
        for kind in ["machine_model", "machine", "process", "filament"] {
            for entry in list[format!("{kind}_list")].as_array().ok_or("No presets")? {
                let path = entry["sub_path"].as_str().ok_or("No path")?;
                fs::create_dir_all(to.join(path).parent().ok_or("No folder")?).map_err(error)?;
                fs::copy(from.join(path), to.join(path)).map_err(error)?;
            }
        }
        for (i, edit) in edits.iter().enumerate() {
            let bases = ["machine", "process", "filament"].into_iter().zip(&edit.bases);
            for ((kind, base), name) in bases.zip(&edit.presets) {
                let mut preset = json!({"type":kind,"name":name,"inherits":base,"instantiation":"true"});
                // Those of an edit fit each other.
                preset["compatible_printers"] = json!([]);
                // Studio would take those of the printer from a filament, too, before the filament's own.
                let fits = |key: &str| kind != "filament" || !OVERRIDES.contains(&key);
                for (key, value) in edit.edits[1].iter().filter(|(key, _)| fits(key)) {
                    preset[key] = json!(value);
                }
                let path = format!("{kind}/edited-{i}.json");
                fs::write(to.join(&path), preset.to_string()).map_err(error)?;
                let entries = list[format!("{kind}_list")].as_array_mut().ok_or("No presets")?;
                entries.push(json!({"name":name,"sub_path":path}));
            }
        }
        let manifest = to.with_extension("json");
        fs::write(&manifest, list.to_string()).map_err(error)?;
        Ok(manifest)
    }

    fn values(value: &Value) -> Vec<String> {
        match value {
            Value::Array(values) => values.iter().flat_map(Self::values).collect(),
            Value::String(s) => vec![s.clone()],
            other => vec![other.to_string()],
        }
    }

    fn collect(&self, kind: &'static str, name: &str, out: &mut Config) -> Result<()> {
        let doc = self.0.get(&(kind, name.to_owned())).ok_or(format!("No preset {name}"))?;
        for key in ["inherits", "include"] {
            for parent in Self::values(&doc[key]).iter().filter(|p| !p.is_empty() && *p != "null") {
                self.collect(kind, parent, out)?;
            }
        }
        for (key, value) in doc.as_object().ok_or("Not a preset")? {
            out.insert(key.clone(), Self::values(value));
        }
        Ok(())
    }

    /// With the values for the nozzle that every printer has.
    fn preset(&self, kind: &'static str, name: &str) -> Result<Config> {
        let mut out = Config::new();
        self.collect(kind, name, &mut out)?;
        let list = match kind {
            "machine" => "printer_extruder_variant",
            "process" => "print_extruder_variant",
            _ => "filament_extruder_variant",
        };
        let variants = out.get(list).cloned().unwrap_or_default();
        if let (Some(i), n @ 2..) = (variants.iter().position(|v| v == "Direct Drive Standard"), variants.len()) {
            for values in out.values_mut() {
                // The limits of the machine have one for the silent mode, too.
                if values.len() == n || values.len() == 2 * n {
                    let each = values.len() / n;
                    *values = values[i * each..(i + 1) * each].to_vec();
                }
            }
        }
        Ok(out)
    }

    fn config(&self, [printer, process, material]: [&str; 3]) -> Result<Config> {
        let mut out = self.preset("machine", printer)?;
        out.append(&mut self.preset("process", process)?);
        let mut material = self.preset("filament", material)?;
        for key in OVERRIDES {
            let value = material.remove(&format!("filament_{key}"));
            if let Some(value) = value.filter(|v| v.first().is_some_and(|v| v != "nil")) {
                out.insert(key.into(), value);
            }
        }
        out.append(&mut material);
        Ok(out)
    }
}

/// One line of the block of settings in a listing.
fn setting(key: &str, values: &[String], like: &str) -> String {
    let escape = |s: &String| s.replace('\\', "\\\\").replace('\r', "\\r").replace('\n', "\\n");
    let value = if like.starts_with('"') {
        let quoted = values.iter().map(|v| format!("\"{}\"", escape(v).replace('"', "\\\"")));
        quoted.collect::<Vec<_>>().join(";")
    } else {
        values.iter().map(escape).collect::<Vec<_>>().join(",")
    };
    format!("; {key} = {value}")
}

#[derive(Clone)]
struct Variation {
    name: String,
    /// A printer, a process and a material that come with Studio.
    bases: [String; 3],
    presets: [String; 3],
    /// Ours and Studio's. Without ours, those are in presets of their own.
    edits: [Vec<(String, String)>; 2],
}

impl Variation {
    fn preset(presets: [&str; 3]) -> Self {
        let base = [PRINTER, PROCESS, MATERIAL];
        let differ: Vec<_> = presets.into_iter().zip(base).filter(|(a, b)| a != b).map(|(a, _)| a).collect();
        let name = if differ.is_empty() { "Corpus".into() } else { differ.join(" · ") };
        let presets = presets.map(str::to_owned);
        Self { name, bases: presets.clone(), presets, edits: Default::default() }
    }

    /// The edit of a line. It can start with the presets to edit, as `[printer; process; material]`.
    fn edit(line: &str) -> Result<Self> {
        let base = line.strip_prefix('[').and_then(|line| line.split_once(']'));
        let (bases, line) = base.unwrap_or(("", line));
        let mut names = bases.split(';').map(|name| name.trim().to_owned()).filter(|name| !name.is_empty());
        let bases = [PRINTER, PROCESS, MATERIAL].map(|usual| names.next().unwrap_or_else(|| usual.into()));
        let (ours, theirs) = line.split_once('|').unwrap_or(("", line));
        let edits = |text: &str| {
            let pairs = text.split(',').map(|pair| {
                let (key, value) = pair.split_once('=').ok_or(format!("No value in {pair}"))?;
                Ok((key.trim().to_owned(), value.trim().to_owned()))
            });
            pairs.collect::<Result<Vec<_>>>()
        };
        if ours.is_empty() {
            let presets = bases.each_ref().map(|base| format!("{base} · {line}"));
            return Ok(Self {
                name: line.into(),
                bases,
                presets,
                edits: [Vec::new(), edits(theirs)?],
            });
        }
        Ok(Self {
            name: ours.trim().into(),
            presets: bases.clone(),
            bases,
            edits: [edits(ours)?, edits(theirs)?],
        })
    }

    /// Whether it starts from the infill of the corpus. The other ones, as well as presets of an
    /// edit, have that of their presets.
    fn along_the_axes(&self) -> bool {
        self.presets == [PRINTER, PROCESS, MATERIAL]
    }

    fn job(&self, registry: &Registry) -> Result<Job> {
        let [printer, process, material] = self.presets.each_ref().map(|name| Id::new("Bambulab", name));
        let mut job = registry.job_for(&printer, None)?;
        job.process = process;
        let tool = job.active_tool;
        job.materials[tool] = material;
        if self.along_the_axes() {
            super::along_the_axes(registry, &mut job)?;
        }
        let mut options = registry.resolve(&job)?.options;
        for (name, value) in &self.edits[0] {
            let on = Some(value == "1");
            let o = &mut job.overrides;
            match name.as_str() {
                "Wipe" => o.wipe = on,
                "RetractOnLayerChange" => o.retract_on_layer_change = on,
                "ReduceInfillRetraction" => o.reduce_infill_retraction = on,
                "DetectNarrow" => o.detect_narrow_internal_solid_infill = on,
                "Hop" => {
                    o.hop_strategy = Some(match value.as_str() {
                        "Normal" => HopStrategy::Normal,
                        "Slope" => HopStrategy::Slope,
                        "Spiral" => HopStrategy::Spiral,
                        _ => return Err(format!("No hop {value}")),
                    });
                }
                "Plate" => {
                    let surface = BedSurface::ALL.into_iter().find(|s| s.label() == value);
                    o.bed_surface = Some(surface.ok_or(format!("No plate {value}"))?);
                }
                _ => {
                    let key = OptionKey::ALL.into_iter().find(|key| format!("{key:?}") == *name);
                    let key = key.ok_or(format!("No option {name}"))?;
                    key.set(&mut options, value.parse().map_err(|_| format!("No number {value}"))?);
                    o.capture(key, &options);
                }
            }
        }
        Ok(job)
    }

    /// The corpus' listing with the settings of this one.
    fn listing(&self, vendor: &Vendor, base: &str) -> Result<String> {
        let normal = vendor.config([PRINTER, PROCESS, MATERIAL])?;
        let mut changed = vendor.config(self.presets.each_ref().map(String::as_str))?;
        changed.retain(|key, value| match INFILL.contains(&key.as_str()) {
            true => !self.along_the_axes(),
            false => normal.get(key) != Some(value),
        });
        let imported = self.edits[0].is_empty();
        if !imported {
            changed.extend(self.edits[1].iter().map(|(k, v)| (k.clone(), vec![v.clone()])));
        }
        let mut found = 0;
        let mut out = String::with_capacity(base.len());
        for line in base.lines() {
            let pair = line.strip_prefix("; ").and_then(|line| line.split_once(" ="));
            match pair.and_then(|(key, old)| Some((key, changed.get(key)?, old))) {
                Some((key, values, old)) => {
                    found += usize::from(self.edits[1].iter().any(|(edited, _)| edited == key));
                    out += &setting(key, values, old.trim_start());
                }
                None => out += line,
            }
            out.push('\n');
            if line == "; CONFIG_BLOCK_END" {
                break;
            }
        }
        if !imported && found != self.edits[1].len() {
            return Err("Studio's listing does not have all of these settings".into());
        }
        Ok(out)
    }
}

/// What is on the bed.
struct Bed {
    name: String,
    /// Each part where Studio has the origin of its file. A single one can be without a place.
    parts: Vec<(PathBuf, Option<[f64; 2]>)>,
}

impl Bed {
    /// A line like `joint@80.5,120 shelf@140,120.25`.
    fn read(line: &str, find: impl Fn(&str) -> PathBuf) -> Result<Self> {
        let part = |text: &str| {
            let place = text.split_once('@').and_then(|(name, at)| {
                let (x, y) = at.split_once(',')?;
                Some((find(name), Some([x.parse().ok()?, y.parse().ok()?])))
            });
            place.ok_or(format!("No place for {text}"))
        };
        Ok(Self { name: line.into(), parts: line.split_whitespace().map(part).collect::<Result<_>>()? })
    }

    fn plate(&self, resolved: &Resolved) -> Result<Plate> {
        let mut plate = Plate::default();
        resolved.update_plate(&mut plate);
        let add = |(part, _): &(PathBuf, _)| Ok(plate.add("part", mesh(part)?).ok_or("Empty mesh")?);
        let ids = self.parts.iter().map(add).collect::<Result<Vec<_>>>()?;
        for (id, (_, place)) in ids.into_iter().zip(&self.parts) {
            if let (Some(object), Some(place)) = (plate.get_mut(id), place) {
                object.offset[..2].copy_from_slice(place);
            }
        }
        Ok(plate)
    }
}

pub struct Sweep<'a> {
    pub corpus: &'a Path,
    /// `studio-defined`
    pub studio: &'a Path,
    /// Cases of the corpus in place of the parts of the slicer's tests.
    pub parts: Option<&'a str>,
    /// Or plates with parts of both.
    pub plates: Option<&'a Path>,
    pub only: Option<&'a str>,
    /// Edits in place of all the presets and those of `settings.txt`.
    pub edits: Option<&'a Path>,
    pub write: Option<&'a Path>,
}

impl Sweep<'_> {
    fn variations(&self, registry: &Registry) -> Result<Vec<Variation>> {
        let of = |text: &str| {
            let lines = text.lines().filter(|line| !line.is_empty() && !line.starts_with('#'));
            lines.map(Variation::edit).collect::<Result<Vec<_>>>()
        };
        if let Some(path) = self.edits {
            return of(&String::from_utf8_lossy(&read(path)?));
        }
        let mut out = vec![Variation::preset([PRINTER, PROCESS, MATERIAL])];
        for nozzle in ["0.2", "0.4", "0.6", "0.8"] {
            let printer = Id::new("Bambulab", &format!("Bambu Lab X1 Carbon {nozzle} nozzle"));
            let job = registry.job_for(&printer, None)?;
            let material = &job.materials[job.active_tool];
            let processes = registry.processes_for(&printer).map(|id| [id, material]);
            let materials = registry.materials_for(&printer).map(|id| [&job.process, id]);
            let all = processes.chain(materials);
            out.extend(all.map(|[a, b]| Variation::preset([&printer.name, &a.name, &b.name])));
        }
        out.extend(of(EDITS)?);
        let mut names = BTreeSet::new();
        out.retain(|v| names.insert((v.presets.clone(), v.name.clone())));
        out.retain(|v| self.only.is_none_or(|list| list.split(',').any(|w| v.name.contains(w))));
        Ok(out)
    }

    fn beds(&self) -> Result<Vec<Bed>> {
        let case = |name: &str| self.corpus.join("cases").join(name).join("part.stl");
        let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("../slicer/tests/studio");
        let own = |name: &str| tests.join(name).with_extension("stl");
        if let Some(path) = self.plates {
            let find = |name: &str| Some(own(name)).filter(|part| part.exists()).unwrap_or_else(|| case(name));
            let text = String::from_utf8_lossy(&read(path)?).into_owned();
            return text.lines().map(|line| Bed::read(line, find)).collect();
        }
        let one = |name: &str, part| Bed { name: name.into(), parts: vec![(part, None)] };
        Ok(match self.parts {
            Some(names) => names.split(',').map(|name| one(name, case(name))).collect(),
            None => ["joint", "sparse", "shelf", "collar", "plate"].map(|name| one(name, own(name))).into(),
        })
    }

    /// What is different, if anything.
    fn compare(&self, registry: &Registry, listing: &Path, v: &Variation, bed: &Bed, out: &Path) -> Result<Vec<String>> {
        let resolved = registry.resolve(&v.job(registry)?)?;
        let theirs = self.studio(listing, bed, &out.with_extension("gcode"))?;
        let report = slice(&Slicer::default(), &bed.plate(&resolved)?, &resolved, &resolved.options)?;
        let refusals = &report.gcode.diagnostics;
        if !refusals.is_empty() {
            return Ok(vec![format!("{REFUSED}{}", refusals.join(" · "))]);
        }
        let mut problems = Vec::new();
        if report.plan.studio.is_none() {
            problems.push("not Studio's order".into());
        }
        // Studio, too, stays below the end of the purge line with some settings.
        let known = "Approach does not clear the end of the purge procedure";
        let issues = &report.checks().ok_or("Missing replay")?.issues;
        for issue in issues.iter().filter(|i| i.severity == Severity::Error && i.message != known) {
            let line = report.gcode.line(issue.line).unwrap_or_default();
            problems.push(format!("{} at line {} ×{}: `{line}`", issue.message, issue.line + 1, issue.count));
        }
        let (ours, theirs) = (executable(report.gcode.as_str())?, executable(&theirs)?);
        if ours != theirs {
            problems.push(super::difference(ours, theirs));
        }
        if self.write.is_some() {
            for (side, text) in [("ours", ours), ("studio", theirs)] {
                fs::write(out.with_extension(side), text).map_err(|e| e.to_string())?;
            }
        }
        Ok(problems)
    }

    /// Studio's listing for the settings of another listing.
    fn studio(&self, settings: &Path, bed: &Bed, gcode: &Path) -> Result<String> {
        let mut run = Command::new(self.studio);
        run.args(["--config".as_ref(), settings.as_os_str(), "--gcode".as_ref(), gcode.as_os_str()]);
        run.args(["--threads", "1"]);
        for (part, place) in &bed.parts {
            run.arg(part);
            if let Some([x, y]) = place {
                run.args(["--offset", &format!("{x},{y}")]);
            }
        }
        let run = run.output().map_err(|e| format!("{} · {e}", self.studio.display()))?;
        if !run.status.success() {
            let text = String::from_utf8_lossy(&run.stderr);
            // It says why with status 1, in a line or more. Everything else is a crash or a wrong
            // call, like settings that it cannot read.
            let why = text.split_once(PROGRAM).map(|(_, why)| why.trim_end().replace('\n', " "));
            let refuses = |why: &String| run.status.code() == Some(1) && !why.starts_with(UNREADABLE);
            return Err(match why.filter(refuses) {
                Some(reason) => format!("{UNPRINTABLE}{reason}"),
                None => {
                    let last = text.lines().last().unwrap_or_default();
                    format!("{} · {} · {last}", self.studio.display(), run.status)
                }
            });
        }
        let listing = String::from_utf8(read(gcode)?).map_err(|e| e.to_string())?;
        fs::remove_file(gcode).map_err(|e| e.to_string())?;
        Ok(listing)
    }

    pub fn run(&self) -> Result<()> {
        let variations = self.variations(&registry(&super::manifest())?)?;
        let presets = env::temp_dir().join(format!("studio-presets-{}", std::process::id()));
        let imported: Vec<_> = variations.iter().filter(|v| v.edits[0].is_empty() && !v.edits[1].is_empty()).cloned().collect();
        let manifest = Vendor::edited(&super::manifest(), &imported, &presets)?;
        let (registry, vendor) = (registry(&manifest)?, Vendor::load(&manifest)?);
        fs::remove_dir_all(&presets).map_err(|e| e.to_string())?;
        let base = self.corpus.join("cases/development-cube/reference.gcode");
        let base = String::from_utf8(read(&base)?).map_err(|e| e.to_string())?;
        let beds = self.beds()?;
        let own = env::temp_dir().join(format!("studio-settings-{}", std::process::id()));
        let dir = self.write.unwrap_or(&own);
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let jobs: Vec<_> = (0..variations.len()).flat_map(|v| (0..beds.len()).map(move |p| (v, p))).collect();
        let (next, results) = (AtomicUsize::new(0), Mutex::new(BTreeMap::new()));
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    while let Some(&(v, p)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let out = dir.join(format!("{v:03}-{p}"));
                        let listing = out.with_extension("settings");
                        let outcome = variations[v].listing(&vendor, &base).and_then(|text| {
                            fs::write(&listing, text).map_err(|e| e.to_string())?;
                            let outcome = self.compare(&registry, &listing, &variations[v], &beds[p], &out);
                            fs::remove_file(&listing).map_err(|e| e.to_string())?;
                            outcome
                        });
                        let problems = outcome.unwrap_or_else(|e| vec![if e.starts_with(UNPRINTABLE) { e } else { format!("failed: {e}") }]);
                        results.lock().unwrap().insert((v, p), problems);
                    }
                });
            }
        });
        if self.write.is_none() {
            fs::remove_dir_all(&own).map_err(|e| e.to_string())?;
        }
        let results = results.into_inner().unwrap();
        let unprintable = |problems: &[String]| problems.iter().any(|p| p.starts_with(UNPRINTABLE));
        let [mut equal, mut refused, mut unknown] = [0; 3];
        for (v, variation) in variations.iter().enumerate() {
            let bad: Vec<_> = (0..beds.len())
                .map(|p| (p, &results[&(v, p)]))
                .filter(|(_, r)| !r.is_empty() && !unprintable(r))
                .collect();
            // A setting that Studio refuses on every plate says nothing about ours.
            let none = (0..beds.len()).all(|p| unprintable(&results[&(v, p)]));
            unknown += usize::from(none);
            equal += usize::from(bad.is_empty() && !none);
            refused += usize::from(bad.iter().any(|(_, r)| r[0].starts_with(REFUSED)));
            for (p, problems) in &bad {
                println!("{v:03}-{p} {} · {} · {}", variation.name, beds[*p].name, problems.join(" · "));
            }
        }
        let compared = variations.len() - unknown;
        println!("{equal} of {compared} settings equal Bambu Studio byte for byte, with {} plates each; our checks refuse {refused}", beds.len());
        let mut reasons = BTreeMap::<_, usize>::new();
        for problem in results.values().flatten().filter(|p| p.starts_with(UNPRINTABLE)) {
            *reasons.entry(&problem[UNPRINTABLE.len()..]).or_default() += 1;
        }
        if !reasons.is_empty() {
            let prints: usize = reasons.values().sum();
            println!("Bambu Studio refuses {prints} prints, and {unknown} settings on every plate:");
            reasons.iter().for_each(|(reason, prints)| println!("  {prints} × {reason}"));
        }
        if equal == compared && equal > 0 { Ok(()) } else { Err("Some settings do not match".into()) }
    }
}
