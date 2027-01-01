//! Translate an effective job to explicit template inputs. Firmware-specific
//! nozzle groups and AMS slots cannot be inferred from physical tool indices.
use super::*;
use gcode_template::{Array, ScalarType, Type, Value};
use slicer::procedures::{FirmwarePolicy, Invocation, Procedure, Procedures, Variables};

/// `get_outer_wall_volumetric_speed()`, which works in single precision.
fn outer_wall_flow(options: &PrintOptions) -> Option<f64> {
    let height_um = (options.slice.layer_height as f64 * 1000.).round() as u32;
    let width_um = options.planning.widths.outer_um;
    if height_um == 0 || width_um < height_um {
        return None;
    }
    let mm = |um: u32| (f64::from(um) / 1000.) as f32;
    let nozzle = mm(options.planning.bridges.nozzle_um);
    let flow = studio::Flow::new(mm(width_um), mm(height_um), nozzle);
    let speed = options.planning.machine.speed;
    let volume = (speed.wall_mm_s.mm_s() * flow.mm3_per_mm()) as f32;
    Some(volume.min(speed.max_flow_mm3_s() as f32).into())
}

/// Keep missing slots in place and preserve each value's origin.
fn set_per_filament<T: Into<Value>>(
    vars: &mut Variables,
    name: &str,
    ty: ScalarType,
    entries: impl Iterator<Item = Option<(T, String)>>,
) -> Result<(), String> {
    let mut origins = Vec::new();
    let values = entries.enumerate().map(|(i, entry)| {
        entry.map(|(value, origin)| {
            origins.push(format!("[{i}] {origin}"));
            value
        })
    });
    let array = Array::partial(ty, values).map_err(|e| e.to_string())?;
    if !origins.is_empty() {
        vars.vector(name, array, origins.join(" · "));
    }
    Ok(())
}

/// One independent example, outside the job's event sequence. Reloading
/// the same slot has no material transition or colour-purge volume.
fn reload_example(tool: usize, printer: &Printer, material: &MaterialProfile) -> Variables {
    let mut vars = Variables::default();
    for name in ["previous_extruder", "next_extruder"] {
        vars.scalar(name, tool as i32, "Sample reload · active filament slot");
    }
    vars.scalar("toolchange_count", 1, "Sample reload · first change");
    for i in 1..=4 {
        vars.scalar(
            &format!("flush_length_{i}"),
            0.,
            "Sample reload · no colour change",
        );
    }
    let retract = material
        .change
        .retract_mm
        .as_ref()
        .or(printer.tools[tool].change.retract_mm.as_ref());
    for name in ["old_retract_length_toolchange", "new_retract_length_toolchange"] {
        if let Some(setting) = retract {
            vars.scalar(name, setting.value, setting.origin.clone());
        } else {
            vars.unavailable(
                name,
                Type::Scalar(ScalarType::Float),
                "Tool change",
                "No tool-change retract length",
            );
        }
    }
    // Binding checks names in inactive branches too.
    if let Some(path) = &printer.firmware.reload_preview_mm {
        for (i, [x, y]) in path.value.into_iter().enumerate() {
            for (axis, coordinate) in [("x", x), ("y", y)] {
                vars.scalar(
                    &format!("travel_point_{}_{axis}", i + 1),
                    coordinate,
                    path.origin.clone(),
                );
            }
        }
    }
    vars
}

