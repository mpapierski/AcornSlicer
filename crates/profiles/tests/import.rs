//! Small synthetic bundle. No vendor installation or network required.
use profiles::{Id, OptionKey, Registry};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;

struct Bundle(PathBuf);
impl Drop for Bundle {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Bundle {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "slicer-bundle-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("Demo")).unwrap();
        Self(path)
    }
    fn load(&self, docs: Vec<(&str, Value)>) -> Registry {
        let mut manifest = json!({"name":"Example","version":"2.3","machine_list":[],"process_list":[],"filament_list":[]});
        for (i, (kind, doc)) in docs.into_iter().enumerate() {
            let file = format!("{i}.json");
            fs::write(self.0.join("Demo").join(&file), doc.to_string()).unwrap();
            manifest[format!("{kind}_list")]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":doc["name"],"sub_path":file}));
        }
        fs::write(self.0.join("Demo.json"), manifest.to_string()).unwrap();
        let mut registry = Registry::default();
        registry.load_path(&self.0).unwrap();
        registry
    }
}

fn id(name: &str) -> Id {
    Id::new("Example", name)
}

#[test]
fn includes_inheritance_compatibility_tool_arrays_and_inert_templates() {
    let bundle = Bundle::new();
    let r=bundle.load(vec![
        ("machine",json!({"name":"Base","instantiation":"false","printable_area":["-100x-90","100x-90","100x90","-100x90"],
            "printable_height":"175","machine_max_speed_x":["500","300"],"gcode_flavor":"klipper","bed_exclude_area":["-100x-90","-80x-90","-80x-70","-100x-70"]})),
        ("machine",json!({"name":"Start","instantiation":false,"machine_start_gcode":"G28\n{opaque_vendor_code}","custom_option":"unknown","printable_height":"160"})),
        ("machine",json!({"name":"Dual","inherits":"Base","include":["Start"],"printable_height":170,
            "nozzle_diameter":["0.4","0.6"],"default_print_profile":"Quality","default_filament_profile":["PLA","PETG"],
            "printer_extruder_id":["1","1","2"],"printer_extruder_variant":["Standard","High Flow","Standard"],
            "extruder_printable_area":["-100x-90,80x-90,80x90,-100x90","-80x-90,100x-90,100x90,-80x90"],
            "extruder_printable_height":["160","155"],"extruder_offset":["0X0","2.5x3"],
            "retraction_length":["1","9","0.55"],"unprintable_filament_types":["","PETG,ABS"]})),
        ("process",json!({"name":"Foundation","instantiation":"false","layer_height":"0.21","wall_loops":"3","line_width":"0.45","sparse_infill_density":"27%"})),
        ("process",json!({"name":"Quality","inherits":"Foundation","wall_loops":2,"compatible_printers":["Dual"],
            "initial_layer_line_width":"110%","outer_wall_line_width":"0.42","print_extruder_id":["1","1","2"],
            "outer_wall_speed":[100,500,130],"travel_speed":["350","450","380"]})),
        ("process",json!({"name":"Different nozzle","compatible_printers":["Other"],"layer_height":"0.5"})),
        ("filament",json!({"name":"PLA","filament_type":["PLA"],"filament_max_volumetric_speed":["8.75"],"filament_flow_ratio":"0.99",
            "filament_retraction_length":["0.42"],"fan_max_speed":"87%","nozzle_temperature":["215"],"hot_plate_temp":["55"]})),
        ("filament",json!({"name":"PETG","filament_type":"PETG","filament_retraction_length":["nil"],"filament_diameter":"2.85"})),
    ]);
    assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
    assert_eq!(r.printers.len(), 1);
    let mut job = r.job_for(&id("Dual"), None).unwrap();
    let printer = &r.printers[&job.printer];
    assert_eq!(&*printer.meta.version, "2.3");
    assert_eq!(printer.data.machine.origin_um, [-100_000, -90_000]);
    assert_eq!(printer.data.tools[1].offset_um, [2500, 3000]);
    assert_eq!(printer.data.firmware.dialect, "klipper");
    assert_eq!(
        &*printer.meta.procedures["machine_start_gcode"],
        "G28\n{opaque_vendor_code}"
    );
    assert_eq!(&*printer.meta.procedure_origins["machine_start_gcode"], "Start");
    assert!(printer.meta.unsupported.iter().any(|k| &**k == "custom_option"));
    assert_eq!(r.processes_for(&job.printer).count(), 1);
    assert_eq!(r.materials[&job.materials[0]].data.fan_max_percent, Some(87));
    let a = r.resolve(&job).unwrap();
    assert_eq!(a.bed_surface, Some(profiles::BedSurface::HighTemp));
    assert_eq!(a.options.bed_size, [200., 180.]);
    assert_eq!(a.options.planning.profile.build_height_um, 170_000);
    assert_eq!(a.area.excluded[0][0], [0, 0]);
    assert_eq!(a.options.planning.widths.first_um, Some(495));
    assert_eq!(a.options.planning.widths.inner_um, 450);
    assert_eq!(a.options.strength.density.percent(), 27);
    assert_eq!(a.options.planning.machine.speed.max_flow_hundredths, 875);
    assert_eq!(a.options.planning.machine.retraction.distance_um, 420);
    assert_eq!(&*a.origins[&OptionKey::MaxX], "Base");
    assert_eq!(&*a.origins[&OptionKey::OuterWidth], "Quality");
    assert_eq!(&*a.origins[&OptionKey::InnerWidth], "Foundation");
    assert_eq!(&*a.origins[&OptionKey::RetractDistance], "PLA");
    assert_eq!(a.options.planning.machine.speed.wall_mm_s, 100);
    assert!(a.warnings.is_empty());
    job.active_tool = 1;
    let b = r.resolve(&job).unwrap();
    assert_eq!(b.options.planning.machine.speed.wall_mm_s, 130);
    assert_eq!(b.options.planning.machine.extrusion.filament_diameter_um, 2850);
    assert_eq!(b.options.planning.machine.retraction.distance_um, 550);
    assert_eq!(b.area.reach[0], [20_000, 0]);
    assert_eq!(b.area.reach_height_um, Some(155_000));
    assert!(b.warnings.iter().any(|s| s.contains("excludes PETG")));
    job.process = id("Different nozzle");
    assert!(
        r.resolve(&job)
            .unwrap()
            .warnings
            .iter()
            .any(|s| s.contains("incompatible"))
    );
    job.active_tool = 2;
    assert!(r.resolve(&job).is_err());
}

