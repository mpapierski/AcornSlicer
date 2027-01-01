//! Small synthetic bundle. No vendor installation or network required.
use profiles::{Id, OptionKey, Registry};
use serde_json::{Value, json};
use slicer::{OwnSpeed, Speed, SpeedOrPercent, Switch};

#[path = "import/bundle.rs"]
mod bundle;
use bundle::Bundle;

fn id(name: &str) -> Id {
    Id::new("Example", name)
}

/// What Studio takes if a process leaves these open, and we do not have.
const OPEN: [&str; 3] =
    ["Unsupported sparse_infill_pattern · cubic", "Unsupported skirt_loops · 1", "Unsupported wall_generator · arachne"];

#[test]
fn studio_seam_gap_follows_the_nozzle_and_honours_explicit_zero() {
    let r = Bundle::new().load_vendor("Bambulab", vec![
        ("process", json!({"name":"Standard"})),
        ("process", json!({"name":"Closed","seam_gap":"0%"})),
        ("process", json!({"name":"Fractional","seam_gap":12.5})),
        ("process", json!({"name":"Bad","seam_gap":"-12%"})),
    ]);
    assert_eq!(r.diagnostics.len(), 1);
    let gap = |name| r.processes[&Id::new("Bambulab", name)].data.seam_gap;
    assert_eq!(gap("Standard").resolve_um(400).unwrap(), 60);
    assert_eq!(gap("Standard").resolve_um(600).unwrap(), 90);
    let standard = &r.processes[&Id::new("Bambulab", "Standard")];
    assert!(standard.meta.origins[&OptionKey::SeamGap].contains("15%"));
    assert_eq!(gap("Closed").resolve_um(400).unwrap(), 0);
    assert_eq!(gap("Fractional").resolve_um(400).unwrap(), 50);
}

#[test]
fn seam_overhang_avoidance_inherits_and_defaults_off_in_studio() {
    let r = Bundle::new().load_vendor("Bambulab", vec![
        ("process", json!({"name":"Default"})),
        ("process", json!({"name":"Avoid","seam_placement_away_from_overhangs":"1"})),
        ("process", json!({"name":"Inherited","inherits":"Avoid"})),
        ("process", json!({"name":"Local","inherits":"Avoid","seam_placement_away_from_overhangs":false})),
        ("process", json!({"name":"Invalid","seam_placement_away_from_overhangs":"yes"})),
    ]);
    assert_eq!(r.diagnostics.len(), 1);
    let avoid = |name| r.processes[&Id::new("Bambulab", name)].data.seam_placement_away_from_overhangs;
    assert!(!avoid("Default"));
    assert!(avoid("Avoid"));
    assert!(avoid("Inherited"));
    assert!(!avoid("Local"));
}

#[test]
fn seams_have_the_four_positions_of_studio_and_its_default() {
    use slicer::Seam::*;
    let process = |name: &str| ("process", json!({"name": name, "seam_position": name}));
    let mut presets: Vec<_> = ["nearest", "aligned", "back", "random"].map(process).into();
    presets.push(("process", json!({"name": "none"})));
    let r = Bundle::new().load_vendor("Bambulab", presets.clone());
    let seam = |r: &Registry, vendor, name| {
        let preset = &r.processes[&Id::new(vendor, name)];
        assert_eq!(preset.meta.diagnostics, OPEN, "{name}");
        preset.data.seam
    };
    for (name, position) in
        [("nearest", Nearest), ("aligned", Aligned), ("back", Rear), ("random", Random), ("none", Aligned)]
    {
        assert_eq!(seam(&r, "Bambulab", name), position, "{name}");
    }
    let r = Bundle::new().load_vendor("Other", presets);
    assert_eq!(seam(&r, "Other", "none"), Aligned);
    assert_eq!(seam(&r, "Other", "random"), Random);
}

/// An earlier version of ours had such a seam. A process that names it still works, and says what
/// it has instead.
#[test]
fn a_seam_at_the_front_becomes_the_default_of_studio() {
    let mut front = ours("Front");
    front["seam_position"] = json!("front");
    let r = Bundle::new().load(vec![("process", ours("Usual")), ("process", front)]);
    assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
    let [usual, front] = ["Usual", "Front"].map(|name| &r.processes[&id(name)]);
    assert_eq!(format!("{:?}", front.data), format!("{:?}", usual.data));
    assert_eq!(usual.meta.diagnostics, [""; 0]);
    assert_eq!(front.meta.diagnostics, ["Unsupported seam_position · front, aligned instead"]);
    assert!(front.meta.origins[&OptionKey::WallSeam].contains("aligned"));
}

/// A process without what Studio takes if it is open, and we do not have.
fn ours(name: &str) -> Value {
    json!({"name":name,"sparse_infill_pattern":"grid","skirt_loops":"0","wall_generator":"classic"})
}

/// Studio does not ask who made a process either.
#[test]
fn processes_of_every_vendor_have_the_same_defaults() {
    let process = || vec![("process", json!({"name":"Default"}))];
    let of = |r: &Registry, vendor| {
        let preset = &r.processes[&Id::new(vendor, "Default")];
        (format!("{:#?}", preset.data), preset.meta.diagnostics.clone())
    };
    let bambu = of(&Bundle::new().load_vendor("Bambulab", process()), "Bambulab");
    let other = Bundle::new().load(process());
    assert_eq!(of(&other, "Example"), bambu);
    let preset = &other.processes[&id("Default")];
    let w = preset.data.widths;
    assert_eq!([w.base_um, w.outer_um, w.inner_um, w.solid_um, w.top_um, w.sparse_um], [400; 6]);
    assert_eq!(bambu.1, OPEN);
    // The only walls that we have are no reason for a remark in the app.
    assert!(!preset.meta.unsupported.iter().any(|key| &**key == "wall_generator"));
}

#[test]
fn studio_loop_direction_follows_the_process() {
    use slicer::LoopDirection::*;
    let r = Bundle::new().load_vendor(
        "Bambulab",
        vec![
            ("process", json!({"name":"Default"})),
            (
                "process",
                json!({"name":"Reverse","print_in_clockwise":"1"}),
            ),
            ("process", json!({"name":"Child","inherits":"Reverse"})),
            (
                "process",
                json!({"name":"Local","inherits":"Reverse","print_in_clockwise":false}),
            ),
            (
                "process",
                json!({"name":"Invalid","print_in_clockwise":"sometimes"}),
            ),
        ],
    );
    assert_eq!(r.diagnostics.len(), 1);
    let direction = |name| r.processes[&Id::new("Bambulab", name)].data.loop_direction;
    assert_eq!(direction("Default"), CounterClockwise);
    assert_eq!(direction("Reverse"), Clockwise);
    assert_eq!(direction("Child"), Clockwise);
    assert_eq!(direction("Local"), CounterClockwise);
}

#[test]
fn other_bundles_distinguish_absolute_gaps_from_percentages() {
    let r = Bundle::new().load(vec![
        ("process", json!({"name":"Default"})),
        ("process", json!({"name":"Fixed","seam_gap":"0.075"})),
        ("process", json!({"name":"Relative","seam_gap":"10%"})),
    ]);
    let gap = |name| r.processes[&id(name)].data.seam_gap;
    assert_eq!(gap("Default").resolve_um(400).unwrap(), 60);
    assert_eq!(gap("Fixed").resolve_um(600).unwrap(), 75);
    assert_eq!(gap("Relative").resolve_um(600).unwrap(), 60);
}

