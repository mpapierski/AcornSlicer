//! Read unpacked Bambu Studio and OrcaSlicer vendor bundles locally. No
//! network, template evaluation, writes to the source, or vendor runtime.
mod decode;
use super::*;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

type Raw = HashMap<String, Value>;
type Fields<'a> = BTreeMap<&'a str, (&'a str, &'a Value)>;

fn read(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{} · {e}", path.display()))?;
    serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
        .map_err(|e| format!("{} · {e}", path.display()))
}

fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::Array(values) => values.iter().flat_map(strings).collect(),
        Value::String(s) => vec![s.clone()],
        Value::Number(_) | Value::Bool(_) => vec![v.to_string()],
        _ => vec![],
    }
}

fn flatten<'a>(
    raw: &'a Raw,
    name: &str,
    stack: &mut Vec<&'a str>,
    fields: &mut Fields<'a>,
) -> Result<(), String> {
    let (name, doc) = raw
        .get_key_value(name)
        .ok_or_else(|| format!("Missing parent or include {name}"))?;
    if stack.contains(&name.as_str()) || stack.len() >= 64 {
        return Err(format!("Cyclic or too deep inheritance through {name}"));
    }
    stack.push(name);
    // The local document wins over includes, and includes win over the
    // inherited base. Retain the defining document for each field.
    for key in ["inherits", "include"] {
        for parent in strings(&doc[key]).into_iter().filter(|s| !s.is_empty()) {
            flatten(raw, &parent, stack, fields)?;
        }
    }
    for (field, value) in doc.as_object().ok_or("Expected a JSON object")? {
        fields.insert(field, (name, value));
    }
    stack.pop();
    Ok(())
}

impl Registry {
    /// Start with the built-in profiles, which need no installation of a vendor.
    pub fn local() -> Self {
        let mut registry = Self::native();
        let paths = match std::env::var_os("SLICER_PROFILE_PATH") {
            Some(paths) => std::env::split_paths(&paths).collect(),
            None => ["BambuStudio", "OrcaSlicer"]
                .map(|app| PathBuf::from(format!("/Applications/{app}.app/Contents/Resources/profiles")))
                .into_iter()
                .filter(|path| path.is_dir())
                .collect::<Vec<_>>(),
        };
        for path in paths {
            if let Err(message) = registry.load_path(&path) {
                registry.diagnostics.push(message);
            }
        }
        registry
    }

