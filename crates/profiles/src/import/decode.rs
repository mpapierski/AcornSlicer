use super::*;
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
        let machine = MachineProfile {
            model: self.text("printer_model", 0).unwrap_or_else(|| name.into()),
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

    pub(super) fn material(&mut self) -> Result<MaterialProfile, String> {
        for (field, key) in [
            (FirstNozzle, "nozzle_temperature_initial_layer"),
            (Nozzle, "nozzle_temperature"),
            (FirstBed, "hot_plate_temp_initial_layer"),
            (Bed, "hot_plate_temp"),
            (FirstFanLayers, "close_fan_the_first_x_layers"),
            (FirstFan, "first_x_layer_fan_speed"),
            (FanMin, "fan_min_speed"),
            (FanMax, "fan_max_speed"),
            (FanThreshold, "fan_cooling_layer_time"),
            (MinLayerTime, "slow_down_layer_time"),
            (MinPrintSpeed, "slow_down_min_speed"),
            (Diameter, "filament_diameter"),
            (Multiplier, "filament_flow_ratio"),
            (MaxFlow, "filament_max_volumetric_speed"),
            (RetractDistance, "filament_retraction_length"),
            (RetractSpeed, "filament_retraction_speed"),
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
        let mut fan_percent = |key| -> Result<Option<u32>, String> {
            let percent = self.number(key, 0, 1.)?;
            if percent.is_some_and(|p| p > 100) {
                return Err(format!("Invalid {key} · fan percentage above 100"));
            }
            Ok(percent)
        };
        let fan_min_percent = fan_percent("fan_min_speed")?;
        let fan_max_percent = fan_percent("fan_max_speed")?;
        let first_fan_percent = fan_percent("first_x_layer_fan_speed")?;
        Ok(MaterialProfile {
            kind: self.text("filament_type", 0).unwrap_or_else(|| "Unknown".into()),
            extrusion: ExtrusionSettings {
                filament_diameter_um: self.positive("filament_diameter", 0, 1000., 1750)?,
                multiplier_permille: self.positive("filament_flow_ratio", i, 1000., 1000)?,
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
            retract_distance_um: self.number("filament_retraction_length", i, 1000.)?,
            retract_speed_mm_s: self
                .number("filament_retraction_speed", i, 1.)?
                .filter(|v| *v > 0),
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
    fn speeds(&mut self, i: usize) -> Result<ProcessSpeeds, String> {
        let d = ProcessSpeeds::default();
        Ok(ProcessSpeeds {
            wall_mm_s: self.positive("outer_wall_speed", i, 1., d.wall_mm_s)?,
            skin_mm_s: self.positive("internal_solid_infill_speed", i, 1., d.skin_mm_s)?,
            infill_mm_s: self.positive("sparse_infill_speed", i, 1., d.infill_mm_s)?,
            travel_mm_s: self.positive("travel_speed", i, 1., d.travel_mm_s)?,
            default_acceleration: self.nonnegative("default_acceleration", i),
            initial_layer_acceleration: self.nonnegative("initial_layer_acceleration", i),
            outer_wall_acceleration: self.nonnegative("outer_wall_acceleration", i),
        })
    }
    pub(super) fn process(&mut self) -> Result<ProcessProfile, String> {
        for (field, key) in [
            (LayerHeight, "layer_height"),
            (FirstLayerHeight, "initial_layer_print_height"),
            (Walls, "wall_loops"),
            (TopLayers, "top_shell_layers"),
            (BottomLayers, "bottom_shell_layers"),
            (Infill, "sparse_infill_density"),
            (WallSpeed, "outer_wall_speed"),
            (InfillSpeed, "sparse_infill_speed"),
            (SkinSpeed, "internal_solid_infill_speed"),
            (TravelSpeed, "travel_speed"),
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
        };
        let base = self
            .number("line_width", 0, 1000.)?
            .filter(|v| *v != 0)
            .unwrap_or(450);
        let first_um = if self.number("initial_layer_line_width", 0, 1000.)?.unwrap_or(0) > 0 {
            Some(self.width(FirstWidth, "initial_layer_line_width", base)?)
        } else {
            self.origin(FirstWidth, "initial_layer_line_width");
            None
        };
        p.widths = LineWidths {
            first_um,
            outer_um: self.width(OuterWidth, "outer_wall_line_width", base)?,
            inner_um: self.width(InnerWidth, "inner_wall_line_width", base)?,
            solid_um: self.width(SolidWidth, "internal_solid_infill_line_width", base)?,
            sparse_um: self.width(SparseWidth, "sparse_infill_line_width", base)?,
        };
        self.meta.seam_origin = Some(
            self.fields
                .get("seam_position")
                .map_or("Slicer default", |(name, _)| *name)
                .into(),
        );
        match self.text("seam_position", 0).as_deref() {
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