#[test]
fn includes_inheritance_compatibility_tool_arrays_and_inert_templates() {
    let bundle = Bundle::new();
    let r=bundle.load(vec![
        ("machine_model",json!({"name":"Model D","model_id":"Demo02"})),
        ("machine",json!({"name":"Base","printer_model":"Model D","instantiation":"false","printable_area":["-100x-90","100x-90","100x90","-100x90"],
            "printable_height":"175","machine_max_speed_x":["500","300"],"gcode_flavor":"klipper","bed_exclude_area":["-100x-90","-80x-90","-80x-70","-100x-70"]})),
        ("machine",json!({"name":"Start","instantiation":false,"machine_start_gcode":"G28\n{opaque_vendor_code}","custom_option":"unknown","printable_height":"160"})),
        ("machine",json!({"name":"Dual","inherits":"Base","include":["Start"],"printable_height":170,
            "nozzle_diameter":["0.4","0.6"],"default_print_profile":"Quality","default_filament_profile":["PLA","PETG"],
            "printer_extruder_id":["1","1","2"],"printer_extruder_variant":["Standard","High Flow","Standard"],
            "extruder_printable_area":["-100x-90,80x-90,80x90,-100x90","-80x-90,100x-90,100x90,-80x90"],
            "extruder_printable_height":["160","155"],"extruder_offset":["0X0","2.5x3"],
            "z_hop":["0.4","0.5","0.6"],"z_hop_types":["Auto Lift","Slope Lift","Normal Lift"],
            "retract_lift_above":["0.2"],"retract_lift_below":["165"],"wipe":["1","0","0"],
            "wipe_distance":["2","4","3"],"retract_before_wipe":["0%","10%","20%"],
            "retraction_length":["1","9","0.55"],"retract_when_changing_layer":["0","0","1"],"unprintable_filament_types":["","PETG,ABS"]})),
        ("process",json!({"name":"Foundation","instantiation":"false","layer_height":"0.21","resolution":"0.012","elefant_foot_compensation":"0.075","bridge_flow":"0.86","bridge_angle":"135","thick_bridges":"1","infill_wall_overlap":"15%","initial_layer_speed":"50","wall_loops":"3","ensure_vertical_shell_thickness":"enabled",
            "top_one_wall_type":"topmost","top_area_threshold":"175%","only_one_wall_first_layer":"1","print_in_clockwise":"1",
            "slice_closing_radius":"0.032","minimum_sparse_infill_area":"9.25","top_surface_pattern":"monotonicline","bottom_surface_pattern":"monotonic","sub_top_surface_pattern":"monotonic",
            "wall_generator":"classic","detect_thin_wall":"1","detect_overhang_wall":"0","gap_infill_speed":["77","110","0"],"filter_out_gap_fill":"0.32",
            "top_shell_thickness":"1.2","bottom_shell_thickness":"0.4","vertical_shell_speed":"75%","seam_gap":"15%",
            "seam_position":"aligned","seam_placement_away_from_overhangs":"true",
            "detect_narrow_internal_solid_infill":"1","detect_floating_vertical_shell":"true","reduce_infill_retraction_mode":"Auto","line_width":"0.45","sparse_infill_density":"27%"})),
        ("process",json!({"name":"Quality","inherits":"Foundation","wall_loops":2,"compatible_printers":["Dual"],
            "initial_layer_line_width":"110%","outer_wall_line_width":"0.42","print_extruder_id":["1","1","2"],
            "enable_overhang_speed":[1,1,0],"overhang_totally_speed":[12,18,24],
            "overhang_1_4_speed":[0,60,80],"overhang_2_4_speed":[50,70,80],
            "overhang_3_4_speed":[30,40,50],"overhang_4_4_speed":[10,20,30],
            "bridge_speed":[32,14,24],"outer_wall_speed":[100,500,130],"inner_wall_speed":[150,300,170],"initial_layer_infill_speed":[105,140,110],"travel_speed":["350","450","380"]})),
        ("process",json!({"name":"Different nozzle","compatible_printers":["Other"],"layer_height":"0.5"})),
        ("filament",json!({"name":"PLA","filament_type":["PLA"],"filament_density":["1.26"],"filament_id":"DemoPLA","filament_vendor":["Demo"],"filament_max_volumetric_speed":["8.75"],"filament_flow_ratio":"0.99",
            "filament_z_hop":["0.3"],"filament_z_hop_types":["nil"],"filament_wipe":["nil"],
            "filament_wipe_distance":["1.75"],"filament_retract_before_wipe":["25%"],
            "filament_retraction_length":["0.42"],"filament_metal_stickiness":["Low"],"filament_retract_when_changing_layer":["1"],"fan_max_speed":"87%","overhang_fan_threshold":["25%"],"nozzle_temperature":["215"],"hot_plate_temp":["55"]})),
        ("filament",json!({"name":"PETG","filament_type":"PETG","filament_retraction_length":["nil"],"filament_metal_stickiness":["High"],"filament_diameter":"2.85"})),
    ]);
    assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
    assert_eq!(r.printers.len(), 1);
    let mut job = r.job_for(&id("Dual"), None).unwrap();
    let printer = &r.printers[&job.printer];
    assert_eq!(&*printer.meta.version, "2.3");
    assert_eq!(printer.data.machine.origin_um, [-100_000, -90_000]);
    assert_eq!(printer.data.machine.model_id.as_deref(), Some("Demo02"));
    let pla = &r.materials[&id("PLA")].data;
    assert_eq!(pla.filament_id.as_deref(), Some("DemoPLA"));
    assert_eq!(pla.density_g_cm3.as_ref().unwrap().value, 1.26);
    assert_eq!(pla.vendor.as_deref(), Some("Demo"));
    assert!(r.materials[&id("PETG")].data.density_g_cm3.is_none());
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
    let degree = |name| r.materials[&id(name)].data.overhang_fan.and_then(|fan| fan.degree);
    assert_eq!(degree("PLA"), Some(2));
    assert_eq!(degree("PETG"), Some(5), "Studio's default is 95%");
    let a = r.resolve(&job).unwrap();
    assert_eq!(
        a.options.planning.hop,
        slicer::HopSettings {
            height_um: 300,
            strategy: slicer::HopStrategy::Auto,
            above_um: 200,
            below_um: Some(165000)
        }
    );
    assert_eq!(
        a.options.planning.wipe,
        slicer::WipeSettings {
            enabled: true,
            distance_um: 1750,
            before_percent: 25
        }
    );
    assert_eq!(&*a.origins[&OptionKey::WipeDistance], "PLA");
    assert_eq!(&*a.origins[&OptionKey::HopBelow], "Dual");
    assert_eq!(a.bed_surface, Some(profiles::BedSurface::HighTemp));
    assert_eq!(a.options.bed_size, [200., 180.]);
    assert_eq!(a.options.planning.profile.build_height_um, 170_000);
    assert_eq!(a.area.excluded[0][0], [0, 0]);
    assert_eq!(a.options.planning.widths.first_um, Some(495));
    assert_eq!(a.options.planning.widths.base_um, 450);
    assert_eq!(a.options.planning.widths.outer_um, 420);
    assert_eq!(&*a.origins[&OptionKey::LineWidth], "Foundation");
    assert_eq!(a.options.planning.wall_resolution.max_deviation_um, 12);
    assert_eq!(
        a.options.planning.loop_direction,
        slicer::LoopDirection::Clockwise
    );
    assert_eq!(a.options.planning.slice_closing_radius_um, 32);
    assert_eq!(&*a.origins[&OptionKey::SliceClosingRadius], "Foundation");
    assert_eq!(
        a.options.planning.classic,
        slicer::ClassicSettings {
            detect_thin_wall: true,
            detect_overhang_wall: false,
            filter_out_gap_fill_um: 320,
            top_one_wall: slicer::TopOneWall::Topmost,
            top_area_threshold_percent: 175,
            only_one_wall_first_layer: true,
        }
    );
    assert_eq!(
        a.options.planning.surfaces,
        slicer::SurfaceSettings {
            minimum_sparse_area_milli_mm2: 9_250,
            top_pattern: slicer::TopPattern::MonotonicLines,
            monotonic_bottom: true,
            monotonic_sub_top: true,
        }
    );
    assert_eq!(&*a.origins[&OptionKey::MonotonicTop], "Foundation");
    assert_eq!(&*a.origins[&OptionKey::MonotonicSubTop], "Foundation");
    assert_eq!(&*a.origins[&OptionKey::MinimumSparseArea], "Foundation");
    assert_eq!(&*a.origins[&OptionKey::SingleTopWall], "Foundation");
    assert_eq!(a.options.planning.machine.speed.gap_mm_s, Speed::new(77));
    assert_eq!(&*a.origins[&OptionKey::GapSpeed], "Foundation");
    assert_eq!(a.options.planning.seam, slicer::Seam::Aligned);
    assert_eq!(&*a.origins[&OptionKey::WallSeam], "Foundation");
    assert_eq!(&*a.origins[&OptionKey::SeamsAvoidOverhangs], "Foundation");
    assert!(a.options.planning.seam_placement_away_from_overhangs);
    assert_eq!(a.options.planning.seam_gap_um, 60);
    assert_eq!(&*a.origins[&OptionKey::SeamGap], "Foundation");
    for (switch, preset) in [
        (Switch::VerticalShells, "Foundation"),
        (Switch::LoopDirection, "Foundation"),
        (Switch::PrintSequence, "Slicer default"),
        // The process leaves this one to the material, which has no wipes of its own.
        (Switch::InfillRetraction, "PLA"),
        (Switch::LayerRetraction, "PLA"),
        (Switch::Wipe, "Dual"),
        (Switch::OverhangFan, "PLA"),
    ] {
        assert_eq!(&*a.switch_origins[&switch], preset, "{switch:?}");
    }
    assert_eq!(a.options.planning.infill_overlap_percent, 15);
    assert_eq!(a.options.planning.elephant_foot_um, 75);
    assert_eq!(&*a.origins[&OptionKey::ElephantFoot], "Foundation");
    assert_eq!(&*a.origins[&OptionKey::InfillOverlap], "Foundation");
    let mut edited = job.clone();
    edited.overrides.sequence = Some(slicer::Sequence::ByObject);
    let mut opts = a.options;
    opts.planning.seam_placement_away_from_overhangs = false;
    edited.overrides.capture(OptionKey::SeamsAvoidOverhangs, &opts);
    opts.planning.seam = slicer::Seam::Rear;
    edited.overrides.capture(OptionKey::WallSeam, &opts);
    OptionKey::SeamGap.set(&mut opts, 0.);
    edited.overrides.capture(OptionKey::SeamGap, &opts);
    OptionKey::LineWidth.set(&mut opts, 0.42);
    edited.overrides.capture(OptionKey::LineWidth, &opts);
    OptionKey::InfillOverlap.set(&mut opts, 0.);
    OptionKey::ElephantFoot.set(&mut opts, 0.15);
    edited.overrides.capture(OptionKey::ElephantFoot, &opts);
    edited.overrides.capture(OptionKey::InfillOverlap, &opts);
    let resolved = r.resolve(&edited).unwrap();
    assert_eq!(resolved.options.planning.seam, slicer::Seam::Rear);
    assert_eq!(&*resolved.origins[&OptionKey::WallSeam], "Job override");
    assert_eq!(resolved.options.planning.sequence, slicer::Sequence::ByObject);
    assert_eq!(resolved.inherited.planning.sequence, slicer::Sequence::ByLayer);
    assert!(!resolved.options.planning.seam_placement_away_from_overhangs);
    assert!(resolved.inherited.planning.seam_placement_away_from_overhangs);
    assert_eq!(resolved.options.planning.seam_gap_um, 0);
    assert_eq!(resolved.inherited.planning.seam_gap_um, 60);
    assert_eq!(&*resolved.origins[&OptionKey::SeamGap], "Job override");
    edited.overrides.reset(OptionKey::SeamGap);
    assert_eq!(r.resolve(&edited).unwrap().options.planning.seam_gap_um, 60);
    assert_eq!(resolved.options.planning.widths.base_um, 420);
    assert_eq!(resolved.options.planning.widths.inner_um, 450);
    assert_eq!(resolved.inherited.planning.widths.base_um, 450);
    assert_eq!(&*resolved.origins[&OptionKey::LineWidth], "Job override");
    assert_eq!(resolved.options.planning.infill_overlap_percent, 0);
    assert_eq!(resolved.options.planning.elephant_foot_um, 150);
    assert_eq!(resolved.inherited.planning.elephant_foot_um, 75);
    edited.overrides.reset(OptionKey::ElephantFoot);
    assert_eq!(r.resolve(&edited).unwrap().options.planning.elephant_foot_um, 75);
    assert_eq!(resolved.inherited.planning.infill_overlap_percent, 15);
    assert_eq!(&*a.origins[&OptionKey::WallResolution], "Foundation");
    let mut overrides = a.options;
    OptionKey::WallResolution.set(&mut overrides, 0.);
    job.overrides.capture(OptionKey::WallResolution, &overrides);
    assert_eq!(
        r.resolve(&job)
            .unwrap()
            .options
            .planning
            .wall_resolution
            .max_deviation_um,
        0
    );
    job.overrides.reset(OptionKey::WallResolution);
    assert_eq!(a.options.planning.widths.inner_um, 450);
    assert_eq!(a.options.strength.density.percent(), 27.);
    assert_eq!(a.options.planning.machine.speed.max_flow_milli, 8750);
    assert_eq!(a.options.planning.machine.retraction.distance_um, 420);
    assert_eq!(&*a.origins[&OptionKey::MaxX], "Base");
    assert_eq!(&*a.origins[&OptionKey::OuterWidth], "Quality");
    assert_eq!(&*a.origins[&OptionKey::InnerWidth], "Foundation");
    assert_eq!(&*a.origins[&OptionKey::RetractDistance], "PLA");
    let speed = a.options.planning.machine.speed;
    assert_eq!(speed.wall_mm_s, Speed::new(100));
    assert_eq!(speed.bridge_mm_s, Speed::new(32));
    let bridges = a.options.planning.bridges;
    assert!(bridges.thick_external);
    assert_eq!(bridges.angle_degrees, 135);
    assert_eq!(bridges.flow_permille, 860);
    assert_eq!(bridges.nozzle_um, 400);
    assert_eq!(&*a.origins[&OptionKey::BridgeFlow], "Foundation");
    assert_eq!(
        a.options.planning.vertical_shell,
        slicer::VerticalShell::Enabled
    );
    assert_eq!(a.options.planning.top_shell_thickness_um, 1200);
    assert_eq!(a.options.planning.bottom_shell_thickness_um, 400);
    assert!(a.options.planning.detect_narrow_internal_solid_infill);
    assert!(a.options.planning.detect_floating_vertical_shell);
    assert_eq!(speed.vertical_shell, SpeedOrPercent::percent(75));
    assert_eq!(speed.vertical_shell.resolve(Speed::new(120)), 90.);
    assert_eq!(&*a.origins[&OptionKey::VerticalShellSpeed], "Foundation");
    assert!(a.options.planning.reduce_infill_retraction);
    assert!(a.options.planning.machine.retraction.on_layer_change);
    let mut travel = job.clone();
    travel.overrides.hop_strategy = Some(slicer::HopStrategy::Spiral);
    travel.overrides.wipe = Some(false);
    travel.overrides.reduce_infill_retraction = Some(false);
    travel.overrides.retract_on_layer_change = Some(false);
    assert!(!travel.overrides.is_empty());
    let off = r.resolve(&travel).unwrap();
    assert_eq!(off.options.planning.hop.strategy, slicer::HopStrategy::Spiral);
    assert!(!off.options.planning.wipe.enabled);
    assert_eq!(off.inherited.planning.hop, a.options.planning.hop);
    assert_eq!(off.inherited.planning.wipe, a.options.planning.wipe);
    assert!(off.inherited.planning.reduce_infill_retraction);
    assert!(!off.options.planning.reduce_infill_retraction);
    assert!(!off.options.planning.machine.retraction.on_layer_change);
    let mut shell_job = job.clone();
    shell_job.overrides.vertical_shell = Some(slicer::VerticalShell::Disabled);
    assert!(!shell_job.overrides.is_empty());
    let off = r.resolve(&shell_job).unwrap();
    assert_eq!(
        off.inherited.planning.vertical_shell,
        slicer::VerticalShell::Enabled
    );
    assert_eq!(
        off.options.planning.vertical_shell,
        slicer::VerticalShell::Disabled
    );
    shell_job.overrides.vertical_shell = Some(slicer::VerticalShell::Partial);
    shell_job.overrides.detect_narrow_internal_solid_infill = Some(false);
    shell_job.overrides.detect_floating_vertical_shell = Some(false);
    let partial = r.resolve(&shell_job).unwrap();
    assert_eq!(
        partial.options.planning.vertical_shell,
        slicer::VerticalShell::Partial
    );
    assert!(!partial.options.planning.detect_narrow_internal_solid_infill);
    assert!(!partial.options.planning.detect_floating_vertical_shell);
    let mut bridged = job.clone();
    OptionKey::BridgeFlow.set(&mut overrides, 1.15);
    bridged.overrides.capture(OptionKey::BridgeFlow, &overrides);
    let active = r.resolve(&bridged).unwrap();
    assert_eq!(active.options.planning.bridges.flow_permille, 1150);
    assert_eq!(active.inherited.planning.bridges.flow_permille, 860);
    assert_eq!(speed.inner_wall_mm_s, OwnSpeed::At(Speed::new(150)));
    assert_eq!(speed.overhang_wall_mm_s, Some(Speed::new(12)));
    assert_eq!(speed.overhang_bands_mm_s, [0, 50, 30, 10].map(Speed::new));
    OptionKey::OverhangHalf.set(&mut overrides, 37.);
    assert_eq!(OptionKey::OverhangHalf.get(&overrides), 37.);
    OptionKey::OverhangWallSpeed.set(&mut overrides, 0.);
    assert_eq!(overrides.planning.machine.speed.overhang_wall_mm_s, None);
    OptionKey::OverhangWallSpeed.set(&mut overrides, 9.);
    assert_eq!(OptionKey::OverhangWallSpeed.get(&overrides), 9.);
    assert_eq!(speed.first_layer_mm_s, Some(Speed::new(50)));
    assert_eq!(speed.first_fill_mm_s, Some(Speed::new(105)));
    assert_eq!(&*a.origins[&OptionKey::FirstLayerSpeed], "Foundation");
    OptionKey::FirstLayerSpeed.set(&mut overrides, 0.);
    job.overrides.capture(OptionKey::FirstLayerSpeed, &overrides);
    assert_eq!(
        r.resolve(&job)
            .unwrap()
            .options
            .planning
            .machine
            .speed
            .first_layer_mm_s,
        None
    );
    job.overrides.reset(OptionKey::FirstLayerSpeed);
    assert!(a.warnings.is_empty());
    job.active_tool = 1;
    let b = r.resolve(&job).unwrap();
    assert_eq!(b.options.planning.hop.height_um, 600);
    assert_eq!(b.options.planning.hop.strategy, slicer::HopStrategy::Normal);
    assert_eq!(
        b.options.planning.wipe,
        slicer::WipeSettings {
            enabled: false,
            distance_um: 3000,
            before_percent: 20
        }
    );
    assert_eq!(b.options.planning.machine.speed.wall_mm_s, Speed::new(130));
    assert_eq!(b.options.planning.machine.speed.bridge_mm_s, Speed::new(24));
    assert_eq!(b.options.planning.bridges.nozzle_um, 600);
    assert_eq!(b.options.planning.seam_gap_um, 90);
    assert_eq!(b.options.planning.machine.speed.inner_wall_mm_s, OwnSpeed::At(Speed::new(170)));
    assert_eq!(b.options.planning.machine.speed.overhang_wall_mm_s, None);
    assert_eq!(b.options.planning.machine.speed.first_fill_mm_s, Some(Speed::new(110)));
    assert_eq!(b.options.planning.machine.extrusion.filament_diameter_nm, 2_850_000);
    assert_eq!(b.options.planning.machine.retraction.distance_um, 550);
    assert!(b.options.planning.machine.retraction.on_layer_change);
    assert!(!b.options.planning.reduce_infill_retraction);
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
        ("process",json!({"name":"Draft","layer_height":0.55,"seam_position":"aligned_back"})),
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
            "nozzle_diameter":"0.4","printable_height":"100","gcode_flavor":"klipper","auxiliary_fan":"1","machine_start_gcode":"START_SECRET","machine_end_gcode":"END_SECRET"})),
        ("process",json!({"name":"Standard","layer_height":"0.2"})),
        ("filament",json!({"name":"Parent","instantiation":"false","nozzle_temperature":"205","hot_plate_temp":55,
            "additional_cooling_fan_speed":["70"],"close_additional_fan_first_x_layers":["1"],"additional_fan_full_speed_layer":["0"],"fan_min_speed":"25%","fan_max_speed":"88%","fan_cooling_layer_time":"13.5","close_fan_the_first_x_layers":"2","first_x_layer_part_fan_speed":"5%","reduce_fan_stop_start_freq":"1","full_fan_speed_layer":"4","overhang_fan_speed":"90","pre_start_fan_time":"0.5","overhang_fan_threshold":"10%","slow_down_layer_time":"7.25","slow_down_min_speed":"12"})),
        ("filament",json!({"name":"PLA","inherits":"Parent","nozzle_temperature_initial_layer":215,"filament_start_gcode":"VENDOR_PURGE"})),
        ("filament",json!({"name":"Other","inherits":"Parent","additional_fan_full_speed_layer":"3","slow_down_for_layer_cooling":"0"})),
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
    assert_eq!(r.printers[&job.printer].data.firmware.auxiliary_fan, Some(true));
    assert_eq!(
        r.materials[&id("PLA")].data.auxiliary_fan,
        Some(slicer::AuxiliaryFanSettings {
            off_layers: 1,
            percent: 70,
            ..Default::default()
        })
    );
    assert_eq!(r.materials[&id("Other")].data.auxiliary_fan.unwrap().full_layer, 3);
    assert!(
        settings.auxiliary_fan.is_none(),
        "generic dialect must not inherit the X1C fan channel"
    );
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
            threshold_ms: 13500,
            keeps_running: true,
            full_layer: 4,
            overhang: Some(slicer::OverhangFan { degree: Some(1), percent: 90, lead_ms: 500 }),
        }
    );
    assert_eq!(settings.slowdown.min_layer_ms, 7250);
    assert_eq!(settings.slowdown.min_print_mm_s, Some(Speed::new(12)));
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
    let slowdown = disabled.options.planning.job.slowdown;
    assert_eq!((slowdown.enabled, slowdown.min_layer_ms), (false, 7250), "the fan needs the time");
    assert_eq!(&*disabled.origins[&OptionKey::SlowShortLayers], "Other");
    assert_eq!(&*disabled.origins[&OptionKey::MinLayerTime], "Parent");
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
                "default_acceleration":["999","10000"], "outer_wall_acceleration":[888,5000],
                "sparse_infill_acceleration":["500","65%"],"initial_layer_travel_acceleration":[1000,6000],
                "top_surface_acceleration":[1500,2000], "travel_short_distance_acceleration":[120,250]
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
fn the_exhaust_fan_filters_if_the_printer_and_the_filament_ask_for_it() {
    let exhaust = |filters: &str, filament| {
        let printer = json!({"printer_model":"Bambu Lab X1 Carbon","support_air_filtration":filters});
        studio(printer, json!({}), filament).1.options.planning.job.firmware.exhaust_percent
    };
    let on = json!({"activate_air_filtration":["1"],"during_print_exhaust_fan_speed":["70"]});
    assert_eq!(exhaust("1", on.clone()), Some(70));
    assert_eq!(exhaust("0", on), None);
    assert_eq!(exhaust("1", json!({"during_print_exhaust_fan_speed":["70"]})), None);
    // What Studio has without the setting.
    assert_eq!(exhaust("1", json!({"activate_air_filtration":["1"]})), Some(60));
}

