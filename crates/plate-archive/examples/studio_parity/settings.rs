// SPDX-License-Identifier: AGPL-3.0-only
//! Compares listings with other presets and settings than those of the corpus.
//!
//! Needs `studio-defined`, see `crates/studio/oracle/README.md`. The parts are those of the
//! slicer's tests, or cases of the corpus. Each is sliced with every process and material for
//! the X1 Carbon, and with the edits in `settings.txt`: of our options, for the plate and for its
//! objects, and of Studio's presets to import. A plate can have several parts at given places
//! instead.
//!
//! Every print goes through the X1C export. A file that this gives has to equal Studio's, too.
//! `exports.txt` says which prints have one, and `refused.txt` which settings our checks refuse.
//! Anything else fails, also one refusal less, a print that Studio refuses, a preset that we do not
//! offer, an option or an imported setting without an edit, and an edit that changes nothing in
//! Studio's listings. So does a setting of Studio that the import neither reads nor names, unless
//! `unread.txt` says why it prints the same, and a plate whose objects Studio would not print one
//! after another, since the head or the rods could hit one, if our check says something else. The same
//! goes for one that only our check finds.
//!
//! An edit can also start from a process of another vendor that Studio comes with, or from ours.
//! Studio then has its own defaults for everything that the process leaves open.
//!
//! The reference program has patches and is built again from time to time. So that it cannot leave
//! Bambu Studio together with our program, `references.txt` has the digests of what it wrote for
//! the public parts.
use super::{Result, executable, mesh, read, registry};
use mesh::Plate;
use plate_archive::{Preview, slice_preview};
use profiles::{BedSurface, Id, Job, JobOverrides, OptionKey, Registry, Resolved};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use slicer::replay::Severity;
use slicer::{HopStrategy, Overrides, Report, Sequence, Slicer, VerticalShell, WarningKind};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::{env, fs, process::Command};

