//! Plans whose paths come from Bambu Studio's own algorithms.
use mesh::{Mesh, Plate, PlaneSide, SliceSettings};
use slicer::procedures::{Expansion, FirmwarePolicy, Procedure, Procedures};
use slicer::{
    Action, ClassicSettings, Density, InfillConnections, MoveKind, Planning, Report, Routing, Seam, Slicer,
    Strength, VerticalShell,
};
use std::sync::atomic::AtomicBool;

#[path = "studio/architecture.rs"]
mod architecture;

fn planning() -> Planning {
    let mut p = Planning {
        slice_closing_radius_um: 49,
        section_xy: slicer::SectionXY::Centered,
        bead_shape: slicer::BeadShape::Rounded,
        classic: Some(ClassicSettings::default()),
        surfaces: Some(Default::default()),
        vertical_shell: VerticalShell::Enabled,
        detect_floating_vertical_shell: true,
        seam: Seam::Aligned,
        seam_placement_away_from_overhangs: false,
        routing: Routing::Studio,
        ..Planning::default()
    };
    p.wall_resolution.max_deviation_um = 12;
    p.bridges.enabled = true;
    p.bridges.thick_external = false;
    p
}

fn strength(density: u8) -> Strength {
    Strength {
        density: Density::new(density).unwrap(),
        infill_connections: InfillConnections::Studio,
        ..Strength::default()
    }
}

/// The settings of the X1 Carbon's 0.20 mm Standard profile with Bambu PLA Basic.
fn x1_carbon() -> Planning {
    let mut p = planning();
    p.plane_side = PlaneSide::Below;
    p.section_z = slicer::SectionZ::Centered;
    p.classic = Some(ClassicSettings { top_one_wall: slicer::TopOneWall::All, ..Default::default() });
    p.surfaces = Some(slicer::SurfaceSettings {
        minimum_sparse_area_milli_mm2: 15_000,
        monotonic_lines: true,
        monotonic_bottom: true,
        monotonic_sub_top: true,
    });
    p.detect_narrow_internal_solid_infill = true;
    p.top_shell_thickness_um = 1000;
    p.reduce_infill_retraction = true;
    p.widths = slicer::LineWidths {
        base_um: 420,
        first_um: Some(500),
        outer_um: 420,
        inner_um: 450,
        solid_um: 420,
        sparse_um: 450,
    };
    p.infill_overlap_percent = 15;
    p.brim = slicer::BrimSettings { auto: true, gap_um: 100, adhesion_permille: 1000 };
    p.elephant_foot_um = 150;
    p.seam_gap_um = 60;
    p.hop.height_um = 400;
    p.hop.strategy = slicer::HopStrategy::Auto;
    p.hop.below_um = 249_000;
    p.wipe.enabled = true;
    p.acceleration = slicer::AccelerationSettings {
        default: 10_000,
        first: 500,
        outer: 5000,
        inner: 0,
        top: 2000,
        sparse: 10_000,
        travel: 10_000,
        first_travel: 6000,
        short_travel: 250,
    };
    p.machine.extrusion.multiplier_permille = 980;
    p.machine.retraction = slicer::RetractionSettings {
        distance_um: 800,
        min_travel_um: 1000,
        on_layer_change: true,
        speed_mm_s: 30,
    };
    p.machine.speed = slicer::SpeedSettings {
        vertical_shell: slicer::ShellSpeed::Percent(80),
        wall_mm_s: 200,
        inner_wall_mm_s: Some(300),
        first_layer_mm_s: Some(50),
        first_fill_mm_s: Some(105),
        infill_mm_s: 270,
        gap_mm_s: 250,
        skin_mm_s: 250,
        top_mm_s: Some(200),
        bridge_mm_s: 50,
        overhang_bands_mm_s: [0, 50, 30, 10],
        overhang_wall_mm_s: Some(10),
        travel_mm_s: 500,
        max_flow_hundredths: 2100,
        smooth_coefficient_milli: 150_000,
    };
    p.job.slowdown = slicer::SlowdownSettings {
        at_floor: slicer::CoolingAtFloor::Continue,
        min_layer_ms: 4000,
        min_print_mm_s: 20,
    };
    p.job.firmware.tool_offset_um = [0, 2000];
    let axes = slicer::AxisLimits {
        velocity_mm_s: [500, 500, 20],
        acceleration_mm_s2: [20_000, 20_000, 500],
    };
    p.profile.axes = axes;
    p.profile.controller = Some(slicer::ControllerLimits {
        axes,
        e_velocity_mm_s: 30,
        e_acceleration_mm_s2: 5000,
        print_mm_s2: 20_000,
        retract_mm_s2: 5000,
        jerk_hundredths: [900, 900, 300, 250],
    });
    p
}