fn filament_settings(
    vars: &mut Variables,
    printer: &Printer,
    materials: &[&Preset<MaterialProfile>],
) -> Result<(), String> {
    use ScalarType::*;
    set_per_filament(
        vars,
        "activate_air_filtration",
        Bool,
        materials.iter().map(|m| {
            let v = m.data.air_filtration.as_ref()?;
            Some((v.value, v.origin.to_string()))
        }),
    )?;
    set_per_filament(
        vars,
        "during_print_exhaust_fan_speed_num",
        Int,
        materials.iter().map(|m| {
            let v = m.data.exhaust_percent.as_ref()?;
            Some((
                i32::from(v.value) * 255 / 100,
                format!("{} · {}%", v.origin, v.value),
            ))
        }),
    )?;
    let changes = || {
        materials.iter().zip(&printer.tools).map(|(material, tool)| {
            let overrides = (printer.cut_mode == CutMode::Filament).then_some(&material.data.change);
            (overrides, &tool.change)
        })
    };
    set_per_filament(
        vars,
        "long_retractions_when_cut",
        Bool,
        changes().map(|(overrides, defaults)| {
            if printer.cut_mode == CutMode::Disabled {
                return Some((false, "Cut retraction disabled".into()));
            }
            let v = overrides
                .and_then(|m| m.long_cut.as_ref())
                .or(defaults.long_cut.as_ref())?;
            Some((v.value, v.origin.to_string()))
        }),
    )?;
    set_per_filament(
        vars,
        "retraction_distances_when_cut",
        Float,
        changes().map(|(overrides, defaults)| {
            let v = overrides
                .and_then(|m| m.cut_distance_mm.as_ref())
                .or(defaults.cut_distance_mm.as_ref())?;
            Some((v.value, v.origin.to_string()))
        }),
    )?;
    Ok(())
}

impl Job {
    pub(crate) fn single_x1c(&self, printer: &Printer) -> bool {
        self.printer.vendor.as_ref() == "Bambulab"
            && printer.machine.model == "Bambu Lab X1 Carbon"
            && printer.tools.len() == 1
    }
}

