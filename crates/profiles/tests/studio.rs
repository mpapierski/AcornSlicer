//! Who made a process does not decide whether Studio's algorithms print it.
use mesh::{Mesh, Plate};
use profiles::{Id, Job, OptionKey, Registry, Resolved};
use serde_json::json;
use slicer::{Action, Branch, MoveKind, PrintOptions, Report, Slicer};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

#[path = "import/bundle.rs"]
mod bundle;
use bundle::Bundle;

/// A slab on two piers, a round post, and a block whose side leans out.
fn parts() -> [(&'static str, Mesh); 3] {
    let mut table = Mesh::cuboid([0.; 3], [5., 12., 2.]);
    for part in [Mesh::cuboid([13., 0., 0.], [18., 12., 2.]), Mesh::cuboid([0., 0., 2.], [18., 12., 5.])] {
        table.positions.extend(part.positions);
        table.normals.extend(part.normals);
    }
    let mut leaning = Mesh::cuboid([0.; 3], [16., 16., 4.]);
    leaning.positions.iter_mut().filter(|p| p[0] > 0. && p[2] > 0.).for_each(|p| p[0] += 2.);
    let mut post = Mesh::default();
    let at = |i: usize, z| {
        let (sin, cos) = (std::f32::consts::TAU * (i % 48) as f32 / 48.).sin_cos();
        [6. * cos, 6. * sin, z]
    };
    for i in 0..48 {
        post.push_triangle([0., 0., 0.], at(i + 1, 0.), at(i, 0.));
        post.push_triangle([0., 0., 6.], at(i, 6.), at(i + 1, 6.));
        post.push_triangle(at(i, 0.), at(i + 1, 0.), at(i + 1, 6.));
        post.push_triangle(at(i, 0.), at(i + 1, 6.), at(i, 6.));
    }
    [("table", table), ("post", post), ("leaning", leaning)]
}

struct Print {
    registry: Registry,
    engine: Slicer,
    plate: Plate,
}

impl Print {
    fn new(registry: Registry, printer: &Id) -> Self {
        let job = registry.job_for(printer, None).unwrap();
        let mut plate = Plate::default();
        registry.resolve(&job).unwrap().update_plate(&mut plate);
        let middle = plate.bed_size.map(|size| f64::from(size) / 2.);
        for ((name, mesh), shift) in parts().into_iter().zip([[-40., -40.], [0., 30.], [30., -30.]]) {
            let id = plate.add(name, mesh).unwrap();
            let offset = &mut plate.get_mut(id).unwrap().offset;
            (offset[0], offset[1]) = (middle[0] + shift[0], middle[1] + shift[1]);
        }
        Self { registry, engine: Slicer::default(), plate }
    }

    fn slice(&self, job: &Job) -> (Resolved, Report) {
        let resolved = self.registry.resolve(job).unwrap();
        let PrintOptions { slice, strength, planning, .. } = resolved.options;
        let local = Default::default();
        let plan = self
            .engine
            .plan_in_area(&self.plate, slice, strength, &local, planning, resolved.area.clone())
            .with_replay();
        let report = self.engine.slice(plan, &AtomicBool::new(false)).unwrap();
        (resolved, report)
    }

    /// Slice with Studio's algorithms, and nothing to complain about.
    fn good(&self, job: &Job) -> Report {
        let (resolved, r) = self.slice(job);
        assert_eq!(r.plan.obstacle, None);
        assert_eq!(r.plan.branches.len(), 3);
        assert!(r.plan.branches.iter().all(Branch::is_native));
        assert_eq!(resolved.warnings, [""; 0]);
        assert!(r.machine.validation.warnings.is_empty(), "{:?}", r.machine.validation.warnings);
        assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
        let checks = r.checks().unwrap();
        assert!(!checks.blocked && checks.issues.is_empty(), "{:?}", checks.issues);
        assert_eq!(checks.checked_moves, r.machine.print.moves.len());
        for wanted in [MoveKind::is_wall, MoveKind::is_fill] {
            assert!(r.machine.print.moves.iter().any(|m| wanted(m.kind)));
        }
        r
    }
}

fn computed(r: &Report) -> BTreeSet<&'static str> {
    let events = r.run.events.values().filter(|e| e.action == Action::Computed);
    events.map(|e| e.node.name).collect()
}

/// Lines with filament that are arcs, and those that are not.
fn deposits(r: &Report) -> [usize; 2] {
    let mut out = [0; 2];
    for line in r.gcode.as_str().lines().filter(|line| line.contains(" E") && !line.contains(" E-")) {
        match line.split(' ').next() {
            Some("G2" | "G3") => out[0] += 1,
            Some("G1") if line.contains(['X', 'Y']) => out[1] += 1,
            _ => {}
        }
    }
    out
}