    /// Accept a vendor manifest or a directory of manifests. Ignore
    /// archives and unrelated files, collecting recoverable errors by preset.
    pub fn load_path(&mut self, path: &Path) -> Result<(), String> {
        if !path.is_dir() {
            return self.import_manifest(path);
        }
        let mut manifests: Vec<_> = std::fs::read_dir(path)
            .map_err(|e| e.to_string())?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|ext| ext == "json") && p.with_extension("").is_dir())
            .collect();
        manifests.sort();
        for path in manifests {
            if let Err(message) = self.import_manifest(&path) {
                self.diagnostics.push(message);
            }
        }
        Ok(())
    }

    pub fn import_manifest(&mut self, manifest: &Path) -> Result<(), String> {
        let doc = read(manifest)?;
        let base = manifest
            .with_extension("")
            .canonicalize()
            .map_err(|e| format!("{} · {e}", manifest.display()))?;
        let vendor = doc["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| manifest.file_stem()?.to_str())
            .ok_or("Missing vendor name")?;
        if self.printers.keys().any(|id| &*id.vendor == vendor) {
            return Err(format!(
                "Skipped duplicate vendor {vendor} in {}",
                manifest.display()
            ));
        }
        let version: Arc<str> = doc["version"].as_str().unwrap_or("unknown").into();
        if !doc["machine_list"].is_array() {
            return Err(format!("Missing machine_list in {}", manifest.display()));
        }
        let mut models = BTreeMap::new();
        for kind in ["machine_model", "machine", "process", "filament"] {
            let Some(entries) = doc[format!("{kind}_list")].as_array() else {
                continue;
            };
            let mut raw = Raw::new();
            for entry in entries {
                let Some(sub) = entry["sub_path"].as_str() else {
                    self.diagnostics.push(format!("{vendor} · missing {kind} path"));
                    continue;
                };
                let rel = Path::new(sub);
                if rel.components().any(|part| !matches!(part, Component::Normal(_)))
                    || !base.join(rel).canonicalize().is_ok_and(|p| p.starts_with(&base))
                {
                    self.diagnostics
                        .push(format!("{vendor} · missing or invalid path {sub}"));
                    continue;
                }
                let item = match read(&base.join(rel)) {
                    Ok(mut item) => {
                        bring_up_to_date(&mut item);
                        item
                    }
                    Err(e) => {
                        self.diagnostics.push(e);
                        continue;
                    }
                };
                let Some(name) = item["name"]
                    .as_str()
                    .or(entry["name"].as_str())
                    .map(str::to_owned)
                else {
                    self.diagnostics.push(format!("{vendor} · missing name in {sub}"));
                    continue;
                };
                if raw.contains_key(&name) {
                    self.diagnostics
                        .push(format!("{vendor} · duplicate {kind} {name}"));
                    continue;
                }
                raw.insert(name, item);
            }
            if kind == "machine_model" {
                for (name, doc) in raw {
                    if let Some(id) = doc["model_id"].as_str().filter(|s| !s.is_empty()) {
                        models.insert(name, id.to_owned());
                    }
                }
                continue;
            }
            for name in raw.keys().collect::<BTreeSet<_>>() {
                let visible = &raw[name]["instantiation"];
                if visible == false || visible == "false" || visible == "0" {
                    continue;
                }
                let id = Id::new(vendor, name);
                let mut fields = Fields::new();
                let result = flatten(&raw, name, &mut Vec::new(), &mut fields).and_then(|_| {
                    let mut reader = Reader::new(vendor, version.clone(), fields);
                    match kind {
                        "machine" => {
                            let mut data = reader.printer(name)?;
                            if let Some(id) = models.get(&data.machine.model) {
                                data.machine.model_id = Some(id.clone());
                            }
                            self.printers.insert(id, reader.preset(data));
                        }
                        "filament" => {
                            let data = reader.material()?;
                            self.materials.insert(id, reader.preset(data));
                        }
                        _ => {
                            let data = reader.process()?;
                            self.processes.insert(id, reader.preset(data));
                        }
                    }
                    Ok(())
                });
                if let Err(message) = result {
                    self.diagnostics.push(format!("{vendor} · {name} · {message}"));
                }
            }
        }
        Ok(())
    }
}

/// Other names that `PrintConfigDef::handle_legacy()` knows. OrcaSlicer still has some of them.
const RENAMED: [(&str, &str); 6] = [
    ("bottom_solid_infill_flow_ratio", "initial_layer_flow_ratio"),
    ("bridge_fan_speed", "overhang_fan_speed"),
    ("cooling", "slow_down_for_layer_cooling"),
    ("infill_anchor", "sparse_infill_anchor"),
    ("infill_anchor_max", "sparse_infill_anchor_max"),
    ("wall_infill_order", "wall_sequence"),
];

/// Settings that it passes over if an old file has a percentage.
const NO_PERCENTAGES: [&str; 5] = [
    "initial_layer_print_height",
    "initial_layer_speed",
    "internal_solid_infill_speed",
    "outer_wall_speed",
    "top_surface_speed",
];

/// Gives the settings of a preset's file their names and values of today, as
/// `ConfigBase::load_from_json()` does before they go over those of the parents.
pub fn bring_up_to_date(preset: &mut Value) {
    let Some(fields) = preset.as_object_mut() else { return };
    for key in NO_PERCENTAGES {
        if fields.get(key).and_then(Value::as_str).is_some_and(|text| text.contains('%')) {
            fields.remove(key);
        }
    }
    // What these two say counts more than the setting of today in the same file.
    if let Some(Value::String(order)) = fields.get_mut("wall_infill_order") {
        let infill_first = order.starts_with("infill/");
        *order = order.trim_start_matches("infill/").trim_end_matches("/infill").into();
        if infill_first {
            fields.insert("is_infill_first".into(), "1".into());
        }
    }
    if let Some(Value::String(switch)) = fields.remove("reduce_infill_retraction")
        && ["0", "false"].contains(&&*switch)
    {
        fields.insert("reduce_infill_retraction_mode".into(), "Disabled".into());
    }
    for (old, new) in RENAMED {
        // Studio reads a file in the order of the alphabet, where all new names come later.
        if let Some(value) = fields.remove(old) {
            fields.entry(new).or_insert(value);
        }
    }
}

struct Reader<'a> {
    vendor: &'a str,
    fields: Fields<'a>,
    used: HashSet<&'static str>,
    meta: Metadata,
}