impl Registry {
    pub(crate) fn procedures(
        &self,
        job: &Job,
        options: &PrintOptions,
        origins: &BTreeMap<OptionKey, Arc<str>>,
        bed_surface: Option<BedSurface>,
    ) -> Result<Procedures, String> {
        use OptionKey::*;
        use ScalarType::*;
        let printer = &self.printers[&job.printer];
        let tool = job.active_tool;
        let material = &job.materials[tool];
        let mut result = Procedures::default();
        // An explicit dialect selects a generic listing, even when the
        // machine's motion dialect is itself Marlin.
        if job.single_x1c(&printer.data) {
            if job.overrides.dialect.is_none() {
                result.policy = FirmwarePolicy::X1Carbon;
            }
            if printer.data.tools[0].nozzle_um == 400 {
                result.x1c = bed_surface.map(|bed| slicer::replay::X1cRequirements {
                    textured_pei: bed == BedSurface::TexturedPei,
                });
            }
        }
        let vars = &mut result.variables;
        let mut fast_flush = false;
        for (role, id, meta) in [
            ("Printer", &job.printer, &printer.meta),
            ("Process", &job.process, &self.processes[&job.process].meta),
            ("Filament", material, &self.materials[material].meta),
        ] {
            for (name, source) in &meta.procedures {
                let origin = meta.procedure_origins.get(name).unwrap_or(&id.name);
                let mut hook = Procedure::new(name, format!("{role} · {origin}"), source.clone());
                if name == "change_filament_gcode" {
                    hook.invocation = Invocation::SampleReload(reload_example(
                        tool,
                        &printer.data,
                        &self.materials[material].data,
                    ));
                }
                result.hooks.push(hook);
            }
            for (&name, (value, origin)) in &meta.template_fields {
                if name == "prime_volume_mode" {
                    fast_flush = matches!(value, Value::String(mode) if mode.as_ref() == "Fast");
                }
                vars.scalar(name, value.clone(), origin.clone());
            }
        }
        if result.hooks.is_empty() {
            return Ok(result);
        }
        result.hooks.sort_by_key(|h| match h.name.as_ref() {
            "machine_start_gcode" => 0,
            "layer_change_gcode" => 1,
            "machine_end_gcode" => 2,
            _ => 3,
        });
        vars.state.active_filament = tool;
        if let Some(surface) = bed_surface {
            if job.overrides.bed_surface.is_some() {
                vars.scalar("curr_bed_type", surface.label(), "Job · build plate");
            } else if vars.get("curr_bed_type").is_none() {
                vars.scalar("curr_bed_type", surface.label(), "Default · build plate");
            }
        }
        let process = &self.processes[&job.process].data;
        let speeds = process.tool_speeds.get(&tool).unwrap_or(&process.speeds);
        for (name, key, setting) in [
            ("default_acceleration", DefaultAccel, &speeds.default_acceleration),
            (
                "initial_layer_acceleration",
                FirstAccel,
                &speeds.initial_layer_acceleration,
            ),
            (
                "outer_wall_acceleration",
                OuterAccel,
                &speeds.outer_wall_acceleration,
            ),
        ] {
            let own = setting.as_ref().filter(|_| !job.overrides.contains(key)).map(|s| s.value);
            let edited = || job.overrides.contains(key).then(|| f64::from(key.get(options)));
            if let Some(value) = own.or_else(edited) {
                vars.scalar(name, value, origins[&key].clone());
                vars.made_of(name, &[key]);
            }
        }
        for name in [
            "current_extruder",
            "current_filament_id",
            "initial_extruder",
            "initial_filament_id",
            "initial_no_support_extruder",
            "initial_no_support_extruder_id",
            "initial_no_support_filament_id",
            "initial_no_support_tool",
        ] {
            vars.scalar(name, tool as i32, "Active tool · zero based");
        }
        // One material slot per physical tool in this preview. The Bambu
        // filament_map values are one-based, unlike filament array subscripts.
        vars.array(
            "filament_map",
            1..=job.materials.len() as i32,
            "Tool assignments · one based",
        )?;
        let tools = &printer.data.tools;
        vars.array(
            "nozzle_diameter",
            tools.iter().map(|t| t.nozzle_um as f64 / 1000.),
            job.printer.name.clone(),
        )?;
        if tools.len() == 1 {
            vars.scalar("initial_nozzle_id", 0, "Single nozzle");
            vars.array(
                "nozzle_diameter_at_nozzle_id",
                [tools[0].nozzle_um as f64 / 1000.],
                job.printer.name.clone(),
            )?;
        }
        let materials = job
            .materials
            .iter()
            .map(|id| self.materials.get(id).ok_or("Unknown assigned filament"))
            .collect::<Result<Vec<_>, _>>()?;
        filament_settings(vars, &printer.data, &materials)?;
        let sources = |key: Option<OptionKey>| {
            materials
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let name = &job.materials[i].name;
                    let origin = match key {
                        Some(k) if i == tool => &origins[&k],
                        Some(k @ (Bed | FirstBed)) if bed_surface.is_some() => {
                            match bed_surface.and_then(|s| m.data.surfaces.get(&s)) {
                                Some(t) if k == FirstBed => &t.first.origin,
                                Some(t) => &t.regular.origin,
                                None => return format!("[{i}] missing plate target"),
                            }
                        }
                        Some(k) => m.meta.origins.get(&k).unwrap_or(name),
                        None => name,
                    };
                    format!("[{i}] {origin}")
                })
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let kinds = materials
            .iter()
            .map(|m| (m.data.kind != "Unknown").then_some(m.data.kind.as_str()));
        vars.vector(
            "filament_type",
            Array::partial(String, kinds).map_err(|e| e.to_string())?,
            sources(None),
        );
        let motion = options.planning.machine;
        let limits = materials
            .iter()
            .enumerate()
            .map(|(i, m)| {
                if i == tool && job.overrides.contains(MaxFlow) {
                    Some(motion.speed.max_flow_mm3_s()).filter(|v| *v > 0.)
                } else {
                    m.data.max_flow_milli.map(|v| v as f64 / 1000.)
                }
            })
            .collect::<Vec<_>>();
        vars.vector(
            "filament_max_volumetric_speed",
            Array::partial(Float, limits.iter().copied()).map_err(|e| e.to_string())?,
            sources(Some(MaxFlow)),
        );
        vars.made_of("filament_max_volumetric_speed", &[MaxFlow]);
        if let Some(flow) = outer_wall_flow(options).filter(|v| *v > 0.)
            && limits[tool].is_some()
        {
            vars.scalar(
                "outer_wall_volumetric_speed",
                flow,
                format!(
                    "Outer width · {} / layer height · {} / wall speed · {} / max flow · {}",
                    origins[&OuterWidth], origins[&LayerHeight], origins[&WallSpeed], origins[&MaxFlow]
                ),
            );
        } else {
            vars.unavailable(
                "outer_wall_volumetric_speed",
                Type::Scalar(Float),
                "Outer wall",
                "Missing flow limit or invalid bead dimensions",
            );
        }
        vars.made_of("outer_wall_volumetric_speed", &[OuterWidth, LayerHeight, WallSpeed, MaxFlow]);
        set_per_filament(
            vars,
            "flush_volumetric_speeds",
            Float,
            materials.iter().enumerate().map(|(i, m)| {
                let v = m.data.flush.speed_mm3_s.as_ref()?;
                if v.value != 0. {
                    return Some((v.value, format!("filament_flush_volumetric_speed · {}", v.origin)));
                }
                let origin = if i == tool {
                    &origins[&MaxFlow]
                } else {
                    m.meta.origins.get(&MaxFlow).unwrap_or(&job.materials[i].name)
                };
                Some((limits[i]?, format!("filament_max_volumetric_speed · {origin}")))
            }),
        )?;
        let own = materials[tool].data.flush.speed_mm3_s.as_ref().is_some_and(|speed| speed.value != 0.);
        if !own && vars.get("flush_volumetric_speeds").is_some() {
            vars.made_of("flush_volumetric_speeds", &[MaxFlow]);
        }
        set_per_filament(
            vars,
            "flush_temperatures",
            Int,
            materials.iter().map(|m| {
                let flush = &m.data.flush;
                let (field, v) = if fast_flush {
                    ("filament_flush_temp_fast", flush.fast_temperature_c.as_ref()?)
                } else {
                    ("filament_flush_temp", flush.temperature_c.as_ref()?)
                };
                let (field, v) = if v.value == 0 {
                    ("nozzle_temperature_range_high", flush.nozzle_max_c.as_ref()?)
                } else {
                    (field, v)
                };
                Some((v.value, format!("{field} · {}", v.origin)))
            }),
        )?;
        for (name, key, divisor) in [
            ("filament_diameter", Diameter, 1e6),
            ("filament_flow_ratio", Multiplier, 10_000.),
            ("retraction_length", RetractDistance, 1000.),
        ] {
            let values = materials.iter().enumerate().map(|(i, m)| {
                let extrusion = if i == tool {
                    motion.extrusion
                } else {
                    m.data.extrusion
                };
                let value = match key {
                    Diameter => extrusion.filament_diameter_nm,
                    Multiplier => extrusion.multiplier_bp,
                    _ if i == tool => motion.retraction.distance_um,
                    _ => m
                        .data
                        .retract_distance_um
                        .unwrap_or(tools[i].retraction.distance_um),
                };
                value as f64 / divisor
            });
            vars.array(name, values, sources(Some(key)))?;
            vars.made_of(name, &[key]);
        }
        let thermal = options.planning.job.thermal;
        for (name, key, active) in [
            ("nozzle_temperature", Nozzle, thermal.nozzle_c),
            (
                "nozzle_temperature_initial_layer",
                FirstNozzle,
                thermal.first_nozzle_c,
            ),
            ("bed_temperature", Bed, thermal.bed_c),
            ("bed_temperature_initial_layer", FirstBed, thermal.first_bed_c),
        ] {
            let values = materials
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let m = &m.data;
                    let preset = match key {
                        Nozzle => m.nozzle_c.or(m.first_nozzle_c),
                        FirstNozzle => m.first_nozzle_c.or(m.nozzle_c),
                        Bed => m.bed_temperature(bed_surface, false),
                        _ => m.bed_temperature(bed_surface, true),
                    };
                    if i == tool && (preset.is_some() || job.overrides.contains(key)) {
                        Some(active)
                    } else {
                        preset
                    }
                })
                .collect::<Vec<_>>();
            if key == FirstBed {
                let single = "bed_temperature_initial_layer_single";
                if let Some(value) = values[tool] {
                    vars.scalar(single, value, origins[&key].clone());
                } else {
                    vars.unavailable(
                        single,
                        Type::Scalar(Int),
                        origins[&key].clone(),
                        "Missing bed target",
                    );
                }
                vars.made_of(single, &[key]);
            }
            vars.vector(
                name,
                Array::partial(Int, values).map_err(|e| e.to_string())?,
                sources(Some(key)),
            );
            vars.made_of(name, &[key]);
        }
        let number = |key: OptionKey| (f64::from(key.get(options)) * 1000.).round() / 1000.;
        for (name, key) in [
            ("layer_height", LayerHeight),
            ("initial_layer_print_height", FirstLayerHeight),
            ("outer_wall_speed", WallSpeed),
            ("travel_speed", TravelSpeed),
            ("sparse_infill_speed", InfillSpeed),
            ("gap_infill_speed", GapSpeed),
            ("filter_out_gap_fill", GapFilter),
        ] {
            vars.scalar(name, number(key), origins[&key].clone());
            vars.made_of(name, &[key]);
        }
        // Studio has none below 1 µm, also not zero.
        let resolution = number(WallResolution).max(0.001);
        vars.scalar("resolution", resolution, origins[&WallResolution].clone());
        vars.made_of("resolution", &[WallResolution]);
        // The only one of these settings that Studio keeps in percent.
        let density = Value::Percent(number(Infill));
        vars.scalar("sparse_infill_density", density, origins[&Infill].clone());
        vars.made_of("sparse_infill_density", &[Infill]);
        for (name, key) in [
            ("inner_wall_speed", InnerWallSpeed),
            ("initial_layer_speed", FirstLayerSpeed),
            ("initial_layer_infill_speed", FirstFillSpeed),
        ] {
            let speed = number(key);
            if speed != 0. {
                // Less than 0 is the limit of the flow, which is 0 for Studio.
                vars.scalar(name, speed.max(0.), origins[&key].clone());
            } else {
                vars.unavailable(
                    name,
                    Type::Scalar(Float),
                    origins[&key].clone(),
                    "No explicit speed set",
                );
            }
            vars.made_of(name, &[key]);
        }
        for (name, key) in [
            ("wall_loops", Walls),
            ("top_shell_layers", TopLayers),
            ("bottom_shell_layers", BottomLayers),
        ] {
            vars.scalar(name, key.get(options) as i32, origins[&key].clone());
            vars.made_of(name, &[key]);
        }
        for (name, ty, provider, reason) in [
            (
                "curr_bed_type",
                Type::Scalar(String),
                "Build surface",
                "No bed surface selected",
            ),
            (
                "initial_nozzle_id",
                Type::Scalar(Int),
                "Tool assignment",
                "No nozzle group mapping",
            ),
            (
                "nozzle_diameter_at_nozzle_id",
                Type::Array(Float),
                "Tool assignment",
                "No nozzle group mapping",
            ),
            (
                "current_hotend",
                Type::Scalar(Int),
                "Tool assignment",
                "No firmware hotend mapping",
            ),
            (
                "initial_no_support_hotend",
                Type::Scalar(Int),
                "Tool assignment",
                "No firmware hotend mapping",
            ),
            (
                "wipe_tower_center_pos_valid",
                Type::Scalar(Bool),
                "Wipe tower",
                "No wipe tower plan",
            ),
            (
                "wipe_tower_center_pos_x",
                Type::Scalar(Float),
                "Wipe tower",
                "No wipe tower plan",
            ),
            (
                "wipe_tower_center_pos_y",
                Type::Scalar(Float),
                "Wipe tower",
                "No wipe tower plan",
            ),
            (
                "flush_volumetric_speeds",
                Type::Array(Float),
                "Purge settings",
                "No purge speed policy",
            ),
            (
                "flush_temperatures",
                Type::Array(Int),
                "Purge settings",
                "No purge temperature policy",
            ),
            (
                "overall_chamber_temperature",
                Type::Scalar(Int),
                "Chamber",
                "No chamber temperature plan",
            ),
        ] {
            if vars.get(name).is_none() {
                vars.unavailable(name, ty, provider, reason);
            }
        }
        Ok(result)
    }
}
