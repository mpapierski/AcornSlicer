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
    assert!(printer.meta.unsupported.iter().any(|k| &**k == "custom_option"));
    assert_eq!(r.processes_for(&job.printer).count(), 1);
    assert_eq!(r.materials[&job.materials[0]].data.fan_max_percent, Some(87));
    let a = r.resolve(&job).unwrap();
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
