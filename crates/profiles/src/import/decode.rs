use super::*;
use crate::SeamGap;
use OptionKey::*;

fn xy(s: &str) -> Result<[i64; 2], String> {
    let bad = || format!("Invalid XY coordinate {s}");
    let (a, b) = s.split_once(['x', 'X']).ok_or_else(bad)?;
    let um = |n: &str| {
        let v = n.trim().parse::<f64>().map_err(|_| bad())?;
        if !v.is_finite() || v.abs() > 1e6 {
            return Err(bad());
        }
        Ok((v * 1000.).round() as i64)
    };
    Ok([um(a)?, um(b)?])
}

fn ring(s: &str, origin: [i64; 2]) -> Result<Ring, String> {
    let mut points = s
        .split(',')
        .map(|s| xy(s).map(|[x, y]| [x - origin[0], y - origin[1]]))
        .collect::<Result<Ring, _>>()?;
    if points.first() == points.last() {
        points.pop();
    }
    if points.len() < 3 {
        return Err("Invalid bed polygon".into());
    }
    let area: i128 = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| i128::from(a[0]) * i128::from(b[1]) - i128::from(a[1]) * i128::from(b[0]))
        .sum();
    if area == 0 {
        return Err("Degenerate bed polygon".into());
    }
    Ok(points)
}

fn standard_slot(ids: &[String], variants: &[String], tool: usize) -> usize {
    let matches = |s: &String| s.parse::<usize>() == Ok(tool + 1);
    ids.iter()
        .enumerate()
        .find(|(i, id)| matches(id) && variants.get(*i).is_some_and(|s| s.contains("Standard")))
        .map(|(i, _)| i)
        .or_else(|| ids.iter().position(matches))
        .unwrap_or(tool)
}