impl<'a> Reader<'a> {
    fn new(vendor: &'a str, version: Arc<str>, fields: Fields<'a>) -> Self {
        let mut r = Self {
            vendor,
            fields,
            used: HashSet::from([
                "name",
                "inherits",
                "include",
                "instantiation",
                "version",
                "from",
                "type",
                "setting_id",
                "description",
            ]),
            meta: Metadata {
                version,
                ..Default::default()
            },
        };
        r.meta.compatible_printers = r.ids("compatible_printers");
        for key in ["compatible_printers_condition", "compatible_prints_condition"] {
            if r.fields
                .get(key)
                .is_some_and(|(_, v)| v.as_str().is_some_and(|s| !s.is_empty()))
            {
                r.meta.diagnostics.push(format!("{UNEVALUATED} · {key}"));
            }
        }
        for (&key, &(origin, v)) in &r.fields {
            if key.ends_with("gcode") || key.ends_with("_g_code") {
                let body = strings(v).join("\n");
                if !body.is_empty() {
                    r.meta.procedures.insert(key.into(), body.into());
                    r.meta.procedure_origins.insert(key.into(), origin.into());
                }
            }
        }
        // Explicit allowlist. Do not turn arbitrary vendor JSON into variables.
        for key in [
            "curr_bed_type",
            "prime_volume_mode",
            "support_air_filtration",
            "timelapse_type",
            "scan_first_layer",
            "cooling_filter_enabled",
        ] {
            let Some(&(origin, raw)) = r.fields.get(key) else {
                continue;
            };
            let values = strings(raw);
            let [value] = values.as_slice() else { continue };
            let typed = match key {
                "curr_bed_type" | "prime_volume_mode" if !value.is_empty() => {
                    Some(gcode_template::Value::from(value.as_str()))
                }
                "timelapse_type" => match value.as_str() {
                    "0" | "Traditional" => Some(gcode_template::Value::Int(0)),
                    "1" | "Smooth" => Some(gcode_template::Value::Int(1)),
                    _ => None,
                },
                "scan_first_layer" | "cooling_filter_enabled" | "support_air_filtration" => {
                    match value.as_str() {
                        "1" | "true" => Some(gcode_template::Value::Bool(true)),
                        "0" | "false" => Some(gcode_template::Value::Bool(false)),
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some(value) = typed {
                r.meta.template_fields.insert(key, (value, origin.into()));
                r.used.insert(key);
            }
        }
        r
    }
    fn preset<T>(mut self, data: T) -> Preset<T> {
        self.meta.unsupported = self
            .fields
            .keys()
            .filter(|&&key| !self.used.contains(key) && !self.meta.procedures.contains_key(key))
            .map(|&s| Arc::from(s))
            .collect();
        Preset {
            data,
            meta: self.meta,
        }
    }
    fn values(&mut self, key: &'static str) -> Vec<String> {
        self.used.insert(key);
        self.fields.get(key).map(|(_, v)| strings(v)).unwrap_or_default()
    }
    fn ids(&mut self, key: &'static str) -> Vec<Id> {
        self.values(key)
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(|s| Id::new(self.vendor, &s))
            .collect()
    }
    fn text(&mut self, key: &'static str, index: usize) -> Option<String> {
        self.used.insert(key);
        self.raw(key, index)
    }
    /// Lists with one value have it for all extruders.
    fn raw(&self, key: &str, index: usize) -> Option<String> {
        let mut values = strings(self.fields.get(key)?.1);
        let index = if values.len() == 1 { 0 } else { index };
        (index < values.len()).then(|| values.swap_remove(index))
    }
    /// Several extruders may have the same value.
    fn note(&mut self, message: String) {
        if !self.meta.diagnostics.contains(&message) {
            self.meta.diagnostics.push(message);
        }
    }
    fn flag(&mut self, key: &'static str) -> Option<bool> {
        match self.text(key, 0)?.as_str() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        }
    }
    /// The preset that defines a value, which can be one that this one inherits from.
    fn source(&self, key: &str) -> Arc<str> {
        self.fields.get(key).map_or("Slicer default", |(name, _)| name).into()
    }
    fn origin(&mut self, field: OptionKey, key: &str) {
        let source = self.source(key);
        self.meta.origins.insert(field, source);
    }
    fn switch_origins<const N: usize>(&mut self, switches: [(Switch, &str); N]) {
        self.meta.switch_origins = switches.map(|(switch, key)| (switch, self.source(key))).into();
    }
    /// Malformed optional template inputs must not invalidate an otherwise
    /// usable preset. Keep absent values distinct from an explicit zero.
    fn optional_setting<T: std::str::FromStr>(
        &mut self,
        key: &'static str,
        index: usize,
        valid: impl FnOnce(&T) -> bool,
    ) -> Option<Sourced<T>> {
        let raw = self.text(key, index)?;
        if raw == "nil" || raw.is_empty() {
            return None;
        }
        let Some(value) = raw.parse::<T>().ok().filter(valid) else {
            self.meta.diagnostics.push(format!("Invalid {key} · {raw}"));
            return None;
        };
        Some(Sourced {
            value,
            origin: self.fields[key].0.into(),
        })
    }
    fn scaled(&mut self, key: &'static str, index: usize, scale: f64) -> Result<Option<f64>, String> {
        let Some(s) = self.text(key, index).filter(|s| s != "nil" && !s.is_empty()) else {
            return Ok(None);
        };
        let n = s.trim_end_matches('%').parse::<f64>().unwrap_or(f64::NAN) * scale;
        if !(0.0..=u32::MAX as f64).contains(&n) {
            return Err(format!("Invalid {key} · {s}"));
        }
        Ok(Some(n))
    }
    /// How many `1 / scale` the value has. A finer value is rounded, with a message.
    fn number(&mut self, key: &'static str, index: usize, scale: f64) -> Result<Option<u32>, String> {
        let Some(n) = self.scaled(key, index, scale)? else {
            return Ok(None);
        };
        let whole = n.round();
        if (n - whole).abs() > 1e-6 {
            let value = self.raw(key, index).unwrap_or_default();
            let percent = if value.ends_with('%') { "%" } else { "" };
            self.note(format!("Rounded {key} · {value} to {}{percent}", whole / scale));
        }
        Ok(Some(whole as u32))
    }
    /// Of settings that Studio itself rounds before it uses them.
    fn rounded(&mut self, key: &'static str, index: usize) -> Result<Option<u32>, String> {
        Ok(self.scaled(key, index, 1.)?.map(|n| n.round() as u32))
    }
    /// Of settings that are whole numbers in Studio, which drops the rest.
    fn integer(&mut self, key: &'static str, index: usize) -> Result<Option<u32>, String> {
        if self.vendor != "Bambulab" {
            return self.number(key, index, 1.);
        }
        Ok(self.scaled(key, index, 1.)?.map(|n| n as u32))
    }
    /// In milliseconds. Studio has whole seconds.
    fn layer_time(&mut self, key: &'static str) -> Result<Option<u32>, String> {
        if self.vendor != "Bambulab" {
            return self.number(key, 0, 1000.);
        }
        Ok(self.integer(key, 0)?.map(|seconds| seconds.saturating_mul(1000)))
    }
    fn speed(&mut self, key: &'static str, index: usize) -> Result<Option<Speed>, String> {
        Ok(self.number(key, index, 1000.)?.map(Speed::from_thousandths))
    }
    fn positive_speed(&mut self, key: &'static str, index: usize, default: Speed) -> Result<Speed, String> {
        match self.speed(key, index)? {
            Some(Speed::ZERO) => Err(format!("Expected positive {key}")),
            speed => Ok(speed.unwrap_or(default)),
        }
    }
    fn speed_or_percent(
        &mut self,
        key: &'static str,
        index: usize,
    ) -> Result<Option<SpeedOrPercent>, String> {
        Ok(if self.text(key, index).is_some_and(|value| value.ends_with('%')) {
            self.number(key, index, 100.)?.map(SpeedOrPercent::Percent)
        } else {
            self.speed(key, index)?.map(SpeedOrPercent::Absolute)
        })
    }
    /// Zero is as fast as the filament flows, and a missing key follows other paths.
    fn own_speed(&mut self, key: &'static str, index: usize) -> Result<OwnSpeed, String> {
        Ok(match self.speed(key, index)? {
            None => OwnSpeed::Shared,
            Some(Speed::ZERO) => OwnSpeed::FlowLimit,
            Some(speed) => OwnSpeed::At(speed),
        })
    }
    fn positive(
        &mut self,
        key: &'static str,
        index: usize,
        scale: f64,
        default: u32,
    ) -> Result<u32, String> {
        let n = self.number(key, index, scale)?.unwrap_or(default);
        if n == 0 {
            return Err(format!("Expected positive {key}"));
        }
        Ok(n)
    }
}