/// The settings that all listings of the corpus have.
const PRINTER: &str = "Bambu Lab X1 Carbon 0.4 nozzle";
const PROCESS: &str = "0.20mm Standard @BBL X1C";
const MATERIAL: &str = "Bambu PLA Basic @BBL X1C";
const LISTING: &str = include_str!("corpus.gcode");
const CORPUS: &str = "Corpus";
/// The presets as they come, with their own infill: what a new print has.
const STOCK: &str = "Stock";
const EDITS: &str = include_str!("settings.txt");
const REFUSALS: &str = include_str!("refused.txt");
const EXPORTS: &str = include_str!("exports.txt");
const REFERENCES: &str = include_str!("references.txt");
/// The parts of the corpus that others published. Those that we made are in the directory `models`.
const MODELS: &str = include_str!("models.txt");
/// Where the digests come from. A C library with other sines could change the last digit of a line.
const REFERENCES_ARE_FROM_HERE: bool = cfg!(all(target_os = "linux", target_arch = "x86_64"));
/// The one public part where that shows, so that the reference recorded on a Mac is another one.
const OTHER_SINE: &str = "held-out-spacer";
/// Options that Studio does not have, or that keep our own algorithms: see "Options of our own" in
/// `docs/studio-ledger.md`. All other ones need an edit in `settings.txt`.
const OWN: [&str; 16] = [
    "ApproachLift",
    "StartupPrime",
    "ParkLift",
    "InfillConnectionLength",
    "BedWidth",
    "BedDepth",
    "BuildHeight",
    "Junction",
    "GantryHeight",
    "SupportSpeed",
    "RaftGap",
    "routing",
    "bead_shape",
    "bridges",
    "dialect",
    "time_lapse",
];
/// Options that are not numbers, with their names in `settings.txt`.
const SWITCHES: [(&str, &str); 9] = [
    ("sequence", "Sequence"),
    ("wipe", "Wipe"),
    ("retract_on_layer_change", "RetractOnLayerChange"),
    ("reduce_infill_retraction", "ReduceInfillRetraction"),
    ("detect_narrow_internal_solid_infill", "DetectNarrow"),
    ("detect_floating_vertical_shell", "DetectFloating"),
    ("vertical_shell", "VerticalShell"),
    ("hop_strategy", "Hop"),
    ("bed_surface", "Plate"),
];
/// The kinds of presets, in the order in which a job has them.
const KINDS: [&str; 3] = ["machine", "process", "filament"];
/// The vendor of presets without one in front of their names.
const BAMBU: &str = "Bambulab";
/// Ours, which Studio does not know. Its half of an edit says what they have.
const OWN_VENDOR: &str = "Built-in";
/// What a preset says about itself and not about prints.
const ABOUT: [&str; 13] = [
    "compatible_printers",
    "compatible_printers_condition",
    "description",
    "from",
    "include",
    "inherits",
    "instantiation",
    "is_custom_defined",
    "name",
    "notes",
    "setting_id",
    "type",
    "version",
];
/// The plate of the corpus. Studio has it with the job, and not in a preset.
const PLATE: (&str, &str) = ("curr_bed_type", "Textured PEI Plate");
/// Settings that the import passes over, and why.
const UNREAD: &str = include_str!("unread.txt");
/// Has the names of the settings with values that it names.
const DECODER: &str = include_str!("../../../profiles/src/import/decode.rs");
/// Has the names of the templates that we print.
const TEMPLATES: &str = include_str!("../../../slicer/src/procedures/composition.rs");
/// Settings that the import reads and nothing here varies.
const FIXED: [&str; 36] = [
    // With another value the import names it, we do not take Studio's algorithms, or refuse to print.
    "gcode_flavor",
    "timelapse_type",
    "wall_generator",
    // They change nothing in what Studio prints with one material and without supports.
    "enable_long_retraction_when_cut",
    "filament_flush_temp_fast",
    "filament_retract_length_toolchange",
    "independent_support_layer_height",
    "long_retractions_when_cut",
    "machine_unload_filament_time",
    "raft_contact_distance",
    "retraction_distances_when_cut",
    "support_speed",
    // They say what the machine is.
    "bed_exclude_area",
    "extruder_clearance_dist_to_rod",
    "extruder_clearance_height_to_lid",
    "extruder_clearance_height_to_rod",
    "extruder_offset",
    "extruder_printable_area",
    "filament_extruder_variant",
    "master_extruder_id",
    "nozzle_height",
    "print_extruder_id",
    "print_extruder_variant",
    "printable_area",
    "printable_height",
    "printer_extruder_id",
    "printer_extruder_variant",
    "printer_model",
    // The templates of the X1C, the same in all of these prints, and variables that they do not use.
    "before_layer_change_gcode",
    "cooling_filter_enabled",
    "filament_end_gcode",
    "layer_change_gcode",
    "machine_end_gcode",
    "prime_volume_mode",
    "time_lapse_gcode",
    // The job has it. There are edits of our option.
    PLATE.0,
];
/// The corpus has lines along the axes, unlike the preset that it comes from.
const INFILL: [&str; 2] = ["sparse_infill_pattern", "infill_direction"];
/// Before the reasons why there is no listing of ours.
const REFUSED: &str = "refused: ";
/// Before the reasons why Studio does not print something.
const UNPRINTABLE: &str = "Studio · ";
/// What the X1C export says when it has a file, before a warning.
const EXPORTED: &str = "exported";
/// Before what the reference program says when it ends with an error of its own or Studio's.
const PROGRAM: &str = "studio-oracle: ";
const UNREADABLE: &str = "the configuration block";
/// A part of what Studio says, and whether a warning of ours says the same.
type Collision = (&'static str, fn(WarningKind) -> bool);
/// Why Studio does not print objects one after another.
const COLLISIONS: [Collision; 3] = [
    ("is too close to others", |kind| matches!(kind, WarningKind::Toolhead { .. })),
    ("is too tall", |kind| matches!(kind, WarningKind::Gantry { .. })),
    ("is too close to exclusion area", |kind| kind == WarningKind::ExcludedArea),
];

/// The settings of a material that go before those of the printer.
const OVERRIDES: [&str; 17] = [
    "retraction_length",
    "retraction_speed",
    "deretraction_speed",
    "retraction_minimum_travel",
    "retract_before_wipe",
    "retract_restart_extra",
    "retract_length_toolchange",
    "retract_restart_extra_toolchange",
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

/// The vendor of a preset and its name there. That of others is in front, as in
/// `Qidi: 0.20mm Standard @Qidi XPlus3`.
fn of_vendor(name: &str) -> (&str, &str) {
    name.split_once(": ").unwrap_or((BAMBU, name))
}

/// The installed presets, and those of the vendors in edits.
fn manifests(edits: &[Variation]) -> Vec<PathBuf> {
    let installed = super::manifest();
    let names = edits.iter().flat_map(|v| &v.bases).map(|name| of_vendor(name).0);
    let others: BTreeSet<_> = names.filter(|vendor| ![BAMBU, OWN_VENDOR].contains(vendor)).collect();
    let others = others.into_iter().map(|vendor| installed.with_file_name(vendor).with_extension("json"));
    std::iter::once(installed.clone()).chain(others).collect()
}

/// The presets of these manifests as we import them, and our processes.
fn import(manifests: &[PathBuf]) -> Result<Registry> {
    let (installed, others) = manifests.split_first().ok_or("No presets")?;
    let mut out = registry(installed)?;
    others.iter().try_for_each(|manifest| out.import_manifest(manifest))?;
    out.processes.extend(Registry::native().processes);
    Ok(out)
}

/// The vendors' documents by kind and name, as Studio reads them.
struct Vendor(BTreeMap<(&'static str, String), Value>);

impl Vendor {
    fn load(manifests: &[PathBuf]) -> Result<Self> {
        let mut docs = BTreeMap::new();
        for manifest in manifests {
            Self::add(manifest, &mut docs)?;
        }
        Ok(Self(docs))
    }

    fn add(manifest: &Path, docs: &mut BTreeMap<(&'static str, String), Value>) -> Result<()> {
        let parse = |path: &Path| serde_json::from_slice::<Value>(&read(path)?).map_err(|e| e.to_string());
        let list = parse(manifest)?;
        let vendor = list["name"].as_str().ok_or("Unnamed vendor")?;
        let own = |name: &str| if vendor == BAMBU { name.to_owned() } else { format!("{vendor}: {name}") };
        for kind in KINDS {
            for entry in list[format!("{kind}_list")].as_array().ok_or("No presets")? {
                let [name, path] = ["name", "sub_path"].map(|key| entry[key].as_str().unwrap_or_default());
                let mut doc = parse(&manifest.with_extension("").join(path))?;
                profiles::bring_up_to_date(&mut doc);
                // The list can have another one, which Studio does not read.
                let name = doc["name"].as_str().unwrap_or(name).to_owned();
                for key in ["inherits", "include"].into_iter().filter(|_| vendor != BAMBU) {
                    let parents = Self::values(&doc[key]);
                    let parents = parents.iter().filter(|p| !p.is_empty() && *p != "null");
                    doc[key] = parents.map(|parent| own(parent)).collect();
                }
                docs.insert((kind, own(&name)), doc);
            }
        }
        Ok(())
    }

    /// A copy of the installed presets of a vendor with those of each edit. Which setting belongs to
    /// which kind does not matter, since readers pass over the others.
    fn edited(manifest: &Path, edits: &[Variation], dir: &Path) -> Result<PathBuf> {
        let error = |e: std::io::Error| e.to_string();
        let mut list: Value = serde_json::from_slice(&read(manifest)?).map_err(|e| e.to_string())?;
        let vendor = list["name"].as_str().ok_or("Unnamed vendor")?.to_owned();
        let (from, to) = (manifest.with_extension(""), dir.join(manifest.file_stem().ok_or("No name")?));
        for kind in ["machine_model", "machine", "process", "filament"] {
            for entry in list[format!("{kind}_list")].as_array().ok_or("No presets")? {
                let path = entry["sub_path"].as_str().ok_or("No path")?;
                fs::create_dir_all(to.join(path).parent().ok_or("No folder")?).map_err(error)?;
                fs::copy(from.join(path), to.join(path)).map_err(error)?;
            }
        }
        for (i, edit) in edits.iter().enumerate() {
            let bases = KINDS.into_iter().zip(&edit.bases);
            for ((kind, base), name) in bases.zip(&edit.presets) {
                let ((of, base), (_, name)) = (of_vendor(base), of_vendor(name));
                if of != vendor {
                    continue;
                }
                let mut preset = json!({"type":kind,"name":name,"inherits":base,"instantiation":"true"});
                // Those of an edit fit each other.
                preset["compatible_printers"] = json!([]);
                // Studio would take those of the printer from a filament, too, before the filament's own.
                let fits = |key: &str| kind != "filament" || !OVERRIDES.contains(&key);
                for (key, value) in edit.edits[1].iter().filter(|(key, _)| fits(key)) {
                    preset[key] = json!(value);
                }
                let path = format!("edited-{kind}-{i}.json");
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
        if of_vendor(name).0 == OWN_VENDOR {
            return Ok(());
        }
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

    /// The names of what Studio offers for a printer, whether we can load it or not.
    fn offers(&self, kind: &'static str, printer: &str) -> Result<Vec<&str>> {
        let mut out = Vec::new();
        for ((_, name), doc) in self.0.iter().filter(|((k, _), _)| *k == kind) {
            if Self::values(&doc["instantiation"]) == ["true"] {
                let mut preset = Config::new();
                self.collect(kind, name, &mut preset)?;
                let printers = preset.get("compatible_printers");
                out.extend(printers.is_some_and(|p| p.iter().any(|p| p == printer)).then_some(name.as_str()));
            }
        }
        Ok(out)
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
        if let (Some(i), n @ 2..) =
            (variants.iter().position(|v| v == "Direct Drive Standard"), variants.len())
        {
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
        let name = if differ.is_empty() { CORPUS.into() } else { differ.join(" · ") };
        let presets = presets.map(str::to_owned);
        Self { name, bases: presets.clone(), presets, edits: Default::default() }
    }

    /// The edit of a line. It can start with the presets to edit, as `[printer; process; material]`,
    /// where those of the corpus can be left out.
    fn edit(line: &str) -> Result<Self> {
        let base = line.strip_prefix('[').and_then(|line| line.split_once(']'));
        let (bases, line) = base.map_or(("", line), |(bases, line)| (bases, line.trim()));
        let mut names = bases.split(';').map(|name| Some(name.trim()).filter(|name| !name.is_empty()));
        let bases =
            [PRINTER, PROCESS, MATERIAL].map(|usual| names.next().flatten().unwrap_or(usual).to_owned());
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
            return Ok(Self { name: line.into(), bases, presets, edits: [Vec::new(), edits(theirs)?] });
        }
        Ok(Self {
            name: ours.trim().into(),
            presets: bases.clone(),
            bases,
            edits: [edits(ours)?, edits(theirs)?],
        })
    }

    /// Studio's half of an edit of our options, in presets to import. None if these cannot have it,
    /// or have it already.
    fn imported(&self, vendor: &Vendor) -> Result<Option<Self>> {
        let [ours, theirs] = &self.edits;
        let presets = vendor.config(self.bases.each_ref().map(String::as_str))?;
        let there =
            |(key, value): &(String, String)| presets.get(key).is_some_and(|old| *old == [value.as_str()]);
        let own = self.bases.iter().any(|base| of_vendor(base).0 == OWN_VENDOR);
        let of_job = theirs.iter().any(|(key, _)| key == PLATE.0);
        if own || ours.is_empty() || of_job || theirs.iter().all(there) {
            return Ok(None);
        }
        let pairs: Vec<_> = theirs.iter().map(|(key, value)| format!("{key}={value}")).collect();
        Self::edit(&format!("[{}] {}", self.bases.join("; "), pairs.join(", "))).map(Some)
    }

    /// Whether it starts from the infill of the corpus. The other ones, as well as presets of an
    /// edit, have that of their presets.
    fn along_the_axes(&self) -> bool {
        self.name != STOCK && self.presets == [PRINTER, PROCESS, MATERIAL]
    }

    /// What it edits.
    fn base(&self) -> Self {
        let name = if self.edits[0].is_empty() { STOCK } else { CORPUS };
        Self {
            name: name.into(),
            bases: self.bases.clone(),
            presets: self.bases.clone(),
            edits: Default::default(),
        }
    }

    /// Its options for a single object. None if objects have none of their own for one of them.
    fn local(&self, registry: &Registry) -> Result<Option<Overrides>> {
        let (options, mut local) = (registry.resolve(&self.job(registry)?)?.options, Overrides::default());
        let key = |name: &str| OptionKey::ALL.into_iter().find(|key| format!("{key:?}") == name);
        let planning = options.planning;
        let mut capture = |name: &str| {
            match name {
                "VerticalShell" => local.vertical_shell = Some(planning.vertical_shell),
                "DetectNarrow" => {
                    let detect = planning.detect_narrow_internal_solid_infill;
                    local.detect_narrow_internal_solid_infill = Some(detect);
                }
                "DetectFloating" => {
                    local.detect_floating_vertical_shell = Some(planning.detect_floating_vertical_shell);
                }
                _ => return key(name).is_some_and(|key| local.capture(key, &options)),
            }
            true
        };
        let mut captures = self.edits[0].iter().map(|(name, _)| capture(name));
        Ok((!self.edits[0].is_empty() && captures.all(|captured| captured)).then_some(local))
    }

    fn job(&self, registry: &Registry) -> Result<Job> {
        let id = |name: &String| {
            let (vendor, name) = of_vendor(name);
            Id::new(vendor, name)
        };
        let [printer, process, material] = self.presets.each_ref().map(id);
        // An edited printer only fits what is edited with it, which can be of another vendor.
        let usual = [&process, &material].iter().any(|preset| preset.vendor != printer.vendor);
        let mut job = registry.job_for(&if usual { id(&self.bases[0]) } else { printer.clone() }, None)?;
        (job.printer, job.process) = (printer, process);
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
                "Sequence" => {
                    o.sequence = Some(match value.as_str() {
                        "ByObject" => Sequence::ByObject,
                        _ => return Err(format!("No sequence {value}")),
                    });
                }
                "Wipe" => o.wipe = on,
                "RetractOnLayerChange" => o.retract_on_layer_change = on,
                "ReduceInfillRetraction" => o.reduce_infill_retraction = on,
                "DetectNarrow" => o.detect_narrow_internal_solid_infill = on,
                "DetectFloating" => o.detect_floating_vertical_shell = on,
                "VerticalShell" => {
                    let all = [VerticalShell::Disabled, VerticalShell::Partial, VerticalShell::Enabled];
                    let mode = all.into_iter().find(|mode| mode.as_str() == value);
                    o.vertical_shell = Some(mode.ok_or(format!("No vertical shell {value}"))?);
                }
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
    fn listing(&self, vendor: &Vendor) -> Result<String> {
        let normal = vendor.config([PRINTER, PROCESS, MATERIAL])?;
        let mut changed = vendor.config(self.presets.each_ref().map(String::as_str))?;
        changed.retain(|key, value| match INFILL.contains(&key.as_str()) {
            true => !self.along_the_axes(),
            false => normal.get(key) != Some(value),
        });
        let imported = self.edits[0].is_empty();
        let edits = self.edits[1].iter().map(|(key, value)| (key.clone(), vec![value.clone()]));
        // A preset of another vendor replaces all settings of its kind: with Studio's defaults for
        // those that it does not have. They come last, since they can have old names.
        let (mut left_out, mut added) = (Config::new(), Config::new());
        let kinds = KINDS.into_iter().zip([PRINTER, PROCESS, MATERIAL]).zip(&self.presets);
        for ((kind, usual), preset) in kinds.filter(|(_, preset)| of_vendor(preset).0 != BAMBU) {
            left_out.append(&mut vendor.preset(kind, usual)?);
            added.append(&mut vendor.preset(kind, preset)?);
        }
        if left_out.is_empty() && !imported {
            changed.extend(edits);
        } else if !imported {
            added.extend(edits);
        }
        added.retain(|key, _| !ABOUT.contains(&key.as_str()));
        changed.retain(|key, _| !added.contains_key(key));
        let mut found = self.edits[1].iter().filter(|(key, _)| added.contains_key(key)).count();
        let mut out = String::with_capacity(LISTING.len());
        for line in LISTING.lines() {
            let pair = line.strip_prefix("; ").and_then(|line| line.split_once(" ="));
            if pair.is_some_and(|(key, _)| left_out.contains_key(key) || added.contains_key(key)) {
                continue;
            }
            if line == "; CONFIG_BLOCK_END" {
                out.extend(added.iter().map(|(key, values)| setting(key, values, "") + "\n"));
            }
            match pair.and_then(|(key, old)| Some((key, changed.get(key)?, old))) {
                Some((key, values, old)) => {
                    found += usize::from(self.edits[1].iter().any(|(edited, _)| edited == key));
                    out += &setting(key, values, old.trim_start());
                }
                None => out += line,
            }
            out.push('\n');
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
        // Ours starts at zero, wherever the bed does for the machine.
        let bed = resolved.options.planning.job.firmware.origin_um.map(|um| um as f64 / 1000.);
        for (id, (_, place)) in ids.into_iter().zip(&self.parts) {
            if let (Some(object), Some([x, y])) = (plate.get_mut(id), place) {
                object.offset[..2].copy_from_slice(&[x - bed[0], y - bed[1]]);
            }
        }
        Ok(plate)
    }
}

/// The lines of a file that say something.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// The settings that our checks refuse, and why.
fn refusals() -> BTreeMap<&'static str, &'static str> {
    lines(REFUSALS).filter_map(|line| line.split_once('|')).map(|(a, b)| (a.trim(), b.trim())).collect()
}

/// Something for each setting and part.
type Table<'a> = BTreeMap<[&'a str; 2], &'a str>;

fn table<'a>(text: &'static str) -> Table<'a> {
    let columns = |line: &'static str| {
        let mut columns = line.splitn(3, '|').map(str::trim);
        Some(([columns.next()?, columns.next()?], columns.next()?))
    };
    lines(text).filter_map(columns).collect()
}

/// Saves a table with the comments at the beginning of the one that it replaces.
fn save(path: &Path, old: &str, table: &Table) -> Result<()> {
    let comments = old.lines().take_while(|line| line.starts_with('#'));
    let mut text: String = comments.map(|line| format!("{line}\n")).collect();
    text.extend(table.iter().map(|([setting, part], value)| format!("{setting} | {part} | {value}\n")));
    fs::write(path, text).map_err(|e| e.to_string())
}

/// What the X1C export says to a setting and a part. It has no file for a setting that is not there.
fn exports<'a>() -> Table<'a> {
    table(EXPORTS)
}

/// The SHA-256 of the executable block of a listing.
fn digest(listing: &str) -> Result<String> {
    let digest = Sha256::digest(executable(listing)?);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Whether a recorded reference of the corpus is not what `references.txt` has for the part.
pub fn is_another_reference(part: &str, listing: &str) -> Result<bool> {
    let known = table(REFERENCES).get(&[CORPUS, part]).copied().filter(|_| part != OTHER_SINE);
    Ok(known.is_some() && known != Some(&digest(listing)?))
}

/// Whether anyone can get the part with `scripts/fetch-corpus.sh`.
fn is_public(part: &str) -> bool {
    let models = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/studio_parity/models");
    let published = lines(MODELS).any(|line| line.split_whitespace().next() == Some(part));
    published || models.join(part).with_extension("stl").exists()
}

/// The settings in the configuration of a listing.
fn configuration(listing: &str) -> BTreeSet<&str> {
    let block = listing.split_once("; CONFIG_BLOCK_START\n").map_or("", |(_, block)| block);
    let lines = block.lines().take_while(|line| *line != "; CONFIG_BLOCK_END");
    lines.filter_map(|line| line.strip_prefix("; ")?.split_once(" =")).map(|(key, _)| key).collect()
}

/// All settings of presets: those of the corpus, and what a material can have in place of the printer.
fn every_setting() -> BTreeSet<String> {
    let own = OVERRIDES.into_iter().map(|key| format!("filament_{key}"));
    configuration(LISTING).into_iter().map(str::to_owned).chain(own).collect()
}

/// The settings that the import reads of a printer, a process or a material that has all of them.
fn read_by_the_import(vendor: &Vendor) -> Result<BTreeSet<String>> {
    let error = |e: std::io::Error| e.to_string();
    let dir = env::temp_dir().join(format!("studio-names-{}", std::process::id()));
    fs::create_dir_all(dir.join("BBL")).map_err(error)?;
    let mut list = json!({"name":"Bambulab","version":super::PRESETS});
    for (kind, name) in KINDS.into_iter().zip([PRINTER, PROCESS, MATERIAL]) {
        let mut preset: BTreeMap<_, _> = every_setting().into_iter().map(|key| (key, json!("nil"))).collect();
        for line in LISTING.lines() {
            if let Some((key, value)) = line.strip_prefix("; ").and_then(|line| line.split_once(" =")) {
                preset.insert(key.into(), json!(value.trim().trim_matches('"')));
            }
        }
        let mut own = Config::new();
        vendor.collect(kind, name, &mut own)?;
        preset.extend(own.into_iter().map(|(key, values)| (key, json!(values))));
        preset.retain(|key, _| !["inherits", "include"].contains(&key.as_str()));
        preset.insert("name".into(), json!(name));
        // Only then a material has speeds for overhangs.
        preset.insert("override_process_overhang_speed".into(), json!("1"));
        fs::write(dir.join("BBL").join(kind), json!(preset).to_string()).map_err(error)?;
        list[format!("{kind}_list")] = json!([{"name":name,"sub_path":kind}]);
    }
    let manifest = dir.join("BBL.json");
    fs::write(&manifest, list.to_string()).map_err(error)?;
    let r = registry(&manifest)?;
    fs::remove_dir_all(&dir).map_err(error)?;
    let metas = [
        r.printers.values().next().map(|preset| &preset.meta),
        r.processes.values().next().map(|preset| &preset.meta),
        r.materials.values().next().map(|preset| &preset.meta),
    ];
    let [Some(a), Some(b), Some(c)] = metas else {
        return Err(format!("The import has no preset with all settings: {:?}", r.diagnostics));
    };
    let read = |key: &String| match key.ends_with("_gcode") {
        true => TEMPLATES.contains(&format!("\"{key}\"")),
        false => [a, b, c].iter().any(|meta| !meta.unsupported.iter().any(|unread| **unread == **key)),
    };
    Ok(every_setting().into_iter().filter(read).collect())
}

/// Whether the import reads or names each setting of Studio, or else `unread.txt` says why Studio
/// prints the same.
fn unread(read: &BTreeSet<String>) -> Result<()> {
    let named = |key: &str| DECODER.contains(&format!("(\"{key}\", \""));
    let open = |key: &str| !read.contains(key) && !named(key);
    let mut reviewed = BTreeSet::new();
    for line in lines(UNREAD) {
        match line.strip_prefix('[').and_then(|line| line.split_once(']')) {
            Some((reasons, _)) => {
                let mut reasons = reasons.split(", ").filter(|key| !key.is_empty());
                if let Some(key) = reasons.find(|key| open(key)) {
                    return Err(format!("The import neither reads nor names {key}, unlike unread.txt says"));
                }
            }
            None => reviewed.extend(line.split_whitespace().map(str::to_owned)),
        }
    }
    let open: BTreeSet<_> = every_setting().into_iter().filter(|key| open(key)).collect();
    let [missing, needless] =
        [&open - &reviewed, &reviewed - &open].map(|keys| keys.into_iter().collect::<Vec<_>>());
    match missing.is_empty() && needless.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "The import passes over {missing:?} without a word. Name them, or say in unread.txt why Studio prints the same. It needs no {needless:?}"
        )),
    }
}

/// All options of a job, as `settings.txt` names them.
fn options() -> impl Iterator<Item = String> {
    // Its text names the ones that are not numbers.
    let job = format!("{:?}", JobOverrides::default());
    let fields = job.trim_end_matches(" }").split(", ").filter_map(|field| field.strip_suffix(": None"));
    let switch = |field: &str| {
        let known = SWITCHES.iter().find(|(name, _)| *name == field);
        known.map_or(field, |(_, name)| name).to_owned()
    };
    let switches: Vec<_> = fields.map(switch).collect();
    OptionKey::ALL.into_iter().map(|key| format!("{key:?}")).chain(switches)
}

/// What came of one print.
#[derive(Default)]
struct Outcome {
    problems: Vec<String>,
    /// What the X1C export says, unless there is no listing.
    export: Option<String>,
    /// Whether Studio's listing is another one than without the edit.
    changed: bool,
    /// That of Studio's listing.
    digest: Option<String>,
}

impl Outcome {
    fn problem(problem: String) -> Self {
        Self { problems: vec![problem], ..Default::default() }
    }
}

/// Whether our check finds the same reasons as Studio, which are none for a plate that it prints.
/// Another check of ours warns of moves on an area that the head has to keep out of.
fn agrees(report: &Report, studio: &str) -> bool {
    COLLISIONS.iter().all(|(text, is)| {
        let mut ours = report.machine.validation.warnings.iter().filter(|w| is(w.kind));
        ours.clone().any(|w| w.first_move.is_some()) || studio.contains(text) == ours.next().is_some()
    })
}

/// Studio's listings without an edit, by the name of the settings, the presets and the bed.
type Bases = Mutex<BTreeMap<(String, [String; 3], usize), Arc<OnceLock<Result<String>>>>>;

pub struct Sweep<'a> {
    pub corpus: Option<&'a Path>,
    /// `studio-defined`
    pub studio: &'a Path,
    /// Cases of the corpus, or `all` of them, in place of the parts of the slicer's tests.
    pub parts: Option<&'a str>,
    /// Or plates with parts of both.
    pub plates: Option<&'a Path>,
    pub only: Option<&'a str>,
    /// Edits in place of all the presets and those of `settings.txt`.
    pub edits: Option<&'a Path>,
    /// One of the parts for each setting, always the same.
    pub spread: bool,
    /// The first, second, ... of so many shares of the settings.
    pub share: Option<[usize; 2]>,
    /// For settings, parts or plates that nobody has seen before: leave out what Studio refuses,
    /// and do not ask what `exports.txt` says.
    pub explore: bool,
    /// How many prints Studio has to refuse. Otherwise, a reference that fails would look like that.
    pub refused: Option<usize>,
    /// Do not quote G-code.
    pub private: bool,
    /// Where to save the listings that differ, what the export says and the digests of the references.
    pub write: Option<&'a Path>,
}

impl Sweep<'_> {
    fn variations(&self) -> Result<Vec<Variation>> {
        let of = |text: &str| lines(text).map(Variation::edit).collect::<Result<Vec<_>>>();
        let mut out = match self.edits {
            Some(path) => of(&String::from_utf8_lossy(&read(path)?))?,
            None => {
                let edits = of(EDITS)?;
                let manifests = manifests(&edits);
                Self::all(&import(&manifests)?, &Vendor::load(&manifests)?, edits)?
            }
        };
        out.retain(|v| self.only.is_none_or(|list| list.split(',').any(|w| v.name.contains(w))));
        Ok(out)
    }

    /// The presets that Studio has for the printer, and the edits.
    fn all(registry: &Registry, vendor: &Vendor, mut edits: Vec<Variation>) -> Result<Vec<Variation>> {
        let corpus = Variation::preset([PRINTER, PROCESS, MATERIAL]);
        let mut out = vec![Variation { name: STOCK.into(), ..corpus.clone() }, corpus];
        for nozzle in ["0.2", "0.4", "0.6", "0.8"] {
            let printer = format!("Bambu Lab X1 Carbon {nozzle} nozzle");
            let id = Id::new("Bambulab", &printer);
            let job = registry.job_for(&id, None)?;
            let (process, material) = (&job.process.name, &job.materials[job.active_tool].name);
            let processes = vendor.offers("process", &printer)?;
            let materials = vendor.offers("filament", &printer)?;
            let ours: [BTreeSet<_>; 2] = [
                registry.processes_for(&id).map(|id| &*id.name).collect(),
                registry.materials_for(&id).map(|id| &*id.name).collect(),
            ];
            for (theirs, ours) in [&processes, &materials].into_iter().zip(ours) {
                let theirs: BTreeSet<_> = theirs.iter().copied().collect();
                if theirs.is_empty() || theirs != ours {
                    let names: Vec<_> = theirs.symmetric_difference(&ours).collect();
                    return Err(format!("For {printer} Studio offers other presets than we do: {names:?}"));
                }
            }
            let pairs = processes.into_iter().map(|name| [name, material]);
            let pairs = pairs.chain(materials.into_iter().map(|name| [process, name]));
            out.extend(pairs.map(|[a, b]| Variation::preset([&printer, a, b])));
        }
        // The usual ones are there with each process and each material.
        let mut names = BTreeSet::new();
        out.retain(|v| names.insert((v.presets.clone(), v.name.clone())));
        Self::options(&edits)?;
        let imported = edits.iter().map(|v| v.imported(vendor)).collect::<Result<Vec<_>>>()?;
        edits.extend(imported.into_iter().flatten());
        Self::settings(vendor, &out, &edits)?;
        out.append(&mut edits);
        if let Some(twice) =
            out.iter().skip(names.len()).find(|v| !names.insert((v.presets.clone(), v.name.clone())))
        {
            return Err(format!(
                "settings.txt has {} twice, or it is the imported half of another edit",
                twice.name
            ));
        }
        let named = refusals().into_keys().chain(exports().into_keys().map(|[setting, _]| setting));
        match named.into_iter().find(|name| !out.iter().any(|v| v.name == *name)) {
            Some(name) => Err(format!("refused.txt or exports.txt has {name}, which is not compared")),
            None => Ok(out),
        }
    }

    /// Whether each option that Studio has is in an edit that we print, and each plate.
    fn options(edits: &[Variation]) -> Result<()> {
        let refusals = refusals();
        let compared: Vec<_> = edits.iter().filter(|v| !refusals.contains_key(v.name.as_str())).collect();
        let has =
            |edit: &dyn Fn(&(String, String)) -> bool| compared.iter().any(|v| v.edits[0].iter().any(edit));
        for option in options() {
            let edited = has(&|(name, _)| *name == option);
            if edited == OWN.contains(&option.as_str()) {
                let what =
                    if edited { "an edit, but is among our own ones" } else { "no edit that we print" };
                return Err(format!("{option} has {what}, see settings.txt"));
            }
        }
        let mut plates = BedSurface::ALL.into_iter().map(BedSurface::label).filter(|label| *label != PLATE.1);
        match plates.find(|label| !has(&|(name, value)| name == "Plate" && value == label)) {
            Some(label) => Err(format!("Plate={label} is missing in settings.txt")),
            None => Ok(()),
        }
    }

    /// Whether each setting that the import reads has several values, in presets or in edits of them.
    fn settings(vendor: &Vendor, presets: &[Variation], edits: &[Variation]) -> Result<()> {
        let names: BTreeSet<_> = presets.iter().flat_map(|v| KINDS.into_iter().zip(&v.presets)).collect();
        let mut values = BTreeMap::<_, BTreeSet<_>>::new();
        for (kind, name) in names {
            for (key, value) in vendor.preset(kind, name)? {
                values.entry(key).or_default().insert(value);
            }
        }
        let mut varied: BTreeSet<_> =
            values.iter().filter(|(_, v)| v.len() > 1).map(|(key, _)| key.as_str()).collect();
        let imported = edits.iter().filter(|v| v.edits[0].is_empty());
        varied.extend(imported.flat_map(|v| &v.edits[1]).map(|(key, _)| key.as_str()));
        let read = read_by_the_import(vendor)?;
        unread(&read)?;
        let names: BTreeSet<_> = read.iter().map(String::as_str).collect();
        let fixed = BTreeSet::from(FIXED);
        let [missing, needless] = [&(&names - &varied) - &fixed, &fixed - &(&names - &varied)]
            .map(|keys| keys.into_iter().collect::<Vec<_>>());
        match missing.is_empty() && needless.is_empty() {
            true => Ok(()),
            false => Err(format!(
                "No edit in settings.txt varies {missing:?}, which the import reads. FIXED needs no {needless:?}"
            )),
        }
    }

    fn beds(&self) -> Result<Vec<Bed>> {
        let cases = self.corpus.unwrap_or(Path::new("CORPUS")).join("cases");
        let case = |name: &str| cases.join(name).join("part.stl");
        let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("../slicer/tests/studio");
        let own = |name: &str| tests.join(name).with_extension("stl");
        if let Some(path) = self.plates {
            let find =
                |name: &str| Some(own(name)).filter(|part| part.exists()).unwrap_or_else(|| case(name));
            let text = String::from_utf8_lossy(&read(path)?).into_owned();
            return lines(&text).map(|line| Bed::read(line, find)).collect();
        }
        let one = |name: &str, part| Bed { name: name.into(), parts: vec![(part, None)] };
        Ok(match self.parts {
            Some("all") => {
                let mut beds = Vec::new();
                for entry in fs::read_dir(&cases).map_err(|e| format!("{} · {e}", cases.display()))? {
                    let name = entry.map_err(|e| e.to_string())?.file_name();
                    let name = name.to_str().ok_or("Unnamed case")?;
                    beds.push(one(name, case(name)));
                }
                beds.sort_by(|a, b| a.name.cmp(&b.name));
                beds
            }
            Some(names) => names.split(',').map(|name| one(name, case(name))).collect(),
            None => ["joint", "sparse", "shelf", "collar", "plate", "post"]
                .map(|name| one(name, own(name)))
                .into(),
        })
    }

    /// What is different, if anything.
    fn compare(
        &self,
        registry: &Registry,
        v: &Variation,
        bed: &Bed,
        theirs: &str,
        out: &Path,
    ) -> Result<Outcome> {
        let mut outcome = self.slice(registry, &v.job(registry)?, None, bed, theirs, out)?;
        // The same options once more, but only for the objects.
        if let Some(local) = v.local(registry)?.filter(|_| outcome.problems.is_empty()) {
            let objects = self.slice(registry, &v.base().job(registry)?, Some(local), bed, theirs, out)?;
            outcome.problems.extend(
                objects.problems.into_iter().map(|problem| format!("for the object alone: {problem}")),
            );
            if objects.export.is_some_and(|export| export.starts_with(EXPORTED)) {
                outcome.problems.push("for the object alone: exported".into());
            }
        }
        Ok(outcome)
    }

    fn slice(
        &self,
        registry: &Registry,
        job: &Job,
        local: Option<Overrides>,
        bed: &Bed,
        theirs: &str,
        out: &Path,
    ) -> Result<Outcome> {
        let plate = bed.plate(&registry.resolve(job)?)?;
        let locals: HashMap<_, _> =
            plate.objects().iter().filter_map(|object| Some((object.id, local?))).collect();
        let cancel = AtomicBool::new(false);
        let Preview { report, file } =
            slice_preview(&Slicer::default(), registry, job, &plate, None, &locals, &cancel)?;
        let refusals = &report.gcode.diagnostics;
        if !refusals.is_empty() {
            return Ok(Outcome::problem(format!("{REFUSED}{}", refusals.join(" · "))));
        }
        let mut problems = Vec::new();
        if !agrees(&report, "") {
            problems.push("only our check says that the head or the rods could hit something".into());
        }
        if report.plan.studio.is_none() {
            problems.push("not Studio's order".into());
        }
        // Studio, too, stays below the end of the purge line with some settings.
        let known = "Approach does not clear the end of the purge procedure";
        let issues = &report.checks().ok_or("Missing replay")?.issues;
        for issue in issues.iter().filter(|i| i.severity == Severity::Error && i.message != known) {
            let line = report.gcode.line(issue.line).filter(|_| !self.private).unwrap_or("…");
            problems.push(format!("{} at line {} ×{}: `{line}`", issue.message, issue.line + 1, issue.count));
        }
        let (ours, theirs) = (executable(report.gcode.as_str())?, executable(theirs)?);
        if ours != theirs {
            problems.push(super::difference(ours, theirs, !self.private));
            if self.write.is_some() {
                for (side, text) in [("ours", ours), ("studio", theirs)] {
                    fs::write(out.with_extension(side), text).map_err(|e| e.to_string())?;
                }
            }
        }
        let export = match file {
            Ok(file) => {
                let path = out.with_extension("x1c.gcode");
                file.save(&path)?;
                let saved = String::from_utf8(read(&path)?).map_err(|e| e.to_string())?;
                fs::remove_file(&path).map_err(|e| e.to_string())?;
                let saved = executable(&saved)?;
                if saved != theirs {
                    problems
                        .push(format!("exported file: {}", super::difference(saved, theirs, !self.private)));
                }
                file.warning.map_or(EXPORTED.into(), |warning| format!("{EXPORTED} · {warning}"))
            }
            Err(reason) => reason,
        };
        Ok(Outcome { problems, export: Some(export), ..Default::default() })
    }

    /// A plate that Studio does not print. Our check has to say the same if that is because its objects
    /// could not be printed one after another. The check does not need a listing of Studio.
    fn unprintable(&self, registry: &Registry, v: &Variation, bed: &Bed, why: String) -> Result<Outcome> {
        let job = v.job(registry)?;
        let resolved = registry.resolve(&job)?;
        let by_object = resolved.options.planning.sequence == Sequence::ByObject && bed.parts.len() > 1;
        let collision = COLLISIONS.iter().any(|(text, _)| why.contains(text));
        if !(by_object && collision && why.starts_with(UNPRINTABLE)) {
            return Ok(Outcome::problem(why));
        }
        let plate = bed.plate(&resolved)?;
        let cancel = AtomicBool::new(false);
        let slicer = Slicer::default();
        let Preview { report, .. } =
            slice_preview(&slicer, registry, &job, &plate, None, &HashMap::new(), &cancel)?;
        Ok(Outcome::problem(if agrees(&report, &why) {
            why
        } else {
            let ours = report.machine.validation.warnings.iter().map(|w| w.kind).collect::<Vec<_>>();
            format!("our check says {ours:?}, unlike {why}")
        }))
    }

    /// Studio's listing, and whether an edit changes the executable part of it.
    fn studio(
        &self,
        vendor: &Vendor,
        bases: &Bases,
        v: &Variation,
        (p, bed): (usize, &Bed),
        out: &Path,
    ) -> Result<(String, bool)> {
        let print = |v: &Variation| {
            let [settings, gcode] = &["settings", "gcode"].map(|extension| out.with_extension(extension));
            fs::write(settings, v.listing(vendor)?).map_err(|e| e.to_string())?;
            let listing = self.print(settings, bed, gcode);
            fs::remove_file(settings).map_err(|e| e.to_string())?;
            listing
        };
        let listing = print(v)?;
        if v.edits[1].is_empty() {
            return Ok((listing, true));
        }
        let base = v.base();
        let without =
            bases.lock().unwrap().entry((base.name.clone(), base.presets.clone(), p)).or_default().clone();
        let without = without.get_or_init(|| print(&base)).as_ref().map_err(Clone::clone)?;
        let changed = executable(&listing)? != executable(without)?;
        Ok((listing, changed))
    }

    fn print(&self, settings: &Path, bed: &Bed, gcode: &Path) -> Result<String> {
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
        let listing = super::listing(gcode)?;
        fs::remove_file(gcode).map_err(|e| e.to_string())?;
        let mut new = configuration(&listing);
        new.retain(|key| !configuration(LISTING).contains(key));
        if !new.is_empty() {
            return Err(format!("corpus.gcode does not have {new:?}, which this Studio has"));
        }
        Ok(listing)
    }

    /// Which setting to print with which plate.
    fn jobs(&self, variations: &[Variation], beds: usize) -> Vec<(usize, usize)> {
        // By its name, so that other settings do not change it.
        let part = |v: &Variation| {
            let hash = v.name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
            });
            (hash % beds as u64) as usize
        };
        let [share, of] = self.share.unwrap_or([1, 1]);
        let settings = variations.iter().enumerate().skip(share - 1).step_by(of);
        let plates = |v| (0..beds).filter(move |p| !self.spread || *p == part(v));
        settings.flat_map(|(i, v)| plates(v).map(move |p| (i, p))).collect()
    }

    pub fn run(&self) -> Result<()> {
        let variations = self.variations()?;
        let presets = env::temp_dir().join(format!("studio-presets-{}", std::process::id()));
        let imported: Vec<_> =
            variations.iter().filter(|v| v.edits[0].is_empty() && !v.edits[1].is_empty()).cloned().collect();
        let installed = manifests(&variations);
        let edited = installed.iter().map(|manifest| Vendor::edited(manifest, &imported, &presets));
        let edited = edited.collect::<Result<Vec<_>>>()?;
        let (registry, vendor) = (import(&edited)?, Vendor::load(&edited)?);
        fs::remove_dir_all(&presets).map_err(|e| e.to_string())?;
        let beds = self.beds()?;
        let own = env::temp_dir().join(format!("studio-settings-{}", std::process::id()));
        let dir = self.write.unwrap_or(&own);
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let jobs = self.jobs(&variations, beds.len());
        let (next, bases, results) = (AtomicUsize::new(0), Bases::default(), Mutex::new(BTreeMap::new()));
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
        let work = || {
            while let Some(&(v, p)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                let (variation, bed) = (&variations[v], &beds[p]);
                let out = dir.join(format!("{v:03}-{p}"));
                let outcome =
                    self.studio(&vendor, &bases, variation, (p, bed), &out).map(|(theirs, changed)| {
                        let outcome = self.compare(&registry, variation, bed, &theirs, &out);
                        let outcome = outcome.unwrap_or_else(|e| Outcome::problem(format!("failed: {e}")));
                        Outcome { changed, digest: digest(&theirs).ok(), ..outcome }
                    });
                let outcome = outcome.unwrap_or_else(|why| {
                    let outcome = self.unprintable(&registry, variation, bed, why);
                    outcome.unwrap_or_else(|e| Outcome::problem(format!("failed: {e}")))
                });
                results.lock().unwrap().insert((v, p), outcome);
            }
        };
        // A thread for each print. In one pool all of them would wait while a part gets its seams.
        let pool = || rayon::ThreadPoolBuilder::new().num_threads(1).build().map_err(|e| e.to_string());
        let pools = (0..workers).map(|_| pool()).collect::<Result<Vec<_>>>()?;
        std::thread::scope(|scope| {
            for pool in &pools {
                scope.spawn(|| pool.install(work));
            }
        });
        if self.write.is_none() {
            fs::remove_dir_all(&own).map_err(|e| e.to_string())?;
        }
        let results = results.into_inner().unwrap();
        if self.report(&variations, &beds, &results)? {
            Ok(())
        } else {
            Err("Some settings do not match".into())
        }
    }

    /// Prints what differs. Whether everything is as expected.
    fn report(
        &self,
        variations: &[Variation],
        beds: &[Bed],
        results: &BTreeMap<(usize, usize), Outcome>,
    ) -> Result<bool> {
        let unprintable = |outcome: &Outcome| outcome.problems.iter().any(|p| p.starts_with(UNPRINTABLE));
        let refusals = refusals();
        // The parts of the tests are there to show every option. Another part need not.
        let tests = !self.explore && !self.spread && self.parts.is_none() && self.plates.is_none();
        let [mut equal, mut refused, mut compared, mut unknown, mut wrong] = [0; 5];
        for (v, variation) in variations.iter().enumerate() {
            let prints: Vec<_> =
                results.range((v, 0)..(v + 1, 0)).map(|(&(_, p), outcome)| (p, outcome)).collect();
            if prints.is_empty() {
                continue;
            }
            // A setting that Studio refuses on every plate says nothing about ours.
            if self.explore && prints.iter().all(|(_, outcome)| unprintable(outcome)) {
                unknown += 1;
                continue;
            }
            compared += 1;
            let expected = refusals.get(variation.name.as_str()).map(|reason| format!("{REFUSED}{reason}"));
            let mut differs = false;
            for (p, outcome) in prints.iter().filter(|(_, outcome)| !(self.explore && unprintable(outcome))) {
                let mut problems = outcome.problems.clone();
                if let Some(expected) = &expected {
                    match problems.iter().position(|problem| problem == expected) {
                        Some(known) => drop(problems.remove(known)),
                        None => problems.push(format!("not {expected}, unlike in refused.txt")),
                    }
                }
                if !problems.is_empty() {
                    differs = true;
                    println!("{v:03}-{p} {} · {} · {}", variation.name, beds[*p].name, problems.join(" · "));
                }
            }
            if tests && !differs && prints.iter().all(|(_, outcome)| !outcome.changed) {
                differs = true;
                println!("{v:03} {} · changes nothing in Bambu Studio's listings", variation.name);
            }
            refused += usize::from(expected.is_some());
            wrong += usize::from(differs);
            equal += usize::from(!differs && expected.is_none());
        }
        println!(
            "{equal} of {compared} settings equal Bambu Studio byte for byte in {} prints; our checks refuse {refused}",
            results.len()
        );
        let mut reasons = BTreeMap::<_, usize>::new();
        for problem in results.values().flat_map(|o| &o.problems).filter(|p| p.starts_with(UNPRINTABLE)) {
            *reasons.entry(&problem[UNPRINTABLE.len()..]).or_default() += 1;
        }
        let prints: usize = reasons.values().sum();
        if !reasons.is_empty() {
            println!("Bambu Studio refuses {prints} prints, and {unknown} settings on every plate:");
            reasons.iter().for_each(|(reason, prints)| println!("  {prints} × {reason}"));
        }
        if let Some(known) = self.refused.filter(|&known| known != prints) {
            println!("Bambu Studio has to refuse {known} prints");
            wrong += 1;
        }
        let exports = self.exports(variations, beds, results)?;
        let references = self.references(variations, beds, results)?;
        Ok(wrong == 0 && equal > 0 && exports && references)
    }

    /// Whether the reference program still writes what `references.txt` has for the public parts.
    fn references(
        &self,
        variations: &[Variation],
        beds: &[Bed],
        results: &BTreeMap<(usize, usize), Outcome>,
    ) -> Result<bool> {
        if self.explore || self.plates.is_some() || !REFERENCES_ARE_FROM_HERE {
            return Ok(true);
        }
        let (mut table, mut checked, mut other) = (table(REFERENCES), 0, Vec::new());
        for ((v, p), outcome) in results {
            let key @ [setting, part] = [variations[*v].name.as_str(), beds[*p].name.as_str()];
            // Without a listing it has failed already.
            let Some(digest) = &outcome.digest else { continue };
            if ![STOCK, CORPUS].contains(&setting) || !is_public(part) {
                continue;
            }
            checked += 1;
            if table.insert(key, digest) != Some(digest) {
                other.push(format!("{setting} | {part} | {digest}"));
            }
        }
        if checked > 0 {
            println!("{} of {checked} listings of Bambu Studio are those of references.txt", checked - other.len());
        }
        if !other.is_empty() {
            println!("The program for the comparison has changed what it writes, or this file is not complete.");
            println!("If it still is Bambu Studio, as that file says, these are its new lines:");
            other.iter().for_each(|line| println!("{line}"));
        }
        if let Some(dir) = self.write {
            save(&dir.join("references.txt"), REFERENCES, &table)?;
        }
        Ok(other.is_empty())
    }

    /// Whether the X1C export makes of each print what `exports.txt` says.
    fn exports(
        &self,
        variations: &[Variation],
        beds: &[Bed],
        results: &BTreeMap<(usize, usize), Outcome>,
    ) -> Result<bool> {
        let exported =
            |outcome: &Outcome| outcome.export.as_ref().is_some_and(|export| export.starts_with(EXPORTED));
        let files = results.values().filter(|outcome| exported(outcome)).count();
        println!("{files} prints have a file for the X1C, each equal to Bambu Studio's unless named above");
        if self.explore {
            return Ok(true);
        }
        let (mut table, mut same) = (exports(), true);
        let name = |v: usize| variations[v].name.as_str();
        // The other ones have no file, like several parts on a plate.
        let mut listed: BTreeSet<_> =
            results.iter().filter(|(_, o)| exported(o)).map(|((v, _), _)| name(*v)).collect();
        if self.plates.is_none() {
            listed.extend(table.keys().map(|[setting, _]| *setting));
        }
        for ((v, p), outcome) in results.iter().filter(|((v, _), _)| listed.contains(name(*v))) {
            let key @ [setting, part] = [name(*v), beds[*p].name.as_str()];
            let expected = table.get(&key).copied();
            let export = outcome.export.as_deref().unwrap_or("no listing");
            if expected != Some(export) {
                same = false;
                println!(
                    "X1C export of {part} with {setting}: `{export}`, in exports.txt `{}`",
                    expected.unwrap_or_default()
                );
                table.insert(key, export);
            }
        }
        if let Some(dir) = self.write {
            save(&dir.join("exports.txt"), EXPORTS, &table)?;
        }
        Ok(same)
    }
}