#[test]
fn acceleration_preserves_tool_variant_provenance_ratios_and_template_overrides() {
    let r = startup_bundle();
    let mut job = r.job_for(&id("Printer"), None).unwrap();
    let mut o = r.resolve(&job).unwrap().options;
    let a = o.planning.acceleration;
    assert_eq!(
        (
            a.default,
            a.outer,
            a.sparse,
            a.top,
            a.first_travel,
            a.short_travel
        ),
        (10000, 5000, 6500, 2000, 6000, 250)
    );
    o.planning.acceleration.default = 8000;
    o.planning.acceleration.outer = 3000;
    for key in [OptionKey::DefaultAccel, OptionKey::OuterAccel] {
        job.overrides.capture(key, &o);
    }
    let changed = r.resolve(&job).unwrap();
    assert_eq!(changed.options.planning.acceleration.sparse, 5200);
    assert_eq!(&*changed.origins[&OptionKey::DefaultAccel], "Job override");
    assert_eq!(&*changed.origins[&OptionKey::TopAccel], "Standard");
    let report = start_preview(&r, &job, &slicer::Slicer::default());
    assert!(startup(&report).contains("8000 3000"));
    o.planning.acceleration.sparse = 1234;
    job.overrides.capture(OptionKey::SparseAccel, &o);
    assert_eq!(
        r.resolve(&job).unwrap().options.planning.acceleration.sparse,
        1234
    );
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
    o.planning.machine.speed.max_flow_milli = 8000;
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

#[test]
fn material_can_replace_process_overhangs_before_job_overrides() {
    let r=Bundle::new().load(vec![
        ("machine",json!({"name":"Good","printable_area":["0x0","250x0","250x210","0x210"],"nozzle_diameter":0.4,"printable_height":200})),
        ("process",json!({"name":"Standard","layer_height":0.2,"bridge_speed":50,"enable_overhang_speed":1,"overhang_totally_speed":10,"overhang_2_4_speed":50})),
        ("process",json!({"name":"Invalid units","overhang_2_4_speed":"50%"})),
        ("filament",json!({"name":"Material","filament_diameter":"1.75","override_process_overhang_speed":1,
            "filament_extruder_variant":["High Flow","Standard"],"filament_enable_overhang_speed":[0,1],
            "filament_bridge_speed":[35,25],"filament_overhang_totally_speed":[15,9],"filament_overhang_2_4_speed":[50,31]})),
    ]);
    assert!(!r.processes.contains_key(&id("Invalid units")));
    let mut job = r.job_for(&id("Good"), None).unwrap();
    let a = r.resolve(&job).unwrap();
    let speed = a.options.planning.machine.speed;
    assert_eq!(speed.bridge_mm_s, Speed::new(25));
    assert_eq!(speed.overhang_wall_mm_s, Some(Speed::new(9)));
    assert_eq!(speed.overhang_bands_mm_s, [0, 31, 0, 0].map(Speed::new));
    assert_eq!(&*a.origins[&OptionKey::OverhangHalf], "Material");
    let mut options = a.options;
    OptionKey::OverhangHalf.set(&mut options, 18.);
    job.overrides.capture(OptionKey::OverhangHalf, &options);
    let b = r.resolve(&job).unwrap();
    assert_eq!(
        b.options.planning.machine.speed.overhang_bands_mm_s,
        [0, 18, 0, 0].map(Speed::new)
    );
    assert_eq!(&*b.origins[&OptionKey::OverhangHalf], "Job override");
}

/// A printer, a process and a material of Bambu Lab with these settings. The process also has what
/// all of Bambu Lab's have.
fn studio(machine: Value, process: Value, filament: Value) -> (Registry, profiles::Resolved) {
    let mut printer = json!({"name":"Printer","printable_area":["0x0","250x0","250x210","0x210"],
        "nozzle_diameter":"0.4","printable_height":200});
    let mut docs = [("process", process), ("filament", filament)];
    for (kind, doc) in &mut docs {
        doc["name"] = json!(*kind);
    }
    let usual = [("wall_generator", "classic"), ("sparse_infill_pattern", "zig-zag"), ("skirt_loops", "0")];
    for (key, value) in usual {
        docs[0].1.as_object_mut().unwrap().entry(key).or_insert(json!(value));
    }
    printer.as_object_mut().unwrap().extend(machine.as_object().unwrap().clone());
    let docs = std::iter::once(("machine", printer)).chain(docs).collect();
    let r = Bundle::new().load_vendor("Bambulab", docs);
    assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
    let job = r.job_for(&Id::new("Bambulab", "Printer"), None).unwrap();
    let resolved = r.resolve(&job).unwrap();
    (r, resolved)
}

fn diagnostics(r: &Registry) -> Vec<&str> {
    let metas = r.printers.values().map(|p| &p.meta);
    let metas = metas.chain(r.processes.values().map(|p| &p.meta));
    let metas = metas.chain(r.materials.values().map(|p| &p.meta));
    metas.flat_map(|meta| &meta.diagnostics).map(String::as_str).collect()
}

#[test]
fn zeros_keep_their_meaning_in_studio() {
    let (r, a) = studio(
        json!({"retract_lift_below":"0","retraction_speed":"30","deretraction_speed":"25"}),
        json!({"outer_wall_speed":"100","inner_wall_speed":"0","top_surface_speed":["0","0"],
            "small_perimeter_speed":["0","50%"],"line_width":"0.42","inner_wall_line_width":"0"}),
        json!({"slow_down_min_speed":"0","slow_down_layer_time":"8","filament_retraction_speed":"20"}),
    );
    assert!(diagnostics(&r).is_empty(), "{:?}", diagnostics(&r));
    let p = a.options.planning;
    assert_eq!(p.hop.below_um, Some(0), "never lifts");
    assert_eq!(p.job.slowdown.min_print_mm_s, None, "no limit");
    let speed = p.machine.speed;
    assert_eq!([speed.inner_wall_mm_s, speed.top_mm_s], [OwnSpeed::FlowLimit; 2]);
    assert_eq!(speed.small_loop, SpeedOrPercent::Absolute(Speed::ZERO), "no limit");
    assert_eq!((p.widths.inner_um, p.wall_proximity_um()), (420, 400));
    assert_eq!((p.machine.retraction.speed_mm_s, p.machine.retraction.deretract_speed()), (20, 25));
    assert_eq!(&*a.origins[&OptionKey::RetractSpeed], "filament");
    assert_eq!(&*a.origins[&OptionKey::DeretractSpeed], "Printer");

    let (r, a) = studio(
        json!({"retract_lift_below":"0","deretraction_speed":"25"}),
        json!({"initial_layer_speed":"0","initial_layer_infill_speed":"105"}),
        json!({"filament_retract_lift_below":"180","filament_deretraction_speed":"0"}),
    );
    assert_eq!(diagnostics(&r), ["Unsupported initial_layer_speed · 0"]);
    let p = a.options.planning;
    assert_eq!(p.hop.below_um, Some(180_000));
    assert_eq!(p.machine.retraction.deretract_mm_s, None, "as fast as the retraction");
    let speed = p.machine.speed;
    let open = [60, 100].map(|mm_s| OwnSpeed::At(Speed::new(mm_s)));
    assert_eq!([speed.inner_wall_mm_s, speed.top_mm_s], open, "Studio's defaults");
    assert_eq!(&*a.origins[&OptionKey::DeretractSpeed], "filament");
}

/// Before there was a third choice, off meant what is partial now.
#[test]
fn vertical_shells_have_the_choices_of_studio() {
    use slicer::VerticalShell::{Disabled, Enabled, Partial};
    for (value, mode) in [
        (None, Enabled),
        (Some("enabled"), Enabled),
        (Some("partial"), Partial),
        (Some("disabled"), Disabled),
        (Some("1"), Enabled),
        (Some("0"), Partial),
    ] {
        let process = value.map_or(json!({}), |value| json!({"ensure_vertical_shell_thickness":value}));
        let (r, a) = studio(json!({}), process, json!({}));
        assert!(diagnostics(&r).is_empty(), "{:?}", diagnostics(&r));
        assert_eq!(a.options.planning.vertical_shell, mode, "{value:?}");
        assert!(a.options.planning.detect_floating_vertical_shell);
    }
    // Studio takes its default for what it does not know.
    let (r, a) = studio(json!({}), json!({"ensure_vertical_shell_thickness":"some"}), json!({}));
    assert_eq!(diagnostics(&r).len(), 1);
    assert_eq!(a.options.planning.vertical_shell, Enabled);
    let (_, a) = studio(json!({}), json!({"detect_floating_vertical_shell":"0"}), json!({}));
    assert!(!a.options.planning.detect_floating_vertical_shell);
}

/// Studio's default counts for a brim, too, and always the first of several values.
#[test]
fn speed_of_supports_has_the_default_of_studio() {
    for (process, mm_s) in [(json!({}), 80), (json!({"support_speed":["150","60"]}), 150)] {
        let (r, a) = studio(json!({}), process, json!({}));
        assert!(diagnostics(&r).is_empty(), "{:?}", diagnostics(&r));
        assert_eq!(a.options.planning.brim.support_mm_s, Speed::new(mm_s));
    }
}

/// These have ports, and their defaults where a process leaves them open.
#[test]
fn walls_follow_the_process() {
    for (process, expected, origin) in [
        (json!({}), (2, 49, 10, true), "Slicer default"),
        (
            json!({"wall_loops":"0","slice_closing_radius":"0","resolution":"0","detect_overhang_wall":"0"}),
            (0, 0, 0, false),
            "process",
        ),
        (json!({"detect_overhang_wall":"1","resolution":"0.001"}), (2, 49, 1, true), "process"),
    ] {
        let (r, a) = studio(json!({}), process, json!({}));
        assert!(diagnostics(&r).is_empty(), "{:?}", diagnostics(&r));
        let (walls, p) = (a.options.strength.walls, a.options.planning);
        let detect = p.classic.detect_overhang_wall;
        let of = (walls, p.slice_closing_radius_um, p.wall_resolution.max_deviation_um, detect);
        assert_eq!(of, expected);
        assert_eq!(&*a.origins[&OptionKey::OverhangWalls], origin);
    }
}

#[test]
fn bridges_are_those_of_the_preset() {
    let (r, a) = studio(json!({}), json!({}), json!({}));
    assert!(diagnostics(&r).is_empty(), "{:?}", diagnostics(&r));
    let usual = a.options.planning.bridges;
    assert_eq!((usual.angle_degrees, usual.flow_permille, usual.thick_external), (0, 1000, false));

    let process = json!({"bridge_angle":"300","bridge_flow":"1.25","thick_bridges":"1"});
    let (r, a) = studio(json!({}), process, json!({}));
    assert!(diagnostics(&r).is_empty(), "{:?}", diagnostics(&r));
    let own = a.options.planning.bridges;
    assert_eq!((own.angle_degrees, own.flow_permille, own.thick_external), (300, 1250, true));
    for key in [OptionKey::BridgeAngle, OptionKey::BridgeFlow, OptionKey::ThickBridges] {
        assert_eq!(&*a.origins[&key], "process", "{key:?}");
    }

    let process = json!({"bridge_angle":"22.5","bridge_flow":"0.8765"});
    let (r, a) = studio(json!({}), process, json!({}));
    let own = a.options.planning.bridges;
    assert_eq!((own.angle_degrees, own.flow_permille), (23, 877));
    assert_eq!(diagnostics(&r), ["Rounded bridge_flow · 0.8765 to 0.877", "Rounded bridge_angle · 22.5 to 23"]);
}

/// Studio has no gap to a raft if there is none to supports either, and can round it to layers.
#[test]
fn gap_to_a_raft_goes_by_that_to_supports_and_by_layers() {
    for (process, nm) in [
        (json!({}), 100_000),
        (json!({"raft_contact_distance":"0.25"}), 250_000),
        (json!({"raft_contact_distance":"-0.25"}), 0),
        (json!({"support_top_z_distance":"0"}), 0),
        (json!({"support_top_z_distance":"-0.1"}), 100_000),
        (json!({"support_top_z_distance":"0.0001"}), 100_000),
        (json!({"independent_support_layer_height":"0"}), -100_000),
        (json!({"independent_support_layer_height":"0","raft_contact_distance":"0.0999"}), -99_900),
    ] {
        let (r, a) = studio(json!({}), process, json!({}));
        assert!(diagnostics(&r).is_empty(), "{:?}", diagnostics(&r));
        assert_eq!(a.options.planning.raft_gap_nm, nm);
    }
}

#[test]
fn fractions_are_kept_or_rounded_with_a_message() {
    let (r, a) = studio(
        json!({"retraction_speed":"30.4"}),
        json!({"outer_wall_speed":"62.5","sparse_infill_density":"12.5%","travel_acceleration":"999.5",
            "small_perimeter_speed":["33.3%","50%"],"small_perimeter_threshold":["3.25","0"],
            "vertical_shell_speed":"62.5%","wall_loops":"3.9"}),
        json!({"filament_max_volumetric_speed":"1.815","filament_diameter":"1.7513",
            "slow_down_min_speed":"12.5","fan_max_speed":"80.9","additional_cooling_fan_speed":"70",
            "close_additional_fan_first_x_layers":"1","additional_fan_full_speed_layer":"0",
            "first_x_layer_fan_speed":"20.6"}),
    );
    assert!(diagnostics(&r).is_empty(), "{:?}", diagnostics(&r));
    let (strength, p) = (a.options.strength, a.options.planning);
    let speed = p.machine.speed;
    assert_eq!((speed.wall_mm_s.mm_s(), speed.max_flow_mm3_s()), (62.5, 1.815));
    assert_eq!((speed.small_loop.resolve(speed.wall_mm_s), speed.small_loop_um), (62.5 * 33.3 / 100., 3250));
    assert_eq!(&*a.origins[&OptionKey::SmallLoopRadius], "process");
    assert_eq!(speed.vertical_shell, SpeedOrPercent::Percent(6250));
    assert_eq!((strength.density.percent(), p.machine.extrusion.filament_diameter_nm), (12.5, 1_751_300));
    assert_eq!(p.job.slowdown.min_print_mm_s.unwrap().mm_s(), 12.5);
    // Studio rounds these.
    assert_eq!((p.machine.retraction.speed_mm_s, p.acceleration.travel), (30, 1000));
    // And these are whole numbers.
    assert_eq!((strength.walls, p.job.fan.max_percent), (3, 80));
    let fan = r.materials[&Id::new("Bambulab", "filament")].data.auxiliary_fan;
    assert_eq!(fan.unwrap().first_percent, 20);

    let (r, a) = studio(
        json!({}),
        json!({"resolution":"0.0125","outer_wall_speed":"62.5004","top_area_threshold":"12.5%","seam_gap":"12.3%"}),
        json!({"filament_retraction_length":"0.80"}),
    );
    assert_eq!(
        diagnostics(&r),
        [
            "Rounded top_area_threshold · 12.5% to 13%",
            "Rounded resolution · 0.0125 to 0.013",
            "Rounded outer_wall_speed · 62.5004 to 62.5",
        ]
    );
    assert!(a.warnings.contains(&"Rounded seam_gap · 12.3% of the nozzle to 0.049 mm".into()));
    let speed = a.options.planning.machine.speed;
    assert_eq!((speed.small_loop, speed.small_loop_um), (SpeedOrPercent::percent(50), 0), "no such keys");
}

#[test]
fn settings_without_a_port_are_named_unless_they_change_nothing() {
    let (r, _) = studio(
        json!({"retract_restart_extra":["0","nil"],"silent_mode":"0","gcode_flavor":"marlin",
            "use_firmware_retraction":"0","default_ams_type":"-1",
            "default_nozzle_volume_type":["Standard","Standard"],"support_chamber_temp_control":"0"}),
        // Studio has jerk and pressure advance only for other printers.
        json!({"top_surface_pattern":"zig-zag","bottom_surface_pattern":"monotonic","wall_generator":"classic",
            "enable_arc_fitting":true,"top_surface_density":"100%","initial_layer_flow_ratio":"1.0",
            "wall_sequence":"inner wall/outer wall","fuzzy_skin":"none","fuzzy_skin_thickness":"0.3",
            "fuzzy_skin_point_distance":"0.8","enforce_support_layers":"0","enable_wrapping_detection":"0",
            "timelapse_type":"0","post_process":[],"default_jerk":"9","exclude_object":"1",
            "ooze_prevention":"0","standby_temperature_delta":"-5"}),
        json!({"filament_shrink":"100%","filament_retract_restart_extra":"nil","enable_pressure_advance":"1"}),
    );
    assert!(diagnostics(&r).is_empty(), "{:?}", diagnostics(&r));
    let (r, a) = studio(
        json!({"retract_restart_extra":"0.1","gcode_flavor":"marlin2","use_firmware_retraction":"1",
            "default_ams_type":"2","default_nozzle_volume_type":["High Flow"],
            "support_chamber_temp_control":"1"}),
        json!({"top_surface_pattern":"concentric","bottom_surface_pattern":"monotonicline",
            "sub_top_surface_pattern":"concentric","sparse_infill_pattern":"honeycomb",
            "initial_layer_flow_ratio":"0.95","custom_option":"1",
            "line_width":"0","sparse_infill_anchor_max":"5","precise_z_height":"1",
            "enforce_support_layers":"3","enable_wrapping_detection":"1","timelapse_type":"1",
            "post_process":["script"],"gcode_add_line_number":"1","fuzzy_skin_thickness":"0",
            "fuzzy_skin_point_distance":"0.005","ooze_prevention":"1"}),
        json!({"filament_shrink":["99%"]}),
    );
    let mut found = diagnostics(&r);
    found.sort_unstable();
    assert_eq!(
        found,
        [
            "Unsupported bottom_surface_pattern · monotonicline",
            "Unsupported default_ams_type · 2",
            "Unsupported default_nozzle_volume_type · High Flow",
            "Unsupported enable_wrapping_detection · 1",
            "Unsupported enforce_support_layers · 3",
            "Unsupported filament_shrink · 99%",
            "Unsupported fuzzy_skin_point_distance · 0.005",
            "Unsupported fuzzy_skin_thickness · 0",
            "Unsupported gcode_add_line_number · 1",
            "Unsupported gcode_flavor · marlin2",
            "Unsupported initial_layer_flow_ratio · 0.95",
            "Unsupported line_width · 0",
            "Unsupported ooze_prevention · 1",
            "Unsupported post_process · script",
            "Unsupported precise_z_height · 1",
            "Unsupported retract_restart_extra · 0.1",
            "Unsupported sparse_infill_anchor_max · 5",
            "Unsupported sparse_infill_pattern · honeycomb",
            "Unsupported sub_top_surface_pattern · concentric",
            "Unsupported support_chamber_temp_control · 1",
            "Unsupported timelapse_type · 1",
            "Unsupported top_surface_pattern · concentric",
            "Unsupported use_firmware_retraction · 1",
        ]
    );
    assert_eq!(a.options.strength.sparse_pattern, slicer::SparsePattern::Rectilinear);
}

/// Studio takes the default of an option for a name that it does not know. The preset says which
/// name that was.
#[test]
fn a_name_that_studio_does_not_know_becomes_its_default() {
    let (_, usual) = studio(json!({}), json!({}), json!({}));
    let of = |preset: usize, key: &str, name: &str| {
        let mut presets = [json!({}), json!({}), json!({})];
        presets[preset][key] = json!(name);
        let [machine, process, filament] = presets;
        studio(machine, process, filament)
    };
    for (preset, key, other) in [
        (0, "z_hop_types", "Normal Lift"),
        (1, "print_sequence", "by object"),
        (1, "ensure_vertical_shell_thickness", "disabled"),
        (1, "top_surface_pattern", "monotonic"),
        (1, "bottom_surface_pattern", "monotonic"),
        (1, "sub_top_surface_pattern", "zig-zag"),
        (1, "top_one_wall_type", "topmost"),
        (1, "reduce_infill_retraction_mode", "Disabled"),
        (1, "brim_type", "no_brim"),
        (1, "seam_position", "back"),
        (2, "filament_z_hop_types", "Normal Lift"),
        (2, "filament_metal_stickiness", "High"),
        (2, "overhang_fan_threshold", "25%"),
    ] {
        let (r, known) = of(preset, key, other);
        assert_eq!(diagnostics(&r), [""; 0], "{key}");
        assert_ne!(format!("{:?}", known.options), format!("{:?}", usual.options), "{key}");
        let (r, unknown) = of(preset, key, "unheard of");
        let [note] = diagnostics(&r)[..] else { panic!("{key}: {:?}", diagnostics(&r)) };
        assert!(note.starts_with(&format!("Unsupported {key} · unheard of")), "{note}");
        assert_eq!(format!("{:?}", unknown.options), format!("{:?}", usual.options), "{key}");
    }
    // A filament has the same default as the printer, and it still goes over what that says.
    let (_, a) =
        studio(json!({"z_hop_types":"Normal Lift"}), json!({}), json!({"filament_z_hop_types":"unheard of"}));
    assert_eq!(a.options.planning.hop.strategy, slicer::HopStrategy::Spiral);
    // Brims that Studio has and we do not are none, and not another kind.
    let (r, a) = of(1, "brim_type", "outer_only");
    assert_eq!(diagnostics(&r), ["Unsupported brim_type · outer_only"]);
    assert!(!a.options.planning.brim.auto);
}

/// Studio reads the old names and values of a file before its settings go over those of the parents.
#[test]
fn old_settings_of_a_file_go_over_those_of_its_parents() {
    let of = |kind: &str, parent: Value, child: Value| {
        let mut parent = parent;
        parent["name"] = json!("Parent");
        let mut child = child;
        (child["name"], child["inherits"]) = (json!("Child"), json!("Parent"));
        let r = Bundle::new().load(vec![(kind, parent), (kind, child)]);
        assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
        r
    };
    let child = Id::new("Example", "Child");
    let process = |mut parent: Value, over: Value| {
        for (key, value) in [("wall_generator", "classic"), ("sparse_infill_pattern", "grid"), ("skirt_loops", "0")] {
            parent[key] = json!(value);
        }
        of("process", parent, over).processes[&child].clone()
    };

    // A percentage counts as nothing, so that the parent's speed stays.
    for (parent, over, mm_s, origin) in [
        (json!({"initial_layer_speed":"15"}), json!({"initial_layer_speed":"35%"}), 15, "Parent"),
        (json!({"initial_layer_speed":"35%"}), json!({"initial_layer_speed":"20"}), 20, "Child"),
        (json!({}), json!({"initial_layer_speed":"35%"}), 30, "Studio default"),
    ] {
        let p = process(parent, over);
        assert_eq!(p.data.speeds.first_layer_mm_s, Some(Speed::new(mm_s)));
        assert_eq!(&*p.meta.origins[&OptionKey::FirstLayerSpeed], origin);
        assert_eq!(p.meta.diagnostics, [""; 0]);
    }

    let outside_first = "Unsupported wall_sequence · outer wall/inner wall";
    let infill_first = "Unsupported is_infill_first · 1";
    for (parent, over, named) in [
        (json!({"wall_sequence":"inner wall/outer wall"}), json!({"wall_infill_order":"outer wall/inner wall/infill"}),
            &[outside_first][..]),
        (json!({"wall_infill_order":"outer wall/inner wall/infill"}), json!({"wall_sequence":"inner wall/outer wall"}), &[]),
        // Of two names in a file the new one counts.
        (json!({}), json!({"wall_infill_order":"outer wall/inner wall/infill","wall_sequence":"inner wall/outer wall"}), &[]),
        (json!({"sparse_infill_anchor":"400%"}), json!({"infill_anchor":"10%"}),
            &["Unsupported sparse_infill_anchor · 10%"]),
        // The old order also says when infill is printed.
        (json!({}), json!({"wall_infill_order":"infill/inner wall/outer wall"}), &[infill_first]),
        (json!({}), json!({"wall_infill_order":"infill/outer wall/inner wall","is_infill_first":"0"}),
            &[infill_first, outside_first]),
        (json!({"wall_infill_order":"infill/inner wall/outer wall"}), json!({"is_infill_first":"0"}), &[]),
        (json!({"is_infill_first":"1"}), json!({"wall_infill_order":"inner wall/outer wall/infill"}), &[infill_first]),
    ] {
        let told = format!("{parent} {over}");
        assert_eq!(process(parent, over).meta.diagnostics, named, "{told}");
    }

    // The old switch only says something if it is off.
    use profiles::InfillRetraction::*;
    for (parent, over, mode) in [
        (json!({"reduce_infill_retraction_mode":"Enabled"}), json!({"reduce_infill_retraction":"0"}), Disabled),
        (json!({"reduce_infill_retraction_mode":"Enabled"}), json!({"reduce_infill_retraction":"1"}), Enabled),
        (json!({"reduce_infill_retraction":"0"}), json!({"reduce_infill_retraction":"1"}), Disabled),
        (json!({"reduce_infill_retraction":"0"}), json!({"reduce_infill_retraction_mode":"Auto"}), Auto),
        (json!({}), json!({"reduce_infill_retraction":"0","reduce_infill_retraction_mode":"Auto"}), Disabled),
        (json!({}), json!({"reduce_infill_retraction":"1"}), Auto),
    ] {
        let told = format!("{parent} {over}");
        assert_eq!(process(parent, over).data.infill_retraction, mode, "{told}");
    }

    let new = json!({"overhang_fan_speed":["100"],"slow_down_for_layer_cooling":["1"]});
    let r = of("filament", new, json!({"bridge_fan_speed":["70"],"cooling":["0"]}));
    let material = &r.materials[&child].data;
    assert_eq!((material.overhang_fan.unwrap().percent, material.slow_short_layers), (70, false));
}

/// Their listings are ours, for Marlin 2 as well, but Studio's would have these commands.
#[test]
fn printers_of_others_have_diagnostics_of_their_own() {
    let printer = json!({"name":"Printer","printable_area":["0x0","250x0","250x210","0x210"],
        "nozzle_diameter":"0.4","printable_height":200,"gcode_flavor":"marlin2"});
    let process = json!({"name":"Process","default_jerk":"9","wall_generator":"arachne",
        "sparse_infill_pattern":"grid","skirt_loops":"0","enable_arc_fitting":"0",
        "accel_to_decel_enable":"1","exclude_object":"1"});
    let filament = json!({"name":"Filament","enable_pressure_advance":["1"],"pressure_advance":["0.02"],
        "compatible_printers_condition":"nozzle_diameter[0]==0.4"});
    let r = Bundle::new().load(vec![("machine", printer), ("process", process), ("filament", filament)]);
    let settings = [
        "Unsupported accel_to_decel_enable · 1",
        "Unsupported default_jerk · 9",
        "Unsupported exclude_object · 1",
        "Unsupported wall_generator · arachne",
        "Unsupported enable_pressure_advance · 1",
    ];
    let condition = "Unevaluated condition · compatible_printers_condition";
    assert_eq!(diagnostics(&r), [&settings[..4], &[condition], &settings[4..]].concat());
    // The condition is about the printers, and not about what they print.
    let material = &r.materials.values().next().unwrap().meta;
    assert_eq!(material.differences().collect::<Vec<_>>(), settings[4..]);
}

/// The arranger has to know how far the print head reaches if objects are printed one by one.
#[test]
fn the_print_sequence_follows_the_preset() {
    use slicer::Sequence::*;
    let by_object = || json!({"print_sequence":"by object"});
    for (machine, process, expected) in [
        (json!({"extruder_clearance_max_radius":"47"}), json!({}), (ByLayer, 47_000, None)),
        (json!({"extruder_clearance_max_radius":"47"}), json!({"print_sequence":"by layer"}), (ByLayer, 47_000, None)),
        (json!({"extruder_clearance_max_radius":"47"}), by_object(), (ByObject, 47_000, Some(47.))),
        // Without it Studio takes its default. The other name is OrcaSlicer's, which it does not read.
        (json!({}), by_object(), (ByObject, 68_000, Some(68.))),
        (json!({"extruder_clearance_radius":"90"}), by_object(), (ByObject, 68_000, Some(68.))),
        (json!({"extruder_clearance_max_radius":"47","extruder_clearance_radius":"90"}), by_object(),
            (ByObject, 47_000, Some(47.))),
    ] {
        let (r, a) = studio(machine, process, json!({}));
        assert!(diagnostics(&r).is_empty(), "{:?}", diagnostics(&r));
        let mut plate = mesh::Plate::default();
        a.update_plate(&mut plate);
        let planning = a.options.planning;
        assert_eq!((planning.sequence, planning.profile.clearance.radius_um, plate.clearance), expected);
        let defaults = slicer::ToolheadClearance { radius_um: expected.1, ..slicer::ToolheadClearance::STUDIO };
        assert_eq!(planning.profile.clearance, defaults);
    }
    let printer = json!({"extruder_clearance_height_to_rod":"34","extruder_clearance_dist_to_rod":"33",
        "extruder_clearance_height_to_lid":"90","nozzle_height":"4.2"});
    let (_, a) = studio(printer, by_object(), json!({}));
    let clearance = slicer::ToolheadClearance {
        radius_um: 68_000,
        gantry_height_um: 34_000,
        rod_distance_um: 33_000,
        lid_height_um: 90_000,
        nozzle_height_um: 4_200,
    };
    assert_eq!(a.options.planning.profile.clearance, clearance);
    // Studio does not print with zero, and our check would find nothing.
    for key in ["max_radius", "height_to_rod", "height_to_lid"].map(|key| format!("extruder_clearance_{key}")) {
        let mut printer = json!({"name":"Printer","printable_area":["0x0","250x0","250x210","0x210"],
            "nozzle_diameter":"0.4","printable_height":200});
        printer[&key] = json!("0");
        let r = Bundle::new().load_vendor("Bambulab", vec![("machine", printer)]);
        assert!(r.printers.is_empty());
        assert!(r.diagnostics[0].ends_with(&format!("Expected positive {key}")), "{:?}", r.diagnostics);
    }

    let (r, a) = studio(json!({"printing_by_object_gcode":"M400"}), by_object(), json!({}));
    assert_eq!(diagnostics(&r), ["Unsupported printing_by_object_gcode · M400"]);
    assert_eq!(a.options.planning.sequence, ByObject);
    let mut job = r.job_for(&Id::new("Bambulab", "Printer"), None).unwrap();
    assert!(job.overrides.is_empty());
    job.overrides.sequence = Some(ByLayer);
    assert!(!job.overrides.is_empty());
    assert_eq!(r.resolve(&job).unwrap().options.planning.sequence, ByLayer);

    let (r, a) = studio(json!({}), json!({"print_sequence":"at random"}), json!({}));
    assert_eq!(diagnostics(&r), ["Unsupported print_sequence · at random"]);
    assert_eq!(a.options.planning.sequence, ByLayer);
}

#[test]
fn infill_follows_the_preset() {
    use slicer::SparsePattern::*;
    for (pattern, direction, expected) in [
        ("grid", "45", (Grid, 45)),
        ("grid", "30", (Grid, 30)),
        ("gyroid", "45", (Gyroid, 45)),
        ("zig-zag", "45", (Rectilinear, 45)),
        ("zig-zag", "0", (Rectilinear, 0)),
    ] {
        let process = json!({"sparse_infill_pattern":pattern,"infill_direction":direction});
        let (r, a) = studio(json!({}), process, json!({}));
        assert!(diagnostics(&r).is_empty());
        let strength = a.options.strength;
        assert_eq!((strength.sparse_pattern, strength.infill_degrees), expected, "{pattern} {direction}");
        for key in [OptionKey::SparsePattern, OptionKey::InfillDirection] {
            assert_eq!(&*a.origins[&key], "process");
        }
    }
}
