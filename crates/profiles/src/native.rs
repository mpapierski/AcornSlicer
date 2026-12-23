use super::*;

fn native<T>(data: T) -> Preset<T> {
    Preset {
        data,
        meta: Metadata {
            version: "1".into(),
            ..Default::default()
        },
    }
}
impl Registry {
    pub fn native() -> Self {
        let mut r = Self::default();
        let id = |name: &str| Id::new("Built-in", name);
        for (kind, max_flow_milli, nozzle, bed) in [("PLA", 12_000, 210, 55), ("PETG", 8500, 240, 75)] {
            r.materials.insert(
                id(kind),
                native(MaterialProfile {
                    transfers: Default::default(),
                    overhang_override: None,
                    filament_id: None,
                    density_g_cm3: None,
                    vendor: None,
                    kind: kind.into(),
                    max_flow_milli: Some(max_flow_milli),
                    extrusion: Default::default(),
                    nozzle_c: Some(nozzle),
                    first_nozzle_c: Some(nozzle),
                    bed_c: Some(bed),
                    first_bed_c: Some(bed),
                    surfaces: BTreeMap::new(),
                    flush: FlushSettings::default(),
                    change: FilamentChangeSettings::default(),
                    air_filtration: None,
                    exhaust_percent: None,
                    first_fan_layers: Some(1),
                    auxiliary_fan: None,
                    first_fan_percent: Some(0),
                    fan_threshold_ms: Some(0),
                    slow_short_layers: true,
                    min_layer_ms: Some(0),
                    min_print_mm_s: Some(Speed::new(10)),
                    fan_min_percent: Some(0),
                    fan_max_percent: Some(if kind == "PLA" { 100 } else { 40 }),
                    fan_keeps_running: true,
                    full_fan_layer: None,
                    overhang_fan: None,
                    retract_distance_um: None,
                    retract_speed_mm_s: None,
                    deretract_speed_mm_s: None,
                    retract_min_travel_um: None,
                    retract_on_layer_change: None,
                    allow_auto_reduction: false,
                    compatible_processes: vec![],
                }),
            );
        }
        for (nozzle, process) in [(400, "0.20 mm Standard"), (600, "0.30 mm Draft")] {
            let mut profile = ProcessProfile::default();
            if nozzle == 600 {
                profile.slice = SliceSettings {
                    layer_height: 0.3,
                    first_layer_height: 0.3,
                };
                profile.widths = LineWidths {
                    base_um: 650,
                    first_um: None,
                    first_fill_um: None,
                    outer_um: 650,
                    inner_um: 650,
                    solid_um: 650,
                    top_um: 650,
                    sparse_um: 650,
                    inner_unset: false,
                };
            }
            let mut preset = native(profile);
            for (model, motion, bed) in [
                ("Standard", slicer::MachineProfile::STANDARD, 220_000),
                ("Compact", slicer::MachineProfile::COMPACT, 180_000),
            ] {
                let key = id(&format!("{model} {:.1} mm", nozzle as f32 / 1000.));
                preset.meta.compatible_printers.push(key.clone());
                r.printers.insert(
                    key,
                    native(Printer {
                        machine: MachineProfile {
                            model_id: None,
                            model: model.into(),
                            motion,
                            bed_um: [bed; 2],
                            origin_um: [0; 2],
                            printable: vec![],
                            excluded: vec![],
                        },
                        tools: vec![ToolProfile {
                            transfers: Default::default(),
                            nozzle_um: nozzle,
                            offset_um: [0; 2],
                            layer_range_um: [50, nozzle * 4 / 5],
                            retraction: Default::default(),
                            change: FilamentChangeSettings::default(),
                            reach: vec![],
                            reach_height_um: None,
                            excluded_materials: vec![],
                        }],
                        cut_mode: CutMode::Disabled,
                        firmware: FirmwareProfile {
                            dialect: "Marlin".into(),
                            heated_bed: Some(true),
                            part_fan: Some(true),
                            auxiliary_fan: None,
                            air_filtration: None,
                            scan_first_layer: None,
                            relative_e: Some(true),
                            supports_arcs: None,
                            firmware_retraction: Some(false),
                            reload_preview_mm: None,
                            procedures: vec![],
                        },
                        default_tool: 0,
                        default_materials: vec![id("PLA")],
                        default_process: Some(id(process)),
                    }),
                );
            }
            r.processes.insert(id(process), preset);
        }
        r
    }

    pub fn initial_job(&self) -> Job {
        self.job_for(&Id::new("Built-in", "Standard 0.4 mm"), None)
            .expect("native Standard profile")
    }
}