/// One more setting computes only the stages that it reaches.
fn edits_compute_only_what_they_reach(print: &Print, job: &Job) {
    let first = print.good(job);
    assert_eq!(computed(&print.good(job)), BTreeSet::new());
    let edited = |key: OptionKey, value: f32| {
        let mut options = print.registry.resolve(job).unwrap().options;
        assert_ne!(key.get(&options), value, "{key:?}");
        key.set(&mut options, value);
        let mut job = job.clone();
        job.overrides.capture(key, &options);
        let r = print.good(&job);
        assert_ne!(r.gcode.fingerprint(), first.gcode.fingerprint(), "{key:?}");
        computed(&r)
    };
    let replay = ["Listing blocks", "Parse G-code", "Body replay", "Replay", "Check flow", "Check moves", "Check travel"];
    let hotter = &edited(OptionKey::Nozzle, 231.) - &BTreeSet::from(replay);
    assert_eq!(hotter, BTreeSet::from(["Thermal", "Print job", "G-code"]));
    let shapes = ["Islands", "External walls", "Classic walls", "Fills", "Arc fitting", "Seam candidates"];
    let faster = edited(OptionKey::WallSpeed, 47.);
    assert!(faster.contains("Path speeds"));
    assert!(shapes.iter().all(|name| !faster.contains(name)), "{faster:?}");
    let denser = edited(OptionKey::Infill, 40.);
    assert!(denser.contains("Fills"));
    for name in ["Islands", "External walls", "Classic walls", "Seam candidates"] {
        assert!(!denser.contains(name), "{name}");
    }
    assert!(edited(OptionKey::Walls, 4.).contains("Classic walls"));
}

#[test]
fn every_built_in_process_uses_the_algorithms_of_studio() {
    let registry = Registry::native();
    assert_eq!(registry.printers.len(), 4);
    for printer in registry.printers.keys() {
        let print = Print::new(Registry::native(), printer);
        let mut job = registry.job_for(printer, None).unwrap();
        for (material, percent, fan) in [("PLA", 100, "M106 S255"), ("PETG", 40, "M106 S102")] {
            job.materials[0] = Id::new("Built-in", material);
            let r = print.good(&job);
            // It rests on the first layer, and then always runs.
            let turns = r.gcode.as_str().lines().filter(|line| line.starts_with("M106"));
            assert_eq!(turns.collect::<Vec<_>>(), [fan], "{}", printer.name);
            for layer in &r.cooling.controls {
                assert_eq!(layer.fan_percent, if layer.run.layer.0 == 0 { 0 } else { percent });
            }
            // The printers can be any that know Marlin's commands, and need not know arcs.
            assert_eq!(deposits(&r)[0], 0, "{}", printer.name);
        }
    }
    let job = registry.initial_job();
    edits_compute_only_what_they_reach(&Print::new(registry, &job.printer), &job);
}

/// Those that Studio does not have. Their prints keep our older algorithms.
#[test]
fn options_of_ours_still_have_our_algorithms() {
    let registry = Registry::native();
    let job = registry.initial_job();
    let print = Print::new(registry, &job.printer);
    let options = print.registry.resolve(&job).unwrap().options;
    type Edit = fn(&mut Job, PrintOptions);
    let edits: [(Edit, &str); 6] = [
        (|job, _| job.overrides.routing = Some(slicer::Routing::Shorter), "Path order is not Studio"),
        (|job, _| job.overrides.routing = Some(slicer::Routing::Scanlines), "Path order is not Studio"),
        (|job, _| job.overrides.bead_shape = Some(slicer::BeadShape::Rectangular), "Bead shape is not Rounded"),
        (|job, _| job.overrides.bridges = Some(false), "Bridge detection is off"),
        (
            |job, mut options| {
                options.planning.seam = slicer::Seam::Front;
                job.overrides.capture(OptionKey::WallSeam, &options);
            },
            "Wall seam is Front",
        ),
        (
            |job, mut options| {
                options.strength.infill_connections = slicer::InfillConnections::Separate;
                job.overrides.capture(OptionKey::InfillConnectionLength, &options);
            },
            "Max infill turn is not Auto",
        ),
    ];
    for (edit, reason) in edits {
        let mut job = job.clone();
        edit(&mut job, options);
        let (_, r) = print.slice(&job);
        assert_eq!(r.plan.obstacle.unwrap().reason, reason);
        assert!(!r.plan.branches.iter().any(Branch::is_native));
        assert_eq!(r.checks().unwrap().errors(), 0, "{reason}");
    }
}