#[test]
fn malformed_presets_are_isolated_and_fallbacks_are_visible() {
    let r=Bundle::new().load(vec![
        ("machine",json!({"name":"Good","printable_area":["0x0","250x0","250x210","0x210"],"bed_exclude_area":["0x0"],"nozzle_diameter":0.4,"printable_height":200})),
        ("machine",json!({"name":"Missing","inherits":"Absent"})),
        ("machine",json!({"name":"Cycle","include":["Other"]})),
        ("machine",json!({"name":"Other","inherits":"Cycle","instantiation":false})),
        ("machine",json!({"name":"Bad coordinates","printable_area":["0x0","NaNx0","0x1"]})),
        ("process",json!({"name":"Broken","sparse_infill_density":"125%"})),
        ("process",json!({"name":"Draft","layer_height":0.55,"seam_position":"random"})),
        ("filament",json!({"name":"PLA","filament_flow_ratio":"NaN"})),
        ("filament",json!({"name":"Valid","filament_diameter":"1.75","compatible_printers_condition":"unhandled expression"})),
    ]);
    assert_eq!(r.diagnostics.len(), 5, "{:?}", r.diagnostics);
    assert_eq!(r.printers.len(), 1);
    let job = r.job_for(&id("Good"), None).unwrap();
    let o = r.resolve(&job).unwrap();
    assert!(!o.warnings.is_empty());
    assert_eq!(&*o.origins[&OptionKey::MaxY], "Slicer default");
    assert!(!r.processes[&id("Draft")].meta.diagnostics.is_empty());
    assert!(!r.materials[&id("Valid")].meta.diagnostics.is_empty());
}