/// The motion from the first deposit to the last, each line with the feed that it has.
fn motion(listing: &str) -> Vec<String> {
    let mut feed = "";
    let mut lines = Vec::new();
    for line in listing.lines() {
        let (words, rates): (Vec<_>, Vec<_>) =
            line.split(';').next().unwrap().split_whitespace().partition(|w| !w.starts_with('F'));
        feed = rates.last().copied().unwrap_or(feed);
        if words.len() > 1 && ["G1", "G2", "G3"].contains(&words[0]) {
            lines.push(format!("{} {feed}", words.join(" ")));
        }
    }
    let deposits = |l: &String| l.contains(['X', 'Y']) && l.contains(" E") && !l.contains(" E-");
    lines.truncate(lines.iter().rposition(deposits).unwrap() + 1);
    lines.drain(..lines.iter().position(deposits).unwrap());
    lines
}

fn slice(engine: &Slicer, plate: &Plate, planning: Planning, density: u8) -> Report {
    let plan = engine.plan_with(
        plate,
        SliceSettings::default(),
        strength(density),
        &Default::default(),
        planning,
    );
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

#[test]
fn a_plan_uses_studio_for_every_object_or_for_none() {
    let engine = Slicer::default();
    let mut plate = Plate::default();
    plate.add("block", Mesh::cuboid([0.; 3], [12., 9., 3.])).unwrap();
    let r = slice(&engine, &plate, planning(), 15);
    let b = &r.plan.branches[0];
    assert!(b.is_native());
    assert!(r.plan.studio.is_some());
    assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
    for stage in &b.studio_stages {
        assert!(r.run.stats(stage).logical > 0, "{}", stage.name);
    }
    let print = r.run.output(&r.plan.print).unwrap();
    assert!(print.moves.iter().any(|m| m.kind != MoveKind::Travel));

    let other = slice(&engine, &plate, Planning { routing: Routing::Shorter, ..planning() }, 15);
    assert!(!other.plan.branches[0].is_native());
    assert!(other.plan.studio.is_none());
    assert!(other.plan.branches[0].studio_stages.is_empty());
}

#[test]
fn density_changes_only_what_reads_it() {
    let engine = Slicer::default();
    let mut plate = Plate::default();
    plate.add("block", Mesh::cuboid([0.; 3], [12., 9., 3.])).unwrap();
    let first = slice(&engine, &plate, planning(), 15);
    let second = slice(&engine, &plate, planning(), 25);
    let computed = |r: &Report| {
        let stages = r.plan.branches[0].studio_stages.iter();
        stages.filter(|s| r.run.stats(s).computed > 0).map(|s| s.name).collect::<Vec<_>>()
    };
    assert_eq!(computed(&first).len(), first.plan.branches[0].studio_stages.len());
    let changed = computed(&second);
    for name in ["Classic walls", "Surface types", "Vertical shells", "Seam candidates", "Aligned seams"] {
        assert!(!changed.contains(&name), "{name} ran again");
    }
    assert!(changed.contains(&"Fills"));
    assert_ne!(first.gcode.as_str(), second.gcode.as_str());

    let again = slice(&engine, &plate, planning(), 15);
    assert_eq!(computed(&again), [""; 0]);
    assert_eq!(first.gcode.as_str(), again.gcode.as_str());
}

/// With the X1 Carbon's bed.
fn plan_for_x1_carbon(engine: &Slicer, plate: &Plate, layer_height: f32, planning: Planning) -> slicer::Plan {
    engine.plan_in_area(
        plate,
        SliceSettings { layer_height, first_layer_height: 0.2 },
        Strength { walls: 2, top_layers: 5, bottom_layers: 3, ..strength(15) },
        &Default::default(),
        planning,
        slicer::PrintArea {
            excluded: vec![vec![[0, 0], [18_000, 0], [18_000, 28_000], [0, 28_000]]],
            ..Default::default()
        },
    )
}

/// With the replay of the listing.
fn slice_for_x1_carbon(plate: &Plate, layer_height: f32, planning: Planning) -> Report {
    let engine = Slicer::default();
    let plan = plan_for_x1_carbon(&engine, plate, layer_height, planning).with_replay();
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

fn plate_with(name: &str, stl: &[u8]) -> Plate {
    let mut plate = Plate::new([256.; 2]);
    plate.excluded = vec![[0., 0.], [18., 0.], [18., 28.], [0., 28.]];
    plate.add(name, mesh::parse_stl(stl).unwrap()).unwrap();
    plate
}

/// `studio/shelf.gcode` has the motion that Bambu Studio 02.09.02.62 wrote for the same file.
#[test]
fn listing_equals_that_of_bambu_studio() {
    let plate = plate_with("shelf", include_bytes!("studio/shelf.stl"));
    let r = slice_for_x1_carbon(&plate, 0.2, x1_carbon());
    let theirs = motion(include_str!("studio/shelf.gcode"));
    let ours = motion(r.gcode.as_str());
    for (i, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
        assert_eq!(ours, theirs, "line {}", i + 1);
    }
    assert_eq!(ours.len(), theirs.len());
    assert_eq!(r.checks().unwrap().errors(), 0);
}

/// Everything that the printer runs, with short templates.
fn executable(name: &str, stl: &[u8]) -> String {
    let mut planning = x1_carbon();
    let job = &mut planning.job;
    job.thermal = slicer::ThermalSettings { first_nozzle_c: 220, nozzle_c: 220, first_bed_c: 55, bed_c: 55 };
    job.fan = slicer::FanSettings {
        first_layers: 1,
        first_percent: 0,
        min_percent: 100,
        max_percent: 100,
        threshold_ms: 100_000,
    };
    job.auxiliary_fan = Some(slicer::AuxiliaryFanSettings { off_layers: 1, percent: 70 });
    job.overhang_fan = Some(3);
    job.firmware.auxiliary_fan_p2 = true;
    let hooks = [
        (
            "machine_start_gcode",
            "; {total_layer_count} layers up to {max_print_z} mm\n\
             M140 S55\nG28\nM190 S55\n\
             G29 A X{first_layer_print_min[0]} Y{first_layer_print_min[1]} \
             I{first_layer_print_size[0]} J{first_layer_print_size[1]}\n\
             M109 S220\nG90\nM83\nG1 X18 Y3 Z0.8 F18000\nG1 Z0.2\nG1 X60 E4 F3000",
        ),
        ("filament_start_gcode", "; filament start\nM106 P3 S150"),
        ("layer_change_gcode", "; layer {layer_num+1} of [total_layer_count]\nM73 L{layer_num+1}"),
        ("time_lapse_gcode", "; picture at {layer_z} below {max_layer_z} mm"),
        ("filament_end_gcode", "; filament end"),
        (
            "machine_end_gcode",
            "M400\nG92 E0\nG1 E-0.8 F1800\nG1 Z{max_layer_z + 0.5} F900\nG1 X65 Y245 F12000\n\
             M140 S0\nM106 S0\nM104 S0\nM400\nM18 X Y Z",
        ),
    ];
    let procedures = Procedures {
        policy: FirmwarePolicy::X1Carbon { time_lapse: true },
        hooks: hooks.map(|(name, source)| Procedure::new(name, "Test", source)).into(),
        ..Default::default()
    };
    let plate = plate_with(name, stl);
    let engine = Slicer::default();
    let plan = plan_for_x1_carbon(&engine, &plate, 0.2, planning).with_procedures(procedures);
    let r = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
    assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
    let checks = r.checks().unwrap();
    assert_eq!(checks.errors(), 0, "{name}: {:?}", checks.issues);
    let listing = r.gcode.as_str();
    listing[listing.find("M73 P0 ").unwrap()..].to_owned()
}

/// The `.gcode` files have what Bambu Studio 02.09.02.62 writes for the same parts, settings
/// and templates. `joint` has all kinds of paths except brims. `sparse` has layers that are
/// empty or print nothing, below other layers and at the top.
#[test]
fn executable_part_equals_that_of_bambu_studio() {
    let same = |name: &str, stl: &[u8], theirs: &str| {
        let ours = executable(name, stl);
        for (i, (ours, theirs)) in ours.lines().zip(theirs.lines()).enumerate() {
            assert_eq!(ours, theirs, "{name}, line {}", i + 1);
        }
        assert_eq!(ours, theirs, "{name}");
    };
    same("joint", include_bytes!("studio/joint.stl"), include_str!("studio/joint.gcode"));
    same("sparse", include_bytes!("studio/sparse.stl"), include_str!("studio/sparse.gcode"));
}

/// Studio leaves out a feed in the same whole mm/min as the last.
#[test]
fn replay_accepts_the_feeds_that_studio_leaves_out() {
    let accept = |r: Report| {
        assert!(r.plan.branches[0].is_native());
        let checks = r.checks().unwrap();
        assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
        r
    };
    // Lines of slowly changing width.
    let collar = plate_with("collar", include_bytes!("studio/collar.stl"));
    accept(slice_for_x1_carbon(&collar, 0.2, x1_carbon()));

    // The limit of the flow gives the outer wall and its wipe nearly the feed of a retraction.
    let mut plate = Plate::new([256.; 2]);
    for (name, size) in [("small", [30., 25., 3.]), ("wide", [40., 40., 2.])] {
        plate.add(name, Mesh::cuboid([0.; 3], size)).unwrap();
    }
    let mut planning = x1_carbon();
    planning.machine.speed.max_flow_hundredths = 142;
    let r = accept(slice_for_x1_carbon(&plate, 0.12, planning));
    let mut feed = "";
    let retracts_at_other_feed = r.gcode.as_str().lines().any(|line| {
        feed = line.split_whitespace().find(|w| w.starts_with('F')).unwrap_or(feed);
        line.starts_with("G1 E-") && feed.starts_with("F1800.")
    });
    assert!(retracts_at_other_feed);
}

/// A post in two pieces, with nothing between 1 and 1.6 mm.
fn post(size: f32) -> Mesh {
    let mut mesh = Mesh::cuboid([0.; 3], [size, size, 1.]);
    let upper = Mesh::cuboid([0., 0., 1.6], [size, size, 40.]);
    for &[a, b, c] in upper.positions.as_chunks::<3>().0 {
        mesh.push_triangle(a, b, c);
    }
    mesh
}

fn templates(engine: &Slicer, plate: &Plate, density: u8) -> Report {
    let hooks = [
        ("machine_start_gcode", "N{total_layer_count} T{max_print_z}"),
        ("layer_change_gcode", "L{layer_num+1} Z{layer_z} M{max_layer_z}"),
        (
            "machine_end_gcode",
            "X{first_layer_print_min[0]} Y{first_layer_print_min[1]} \
             I{first_layer_print_size[0]} J{first_layer_print_size[1]}",
        ),
    ];
    let mut planning = x1_carbon();
    planning.elephant_foot_um = 0;
    let settings = SliceSettings { layer_height: 0.2, first_layer_height: 0.2 };
    let plan = engine
        .plan_with(plate, settings, strength(density), &Default::default(), planning)
        .with_procedures(Procedures {
            policy: FirmwarePolicy::Generic,
            hooks: hooks.map(|(name, source)| Procedure::new(name, "Test", source)).into(),
            ..Default::default()
        });
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

fn rendered(r: &Report, name: &str) -> Vec<String> {
    let hooks = &r.plan.procedures.as_ref().unwrap().hooks;
    let hook = hooks.iter().find(|h| h.hook.name.as_ref() == name).unwrap();
    let expansions = r.run.output(&hook.expand).unwrap();
    let text = |e: &Expansion| match e {
        Expansion::Rendered(e) => e.output.to_string(),
        other => panic!("{name} · {other:?}"),
    };
    expansions.iter().map(|e| text(e)).collect()
}

#[test]
fn templates_get_the_values_of_the_objects_and_not_of_the_paths() {
    let engine = Slicer::default();
    let mut plate = Plate::new([256.; 2]);
    let id = plate.add("post", post(9.)).unwrap();
    let first = templates(&engine, &plate, 15);
    assert!(first.plan.branches[0].is_native());
    // Three layers are empty, and 200 heights of 0.2 add up to slightly more than 40.
    let layers = rendered(&first, "layer_change_gcode");
    assert_eq!(layers.len(), 197);
    assert_eq!(rendered(&first, "machine_start_gcode"), ["N200 T41"]);
    assert_eq!(layers[4..6], ["L5 Z1 M1", "L6 Z1.8 M1.8"]);
    let area = rendered(&first, "machine_end_gcode");

    let computed = |r: &Report, name| {
        let mut events = r.run.events.values().filter(|e| e.node.name == name).peekable();
        assert!(events.peek().is_some(), "{name}");
        events.any(|e| e.action == Action::Computed)
    };
    assert!(computed(&first, "Leveling area"));
    let denser = templates(&engine, &plate, 25);
    assert_eq!(rendered(&denser, "machine_end_gcode"), area);
    assert!(computed(&denser, "Fills") && !computed(&denser, "Leveling area"));

    plate.get_mut(id).unwrap().offset[0] += 10.;
    let moved = templates(&engine, &plate, 25);
    assert_ne!(rendered(&moved, "machine_end_gcode"), area);
    assert!(computed(&moved, "Leveling area") && !computed(&moved, "Fills"));
}