/// With names from OrcaSlicer, old ones, and settings that Studio's own presets always have.
fn other_vendor() -> Registry {
    let printer = |name, flavor| {
        json!({"name":name,"printable_area":["-110x-110","110x-110","110x110","-110x110"],
            "printable_height":"250","nozzle_diameter":["0.4"],"gcode_flavor":flavor,"printer_structure":"undefine",
            "machine_max_speed_x":["500","200"],"machine_max_acceleration_x":["5000","2000"],
            "min_layer_height":["0.08"],"max_layer_height":["0.28"],
            "retraction_length":["0.8"],"retraction_speed":["40"],"retraction_minimum_travel":["1.5"],
            "z_hop":["0.4"],"wipe":["1"],"wipe_distance":["1"],"retract_before_wipe":["70%"],
            "retract_when_changing_layer":["1"],"default_filament_profile":["PLA"],
            "machine_start_gcode":"G28\nG1 Z5 F5000"})
    };
    Bundle::new().load(vec![
        ("machine", printer("Belt", "marlin")),
        ("machine", printer("Cage", "klipper")),
        ("process", json!({
            "name":"Plain","layer_height":"0.2","initial_layer_print_height":"0.2","wall_loops":"3",
            "top_shell_layers":"4","bottom_shell_layers":"3","line_width":"0.42","initial_layer_line_width":"0.5",
            "wall_generator":"classic","sparse_infill_pattern":"grid","sparse_infill_density":"15%","skirt_loops":"0",
            "outer_wall_speed":"60","inner_wall_speed":"80","sparse_infill_speed":"100",
            "internal_solid_infill_speed":"90","top_surface_speed":"50","gap_infill_speed":"40","bridge_speed":"30",
            // Studio does not take a percentage here.
            "initial_layer_speed":"35%","initial_layer_infill_speed":"35%",
            "overhang_1_4_speed":"0","overhang_2_4_speed":"30","overhang_3_4_speed":"20","overhang_4_4_speed":"10",
            "travel_speed":"150","default_acceleration":"1500","outer_wall_acceleration":"700",
            "initial_layer_acceleration":"500","top_surface_acceleration":"700","travel_acceleration":"1500",
            "ensure_vertical_shell_thickness":"ensure_all","only_one_wall_top":"1","reduce_infill_retraction":"1",
            "wall_infill_order":"inner wall/outer wall/infill","infill_anchor":"400%","infill_anchor_max":"20",
        })),
        ("process", json!({"name":"Round","inherits":"Plain","enable_arc_fitting":"1"})),
        ("process", json!({
            "name":"Different","inherits":"Plain","wall_generator":"arachne","sparse_infill_pattern":"cubic",
            "skirt_loops":"2","default_jerk":"9","exclude_object":"1","bridge_density":"80%","wall_direction":"cw",
            "staggered_inner_seams":"1","wall_infill_order":"outer wall/inner wall/infill",
        })),
        ("filament", json!({
            "name":"PLA","filament_type":["PLA"],"filament_diameter":["1.75"],"filament_flow_ratio":["0.98"],
            "filament_max_volumetric_speed":["12"],"nozzle_temperature":["210"],"nozzle_temperature_initial_layer":["215"],
            "hot_plate_temp":["60"],"hot_plate_temp_initial_layer":["60"],"fan_min_speed":["60"],"fan_max_speed":["100"],
            "bridge_fan_speed":["100"],"overhang_fan_threshold":["50%"],"cooling":["1"],"slow_down_layer_time":["6"],
            "slow_down_min_speed":["10"],"fan_cooling_layer_time":["80"],"close_fan_the_first_x_layers":["1"],
        })),
    ])
}

#[test]
fn processes_of_other_vendors_use_the_algorithms_of_studio() {
    let id = |name| Id::new("Example", name);
    for printer in ["Belt", "Cage"] {
        let r = other_vendor();
        assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
        for name in ["Plain", "Round"] {
            assert_eq!(r.processes[&id(name)].meta.diagnostics, [""; 0], "{name}");
        }
        assert_eq!(
            r.processes[&id("Different")].meta.diagnostics,
            [
                "Unsupported sparse_infill_pattern · cubic",
                "Unsupported default_jerk · 9",
                "Unsupported exclude_object · 1",
                "Unsupported skirt_loops · 2",
                "Unsupported wall_generator · arachne",
                "Unsupported wall_sequence · outer wall/inner wall",
                "Unsupported bridge_density · 80%",
                "Unsupported staggered_inner_seams · 1",
                "Unsupported wall_direction · cw",
            ]
        );
        let print = Print::new(r, &id(printer));
        let mut job = print.registry.job_for(&id(printer), None).unwrap();
        job.process = id("Plain");
        let r = print.good(&job);
        let speed = r.plan.planning.machine.speed;
        assert_eq!(speed.first_layer_mm_s, Some(slicer::Speed::new(30)));
        assert_eq!(speed.first_fill_mm_s, Some(slicer::Speed::new(35)));
        let klipper = printer == "Cage";
        assert_eq!(r.gcode.as_str().contains("SET_HEATER_TEMPERATURE"), klipper);
        assert_eq!(r.gcode.as_str().contains("M104 S"), !klipper);
        assert_eq!(deposits(&r)[0], 0);
        if klipper {
            edits_compute_only_what_they_reach(&print, &job);
        }

        job.process = id("Round");
        let round = print.good(&job);
        let [arcs, lines] = deposits(&round);
        assert!(arcs > 0 && lines < deposits(&r)[1]);
        let again = computed(&round);
        assert!(again.contains("Arc fitting") && !again.contains("Islands"), "{again:?}");

        job.process = id("Different");
        print.good(&job);
    }
}