#[test]
fn imported_thermal_cooling_and_firmware_reach_the_job_without_templates() {
    let r=Bundle::new().load(vec![
        ("machine",json!({"name":"Printer","printable_area":["-50x-50","50x-50","50x50","-50x50"],
            "nozzle_diameter":"0.4","printable_height":"100","gcode_flavor":"klipper","machine_start_gcode":"START_SECRET","machine_end_gcode":"END_SECRET"})),
        ("process",json!({"name":"Standard","layer_height":"0.2"})),
        ("filament",json!({"name":"Parent","instantiation":"false","nozzle_temperature":"205","hot_plate_temp":55,"fan_min_speed":"25%","fan_max_speed":"88%","fan_cooling_layer_time":"13.5","close_fan_the_first_x_layers":"2","first_x_layer_fan_speed":"5%","slow_down_layer_time":"7.25","slow_down_min_speed":"12"})),
        ("filament",json!({"name":"PLA","inherits":"Parent","nozzle_temperature_initial_layer":215,"filament_start_gcode":"VENDOR_PURGE"})),
        ("filament",json!({"name":"Other","inherits":"Parent","slow_down_for_layer_cooling":"0"})),
        ("filament",json!({"name":"Bad fan","inherits":"Parent","fan_max_speed":"101%"})),
    ]);
    assert_eq!(r.diagnostics.len(), 1);
    let mut job = r.job_for(&id("Printer"), None).unwrap();
    job.materials[0] = id("PLA");
    let resolved = r.resolve(&job).unwrap();
    let o = resolved.options;
    let settings = o.planning.job;
    assert_eq!(settings.firmware.dialect, slicer::Dialect::Klipper);
    assert_eq!(settings.firmware.origin_um, [-50000, -50000]);
    assert_eq!(
        settings.thermal,
        slicer::ThermalSettings {
            first_nozzle_c: 215,
            nozzle_c: 205,
            first_bed_c: 55,
            bed_c: 55
        }
    );
    assert_eq!(
        settings.fan,
        slicer::FanSettings {
            first_layers: 2,
            first_percent: 5,
            min_percent: 25,
            max_percent: 88,
            threshold_ms: 13500
        }
    );
    assert_eq!(settings.slowdown.min_layer_ms, 7250);
    assert_eq!(settings.slowdown.min_print_mm_s, 12);
    assert_eq!(&*resolved.origins[&OptionKey::FirstBed], "Parent");
    assert_eq!(&*resolved.origins[&OptionKey::FirstNozzle], "PLA");
    let engine = slicer::Slicer::default();
    let mut p = mesh::Plate::default();
    resolved.update_plate(&mut p);
    p.add("sample", mesh::Mesh::cuboid([0.; 3], [7., 7., 1.]))
        .unwrap();
    let plan = engine.plan_in_area(
        &p,
        o.slice,
        o.strength,
        &Default::default(),
        o.planning,
        resolved.area,
    );
    let report = engine
        .slice(plan, &std::sync::atomic::AtomicBool::new(false))
        .unwrap();
    let code = report.gcode.as_str();
    assert!(code.contains("M109 S215"));
    assert!(code.contains("SET_HEATER_TEMPERATURE HEATER=extruder TARGET=205"));
    assert!(code.contains("TURN_OFF_HEATERS"));
    for token in ["START_SECRET", "END_SECRET", "VENDOR_PURGE"] {
        assert!(!code.contains(token));
    }
    job.materials[0] = id("Other");
    let disabled = r.resolve(&job).unwrap();
    assert_eq!(disabled.options.planning.job.slowdown.min_layer_ms, 0);
    assert_eq!(&*disabled.origins[&OptionKey::MinLayerTime], "Other");
}

fn startup_bundle() -> Registry {
    let start = concat!(
        "{curr_bed_type} {bed_temperature_initial_layer_single}/{bed_temperature[0]} ",
        "{if curr_bed_type==\"Textured PEI Plate\"}adjust {endif}",
        "[default_acceleration] [outer_wall_acceleration] {outer_wall_volumetric_speed} ",
        "{flush_volumetric_speeds[0]} {flush_temperatures[0]}",
    );
    Bundle::new().load(vec![
        (
            "machine",
            json!({
                "name":"Printer", "printable_area":["0x0","200x0","200x200","0x200"],
                "printable_height":200, "nozzle_diameter":"0.4", "machine_start_gcode":start,
                "layer_change_gcode":"L{layer_num+1}", "default_filament_profile":"PLA",
                "default_print_profile":"Standard"
            }),
        ),
        (
            "process",
            json!({
                "name":"Standard", "print_extruder_id":["1","1"],
                "print_extruder_variant":["High Flow","Standard"], "layer_height":0.2,
                "outer_wall_line_width":0.42, "outer_wall_speed":[350,200],
                "default_acceleration":["999","10000"], "outer_wall_acceleration":[888,5000]
            }),
        ),
        (
            "process",
            json!({"name":"Fast","inherits":"Standard","prime_volume_mode":"Fast"}),
        ),
        (
            "filament",
            json!({
                "name":"Base", "instantiation":false, "hot_plate_temp":55, "cool_plate_temp":0,
                "textured_plate_temp":58, "textured_plate_temp_initial_layer":62,
                "filament_extruder_variant":["High Flow","Standard"],
                "filament_flush_volumetric_speed":[40,0], "filament_flush_temp":[260,0],
                "filament_flush_temp_fast":[270,250]
            }),
        ),
        (
            "filament",
            json!({
                "name":"PLA","inherits":"Base","filament_max_volumetric_speed":[29,21],
                "nozzle_temperature_range_high":240
            }),
        ),
        ("filament", json!({"name":"Unknown","inherits":"Base"})),
        (
            "filament",
            json!({
                "name":"Explicit","inherits":"PLA","filament_flush_temp":235,
                "filament_flush_volumetric_speed":"17.25"
            }),
        ),
    ])
}

