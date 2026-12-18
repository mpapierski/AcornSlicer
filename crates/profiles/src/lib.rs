//! Profile identities, inheritance and UI metadata end here. Only resolved
//! numeric values, physical regions and process choices enter the slice DAG.
mod import;
mod native;
mod resolve;
mod settings;

use mesh::SliceSettings;
pub use resolve::{Job, JobOverrides, Resolved};
pub use settings::{OptionKey, PrintOptions};
use slicer::{ExtrusionSettings, LineWidths, RetractionSettings, Ring, Seam, Strength};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Names are scoped by the source bundle, including compatibility references.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Id {
    pub vendor: Arc<str>,
    pub name: Arc<str>,
}
impl Id {
    pub fn new(vendor: &str, name: &str) -> Self {
        Self {
            vendor: vendor.into(),
            name: name.into(),
        }
    }
    pub fn family(&self) -> &str {
        self.name.split(" @").next().unwrap().trim()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Metadata {
    pub version: Arc<str>,
    /// Name of the actual defining preset, including inherited values.
    pub origins: BTreeMap<OptionKey, Arc<str>>,
    pub seam_origin: Option<Arc<str>>,
    pub unsupported: Vec<Arc<str>>,
    pub diagnostics: Vec<String>,
    /// Vendor procedure bodies are opaque data. Never expanded or executed.
    pub procedures: BTreeMap<String, Arc<str>>,
    pub compatible_printers: Vec<Id>,
}

#[derive(Clone, Debug)]
pub struct Preset<T> {
    pub data: T,
    pub meta: Metadata,
}

#[derive(Clone, Debug)]
pub struct MachineProfile {
    pub model: String,
    pub bed_um: [u32; 2],
    /// Machine-space origin of the lower left of the local bed.
    pub origin_um: [i64; 2],
    pub printable: Ring,
    pub excluded: Vec<Ring>,
    pub motion: slicer::MachineProfile,
}

#[derive(Clone, Debug)]
pub struct ToolProfile {
    pub nozzle_um: u32,
    pub offset_um: [i64; 2],
    pub layer_range_um: [u32; 2],
    pub retraction: RetractionSettings,
    pub reach: Ring,
    pub reach_height_um: Option<u32>,
    pub excluded_materials: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct MaterialProfile {
    pub kind: String,
    pub extrusion: ExtrusionSettings,
    pub max_flow_hundredths: u32,
    pub nozzle_c: Option<u32>,
    pub first_nozzle_c: Option<u32>,
    pub bed_c: Option<u32>,
    pub first_bed_c: Option<u32>,
    pub first_fan_layers: Option<u32>,
    pub first_fan_percent: Option<u32>,
    pub fan_threshold_ms: Option<u32>,
    pub min_layer_ms: Option<u32>,
    pub min_print_mm_s: Option<u32>,
    pub fan_min_percent: Option<u32>,
    pub fan_max_percent: Option<u32>,
    pub retract_distance_um: Option<u32>,
    pub retract_speed_mm_s: Option<u32>,
    pub retract_min_travel_um: Option<u32>,
    pub compatible_processes: Vec<Id>,
}

#[derive(Clone, Copy, Debug)]
pub struct ProcessSpeeds {
    pub wall_mm_s: u32,
    pub infill_mm_s: u32,
    pub skin_mm_s: u32,
    pub travel_mm_s: u32,
}
impl Default for ProcessSpeeds {
    fn default() -> Self {
        let v = slicer::SpeedSettings::default();
        Self {
            wall_mm_s: v.wall_mm_s,
            infill_mm_s: v.infill_mm_s,
            skin_mm_s: v.skin_mm_s,
            travel_mm_s: v.travel_mm_s,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProcessProfile {
    pub slice: SliceSettings,
    pub strength: Strength,
    pub widths: LineWidths,
    pub seam: Seam,
    pub speeds: ProcessSpeeds,
    /// Optional per-extruder overrides, indexed by zero-based physical tool.
    pub tool_speeds: BTreeMap<usize, ProcessSpeeds>,
}

#[derive(Clone, Debug)]
pub struct FirmwareProfile {
    pub dialect: String,
    pub heated_bed: Option<bool>,
    pub part_fan: Option<bool>,
    pub relative_e: Option<bool>,
    pub supports_arcs: Option<bool>,
    pub firmware_retraction: Option<bool>,
    /// Keys into the printer's opaque procedure table.
    pub procedures: Vec<String>,
}

/// A concrete nozzle configuration of a printer model.
#[derive(Clone, Debug)]
pub struct Printer {
    pub machine: MachineProfile,
    pub tools: Vec<ToolProfile>,
    pub firmware: FirmwareProfile,
    pub default_tool: usize,
    pub default_materials: Vec<Id>,
    pub default_process: Option<Id>,
}

#[derive(Default)]
pub struct Registry {
    pub printers: BTreeMap<Id, Preset<Printer>>,
    pub materials: BTreeMap<Id, Preset<MaterialProfile>>,
    pub processes: BTreeMap<Id, Preset<ProcessProfile>>,
    pub diagnostics: Vec<String>,
}