impl Reader<'_> {
    fn sourced_flag(&mut self, key: &'static str, index: usize) -> Option<Sourced<bool>> {
        let value = match self.text(key, index)?.as_str() {
            "1" | "true" => true,
            "0" | "false" => false,
            _ => return None,
        };
        Some(Sourced {
            value,
            origin: self.fields[key].0.into(),
        })
    }

    fn transfers(&mut self, i: usize, filament: bool) -> Result<TransferDefaults, String> {
        let [hop, mode, above, below, wipe, distance, before] = if filament {
            [
                "filament_z_hop",
                "filament_z_hop_types",
                "filament_retract_lift_above",
                "filament_retract_lift_below",
                "filament_wipe",
                "filament_wipe_distance",
                "filament_retract_before_wipe",
            ]
        } else {
            [
                "z_hop",
                "z_hop_types",
                "retract_lift_above",
                "retract_lift_below",
                "wipe",
                "wipe_distance",
                "retract_before_wipe",
            ]
        };
        use slicer::HopStrategy::*;
        let strategy = match self.text(mode, i).as_deref() {
            Some("Normal Lift" | "Normal" | "normal") => Some(Normal),
            Some("Slope Lift" | "Slope" | "slope") => Some(Slope),
            Some("Spiral Lift" | "Spiral" | "spiral") => Some(Spiral),
            Some("Auto Lift" | "Auto" | "auto") => Some(Auto),
            Some("nil" | "") | None => None,
            Some(v) => return Err(format!("Unsupported {mode} · {v}")),
        };
        let before_percent = self.number(before, i, 1.)?;
        if before_percent.is_some_and(|n| n > 100) {
            return Err("Retraction before wipe exceeds 100%".into());
        }
        Ok(TransferDefaults {
            strategy,
            hop_um: self.number(hop, i, 1000.)?,
            above_um: self.number(above, i, 1000.)?,
            below_um: self.number(below, i, 1000.)?,
            wipe: self.sourced_flag(wipe, i).map(|v| v.value),
            wipe_um: self.number(distance, i, 1000.)?,
            before_percent,
        })
    }
    fn nonnegative(&mut self, key: &'static str, index: usize) -> Option<Sourced<f64>> {
        self.optional_setting(key, index, |v: &f64| v.is_finite() && *v >= 0.)
    }

    fn bed_surfaces(&mut self) -> BTreeMap<BedSurface, BedTargets> {
        let mut surfaces = BTreeMap::new();
        for surface in BedSurface::ALL {
            let (regular_key, first_key) = surface.temperature_keys();
            let regular = self.optional_setting(regular_key, 0, |_| true);
            let first = self.optional_setting(first_key, 0, |_| true);
            // Zero marks an unsupported material/surface combination. A single
            // supplied temperature can cover both phases, as in the job model.
            let (regular, first) = match (regular, first) {
                (Some(a), Some(b)) => (a, b),
                (Some(t), None) | (None, Some(t)) => (t.clone(), t),
                (None, None) => continue,
            };
            if regular.value > 0 && first.value > 0 {
                surfaces.insert(surface, BedTargets { regular, first });
            }
        }
        surfaces
    }

    pub(super) fn printer(&mut self, name: &str) -> Result<Printer, String> {
        let bambu = self.vendor == "Bambulab";
        if bambu && !self.fields.contains_key("timelapse_type") {
            self.meta.template_fields.insert(
                "timelapse_type",
                (
                    gcode_template::Value::Int(0),
                    "Bambu default · traditional time-lapse".into(),
                ),
            );
        }
        let mut motion = slicer::MachineProfile::default();
        for (i, (v, a, k, l)) in [
            (MaxX, AccelX, "machine_max_speed_x", "machine_max_acceleration_x"),
            (MaxY, AccelY, "machine_max_speed_y", "machine_max_acceleration_y"),
            (MaxZ, AccelZ, "machine_max_speed_z", "machine_max_acceleration_z"),
        ]
        .into_iter()
        .enumerate()
        {
            self.origin(v, k);
            self.origin(a, l);
            motion.axes.velocity_mm_s[i] = self.positive(k, 0, 1., motion.axes.velocity_mm_s[i])?;
            motion.axes.acceleration_mm_s2[i] =
                self.positive(l, 0, 1., motion.axes.acceleration_mm_s2[i])?;
        }
        let rod = if self.fields.contains_key("extruder_clearance_height_to_rod") {
            "extruder_clearance_height_to_rod"
        } else {
            "extruder_clearance_height"
        };
        for (field, key) in [
            (BedWidth, "printable_area"),
            (BedDepth, "printable_area"),
            (BuildHeight, "printable_height"),
            (HeadRadius, "extruder_clearance_radius"),
            (GantryHeight, rod),
            (Junction, "junction_deviation"),
            (RetractDistance, "retraction_length"),
            (RetractSpeed, "retraction_speed"),
            (HopHeight, "z_hop"),
            (HopAbove, "retract_lift_above"),
            (HopBelow, "retract_lift_below"),
            (WipeDistance, "wipe_distance"),
            (BeforeWipe, "retract_before_wipe"),
            (MinTravel, "retraction_minimum_travel"),
        ] {
            self.origin(field, key);
        }
        motion.build_height_um = self.positive("printable_height", 0, 1000., 0)?;
        motion.clearance.radius_um = self
            .number("extruder_clearance_radius", 0, 1000.)?
            .unwrap_or(motion.clearance.radius_um);
        motion.clearance.gantry_height_um = self
            .number(rod, 0, 1000.)?
            .unwrap_or(motion.clearance.gantry_height_um);
        motion.junction_deviation_um = self
            .number("junction_deviation", 0, 1000.)?
            .unwrap_or(motion.junction_deviation_um);
        let mut printable = ring(&self.values("printable_area").join(","), [0, 0])?;
        let origin_um = [0, 1].map(|i| printable.iter().map(|p| p[i]).min().unwrap());
        for p in &mut printable {
            p[0] -= origin_um[0];
            p[1] -= origin_um[1];
        }
        let bed_um = [0, 1].map(|i| printable.iter().map(|p| p[i]).max().unwrap() as u32);
        let zones = self.values("bed_exclude_area");
        let excluded = if zones.iter().any(|s| s.contains(',')) {
            zones
                .iter()
                .map(|s| ring(s, origin_um))
                .collect::<Result<_, _>>()?
        } else if zones.is_empty() || zones == ["0x0"] {
            vec![]
        } else {
            // Bambu's flat list stores four corners per exclusion rectangle.
            let size = if zones.len().is_multiple_of(4) {
                4
            } else {
                zones.len()
            };
            zones
                .chunks(size)
                .map(|s| ring(&s.join(","), origin_um))
                .collect::<Result<_, _>>()?
        };
        let model = self.text("printer_model", 0).unwrap_or_else(|| name.into());
        if bambu && model == "Bambu Lab X1 Carbon" {
            motion.controller = self.controller_limits(motion.axes);
            let mut ms = |key, default| Ok::<_, String>(self.number(key, 0, 1000.)?.unwrap_or(default));
            motion.procedures = slicer::ProcedureTimes {
                load_ms: ms("machine_load_filament_time", 0)?,
                unload_ms: ms("machine_unload_filament_time", 0)?,
                leveling_ms: ms("machine_prepare_compensation_time", 260_000)?,
            };
        }
        let machine = MachineProfile {
            model_id: self.text("printer_model_id", 0),
            model,
            bed_um,
            origin_um,
            printable,
            excluded,
            motion,
        };
        let count = self.values("nozzle_diameter").len();
        if count == 0 {
            return Err("Missing nozzle_diameter".into());
        }
        let ids = self.values("printer_extruder_id");
        let variants = self.values("printer_extruder_variant");
        let mut tools = vec![];
        for i in 0..count {
            let slot = standard_slot(&ids, &variants, i);
            let nozzle_um = self.positive("nozzle_diameter", i, 1000., 0)?;
            if !(50..=5000).contains(&nozzle_um) {
                return Err("Implausible nozzle diameter".into());
            }
            let mut r = RetractionSettings::default();
            r.distance_um = self
                .number("retraction_length", slot, 1000.)?
                .unwrap_or(r.distance_um);
            r.speed_mm_s = self.positive("retraction_speed", slot, 1., r.speed_mm_s)?;
            r.on_layer_change = self
                .sourced_flag("retract_when_changing_layer", slot)
                .is_some_and(|s| s.value);
            r.min_travel_um = self
                .number("retraction_minimum_travel", slot, 1000.)?
                .unwrap_or(r.min_travel_um);
            let min = self.number("min_layer_height", i, 1000.)?.unwrap_or(10);
            let max = self
                .number("max_layer_height", i, 1000.)?
                .filter(|v| *v != 0)
                .unwrap_or(nozzle_um * 4 / 5);
            let reach = self
                .text("extruder_printable_area", i)
                .filter(|s| !s.is_empty())
                .map(|s| ring(&s, origin_um))
                .transpose()?
                .unwrap_or_default();
            let offset_um = self
                .text("extruder_offset", i)
                .map(|s| xy(&s))
                .transpose()?
                .unwrap_or_default();
            let excluded_materials = self
                .text("unprintable_filament_types", i)
                .unwrap_or_default()
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            tools.push(ToolProfile {
                transfers: self.transfers(slot, false)?,
                nozzle_um,
                offset_um,
                layer_range_um: [min, max],
                retraction: r,
                change: FilamentChangeSettings {
                    retract_mm: self.nonnegative("retract_length_toolchange", slot),
                    long_cut: self.sourced_flag("long_retractions_when_cut", slot),
                    cut_distance_mm: self.nonnegative("retraction_distances_when_cut", slot),
                },
                reach,
                reach_height_um: self
                    .number("extruder_printable_height", i, 1000.)?
                    .filter(|v| *v > 0),
                excluded_materials,
            });
        }
        let default_tool = self
            .number("master_extruder_id", 0, 1.)?
            .unwrap_or(1)
            .saturating_sub(1) as usize;
        if default_tool >= count {
            return Err("Missing master extruder".into());
        }
        let firmware = FirmwareProfile {
            dialect: self.text("gcode_flavor", 0).unwrap_or_else(|| "Unknown".into()),
            heated_bed: self.flag("has_heated_bed"),
            part_fan: self.flag("has_part_cooling_fan"),
            auxiliary_fan: self.flag("auxiliary_fan"),
            relative_e: self.flag("supports_relative_e"),
            supports_arcs: self.flag("enable_arc_fitting"),
            firmware_retraction: self.flag("use_firmware_retraction"),
            // Bambu's fallback for the second-change branch. Never substitute
            // these waypoints for an explicit start/end path.
            reload_preview_mm: (bambu && !self.fields.contains_key("start_end_points")).then(|| Sourced {
                value: [[54., 0.], [54., 0.], [54., 245.]],
                origin: "Bambu fallback · unscheduled sample route, mm".into(),
            }),
            procedures: self.meta.procedures.keys().cloned().collect(),
        };
        Ok(Printer {
            machine,
            tools,
            cut_mode: match self.text("enable_long_retraction_when_cut", 0).as_deref() {
                Some("1") => CutMode::Machine,
                Some("2") => CutMode::Filament,
                _ => CutMode::Disabled,
            },
            firmware,
            default_tool,
            default_materials: self.ids("default_filament_profile"),
            default_process: self.ids("default_print_profile").into_iter().next(),
        })
    }

    /// `overhang_fan_threshold` by its place in Studio's list. All have Studio's defaults.
    fn overhang_fan(&mut self) -> Result<Option<slicer::OverhangFan>, String> {
        if self.flag("enable_overhang_bridge_fan") == Some(false) {
            return Ok(None);
        }
        let degree = match self.text("overhang_fan_threshold", 0).as_deref() {
            Some("0%") => 0,
            // Studio reads the 5% of old profiles as 10%.
            Some("5%" | "10%") => 1,
            Some("25%") => 2,
            Some("50%") => 3,
            Some("75%") => 4,
            _ => 5,
        };
        Ok(Some(slicer::OverhangFan {
            degree,
            percent: self.fan_percent("overhang_fan_speed")?.unwrap_or(100),
            lead_ms: self.number("pre_start_fan_time", 0, 1000.)?.unwrap_or(0),
        }))
    }

    fn fan_percent(&mut self, key: &'static str) -> Result<Option<u32>, String> {
        let percent = self.number(key, 0, 1.)?;
        if percent.is_some_and(|p| p > 100) {
            return Err(format!("Invalid {key} · fan percentage above 100"));
        }
        Ok(percent)
    }

    pub(super) fn material(&mut self) -> Result<MaterialProfile, String> {
        for (field, key) in [
            (FirstNozzle, "nozzle_temperature_initial_layer"),
            (Nozzle, "nozzle_temperature"),
            (FirstBed, "hot_plate_temp_initial_layer"),
            (Bed, "hot_plate_temp"),
            (FirstFanLayers, "close_fan_the_first_x_layers"),
            (FirstFan, "first_x_layer_part_fan_speed"),
            (FanMin, "fan_min_speed"),
            (FanMax, "fan_max_speed"),
            (AuxiliaryFan, "additional_cooling_fan_speed"),
            (AuxiliaryOffLayers, "close_additional_fan_first_x_layers"),
            (FanThreshold, "fan_cooling_layer_time"),
            (MinLayerTime, "slow_down_layer_time"),
            (MinPrintSpeed, "slow_down_min_speed"),
            (Diameter, "filament_diameter"),
            (Multiplier, "filament_flow_ratio"),
            (MaxFlow, "filament_max_volumetric_speed"),
            (RetractDistance, "filament_retraction_length"),
            (RetractSpeed, "filament_retraction_speed"),
            (HopHeight, "filament_z_hop"),
            (HopAbove, "filament_retract_lift_above"),
            (HopBelow, "filament_retract_lift_below"),
            (WipeDistance, "filament_wipe_distance"),
            (BeforeWipe, "filament_retract_before_wipe"),
            (MinTravel, "filament_retraction_minimum_travel"),
        ] {
            self.origin(field, key);
        }
        let variants = self.values("filament_extruder_variant");
        let i = variants.iter().position(|v| v.contains("Standard")).unwrap_or(0);
        let flow = self.number("filament_max_volumetric_speed", i, 100.)?;
        if flow == Some(0) {
            self.meta
                .diagnostics
                .push("Unlimited flow replaced with preview default 12 mm³/s".into());
        }
        let min_layer_ms = self.number("slow_down_layer_time", 0, 1000.)?;
        let enabled = self.flag("slow_down_for_layer_cooling") != Some(false);
        if !enabled {
            self.origin(MinLayerTime, "slow_down_for_layer_cooling");
        }
        let first_nozzle_c = self.number("nozzle_temperature_initial_layer", i, 1.)?;
        let nozzle_c = self.number("nozzle_temperature", i, 1.)?;
        let first_bed_c = self.number("hot_plate_temp_initial_layer", 0, 1.)?;
        let bed_c = self.number("hot_plate_temp", 0, 1.)?;
        if first_nozzle_c.is_none() {
            self.origin(FirstNozzle, "nozzle_temperature");
        }
        if nozzle_c.is_none() {
            self.origin(Nozzle, "nozzle_temperature_initial_layer");
        }
        if first_bed_c.is_none() {
            self.origin(FirstBed, "hot_plate_temp");
        }
        if bed_c.is_none() {
            self.origin(Bed, "hot_plate_temp_initial_layer");
        }
        let fan_min_percent = self.fan_percent("fan_min_speed")?;
        let fan_max_percent = self.fan_percent("fan_max_speed")?;
        let first_fan_percent = self.fan_percent("first_x_layer_part_fan_speed")?;
        // Preserve the difference between an explicitly disabled fan and
        // an unknown policy.
        let auxiliary_fan = match (
            self.fan_percent("additional_cooling_fan_speed")?,
            self.number("close_additional_fan_first_x_layers", 0, 1.)?,
            self.number("additional_fan_full_speed_layer", 0, 1.)?,
        ) {
            (Some(percent), Some(off_layers), Some(full_layer)) => Some(slicer::AuxiliaryFanSettings {
                off_layers,
                percent,
                first_percent: self.fan_percent("first_x_layer_fan_speed")?.unwrap_or(0),
                full_layer,
            }),
            _ => None,
        };
        let overhang_override = if self
            .sourced_flag("override_process_overhang_speed", i)
            .is_some_and(|s| s.value)
        {
            Some(self.overhang(i, true)?)
        } else {
            None
        };
        Ok(MaterialProfile {
            transfers: self.transfers(i, true)?,
            overhang_override,
            auxiliary_fan,
            filament_id: self.text("filament_id", 0).filter(|s| !s.is_empty()),
            density_g_cm3: self.optional_setting("filament_density", 0, |n: &f64| n.is_finite() && *n > 0.),
            vendor: self.text("filament_vendor", 0),
            kind: self.text("filament_type", 0).unwrap_or_else(|| "Unknown".into()),
            extrusion: ExtrusionSettings {
                filament_diameter_um: self.positive("filament_diameter", 0, 1000., 1750)?,
                multiplier_bp: self.positive("filament_flow_ratio", i, 10_000., 10_000)?,
            },
            max_flow_hundredths: flow.filter(|&v| v != 0),
            nozzle_c,
            first_nozzle_c,
            bed_c,
            first_bed_c,
            surfaces: self.bed_surfaces(),
            change: FilamentChangeSettings {
                retract_mm: self.nonnegative("filament_retract_length_toolchange", i),
                long_cut: self.sourced_flag("filament_long_retractions_when_cut", i),
                cut_distance_mm: self.nonnegative("filament_retraction_distances_when_cut", i),
            },
            air_filtration: self.sourced_flag("activate_air_filtration", 0),
            exhaust_percent: self.optional_setting("during_print_exhaust_fan_speed", 0, |v| *v <= 100),
            flush: FlushSettings {
                speed_mm3_s: self.nonnegative("filament_flush_volumetric_speed", i),
                temperature_c: self.optional_setting("filament_flush_temp", i, |_| true),
                fast_temperature_c: self.optional_setting("filament_flush_temp_fast", i, |_| true),
                nozzle_max_c: self.optional_setting("nozzle_temperature_range_high", 0, |v| *v > 0),
            },
            first_fan_layers: self.number("close_fan_the_first_x_layers", 0, 1.)?,
            first_fan_percent,
            fan_threshold_ms: self.number("fan_cooling_layer_time", 0, 1000.)?,
            min_layer_ms: if enabled { min_layer_ms } else { Some(0) },
            min_print_mm_s: self.number("slow_down_min_speed", i, 1.)?.filter(|v| *v > 0),
            fan_min_percent,
            fan_max_percent,
            fan_keeps_running: self.flag("reduce_fan_stop_start_freq").unwrap_or(false),
            full_fan_layer: self.number("full_fan_speed_layer", 0, 1.)?,
            overhang_fan: self.overhang_fan()?,
            retract_distance_um: self.number("filament_retraction_length", i, 1000.)?,
            retract_speed_mm_s: self
                .number("filament_retraction_speed", i, 1.)?
                .filter(|v| *v > 0),
            retract_on_layer_change: self
                .sourced_flag("filament_retract_when_changing_layer", i)
                .map(|s| s.value),
            // Studio treats an unknown stickiness as Low.
            allow_auto_reduction: matches!(
                self.text("filament_metal_stickiness", i).as_deref(),
                Some("Low" | "None") | None
            ),
            retract_min_travel_um: self.number("filament_retraction_minimum_travel", i, 1000.)?,
            compatible_processes: self.ids("compatible_prints"),
        })
    }

    fn width(&mut self, k: OptionKey, key: &'static str, base: u32) -> Result<u32, String> {
        let raw = self.text(key, 0).unwrap_or_default();
        let value = if raw.ends_with('%') {
            self.number(key, 0, base as f64 / 100.)?
        } else {
            self.number(key, 0, 1000.)?
        };
        let explicit = value.filter(|v| *v != 0);
        self.origin(k, if explicit.is_some() { key } else { "line_width" });
        let width = explicit.unwrap_or(base);
        if !(10..=10_000).contains(&width) {
            return Err(format!("Invalid {key}"));
        }
        Ok(width)
    }
    // A partial profile cannot supply safe machine setup commands. In
    // particular never substitute the native XYZ defaults for missing fields.
    fn controller_limits(&mut self, axes: slicer::AxisLimits) -> Option<slicer::ControllerLimits> {
        let mut read = |key, scale| self.number(key, 0, scale).ok().flatten().filter(|v| *v > 0);
        for key in [
            "machine_max_speed_x",
            "machine_max_speed_y",
            "machine_max_speed_z",
            "machine_max_acceleration_x",
            "machine_max_acceleration_y",
            "machine_max_acceleration_z",
        ] {
            read(key, 1.)?;
        }
        Some(slicer::ControllerLimits {
            axes,
            e_velocity_mm_s: read("machine_max_speed_e", 1.)?,
            e_acceleration_mm_s2: read("machine_max_acceleration_e", 1.)?,
            print_mm_s2: read("machine_max_acceleration_extruding", 1.)?,
            retract_mm_s2: read("machine_max_acceleration_retracting", 1.)?,
            jerk_hundredths: [
                read("machine_max_jerk_x", 100.)?,
                read("machine_max_jerk_y", 100.)?,
                read("machine_max_jerk_z", 100.)?,
                read("machine_max_jerk_e", 100.)?,
            ],
        })
    }

    fn overhang(&mut self, i: usize, filament: bool) -> Result<OverhangSpeeds, String> {
        let switch = if filament {
            "filament_enable_overhang_speed"
        } else {
            "enable_overhang_speed"
        };
        let enabled = self.sourced_flag(switch, i).is_some_and(|s| s.value);
        let mut read = |field, process_key, material_key| -> Result<Option<u32>, String> {
            let key = if filament { material_key } else { process_key };
            self.origin(field, key);
            if self.text(key, i).is_some_and(|s| s.ends_with('%')) {
                return Err(format!("Expected absolute speed for {key}"));
            }
            self.number(key, i, 1.)
        };
        let bridge_mm_s = read(BridgeSpeed, "bridge_speed", "filament_bridge_speed")?
            .unwrap_or(slicer::SpeedSettings::default().bridge_mm_s);
        if bridge_mm_s == 0 {
            return Err("Expected positive bridge speed".into());
        }
        let unsupported = read(
            OverhangWallSpeed,
            "overhang_totally_speed",
            "filament_overhang_totally_speed",
        )?;
        let bands_mm_s = [
            read(
                OverhangQuarter,
                "overhang_1_4_speed",
                "filament_overhang_1_4_speed",
            )?
            .unwrap_or(0),
            read(OverhangHalf, "overhang_2_4_speed", "filament_overhang_2_4_speed")?.unwrap_or(0),
            read(
                OverhangThreeQuarters,
                "overhang_3_4_speed",
                "filament_overhang_3_4_speed",
            )?
            .unwrap_or(0),
            read(OverhangFull, "overhang_4_4_speed", "filament_overhang_4_4_speed")?.unwrap_or(0),
        ];
        if enabled && unsupported == Some(0) {
            // Studio goes as fast as the filament flows.
            self.meta.diagnostics.push("Unsupported overhang speed of 0 · no slowdown".into());
        }
        Ok(OverhangSpeeds {
            bridge_mm_s,
            unsupported_mm_s: unsupported.filter(|&v| enabled && v > 0),
            bands_mm_s,
        })
    }

    fn speeds(&mut self, i: usize) -> Result<ProcessSpeeds, String> {
        let d = ProcessSpeeds::default();
        let bambu = self.vendor == "Bambulab";
        let default_acceleration = self.nonnegative("default_acceleration", i);
        let initial_layer_acceleration = self.nonnegative("initial_layer_acceleration", i);
        let outer_wall_acceleration = self.nonnegative("outer_wall_acceleration", i);
        let rate = |a: &Option<Sourced<f64>>| a.as_ref().map_or(0, |v| v.value.round() as u32);
        let default = rate(&default_acceleration);
        let sparse_key = "sparse_infill_acceleration";
        let sparse_percent = self
            .text(sparse_key, i)
            .and_then(|v| v.strip_suffix('%')?.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.);
        let sparse = if let Some(pct) = sparse_percent {
            (f64::from(default) * pct / 100.).round() as u32
        } else {
            self.number(sparse_key, i, 1.)?.unwrap_or(0)
        };
        let vertical_shell = match self.text("vertical_shell_speed", i).as_deref() {
            Some("nil" | "") | None if self.vendor == "Bambulab" => slicer::ShellSpeed::Percent(80),
            Some("nil" | "") | None => d.vertical_shell,
            Some(s) if s.ends_with('%') => {
                slicer::ShellSpeed::Percent(self.positive("vertical_shell_speed", i, 1., 80)?)
            }
            Some(_) => slicer::ShellSpeed::Absolute(self.positive(
                "vertical_shell_speed",
                i,
                1.,
                d.skin_mm_s,
            )?),
        };
        Ok(ProcessSpeeds {
            vertical_shell,
            acceleration: slicer::AccelerationSettings {
                default,
                first: rate(&initial_layer_acceleration),
                outer: rate(&outer_wall_acceleration),
                sparse,
                inner: self.number("inner_wall_acceleration", i, 1.)?.unwrap_or(0),
                top: self.number("top_surface_acceleration", i, 1.)?.unwrap_or(0),
                travel: self.number("travel_acceleration", i, 1.)?.unwrap_or(0),
                first_travel: self
                    .number("initial_layer_travel_acceleration", i, 1.)?
                    .unwrap_or(0),
                short_travel: self
                    .number("travel_short_distance_acceleration", i, 1.)?
                    .unwrap_or(0),
            },
            sparse_percent,
            inner_wall_mm_s: self.number("inner_wall_speed", i, 1.)?.filter(|&v| v != 0),
            first_layer_mm_s: self.number("initial_layer_speed", i, 1.)?.filter(|&v| v != 0),
            first_fill_mm_s: self
                .number("initial_layer_infill_speed", i, 1.)?
                .filter(|&v| v != 0),
            wall_mm_s: self.positive("outer_wall_speed", i, 1., d.wall_mm_s)?,
            overhang: self.overhang(i, false)?,
            skin_mm_s: self.positive("internal_solid_infill_speed", i, 1., d.skin_mm_s)?,
            top_mm_s: self.number("top_surface_speed", i, 1.)?.filter(|&v| v != 0),
            smooth_coefficient_milli: if self.flag("smooth_speed_discontinuity_area").unwrap_or(bambu) {
                let default = if bambu { 80_000 } else { 0 };
                self.number("smooth_coefficient", 0, 1000.)?.unwrap_or(default)
            } else {
                0
            },
            gap_mm_s: self
                .number("gap_infill_speed", i, 1.)?
                .unwrap_or(d.gap_mm_s),
            infill_mm_s: self.positive("sparse_infill_speed", i, 1., d.infill_mm_s)?,
            travel_mm_s: self.positive("travel_speed", i, 1., d.travel_mm_s)?,
            default_acceleration,
            initial_layer_acceleration,
            outer_wall_acceleration,
        })
    }
    fn seam_gap(&mut self) -> Result<SeamGap, String> {
        // Studio v02.09.02.62, PrintConfig.cpp (coPercent). The BBL
        // process bundle omits this field even when Studio applies 15%.
        let studio = self.vendor == "Bambulab";
        let raw = self.text("seam_gap", 0);
        let Some(value) = raw.as_deref().filter(|v| !matches!(*v, "" | "nil")) else {
            let source = if studio { "Studio default · 15% of nozzle" } else { "Slicer default" };
            self.meta.origins.insert(OptionKey::SeamGap, source.into());
            return Ok(if studio {
                SeamGap::NozzlePercent(15.)
            } else {
                SeamGap::None
            });
        };
        self.origin(OptionKey::SeamGap, "seam_gap");
        let percent = value.strip_suffix('%');
        let number = percent
            .unwrap_or(value)
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.)
            .ok_or_else(|| format!("Invalid seam_gap · {value}"))?;
        if studio || percent.is_some() {
            Ok(SeamGap::NozzlePercent(number))
        } else if number * 1000. <= f64::from(u32::MAX) {
            Ok(SeamGap::FixedUm((number * 1000.).round() as u32))
        } else {
            Err(format!("Invalid seam_gap · {value}"))
        }
    }

    pub(super) fn process(&mut self) -> Result<ProcessProfile, String> {
        for (field, key) in [
            (LayerHeight, "layer_height"),
            (FirstLayerHeight, "initial_layer_print_height"),
            (Walls, "wall_loops"),
            (ElephantFoot, "elefant_foot_compensation"),
            (AutoBrim, "brim_type"),
            (BrimGap, "brim_object_gap"),
            (SliceClosingRadius, "slice_closing_radius"),
            (WallResolution, "resolution"),
            (LineWidth, "line_width"),
            (InfillOverlap, "infill_wall_overlap"),
            (TopLayers, "top_shell_layers"),
            (BottomLayers, "bottom_shell_layers"),
            (Infill, "sparse_infill_density"),
            (SparsePattern, "sparse_infill_pattern"),
            (InfillDirection, "infill_direction"),
            (WallSpeed, "outer_wall_speed"),
            (InnerWallSpeed, "inner_wall_speed"),
            (FirstLayerSpeed, "initial_layer_speed"),
            (FirstFillSpeed, "initial_layer_infill_speed"),
            (InfillSpeed, "sparse_infill_speed"),
            (GapSpeed, "gap_infill_speed"),
            (GapFilter, "filter_out_gap_fill"),
            (ThinWalls, "detect_thin_wall"),
            (SingleTopWall, "top_one_wall_type"),
            (TopAreaThreshold, "top_area_threshold"),
            (MonotonicBottom, "bottom_surface_pattern"),
            (MonotonicSubTop, "sub_top_surface_pattern"),
            (MonotonicTop, "top_surface_pattern"),
            (MinimumSparseArea, "minimum_sparse_infill_area"),
            (SingleFirstWall, "only_one_wall_first_layer"),
            (BridgeAngle, "bridge_angle"),
            (BridgeFlow, "bridge_flow"),
            (SkinSpeed, "internal_solid_infill_speed"),
            (VerticalShellSpeed, "vertical_shell_speed"),
            (TravelSpeed, "travel_speed"),
            (DefaultAccel, "default_acceleration"),
            (FirstAccel, "initial_layer_acceleration"),
            (OuterAccel, "outer_wall_acceleration"),
            (InnerAccel, "inner_wall_acceleration"),
            (TopAccel, "top_surface_acceleration"),
            (SparseAccel, "sparse_infill_acceleration"),
            (TravelAccel, "travel_acceleration"),
            (FirstTravelAccel, "initial_layer_travel_acceleration"),
            (ShortTravelAccel, "travel_short_distance_acceleration"),
        ] {
            self.origin(field, key);
        }
        let mut p = ProcessProfile::default();
        let layer = self.positive("layer_height", 0, 1000., 200)?;
        let first = self.positive("initial_layer_print_height", 0, 1000., layer)?;
        p.slice = SliceSettings {
            layer_height: layer as f32 / 1000.,
            first_layer_height: first as f32 / 1000.,
        };
        if !self.fields.contains_key("initial_layer_print_height") {
            self.origin(FirstLayerHeight, "layer_height");
        }
        let n = |v: u32| u8::try_from(v).map_err(|_| "Invalid layer or wall count".to_string());
        p.strength = Strength {
            walls: n(self.number("wall_loops", 0, 1.)?.unwrap_or(2))?,
            top_layers: n(self.number("top_shell_layers", 0, 1.)?.unwrap_or(3))?,
            bottom_layers: n(self.number("bottom_shell_layers", 0, 1.)?.unwrap_or(3))?,
            density: slicer::Density::new(n(self.number("sparse_infill_density", 0, 1.)?.unwrap_or(15))?)
                .ok_or("Invalid density")?,
            // The stock processes have a grid at 45 degrees. They still get the lines along the
            // axes that the reference prints were made with.
            sparse_pattern: match self.text("sparse_infill_pattern", 0).as_deref() {
                Some("gyroid") => slicer::SparsePattern::Gyroid,
                Some("grid" | "zig-zag" | "rectilinear") | None => slicer::SparsePattern::Rectilinear,
                Some(pattern) => {
                    let message = format!("Unsupported sparse infill pattern · {pattern}");
                    self.meta.diagnostics.push(message);
                    slicer::SparsePattern::Rectilinear
                }
            },
            infill_degrees: 0,
            infill_connections: Default::default(),
        };
        let line_width = self.number("line_width", 0, 1000.)?;
        // Studio uses the absolute process value for single-nozzle lift
        // detection, including an explicit zero. Preserve our role defaults.
        let base = line_width.filter(|v| *v != 0).unwrap_or(450);
        let first_um = if self.number("initial_layer_line_width", 0, 1000.)?.unwrap_or(0) > 0 {
            Some(self.width(FirstWidth, "initial_layer_line_width", base)?)
        } else {
            self.origin(FirstWidth, "initial_layer_line_width");
            None
        };
        let first_fill_um = if self.number("initial_layer_infill_line_width", 0, 1000.)?.unwrap_or(0) > 0 {
            Some(self.width(FirstFillWidth, "initial_layer_infill_line_width", base)?)
        } else {
            self.origin(FirstFillWidth, "initial_layer_infill_line_width");
            None
        };
        if self.vendor == "Bambulab" {
            p.bridges.enabled = true;
            // Studio v02.09.02.62, TriangleMeshSlicer.cpp:195–225,
            // 503–510. Only top edges contribute on an exact tie after
            // centering the mesh and placing it back on the plate.
            p.section_xy = slicer::SectionXY::Centered;
            p.section_z = slicer::SectionZ::Centered;
            p.plane_side = mesh::PlaneSide::Below;
            p.bead_shape = slicer::BeadShape::Rounded;
            p.routing = slicer::Routing::Studio;
        }
        // Studio supplies this default in the resolved listing even
        // when the process JSON omits the switch.
        p.vertical_shell = match self.text("ensure_vertical_shell_thickness", 0).as_deref() {
            Some("enabled" | "1" | "true") => slicer::VerticalShell::Enabled,
            Some("partial") => slicer::VerticalShell::Partial,
            Some("disabled" | "0" | "false") => slicer::VerticalShell::Disabled,
            None if self.vendor == "Bambulab" => slicer::VerticalShell::Enabled,
            None => slicer::VerticalShell::Disabled,
            Some(mode) => {
                self.meta
                    .diagnostics
                    .push(format!("Unsupported vertical shell mode · {mode}"));
                slicer::VerticalShell::Disabled
            }
        };
        p.top_shell_thickness_um = self
            .number("top_shell_thickness", 0, 1000.)?
            .unwrap_or_default();
        p.bottom_shell_thickness_um = self
            .number("bottom_shell_thickness", 0, 1000.)?
            .unwrap_or_default();
        let studio = self.vendor == "Bambulab";
        let mut switch = |key, fallback| match self.text(key, 0).as_deref() {
            Some("1" | "true") => Ok(true),
            Some("0" | "false") => Ok(false),
            None => Ok(fallback),
            Some(s) => Err(format!("Invalid {key} · {s}")),
        };
        p.detect_narrow_internal_solid_infill = switch("detect_narrow_internal_solid_infill", studio)?;
        p.detect_floating_vertical_shell = switch("detect_floating_vertical_shell", studio)?;
        p.seam_placement_away_from_overhangs = switch("seam_placement_away_from_overhangs", false)?;
        let thin = switch("detect_thin_wall", false)?;
        let first = switch("only_one_wall_first_layer", false)?;
        p.loop_direction = match self.text("print_in_clockwise", 0).as_deref() {
            Some("1" | "true") => slicer::LoopDirection::Clockwise,
            Some("0" | "false") => slicer::LoopDirection::CounterClockwise,
            None if studio => slicer::LoopDirection::CounterClockwise,
            None => slicer::LoopDirection::Source,
            Some(s) => return Err(format!("Invalid print_in_clockwise · {s}")),
        };
        let minimum = self.number("minimum_sparse_infill_area", 0, 1000.)?;
        let top_pattern = match self.text("top_surface_pattern", 0).as_deref() {
            Some("monotonicline") => slicer::TopPattern::MonotonicLines,
            Some("monotonic") => slicer::TopPattern::Monotonic,
            _ => slicer::TopPattern::Rectilinear,
        };
        let monotonic_bottom = matches!(
            self.text("bottom_surface_pattern", 0).as_deref(),
            Some("monotonic")
        );
        // PrintConfig defaults the supporting solid layer to ipMonotonic.
        let monotonic_sub_top = self
            .text("sub_top_surface_pattern", 0)
            .map_or(studio, |pattern| pattern == "monotonic");
        let patterned = top_pattern != slicer::TopPattern::Rectilinear;
        if studio || minimum.is_some() || patterned || monotonic_bottom || monotonic_sub_top {
            p.surfaces = Some(slicer::SurfaceSettings {
                minimum_sparse_area_milli_mm2: minimum.unwrap_or(15_000),
                top_pattern,
                monotonic_bottom,
                monotonic_sub_top,
            });
        }
        let generator = self.text("wall_generator", 0);
        if matches!(generator.as_deref(), Some("classic")) || (studio && generator.is_none()) {
            let top_one_wall = match self.text("top_one_wall_type", 0).as_deref() {
                Some("not apply") => slicer::TopOneWall::Off,
                Some("topmost") => slicer::TopOneWall::Topmost,
                Some("all top") => slicer::TopOneWall::All,
                None if studio => slicer::TopOneWall::All,
                None => slicer::TopOneWall::Off,
                Some(other) => return Err(format!("Invalid top_one_wall_type · {other}")),
            };
            let threshold = self.number("top_area_threshold", 0, 1.)?.unwrap_or(200);
            if threshold > 500 {
                return Err("Top area threshold exceeds 500%".into());
            }
            p.classic = Some(slicer::ClassicSettings {
                top_one_wall,
                top_area_threshold_percent: threshold as u16,
                only_one_wall_first_layer: first,
                detect_thin_wall: thin,
                detect_overhang_wall: self.flag("detect_overhang_wall").unwrap_or(studio),
                filter_out_gap_fill_um: self.number("filter_out_gap_fill", 0, 1000.)?.unwrap_or(0),
            });
        }
        p.infill_retraction = match self.text("reduce_infill_retraction_mode", 0).as_deref() {
            Some("Auto") => InfillRetraction::Auto,
            Some("Enabled") => InfillRetraction::Enabled,
            Some("Disabled") => InfillRetraction::Disabled,
            None if self.flag("reduce_infill_retraction") == Some(true) => InfillRetraction::Enabled,
            None => InfillRetraction::Disabled,
            Some(mode) => {
                self.meta
                    .diagnostics
                    .push(format!("Unsupported infill retraction mode · {mode}"));
                InfillRetraction::Disabled
            }
        };
        // Bambu's field may also be a distance. Never read a millimetre
        // value as a percentage when importing an unfamiliar bundle.
        if let Some(raw) = self.text("infill_wall_overlap", 0) {
            if let Some(percent) = raw.strip_suffix('%') {
                p.infill_overlap_percent = percent
                    .parse::<u8>()
                    .ok()
                    .filter(|v| *v <= 100)
                    .ok_or_else(|| format!("Invalid infill_wall_overlap · {raw}"))?;
            } else if raw != "0" {
                self.used.remove("infill_wall_overlap");
                self.meta
                    .diagnostics
                    .push(format!("Unsupported absolute infill overlap · {raw}"));
                self.meta.origins.insert(InfillOverlap, "Slicer default".into());
            }
        }
        p.bridges.flow_permille = self.positive("bridge_flow", 0, 1000., 1000)?;
        p.bridges.angle_degrees = self
            .number("bridge_angle", 0, 1.)?
            .unwrap_or(0)
            .try_into()
            .map_err(|_| "Invalid bridge angle")?;
        if p.bridges.angle_degrees > 180 {
            return Err("Invalid bridge angle".into());
        }
        p.bridges.thick_external = self.flag("thick_bridges").unwrap_or(false);
        p.elephant_foot_um = self.number("elefant_foot_compensation", 0, 1000.)?.unwrap_or(0);
        p.brim.gap_um = self.number("brim_object_gap", 0, 1000.)?.unwrap_or(0);
        p.brim.auto = match self.text("brim_type", 0).as_deref() {
            Some("auto_brim") => true,
            Some("no_brim") => false,
            None => studio,
            Some(kind) => {
                self.meta.diagnostics.push(format!("Unsupported brim · {kind}"));
                false
            }
        };
        p.slice_closing_radius_um = self
            .number("slice_closing_radius", 0, 1000.)?
            .unwrap_or(if studio { 49 } else { 0 });
        p.wall_resolution.max_deviation_um = self.number("resolution", 0, 1000.)?.unwrap_or(0);
        p.widths = LineWidths {
            base_um: line_width.unwrap_or(if self.vendor == "Bambulab" { 400 } else { base }),
            first_um,
            first_fill_um,
            outer_um: self.width(OuterWidth, "outer_wall_line_width", base)?,
            inner_um: self.width(InnerWidth, "inner_wall_line_width", base)?,
            solid_um: self.width(SolidWidth, "internal_solid_infill_line_width", base)?,
            top_um: self.width(TopWidth, "top_surface_line_width", base)?,
            sparse_um: self.width(SparseWidth, "sparse_infill_line_width", base)?,
        };
        p.seam_gap = self.seam_gap()?;
        self.meta.seam_origin = Some(
            self.fields
                .get("seam_position")
                .map_or("Slicer default", |(name, _)| *name)
                .into(),
        );
        match self.text("seam_position", 0).as_deref() {
            Some("aligned") => p.seam = Seam::Aligned,
            Some("front") => p.seam = Seam::Front,
            Some("back" | "rear") | None => {}
            Some(s) => {
                self.meta.seam_origin = Some("Slicer default".into());
                self.used.remove("seam_position");
                self.meta
                    .diagnostics
                    .push(format!("Seam “{s}” approximated by rear"));
            }
        }
        let ids = self.values("print_extruder_id");
        let variants = self.values("print_extruder_variant");
        p.speeds = self.speeds(standard_slot(&ids, &variants, 0))?;
        for tool in ids
            .iter()
            .filter_map(|s| s.parse::<usize>().ok())
            .filter(|i| *i > 1)
            .collect::<BTreeSet<_>>()
        {
            p.tool_speeds
                .insert(tool - 1, self.speeds(standard_slot(&ids, &variants, tool - 1))?);
        }
        Ok(p)
    }
}