fn start_preview(r: &Registry, j: &profiles::Job, s: &slicer::Slicer) -> slicer::Report {
    let resolved = r.resolve(j).unwrap();
    let o = resolved.options;
    let mut plate = mesh::Plate::new(o.bed_size);
    plate
        .add("test", mesh::Mesh::cuboid([0.; 3], [8., 8., 1.]))
        .unwrap();
    let plan = s
        .plan_in_area(
            &plate,
            o.slice,
            o.strength,
            &Default::default(),
            o.planning,
            resolved.area,
        )
        .with_procedures(resolved.procedures);
    s.slice(plan, &std::sync::atomic::AtomicBool::new(false)).unwrap()
}

fn startup(r: &slicer::Report) -> &str {
    let hook = &r.plan.procedures.as_ref().unwrap().hooks[0];
    match hook.expansion(r, 0).unwrap() {
        slicer::procedures::Expansion::Rendered(e) => &e.output,
        other => panic!("{other:?}"),
    }
}

#[test]
fn reload_preview_uses_the_first_printed_position_and_scoped_filament_settings() {
    use slicer::procedures::{Expansion, Invocation};
    let change = concat!(
        "{previous_extruder}>{next_extruder} N{toolchange_count} ",
        "Z{layer_z}/{max_layer_z}/{z_after_toolchange} T{old_filament_temp}/{new_filament_temp} ",
        "R{old_retract_length_toolchange}/{new_retract_length_toolchange} ",
        "{if long_retractions_when_cut[previous_extruder]}cut{retraction_distances_when_cut[previous_extruder]}{endif} ",
        "F{flush_length_1+flush_length_2+flush_length_3+flush_length_4} A[initial_layer_acceleration] ",
        "X{x_after_toolchange} Y{y_after_toolchange}",
    );
    let mut r = Bundle::new().load(vec![
        ("machine", json!({
            "name":"Printer","printable_area":["-100x-90","100x-90","100x90","-100x90"],
            "printable_height":180,"nozzle_diameter":"0.4","gcode_flavor":"marlin",
            "machine_start_gcode":"{next_extruder}","machine_end_gcode":"Z{max_layer_z}",
            "change_filament_gcode":change,"time_lapse_gcode":"{timelapse_type} Z{layer_z}",
            "enable_long_retraction_when_cut":"2","long_retractions_when_cut":["0"],
            "retraction_distances_when_cut":["15"],"retract_length_toolchange":["2"],
            "support_air_filtration":"1"
        })),
        ("process", json!({
            "name":"Standard","layer_height":0.2,"print_extruder_id":["1","1"],
            "print_extruder_variant":["High Flow","Standard"],"initial_layer_acceleration":[900,500],
            "timelapse_type":"Smooth"
        })),
        ("filament", json!({
            "name":"PLA","nozzle_temperature_initial_layer":215,"nozzle_temperature":205,
            "filament_long_retractions_when_cut":["1"],"filament_retraction_distances_when_cut":[18],
            "filament_retract_length_toolchange":["nil"],"during_print_exhaust_fan_speed":70,
            "activate_air_filtration":"1",
            "filament_start_gcode":"{if activate_air_filtration[current_extruder] && support_air_filtration}F{during_print_exhaust_fan_speed_num[current_extruder]}{endif}"
        })),
    ]);
    let s = slicer::Slicer::default();
    let j = r.job_for(&id("Printer"), None).unwrap();
    let a = start_preview(&r, &j, &s);
    let plan = a.plan.procedures.as_ref().unwrap();
    let hook = |name: &str| plan.hooks.iter().find(|h| h.hook.name.as_ref() == name).unwrap();
    let output = |name: &str| match hook(name).expansion(&a, 0).unwrap() {
        Expansion::Rendered(e) => &e.output,
        other => panic!("{name} · {other:?}"),
    };
    let reload = hook("change_filament_gcode");
    assert!(matches!(reload.hook.invocation, Invocation::SampleReload(_)));
    assert_eq!(a.run.output(&reload.expand).unwrap().len(), 1);
    let print = &a.machine.print;
    let [x, y, z] = print.moves[print.by_layer.runs[0].moves.end - 1].to;
    let end = [x - 100_000, y - 90_000, z];
    assert_eq!(a.run.output(&plan.facts).unwrap().first_end_um, Some(end));
    assert_eq!(
        output("change_filament_gcode"),
        &format!(
            "0>0 N1 Z0.2/0.2/0.2 T215/215 R2/2 cut18 F0 A500 X{} Y{}",
            end[0] as f64 / 1000.,
            end[1] as f64 / 1000.
        )
    );
    assert_eq!(output("time_lapse_gcode"), "1 Z0.2");
    assert_eq!(output("filament_start_gcode"), "F178");
    assert_eq!(output("machine_end_gcode"), "Z1");
    let errors = hook("machine_start_gcode").expansion(&a, 0).unwrap().errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("next_extruder"));

    r.materials
        .get_mut(&j.materials[0])
        .unwrap()
        .data
        .change
        .retract_mm = Some(profiles::Sourced {
        value: 3.,
        origin: "PLA".into(),
    });
    let b = start_preview(&r, &j, &s);
    for h in &b.plan.procedures.as_ref().unwrap().hooks {
        let changed = h.hook.name.as_ref() == "change_filament_gcode";
        assert_eq!(b.run.stats(&h.expand.node).computed, usize::from(changed));
        if changed {
            assert!(
                matches!(h.expansion(&b, 0), Some(Expansion::Rendered(e)) if e.output.contains("R3/3"))
            );
        }
    }
    assert_eq!(a.commands.fingerprint(), b.commands.fingerprint());
    assert_eq!(a.job.fingerprint(), b.job.fingerprint());
    assert_eq!(a.gcode.fingerprint(), b.gcode.fingerprint());
}

