use super::*;
use crate::SeamGap;
use OptionKey::*;
use std::sync::LazyLock;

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

/// Of lines if a preset asks for one from the nozzle, which we do not have.
const STANDARD_WIDTH_UM: u32 = 450;

/// Settings that change Studio's listing and have no port, with the value that changes nothing.
const UNPORTED: [(&str, &str); 72] = [
    ("accel_to_decel_enable", "0"),
    ("alternate_extra_wall", "0"),
    ("aux_fan_independent_control", "0"),
    ("bottom_surface_density", "100"),
    ("conformal_infill", "0"),
    ("cooling_slowdown_logic", "uniform_cooling"),
    ("counterbore_hole_bridging", "none"),
    ("default_ams_type", "-1"),
    ("default_jerk", "0"),
    ("default_nozzle_volume_type", "Standard"),
    ("draft_shield", "disabled"),
    ("enable_circle_compensation", "0"),
    ("enable_height_slowdown", "0"),
    ("enable_pressure_advance", "0"),
    ("enable_support", "0"),
    ("enable_wrapping_detection", "0"),
    ("enforce_support_layers", "0"),
    ("exclude_object", "0"),
    ("farthest_point_timelapse", "0"),
    ("filament_adaptive_volumetric_speed", "0"),
    ("filament_retract_restart_extra", "0"),
    ("filament_scarf_seam_type", "none"),
    ("filament_shrink", "100"),
    ("filament_velocity_adaptation_factor", "1"),
    ("fill_multiline", "1"),
    ("fuzzy_skin", "none"),
    ("gcode_add_line_number", "0"),
    ("gcode_flavor", "marlin"),
    ("infill_combination", "0"),
    ("initial_layer_flow_ratio", "1"),
    ("interface_shells", "0"),
    ("interlocking_beam", "0"),
    ("internal_solid_infill_pattern", "zig-zag"),
    ("ironing_type", "no ironing"),
    ("is_infill_first", "0"),
    ("machine_min_extruding_rate", "0"),
    ("machine_min_travel_rate", "0"),
    ("monotonic_travel_into_wall", "0"),
    ("no_slow_down_for_cooling_on_outwalls", "0"),
    ("ooze_prevention", "0"),
    ("overhang_threshold_participating_cooling", "95"),
    ("periodic_modifier", "0"),
    ("post_process", ""),
    ("precise_outer_wall", "0"),
    ("precise_z_height", "0"),
    ("print_flow_ratio", "1"),
    ("printer_structure", "corexy"),
    ("printing_by_object_gcode", ""),
    ("raft_layers", "0"),
    ("reduce_crossing_wall", "0"),
    ("retract_restart_extra", "0"),
    ("role_base_wipe_speed", "1"),
    ("seam_slope_type", "none"),
    ("silent_mode", "0"),
    ("skirt_loops", "0"),
    ("slicing_mode", "regular"),
    ("sparse_infill_anchor", "400"),
    ("sparse_infill_anchor_max", "20"),
    ("spiral_mode", "0"),
    ("support_chamber_temp_control", "0"),
    ("sync_auxiliary_fan_to_second_fan", "0"),
    ("timelapse_type", "0"),
    ("top_solid_infill_flow_ratio", "1"),
    ("top_surface_density", "100"),
    ("travel_speed_z", "0"),
    ("use_firmware_retraction", "0"),
    ("use_relative_e_distances", "1"),
    ("wall_generator", "classic"),
    ("wall_sequence", "inner wall/outer wall"),
    ("xy_contour_compensation", "0"),
    ("xy_hole_compensation", "0"),
    ("z_direction_outwall_speed_continuous", "0"),
];

/// The same for settings that only OrcaSlicer has.
const UNPORTED_ORCA: [(&str, &str); 8] = [
    ("bridge_density", "100"),
    ("extra_perimeters_on_overhangs", "0"),
    ("hole_to_polyhole", "0"),
    ("internal_bridge_density", "100"),
    ("internal_bridge_flow", "1"),
    ("overhang_reverse", "0"),
    ("staggered_inner_seams", "0"),
    ("wall_direction", "auto"),
];

/// What Studio takes for settings that a process leaves open, from its PrintConfig.cpp, where
/// `ProcessProfile::default()` has something of ours. The last three have no port. The widths of
/// single kinds of lines are not here, since they go by `line_width`, as in OrcaSlicer.
static OPEN: LazyLock<Vec<(&str, Value)>> = LazyLock::new(|| {
    let numbers = [
        ("bridge_speed", "25"),
        ("default_acceleration", "500"),
        ("gap_infill_speed", "30"),
        ("initial_layer_acceleration", "300"),
        ("initial_layer_infill_speed", "60"),
        ("initial_layer_print_height", "0.2"),
        ("initial_layer_speed", "30"),
        ("initial_layer_travel_acceleration", "500"),
        ("inner_wall_acceleration", "0"),
        ("inner_wall_speed", "60"),
        ("internal_solid_infill_speed", "100"),
        ("line_width", "0.4"),
        ("outer_wall_acceleration", "500"),
        ("outer_wall_speed", "60"),
        ("overhang_totally_speed", "10"),
        ("sparse_infill_density", "20%"),
        ("sparse_infill_speed", "100"),
        ("top_shell_layers", "4"),
        ("top_shell_thickness", "0.6"),
        ("top_surface_acceleration", "500"),
        ("top_surface_speed", "100"),
        ("travel_acceleration", "500"),
        ("travel_short_distance_acceleration", "250"),
        ("travel_speed", "120"),
    ];
    let others = [("skirt_loops", "1"), ("sparse_infill_pattern", "cubic"), ("wall_generator", "arachne")];
    numbers.into_iter().chain(others).map(|(key, value)| (key, value.into())).collect()
});

impl Reader<'_> {
    /// Name the settings that Studio would print with and we do not.
    fn unported(&mut self, index: usize) {
        let bambu = self.vendor == "Bambulab";
        let matters = |key| match key {
            // Other printers have a dialect of their own.
            "gcode_flavor" => bambu,
            // Studio reads these only for them.
            "accel_to_decel_enable" | "default_jerk" | "enable_pressure_advance" | "exclude_object" => !bambu,
            _ => true,
        };
        let known = UNPORTED.into_iter().chain(UNPORTED_ORCA);
        for (key, neutral) in known.filter(|(key, _)| matters(key)) {
            let Some(value) = self.raw(key, index) else { continue };
            let plain = match value.trim_end_matches('%') {
                "true" => "1",
                "false" | "Traditional" => "0",
                // Only that of a bed slinger changes the listing.
                "undefine" | "hbot" | "delta" if key == "printer_structure" => neutral,
                plain => plain,
            };
            let same = match (plain.parse::<f64>(), neutral.parse::<f64>()) {
                (Ok(value), Ok(neutral)) => value == neutral,
                _ => plain == neutral,
            };
            if !same && !matches!(plain, "" | "nil") {
                self.note(format!("Unsupported {key} · {value}"));
            }
        }
        // Below these Studio turns fuzzy skin off for good, and then simplifies all walls more.
        for (key, least) in [("fuzzy_skin_point_distance", 0.01), ("fuzzy_skin_thickness", 0.001)] {
            let small = |value: &String| value.parse::<f64>().is_ok_and(|value| value < least);
            if let Some(value) = self.raw(key, index).filter(small) {
                self.note(format!("Unsupported {key} · {value}"));
            }
        }
    }

    /// The pattern of infill if `ported` knows it.
    fn pattern<T>(&mut self, key: &'static str, ported: impl FnOnce(&str) -> Option<T>) -> Option<T> {
        let name = self.text(key, 0)?;
        let pattern = ported(&name);
        if pattern.is_none() {
            self.note(format!("Unsupported {key} · {name}"));
        }
        pattern
    }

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
            // Studio takes the default of an option for a name that it does not know, here and below.
            Some(name) => {
                self.note(format!("Unsupported {mode} · {name}"));
                Some(Spiral)
            }
        };
        let before_percent = self.number(before, i, 1.)?;
        if before_percent.is_some_and(|n| n > 100) {
            return Err("Retraction before wipe exceeds 100%".into());
        }
        // Studio's defaults for a printer.
        let below_um = self.number(below, i, 1000.)?.or((!filament).then_some(0));
        let strategy = strategy.or((!filament).then_some(Spiral));
        Ok(TransferDefaults {
            strategy,
            hop_um: self.number(hop, i, 1000.)?,
            above_um: self.number(above, i, 1000.)?,
            below_um,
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
        let [radius, rod] = ["extruder_clearance_max_radius", "extruder_clearance_height_to_rod"];
        for (field, key) in [
            (BedWidth, "printable_area"),
            (BedDepth, "printable_area"),
            (BuildHeight, "printable_height"),
            (HeadRadius, radius),
            (GantryHeight, rod),
            (Junction, "junction_deviation"),
            (RetractDistance, "retraction_length"),
            (RetractSpeed, "retraction_speed"),
            (DeretractSpeed, "deretraction_speed"),
            (HopHeight, "z_hop"),
            (HopAbove, "retract_lift_above"),
            (HopBelow, "retract_lift_below"),
            (WipeDistance, "wipe_distance"),
            (BeforeWipe, "retract_before_wipe"),
            (MinTravel, "retraction_minimum_travel"),
        ] {
            self.origin(field, key);
        }
        self.switch_origins([
            (Switch::LayerRetraction, "retract_when_changing_layer"),
            (Switch::LiftStrategy, "z_hop_types"),
            (Switch::Wipe, "wipe"),
            (Switch::FirstLayerScan, "scan_first_layer"),
        ]);
        motion.build_height_um = self.positive("printable_height", 0, 1000., 0)?;
        for (field, key) in [(HeadRadius, radius), (GantryHeight, rod)] {
            if !self.fields.contains_key(key) {
                self.meta.origins.insert(field, "Studio default".into());
            }
        }
        // Studio does not read `extruder_clearance_radius`, OrcaSlicer's name for the head.
        let c = slicer::ToolheadClearance::STUDIO;
        let distance = "extruder_clearance_dist_to_rod";
        // Studio does not print with zero, but for the distance.
        motion.clearance = slicer::ToolheadClearance {
            radius_um: self.positive(radius, 0, 1000., c.radius_um)?,
            gantry_height_um: self.positive(rod, 0, 1000., c.gantry_height_um)?,
            rod_distance_um: self.number(distance, 0, 1000.)?.unwrap_or(c.rod_distance_um),
            lid_height_um: self.positive("extruder_clearance_height_to_lid", 0, 1000., c.lid_height_um)?,
            nozzle_height_um: self.positive("nozzle_height", 0, 1000., c.nozzle_height_um)?,
        };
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
            self.unported(slot);
            let nozzle_um = self.positive("nozzle_diameter", i, 1000., 0)?;
            if !(50..=5000).contains(&nozzle_um) {
                return Err("Implausible nozzle diameter".into());
            }
            let mut r = RetractionSettings::default();
            r.distance_um = self
                .number("retraction_length", slot, 1000.)?
                .unwrap_or(r.distance_um);
            r.speed_mm_s = self.rounded("retraction_speed", slot)?.unwrap_or(r.speed_mm_s);
            if r.speed_mm_s == 0 {
                return Err("Expected positive retraction_speed".into());
            }
            r.deretract_mm_s = self.rounded("deretraction_speed", slot)?.filter(|&v| v != 0);
            r.on_layer_change = self
                .sourced_flag("retract_when_changing_layer", slot)
                .is_some_and(|s| s.value);
            r.min_travel_um = self
                .number("retraction_minimum_travel", slot, 1000.)?
                .unwrap_or(r.min_travel_um);
            // Studio takes this height if the preset has none, or zero.
            let min = self.number("min_layer_height", i, 1000.)?.filter(|v| *v != 0).unwrap_or(70);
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
            air_filtration: self.flag("support_air_filtration"),
            scan_first_layer: self.flag("scan_first_layer"),
            relative_e: self.flag("supports_relative_e"),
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
    fn overhang_fan(&mut self) -> Result<slicer::OverhangFan, String> {
        let enabled = self.flag("enable_overhang_bridge_fan") != Some(false);
        let degree = match self.text("overhang_fan_threshold", 0).as_deref() {
            Some("0%") => 0,
            // Studio reads the 5% of old profiles as 10%.
            Some("5%" | "10%") => 1,
            Some("25%") => 2,
            Some("50%") => 3,
            Some("75%") => 4,
            Some("95%") | None => 5,
            Some(name) => {
                self.note(format!("Unsupported overhang_fan_threshold · {name}"));
                5
            }
        };
        Ok(slicer::OverhangFan {
            degree: enabled.then_some(degree),
            percent: self.fan_percent("overhang_fan_speed")?.unwrap_or(100),
            lead_ms: self.number("pre_start_fan_time", 0, 1000.)?.unwrap_or(0),
        })
    }

    fn fan_percent(&mut self, key: &'static str) -> Result<Option<u32>, String> {
        let percent = self.integer(key, 0)?;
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
            (SlowShortLayers, "slow_down_for_layer_cooling"),
            (MinLayerTime, "slow_down_layer_time"),
            (MinPrintSpeed, "slow_down_min_speed"),
            (Diameter, "filament_diameter"),
            (Multiplier, "filament_flow_ratio"),
            (MaxFlow, "filament_max_volumetric_speed"),
            (RetractDistance, "filament_retraction_length"),
            (RetractSpeed, "filament_retraction_speed"),
            (DeretractSpeed, "filament_deretraction_speed"),
            (HopHeight, "filament_z_hop"),
            (HopAbove, "filament_retract_lift_above"),
            (HopBelow, "filament_retract_lift_below"),
            (WipeDistance, "filament_wipe_distance"),
            (BeforeWipe, "filament_retract_before_wipe"),
            (MinTravel, "filament_retraction_minimum_travel"),
        ] {
            self.origin(field, key);
        }
        self.switch_origins([
            (Switch::LayerRetraction, "filament_retract_when_changing_layer"),
            (Switch::LiftStrategy, "filament_z_hop_types"),
            (Switch::Wipe, "filament_wipe"),
            (Switch::InfillRetraction, "filament_metal_stickiness"),
            (Switch::OverhangFan, "overhang_fan_threshold"),
            (Switch::FullFanLayer, "full_fan_speed_layer"),
            (Switch::SlowLayerFan, "reduce_fan_stop_start_freq"),
        ]);
        let variants = self.values("filament_extruder_variant");
        let i = variants.iter().position(|v| v.contains("Standard")).unwrap_or(0);
        self.unported(i);
        let flow = self.number("filament_max_volumetric_speed", i, 1000.)?;
        if flow == Some(0) {
            self.meta
                .diagnostics
                .push("Unlimited flow replaced with preview default 12 mm³/s".into());
        }
        let first_nozzle_c = self.integer("nozzle_temperature_initial_layer", i)?;
        let nozzle_c = self.integer("nozzle_temperature", i)?;
        let first_bed_c = self.integer("hot_plate_temp_initial_layer", 0)?;
        let bed_c = self.integer("hot_plate_temp", 0)?;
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
            self.integer("close_additional_fan_first_x_layers", 0)?,
            self.integer("additional_fan_full_speed_layer", 0)?,
        ) {
            (Some(percent), Some(off_layers), Some(full_layer)) => Some(slicer::AuxiliaryFanSettings {
                off_layers,
                percent,
                first_percent: self.fan_percent("first_x_layer_fan_speed")?.unwrap_or(0),
                full_layer,
            }),
            _ => None,
        };
        let retract_speed_mm_s = self.rounded("filament_retraction_speed", i)?;
        if retract_speed_mm_s == Some(0) {
            // Studio rounds less than 0.5, too.
            let value = self.raw("filament_retraction_speed", i).unwrap_or_default();
            self.note(format!("Unsupported filament_retraction_speed · {value}"));
        }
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
                filament_diameter_nm: self.positive("filament_diameter", 0, 1e6, 1_750_000)?,
                multiplier_bp: self.positive("filament_flow_ratio", i, 10_000., 10_000)?,
            },
            max_flow_milli: flow.filter(|&v| v != 0),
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
            first_fan_layers: self.integer("close_fan_the_first_x_layers", 0)?,
            first_fan_percent,
            fan_threshold_ms: self.layer_time("fan_cooling_layer_time")?,
            slow_short_layers: self.flag("slow_down_for_layer_cooling") != Some(false),
            min_layer_ms: self.layer_time("slow_down_layer_time")?,
            min_print_mm_s: Some(self.speed("slow_down_min_speed", i)?.unwrap_or(Speed::new(10)))
                .filter(|&speed| speed != Speed::ZERO),
            fan_min_percent,
            fan_max_percent,
            fan_keeps_running: self.flag("reduce_fan_stop_start_freq").unwrap_or(false),
            full_fan_layer: self.integer("full_fan_speed_layer", 0)?,
            overhang_fan: Some(self.overhang_fan()?),
            retract_distance_um: self.number("filament_retraction_length", i, 1000.)?,
            retract_speed_mm_s: retract_speed_mm_s.filter(|&v| v != 0),
            deretract_speed_mm_s: self.rounded("filament_deretraction_speed", i)?,
            retract_on_layer_change: self
                .sourced_flag("filament_retract_when_changing_layer", i)
                .map(|s| s.value),
            // Studio treats its default, None, like Low.
            allow_auto_reduction: match self.text("filament_metal_stickiness", i).as_deref() {
                Some("Low" | "None") | None => true,
                Some("Medium" | "High") => false,
                Some(name) => {
                    self.note(format!("Unsupported filament_metal_stickiness · {name}"));
                    true
                }
            },
            retract_min_travel_um: self.number("filament_retraction_minimum_travel", i, 1000.)?,
            compatible_processes: self.ids("compatible_prints"),
        })
    }

    /// The base is None if `line_width` is 0, too.
    fn width(&mut self, k: OptionKey, key: &'static str, base: Option<u32>) -> Result<u32, String> {
        let raw = self.text(key, 0).unwrap_or_default();
        let value = if raw.ends_with('%') {
            self.number(key, 0, f64::from(base.unwrap_or(STANDARD_WIDTH_UM)) / 100.)?
        } else {
            self.number(key, 0, 1000.)?
        };
        let explicit = value.filter(|v| *v != 0);
        self.origin(k, if explicit.is_some() { key } else { "line_width" });
        if explicit.or(base).is_none() {
            // Studio then derives a width from the nozzle.
            self.note("Unsupported line_width · 0".into());
        }
        let width = explicit.or(base).unwrap_or(STANDARD_WIDTH_UM);
        if !(10..=10_000).contains(&width) {
            return Err(format!("Invalid {key}"));
        }
        Ok(width)
    }
    // A partial profile cannot supply safe machine setup commands. In
    // particular never substitute the built-in XYZ defaults for missing fields.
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
        let enabled = self.sourced_flag(switch, i).is_none_or(|s| s.value);
        let mut read = |field, process_key, material_key| -> Result<Option<Speed>, String> {
            let key = if filament { material_key } else { process_key };
            self.origin(field, key);
            if self.text(key, i).is_some_and(|s| s.ends_with('%')) {
                return Err(format!("Expected absolute speed for {key}"));
            }
            self.speed(key, i)
        };
        let bridge_mm_s = read(BridgeSpeed, "bridge_speed", "filament_bridge_speed")?
            .unwrap_or(slicer::SpeedSettings::default().bridge_mm_s);
        if bridge_mm_s == Speed::ZERO {
            return Err("Expected positive bridge speed".into());
        }
        let open_keys = ["overhang_totally_speed", "filament_overhang_totally_speed"];
        let unsupported = read(OverhangWallSpeed, open_keys[0], open_keys[1])?.or(Some(Speed::new(10)));
        let bands_mm_s = [
            read(
                OverhangQuarter,
                "overhang_1_4_speed",
                "filament_overhang_1_4_speed",
            )?
            .unwrap_or_default(),
            read(OverhangHalf, "overhang_2_4_speed", "filament_overhang_2_4_speed")?.unwrap_or_default(),
            read(
                OverhangThreeQuarters,
                "overhang_3_4_speed",
                "filament_overhang_3_4_speed",
            )?
            .unwrap_or_default(),
            read(OverhangFull, "overhang_4_4_speed", "filament_overhang_4_4_speed")?.unwrap_or_default(),
        ];
        if enabled && unsupported == Some(Speed::ZERO) {
            // Studio goes as fast as the filament flows. We do not slow down.
            self.note(format!("Unsupported {} · 0", open_keys[usize::from(filament)]));
        }
        Ok(OverhangSpeeds {
            bridge_mm_s,
            unsupported_mm_s: unsupported.filter(|&v| enabled && v != Speed::ZERO),
            bands_mm_s,
        })
    }

    fn speeds(&mut self, i: usize) -> Result<ProcessSpeeds, String> {
        let d = ProcessSpeeds::default();
        let default_acceleration = self.nonnegative("default_acceleration", i);
        let initial_layer_acceleration = self.nonnegative("initial_layer_acceleration", i);
        let outer_wall_acceleration = self.nonnegative("outer_wall_acceleration", i);
        let exact = |a: &Option<Sourced<f64>>| a.as_ref().map_or(0., |v| v.value);
        let rate = |a| exact(a).round() as u32;
        let sparse_key = "sparse_infill_acceleration";
        let sparse_percent = self
            .text(sparse_key, i)
            .and_then(|v| v.strip_suffix('%')?.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.);
        let sparse = if let Some(pct) = sparse_percent {
            (exact(&default_acceleration) * pct / 100.).round() as u32
        } else {
            self.rounded(sparse_key, i)?.unwrap_or(0)
        };
        let vertical_shell = match self.speed_or_percent("vertical_shell_speed", i)? {
            None => d.vertical_shell,
            Some(SpeedOrPercent::Percent(0) | SpeedOrPercent::Absolute(Speed::ZERO)) => {
                return Err("Expected positive vertical_shell_speed".into());
            }
            Some(speed) => speed,
        };
        for key in ["initial_layer_speed", "initial_layer_infill_speed"] {
            if self.speed(key, i)? == Some(Speed::ZERO) {
                self.note(format!("Unsupported {key} · 0"));
            }
        }
        Ok(ProcessSpeeds {
            vertical_shell,
            acceleration: slicer::AccelerationSettings {
                default: rate(&default_acceleration),
                first: rate(&initial_layer_acceleration),
                outer: rate(&outer_wall_acceleration),
                sparse,
                inner: self.rounded("inner_wall_acceleration", i)?.unwrap_or(0),
                top: self.rounded("top_surface_acceleration", i)?.unwrap_or(0),
                travel: self.rounded("travel_acceleration", i)?.unwrap_or(0),
                first_travel: self.rounded("initial_layer_travel_acceleration", i)?.unwrap_or(0),
                short_travel: self.rounded("travel_short_distance_acceleration", i)?.unwrap_or(0),
            },
            sparse_percent,
            inner_wall_mm_s: self.own_speed("inner_wall_speed", i)?,
            small_loop: self.speed_or_percent("small_perimeter_speed", i)?.unwrap_or(d.small_loop),
            small_loop_um: self.number("small_perimeter_threshold", i, 1000.)?.unwrap_or(0),
            first_layer_mm_s: self.speed("initial_layer_speed", i)?.filter(|&v| v != Speed::ZERO),
            first_fill_mm_s: self
                .speed("initial_layer_infill_speed", i)?
                .filter(|&v| v != Speed::ZERO),
            wall_mm_s: self.positive_speed("outer_wall_speed", i, d.wall_mm_s)?,
            overhang: self.overhang(i, false)?,
            skin_mm_s: self.positive_speed("internal_solid_infill_speed", i, d.skin_mm_s)?,
            top_mm_s: self.own_speed("top_surface_speed", i)?,
            smooth_coefficient_milli: if self.flag("smooth_speed_discontinuity_area").unwrap_or(true) {
                self.number("smooth_coefficient", 0, 1000.)?.unwrap_or(d.smooth_coefficient_milli)
            } else {
                0
            },
            gap_mm_s: self.speed("gap_infill_speed", i)?.unwrap_or(d.gap_mm_s),
            infill_mm_s: self.positive_speed("sparse_infill_speed", i, d.infill_mm_s)?,
            travel_mm_s: self.positive_speed("travel_speed", i, d.travel_mm_s)?,
            default_acceleration,
            initial_layer_acceleration,
            outer_wall_acceleration,
        })
    }
    fn seam_gap(&mut self) -> Result<SeamGap, String> {
        // Studio v02.09.02.62, PrintConfig.cpp (coPercent). The BBL
        // process bundle omits this field even when Studio applies 15%.
        let raw = self.text("seam_gap", 0);
        let Some(value) = raw.as_deref().filter(|v| !matches!(*v, "" | "nil")) else {
            self.meta.origins.insert(OptionKey::SeamGap, "Studio default · 15% of nozzle".into());
            return Ok(SeamGap::NozzlePercent(15.));
        };
        self.origin(OptionKey::SeamGap, "seam_gap");
        let percent = value.strip_suffix('%');
        let number = percent
            .unwrap_or(value)
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.)
            .ok_or_else(|| format!("Invalid seam_gap · {value}"))?;
        // OrcaSlicer also has millimetres.
        if self.vendor == "Bambulab" || percent.is_some() {
            Ok(SeamGap::NozzlePercent(number))
        } else {
            Ok(SeamGap::FixedUm(self.number("seam_gap", 0, 1000.)?.unwrap_or(0)))
        }
    }

    pub(super) fn process(&mut self) -> Result<ProcessProfile, String> {
        for (key, value) in OPEN.iter() {
            self.fields.entry(key).or_insert(("Studio default", value));
        }
        for (field, key) in [
            (LayerHeight, "layer_height"),
            (FirstLayerHeight, "initial_layer_print_height"),
            (Walls, "wall_loops"),
            (ElephantFoot, "elefant_foot_compensation"),
            (AutoBrim, "brim_type"),
            (BrimGap, "brim_object_gap"),
            (SliceClosingRadius, "slice_closing_radius"),
            (WallResolution, "resolution"),
            (WallSeam, "seam_position"),
            (SeamsAvoidOverhangs, "seam_placement_away_from_overhangs"),
            (LineWidth, "line_width"),
            (InfillOverlap, "infill_wall_overlap"),
            (TopLayers, "top_shell_layers"),
            (BottomLayers, "bottom_shell_layers"),
            (Infill, "sparse_infill_density"),
            (SparsePattern, "sparse_infill_pattern"),
            (InfillDirection, "infill_direction"),
            (WallSpeed, "outer_wall_speed"),
            (InnerWallSpeed, "inner_wall_speed"),
            (SmallLoopSpeed, "small_perimeter_speed"),
            (SmallLoopRadius, "small_perimeter_threshold"),
            (FirstLayerSpeed, "initial_layer_speed"),
            (FirstFillSpeed, "initial_layer_infill_speed"),
            (InfillSpeed, "sparse_infill_speed"),
            (GapSpeed, "gap_infill_speed"),
            (GapFilter, "filter_out_gap_fill"),
            (ThinWalls, "detect_thin_wall"),
            (OverhangWalls, "detect_overhang_wall"),
            (SingleTopWall, "top_one_wall_type"),
            (TopAreaThreshold, "top_area_threshold"),
            (MonotonicBottom, "bottom_surface_pattern"),
            (MonotonicSubTop, "sub_top_surface_pattern"),
            (MonotonicTop, "top_surface_pattern"),
            (MinimumSparseArea, "minimum_sparse_infill_area"),
            (SingleFirstWall, "only_one_wall_first_layer"),
            (BridgeAngle, "bridge_angle"),
            (BridgeFlow, "bridge_flow"),
            (ThickBridges, "thick_bridges"),
            (SkinSpeed, "internal_solid_infill_speed"),
            (TopSpeed, "top_surface_speed"),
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
            (SupportSpeed, "support_speed"),
            (RaftGap, "raft_contact_distance"),
        ] {
            self.origin(field, key);
        }
        self.switch_origins([
            (Switch::PrintSequence, "print_sequence"),
            (Switch::VerticalShells, "ensure_vertical_shell_thickness"),
            (Switch::NarrowFill, "detect_narrow_internal_solid_infill"),
            (Switch::FloatingShells, "detect_floating_vertical_shell"),
            (Switch::ArcFitting, "enable_arc_fitting"),
            (Switch::LoopDirection, "print_in_clockwise"),
            (Switch::SmoothSpeeds, "smooth_speed_discontinuity_area"),
            (Switch::InfillRetraction, "reduce_infill_retraction_mode"),
        ]);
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
        let infill_degrees = match self.number("infill_direction", 0, 1.)?.unwrap_or(45) {
            degrees @ 0..=360 => degrees as u16,
            degrees => return Err(format!("Invalid infill_direction · {degrees}")),
        };
        let sparse_pattern = self.pattern("sparse_infill_pattern", |name| match name {
            "grid" => Some(slicer::SparsePattern::Grid),
            "gyroid" => Some(slicer::SparsePattern::Gyroid),
            "zig-zag" | "rectilinear" => Some(slicer::SparsePattern::Rectilinear),
            _ => None,
        });
        let n = |v: u32| u8::try_from(v).map_err(|_| "Invalid layer or wall count".to_string());
        p.strength = Strength {
            walls: n(self.integer("wall_loops", 0)?.unwrap_or(2))?,
            top_layers: n(self.integer("top_shell_layers", 0)?.unwrap_or(3))?,
            bottom_layers: n(self.integer("bottom_shell_layers", 0)?.unwrap_or(3))?,
            density: self
                .number("sparse_infill_density", 0, 100.)?
                .map_or(Some(p.strength.density), slicer::Density::from_hundredths)
                .ok_or("Invalid density")?,
            sparse_pattern: sparse_pattern.unwrap_or_default(),
            infill_degrees,
        };
        let line_width = self.number("line_width", 0, 1000.)?;
        // Studio uses the absolute process value for single-nozzle lift
        // detection, including an explicit zero. Preserve our role defaults.
        let base = line_width.filter(|&v| v != 0);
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
        p.sequence = match self.text("print_sequence", 0).as_deref() {
            Some("by object") => slicer::Sequence::ByObject,
            Some("by layer" | "") | None => slicer::Sequence::ByLayer,
            Some(name) => {
                self.note(format!("Unsupported print_sequence · {name}"));
                slicer::Sequence::ByLayer
            }
        };
        p.vertical_shell = match self.text("ensure_vertical_shell_thickness", 0).as_deref() {
            // The second words are OrcaSlicer's.
            Some("enabled" | "1" | "true" | "ensure_all") => slicer::VerticalShell::Enabled,
            // Before there were three choices, off was what is partial now.
            Some("partial" | "0" | "false") => slicer::VerticalShell::Partial,
            Some("disabled" | "none") => slicer::VerticalShell::Disabled,
            None => p.vertical_shell,
            Some(mode) => {
                self.note(format!("Unsupported ensure_vertical_shell_thickness · {mode}"));
                p.vertical_shell
            }
        };
        p.top_shell_thickness_um = self
            .number("top_shell_thickness", 0, 1000.)?
            .unwrap_or_default();
        p.bottom_shell_thickness_um = self
            .number("bottom_shell_thickness", 0, 1000.)?
            .unwrap_or_default();
        let mut switch = |key, fallback| match self.text(key, 0).as_deref() {
            Some("1" | "true") => Ok(true),
            Some("0" | "false") => Ok(false),
            None => Ok(fallback),
            Some(s) => Err(format!("Invalid {key} · {s}")),
        };
        p.detect_narrow_internal_solid_infill = switch("detect_narrow_internal_solid_infill", true)?;
        p.detect_floating_vertical_shell = switch("detect_floating_vertical_shell", true)?;
        p.seam_placement_away_from_overhangs = switch("seam_placement_away_from_overhangs", false)?;
        let thin = switch("detect_thin_wall", false)?;
        let first = switch("only_one_wall_first_layer", false)?;
        p.curves = match switch("enable_arc_fitting", false)? {
            true => slicer::Curves::Arcs,
            false => slicer::Curves::Lines,
        };
        p.loop_direction = match self.text("print_in_clockwise", 0).as_deref() {
            Some("1" | "true") => slicer::LoopDirection::Clockwise,
            Some("0" | "false") => slicer::LoopDirection::CounterClockwise,
            None => p.loop_direction,
            Some(s) => return Err(format!("Invalid print_in_clockwise · {s}")),
        };
        let minimum = self.number("minimum_sparse_infill_area", 0, 1000.)?;
        let top_pattern = self.pattern("top_surface_pattern", |name| match name {
            "monotonicline" => Some(slicer::TopPattern::MonotonicLines),
            "monotonic" => Some(slicer::TopPattern::Monotonic),
            "zig-zag" | "rectilinear" => Some(slicer::TopPattern::Rectilinear),
            _ => None,
        });
        let top_pattern = top_pattern.unwrap_or(slicer::TopPattern::Rectilinear);
        let monotonic = |name: &str| match name {
            "monotonic" => Some(true),
            "zig-zag" | "rectilinear" => Some(false),
            _ => None,
        };
        let monotonic_bottom = self.pattern("bottom_surface_pattern", monotonic).unwrap_or(false);
        // PrintConfig defaults the supporting solid layer to ipMonotonic.
        let monotonic_sub_top = self.pattern("sub_top_surface_pattern", monotonic).unwrap_or(true);
        p.surfaces = slicer::SurfaceSettings {
            minimum_sparse_area_milli_mm2: minimum.unwrap_or(15_000),
            top_pattern,
            monotonic_bottom,
            monotonic_sub_top,
        };
        let top_one_wall = match self.text("top_one_wall_type", 0).as_deref() {
            Some("not apply") => slicer::TopOneWall::Off,
            Some("topmost") => slicer::TopOneWall::Topmost,
            Some("all top") => slicer::TopOneWall::All,
            // OrcaSlicer's switch. Studio ignores it, and all of its own presets have it on.
            None if self.flag("only_one_wall_top") == Some(false) => slicer::TopOneWall::Off,
            None => slicer::TopOneWall::All,
            Some(name) => {
                self.note(format!("Unsupported top_one_wall_type · {name}"));
                slicer::TopOneWall::All
            }
        };
        let threshold = self.number("top_area_threshold", 0, 1.)?.unwrap_or(200);
        if threshold > 500 {
            return Err("Top area threshold exceeds 500%".into());
        }
        // The only walls that we have. `unported()` names others.
        self.used.insert("wall_generator");
        p.classic = slicer::ClassicSettings {
            top_one_wall,
            top_area_threshold_percent: threshold as u16,
            only_one_wall_first_layer: first,
            detect_thin_wall: thin,
            detect_overhang_wall: self.flag("detect_overhang_wall").unwrap_or(true),
            filter_out_gap_fill_um: self.number("filter_out_gap_fill", 0, 1000.)?.unwrap_or(0),
        };
        p.infill_retraction = match self.text("reduce_infill_retraction_mode", 0).as_deref() {
            Some("Auto") => InfillRetraction::Auto,
            Some("Enabled") => InfillRetraction::Enabled,
            Some("Disabled") => InfillRetraction::Disabled,
            None => p.infill_retraction,
            Some(mode) => {
                self.note(format!("Unsupported reduce_infill_retraction_mode · {mode}"));
                InfillRetraction::Auto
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
            } else if raw == "0" {
                p.infill_overlap_percent = 0;
            } else {
                self.used.remove("infill_wall_overlap");
                self.note(format!("Unsupported infill_wall_overlap · {raw}"));
                self.meta.origins.insert(InfillOverlap, "Slicer default".into());
            }
        }
        p.bridges.flow_permille = self.positive("bridge_flow", 0, 1000., 1000)?;
        p.bridges.angle_degrees = match self.number("bridge_angle", 0, 1.)?.unwrap_or(0) {
            degrees @ 0..=360 => degrees as u16,
            degrees => return Err(format!("Invalid bridge_angle · {degrees}")),
        };
        p.bridges.thick_external = self.flag("thick_bridges").unwrap_or(false);
        p.elephant_foot_um = self.number("elefant_foot_compensation", 0, 1000.)?.unwrap_or(0);
        p.brim.gap_um = self.number("brim_object_gap", 0, 1000.)?.unwrap_or(0);
        p.brim.auto = match self.text("brim_type", 0).as_deref() {
            Some("auto_brim") => true,
            Some("no_brim") => false,
            None => p.brim.auto,
            Some(kind) => {
                self.note(format!("Unsupported brim_type · {kind}"));
                // Studio has these, and we do not.
                !matches!(kind, "outer_only" | "inner_only" | "outer_and_inner" | "brim_ears")
            }
        };
        p.brim.support_mm_s = self.speed("support_speed", 0)?.unwrap_or(p.brim.support_mm_s);
        // Studio has no gap to a raft either if there is none to supports. It takes any number.
        let mut distance = |key| self.optional_setting(key, 0, |mm: &f64| mm.is_finite()).map(|mm| mm.value);
        let soluble = distance("support_top_z_distance") == Some(0.);
        let gap = distance("raft_contact_distance").unwrap_or(0.1);
        let free = self.flag("independent_support_layer_height").unwrap_or(true);
        p.raft_gap_nm = match (gap.max(0.) * 1e6).round() as i32 {
            _ if soluble => 0,
            gap if free => gap,
            gap => -gap,
        };
        p.slice_closing_radius_um = self
            .number("slice_closing_radius", 0, 1000.)?
            .unwrap_or(p.slice_closing_radius_um);
        let resolution = self.number("resolution", 0, 1000.)?;
        p.wall_resolution.max_deviation_um = resolution.unwrap_or(p.wall_resolution.max_deviation_um);
        p.widths = LineWidths {
            base_um: line_width.unwrap_or(400),
            first_um,
            first_fill_um,
            outer_um: self.width(OuterWidth, "outer_wall_line_width", base)?,
            inner_um: self.width(InnerWidth, "inner_wall_line_width", base)?,
            solid_um: self.width(SolidWidth, "internal_solid_infill_line_width", base)?,
            top_um: self.width(TopWidth, "top_surface_line_width", base)?,
            sparse_um: self.width(SparseWidth, "sparse_infill_line_width", base)?,
            inner_unset: self.number("inner_wall_line_width", 0, 1000.)?.unwrap_or(0) == 0,
        };
        p.seam_gap = self.seam_gap()?;
        p.seam = match self.text("seam_position", 0).as_deref() {
            Some("aligned") => Seam::Aligned,
            Some("nearest") => Seam::Nearest,
            Some("random") => Seam::Random,
            Some("back") => Seam::Rear,
            other => {
                if let Some(name) = other {
                    self.note(format!("Unsupported seam_position · {name}, aligned instead"));
                }
                self.meta.origins.insert(WallSeam, "Studio default · aligned".into());
                Seam::Aligned
            }
        };
        let ids = self.values("print_extruder_id");
        let variants = self.values("print_extruder_variant");
        let slot = standard_slot(&ids, &variants, 0);
        self.unported(slot);
        p.speeds = self.speeds(slot)?;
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