#[test]
fn selected_plate_controls_thermal_targets_and_startup_without_reslicing() {
    use profiles::BedSurface;
    let r = startup_bundle();
    let s = slicer::Slicer::default();
    let mut j = r.job_for(&id("Printer"), None).unwrap();
    assert!(
        !r.materials[&j.materials[0]]
            .data
            .surfaces
            .contains_key(&BedSurface::Cool)
    );
    let res = r.resolve(&j).unwrap();
    assert_eq!(res.bed_surface, Some(BedSurface::TexturedPei));
    let thermal = res.options.planning.job.thermal;
    assert_eq!((thermal.first_bed_c, thermal.bed_c), (62, 58));
    assert_eq!(&*res.origins[&OptionKey::FirstBed], "Base");
    let a = start_preview(&r, &j, &s);
    assert_eq!(
        startup(&a),
        "Textured PEI Plate 62/58 adjust 10000 5000 15.0832 21 240"
    );
    j.overrides.bed_surface = Some(BedSurface::HighTemp);
    let b = start_preview(&r, &j, &s);
    assert_eq!(startup(&b), "High Temp Plate 55/55 10000 5000 15.0832 21 240");
    let hooks = &b.plan.procedures.as_ref().unwrap().hooks;
    assert_eq!(b.run.stats(&hooks[0].expand.node).computed, 1);
    assert_eq!(b.run.stats(&hooks[1].expand.node).reused, 5);
    assert_eq!(b.run.stats(&b.plan.print.node).reused, 1);
    assert_eq!(b.commands.fingerprint(), a.commands.fingerprint());
    j.overrides.bed_surface = None;
    let c = start_preview(&r, &j, &s);
    assert!(c.run.events.values().all(|e| e.action == slicer::Action::Reused));
}

#[test]
fn purge_settings_use_real_limits_and_explicit_values_take_precedence() {
    let r = startup_bundle();
    let s = slicer::Slicer::default();
    let mut j = r.job_for(&id("Printer"), None).unwrap();
    let mut o = r.resolve(&j).unwrap().options;
    o.planning.machine.speed.max_flow_hundredths = 800;
    j.overrides.capture(OptionKey::MaxFlow, &o);
    assert!(startup(&start_preview(&r, &j, &s)).ends_with("5000 8 8 240"));
    j.materials[0] = id("Explicit");
    assert!(startup(&start_preview(&r, &j, &s)).ends_with("5000 8 17.25 235"));
    j.process = id("Fast");
    assert!(startup(&start_preview(&r, &j, &s)).ends_with("5000 8 17.25 250"));
    j.process = id("Standard");
    j.materials[0] = id("Unknown");
    j.overrides.reset(OptionKey::MaxFlow);
    let report = start_preview(&r, &j, &s);
    let h = &report.plan.procedures.as_ref().unwrap().hooks[0];
    let errors = h.expansion(&report, 0).unwrap().errors();
    for name in [
        "flush_temperatures",
        "flush_volumetric_speeds",
        "outer_wall_volumetric_speed",
    ] {
        assert!(errors.iter().any(|e| e.message.contains(name)), "{errors:?}");
    }
}
