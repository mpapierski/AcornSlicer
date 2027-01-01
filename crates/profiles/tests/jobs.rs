use mesh::{Mesh, Plate};
use profiles::{Id, Job, OptionKey, PrintOptions, Registry};
use slicer::{Action, LayerId, Report, Slicer, WarningKind};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

fn preview(engine: &Slicer, r: &Registry, job: &Job, plate: &mut Plate) -> Report {
    let resolved = r.resolve(job).unwrap();
    let o = resolved.options;
    resolved.update_plate(plate);
    let plan = engine.plan_in_area(
        plate,
        o.slice,
        o.strength,
        &Default::default(),
        o.planning,
        resolved.area,
    );
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}
fn computed(r: &Report) -> BTreeSet<&'static str> {
    r.run
        .events
        .values()
        .filter(|e| e.action == Action::Computed)
        .map(|e| e.node.name)
        .collect()
}
/// The options of our first printer: ours, and what Studio has for settings that a preset leaves open.
/// Those are also the defaults of the slicer, except for the two that the tool and the material have.
fn defaults() -> PrintOptions {
    use slicer::*;
    let mut o = PrintOptions::default();
    let p = &mut o.planning;
    p.slice_closing_radius_um = 49;
    p.classic.top_one_wall = TopOneWall::All;
    p.surfaces = SurfaceSettings {
        minimum_sparse_area_milli_mm2: 15_000,
        top_pattern: TopPattern::Rectilinear,
        monotonic_bottom: false,
        monotonic_sub_top: true,
    };
    p.vertical_shell = VerticalShell::Enabled;
    p.detect_narrow_internal_solid_infill = true;
    p.detect_floating_vertical_shell = true;
    p.infill_overlap_percent = 15;
    p.brim.auto = true;
    p.brim.support_mm_s = Speed::new(80);
    p.wall_resolution.max_deviation_um = 10;
    p.curves = Curves::Lines;
    p.seam = Seam::Aligned;
    p.seam_gap_um = 60;
    p.loop_direction = LoopDirection::CounterClockwise;
    p.raft_gap_nm = 100_000;
    let speed = &mut p.machine.speed;
    speed.small_loop = SpeedOrPercent::percent(50);
    speed.vertical_shell = SpeedOrPercent::percent(80);
    speed.smooth_coefficient_milli = 80_000;
    assert_eq!(o, PrintOptions::default());
    o.planning.min_layer_um = 50;
    o.planning.job.fan.min_percent = 100;
    o
}
fn plate() -> Plate {
    let mut p = Plate::default();
    p.add("block", Mesh::cuboid([0.; 3], [12., 12., 3.])).unwrap();
    p
}

#[test]
fn native_overrides_round_trip_and_cache_by_value() {
    let mut r = Registry::native();
    let mut job = r.initial_job();
    let mut p = plate();
    let s = Slicer::default();
    let offset = p.objects()[0].offset;
    assert_eq!(r.resolve(&job).unwrap().options, defaults());
    let first = preview(&s, &r, &job, &mut p);
    let alias = r.materials[&job.materials[0]].clone();

    let id = Id::new("Built-in", "Same flow");
    r.materials.insert(id.clone(), alias);
    job.materials[0] = id;
    assert!(computed(&preview(&s, &r, &job, &mut p)).is_empty());
    r.materials.get_mut(&job.materials[0]).unwrap().data.nozzle_c = Some(240);
    let warmer = preview(&s, &r, &job, &mut p);
    assert_eq!(
        computed(&warmer),
        BTreeSet::from(["Thermal", "Print job", "G-code"])
    );
    assert_eq!(warmer.commands.fingerprint(), first.commands.fingerprint());
    job.materials[0] = Id::new("Built-in", "PETG");
    let petg = preview(&s, &r, &job, &mut p);
    assert_eq!(
        first.machine.print.fingerprint(),
        petg.machine.print.fingerprint()
    );
    assert!(computed(&petg).contains("Path speeds"));
    let mut options = r.resolve(&job).unwrap().options;
    options.strength.walls = 4;
    job.overrides.capture(OptionKey::Walls, &options);
    job = r
        .job_for(&Id::new("Built-in", "Compact 0.4 mm"), Some(&job))
        .unwrap();
    let o = r.resolve(&job).unwrap();
    assert_eq!(o.options.strength.walls, 4);
    assert_eq!(&*o.origins[&OptionKey::Walls], "Job override");
    job.overrides.reset(OptionKey::Walls);
    let small = preview(&s, &r, &job, &mut p);
    assert_eq!(
        small.machine.print.fingerprint(),
        first.machine.print.fingerprint()
    );
    assert_eq!(p.objects()[0].offset, offset);
    assert!(computed(&preview(&s, &r, &r.initial_job(), &mut p)).is_empty());
}

#[test]
fn optional_installed_bambu_round_trip() {
    let supplied = std::env::var_os("SLICER_BBL_MANIFEST");
    let path = supplied
        .as_ref()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json".into());
    if !path.is_file() && supplied.is_none() {
        return;
    }
    let mut r = Registry::default();
    r.import_manifest(&path).unwrap();
    eprintln!(
        "{} printers, {} processes, {} materials, {} diagnostics · {:?}",
        r.printers.len(),
        r.processes.len(),
        r.materials.len(),
        r.diagnostics.len(),
        r.diagnostics.iter().take(6).collect::<Vec<_>>()
    );
    let printer = |name: &str| r.printers.keys().find(|id| &*id.name == name).cloned();
    let (Some(a), Some(b)) = (
        printer("Bambu Lab X1 Carbon 0.4 nozzle"),
        printer("Bambu Lab H2C 0.4 nozzle"),
    ) else {
        return;
    };
    let x = r.job_for(&a, None).unwrap();
    let mut h = r.job_for(&b, Some(&x)).unwrap();
    assert_eq!(h.materials.len(), 2);
    assert!(!r.printers[&a].meta.procedures.is_empty());
    let mut p = plate();
    let s = Slicer::default();
    let first = preview(&s, &r, &x, &mut p);
    let second = preview(&s, &r, &h, &mut p);
    eprintln!("X1C → H2C · {:?}", computed(&second));
    // Machine-specific wiping and lift policy can change XYZ travel. The
    // placed deposits and their original gaps must be identical.
    let deposits = |r: &slicer::Report| r.run.output(&r.plan.deposits).unwrap().fingerprint();
    assert_eq!(deposits(&first), deposits(&second));
    if first.plan.planning.wipe != second.plan.planning.wipe {
        assert!(computed(&second).contains("Travel moves"));
    }
    assert!(computed(&second).contains("Validation"));
    // Studio orders the paths by their speeds and after the wipes, but only at the plate.
    assert!(computed(&second).contains("Print order"));
    // Of the object it makes only the walls again, because those of the H2C have no arcs.
    assert_ne!(first.plan.planning.curves, second.plan.planning.curves);
    for name in ["Contours", "Inside walls", "Surface types", "Fills"] {
        assert!(!computed(&second).contains(name), "{name}");
    }
    let mut other = h.clone();
    other.active_tool = 1 - h.active_tool;
    let swapped = preview(&s, &r, &other, &mut p);
    // The other tool has another area, where Studio's brims end. These are far from its edges and stay
    // the same.
    assert_eq!(computed(&swapped), BTreeSet::from(["Brims", "Validation"]));
    let petg = r
        .materials_for(&b)
        .find(|m| r.materials[*m].data.kind == "PETG")
        .unwrap();
    h.materials[h.active_tool] = petg.clone();
    let third = preview(&s, &r, &h, &mut p);
    eprintln!("PLA → PETG · {:?}", computed(&third));
    assert_eq!(deposits(&first), deposits(&third));
    assert_eq!(third.run.stats(&third.plan.deposits.node).computed, 0);
    if second.plan.planning.reduce_infill_retraction == third.plan.planning.reduce_infill_retraction
        && second.plan.planning.wipe == third.plan.planning.wipe
        && second.plan.planning.hop == third.plan.planning.hop
        && second.plan.planning.machine.retraction == third.plan.planning.machine.retraction
    {
        assert_eq!(
            second.machine.print.fingerprint(),
            third.machine.print.fingerprint()
        );
        assert_eq!(third.run.stats(&third.plan.print.node).computed, 0);
    }
    let returned = r.job_for(&a, Some(&h)).unwrap();
    assert_eq!(r.materials[&returned.materials[0]].data.kind, "PETG");
    assert!(computed(&preview(&s, &r, &x, &mut p)).is_empty());
}

#[test]
fn role_widths_are_scoped_to_their_layer_and_projected_into_moves() {
    let r = Registry::native();
    let mut job = r.initial_job();
    let mut options = defaults();
    let mut p = plate();
    let s = Slicer::default();
    preview(&s, &r, &job, &mut p);
    options.planning.widths.first_um = Some(500);
    job.overrides.capture(OptionKey::FirstWidth, &options);
    let walls = |r: &Report, layer| {
        let stage = r.plan.branches[0].studio_stages.iter().find(|s| s.name == "Classic walls").unwrap();
        (r.run.stats(stage).computed, r.run.event(stage, Some(LayerId(layer))).unwrap().action)
    };
    let first = preview(&s, &r, &job, &mut p);
    assert_eq!(walls(&first, 0), (1, Action::Computed));
    assert_eq!(walls(&first, 1), (1, Action::Reused));
    options.planning.widths.outer_um = 420;
    job.overrides.capture(OptionKey::OuterWidth, &options);
    let outer = preview(&s, &r, &job, &mut p);
    assert_eq!(walls(&outer, 0).1, Action::Reused);
    assert_eq!(walls(&outer, 1).1, Action::Computed);
    assert_eq!(outer.run.stats(&outer.plan.branches[0].regions.node).computed, 0);
    for m in &outer.machine.print.moves {
        if let slicer::MoveKind::Wall { depth } = m.kind {
            assert_eq!(
                m.width_um,
                if m.layer.0 == 0 {
                    500
                } else if depth == 0 {
                    420
                } else {
                    450
                }
            );
        }
    }
}

#[test]
fn changing_only_tool_reach_validates_the_same_paths() {
    let mut r = Registry::native();
    let job = r.initial_job();
    let mut p = plate();
    let s = Slicer::default();
    let first = preview(&s, &r, &job, &mut p);
    assert!(first.machine.validation.warnings.is_empty());
    let printer = &mut r.printers.get_mut(&job.printer).unwrap().data;
    printer.tools[0].reach = vec![[0, 0], [100_000, 0], [100_000, 220_000], [0, 220_000]];
    printer.machine.excluded.push(vec![
        [102_000, 102_000],
        [120_000, 102_000],
        [120_000, 120_000],
        [102_000, 120_000],
    ]);
    let second = preview(&s, &r, &job, &mut p);
    // Brims keep away from the excluded area, too.
    assert_eq!(computed(&second), BTreeSet::from(["Brims", "Validation"]));
    for kind in [WarningKind::ExcludedArea, WarningKind::OutsideToolReach] {
        assert!(
            second
                .machine
                .validation
                .warnings
                .iter()
                .any(|w| w.kind == kind && w.first_move.is_some())
        );
    }
}

#[test]
fn local_registry_keeps_native_defaults_and_resolves_imported_jobs() {
    let r = Registry::local();
    assert_eq!(r.resolve(&r.initial_job()).unwrap().options, defaults());
    let errors: Vec<_> = r
        .printers
        .keys()
        .filter_map(|id| {
            r.job_for(id, None)
                .and_then(|job| r.resolve(&job))
                .err()
                .map(|e| (&id.name, e))
        })
        .collect();
    eprintln!(
        "Local database · {} printers, {} processes, {} materials, {} diagnostics, {} without a working default · {:?} {:?}",
        r.printers.len(),
        r.processes.len(),
        r.materials.len(),
        r.diagnostics.len(),
        errors.len(),
        r.diagnostics.iter().take(6).collect::<Vec<_>>(),
        errors.iter().take(5).collect::<Vec<_>>()
    );
}

/// A filament can have values of its own for some settings of the printer.
#[test]
fn switches_come_from_the_preset_that_has_them() {
    use slicer::Switch::*;
    let mut r = Registry::native();
    let mut job = r.initial_job();
    let [printer, process, material] = [&job.printer, &job.process, &job.materials[0]].map(|id| id.name.clone());
    let from = |r: &Registry, job: &Job| {
        let origins = r.resolve(job).unwrap().switch_origins;
        [LayerRetraction, Wipe, LiftStrategy, InfillRetraction, ArcFitting, FullFanLayer].map(|s| origins[&s].clone())
    };
    let [p, q, m] = [&printer, &process, &material];
    // The process can leave it to the filament whether the way over infill needs a retraction.
    assert_eq!(from(&r, &job).each_ref(), [p, p, p, m, q, m]);
    let filament = &mut r.materials.get_mut(&job.materials[0]).unwrap().data;
    filament.retract_on_layer_change = Some(false);
    filament.transfers.wipe = Some(true);
    filament.transfers.strategy = Some(slicer::HopStrategy::Normal);
    r.processes.get_mut(&job.process).unwrap().data.infill_retraction = profiles::InfillRetraction::Enabled;
    assert_eq!(from(&r, &job).each_ref(), [m, m, m, q, q, m]);
    job.overrides.wipe = Some(false);
    assert_eq!(&*from(&r, &job)[1], "Job override");
}

#[test]
fn job_controls_round_trip_and_dialect_changes_only_the_listing() {
    let r = Registry::native();
    let mut job = r.initial_job();
    let s = Slicer::default();
    let mut p = plate();
    let base = preview(&s, &r, &job, &mut p);
    job.overrides.dialect = Some(slicer::Dialect::Klipper);
    let klipper = preview(&s, &r, &job, &mut p);
    assert_eq!(computed(&klipper), BTreeSet::from(["G-code"]));
    assert_eq!(base.job.fingerprint(), klipper.job.fingerprint());
    assert!(klipper.gcode.as_str().contains("TURN_OFF_HEATERS"));
    use OptionKey::*;
    let edits = [
        (FirstNozzle, 237.),
        (Nozzle, 225.),
        (FirstBed, 67.),
        (Bed, 60.),
        (FirstFanLayers, 3.),
        (FirstFan, 12.),
        (FanMin, 24.),
        (FanMax, 80.),
        (FanThreshold, 15.25),
        (MinLayerTime, 7.25),
        (MinPrintSpeed, 16.),
        (StartupPrime, 0.75),
        (ParkLift, 1.25),
    ];
    let mut options = r.resolve(&job).unwrap().options;
    for (key, value) in edits {
        key.set(&mut options, value);
        job.overrides.capture(key, &options);
    }
    let edited = r.resolve(&job).unwrap();
    for (key, value) in edits {
        assert_eq!(key.get(&edited.options), value);
        assert_eq!(&*edited.origins[&key], "Job override");
        job.overrides.reset(key);
    }
    assert!(!job.overrides.is_empty());
    job.overrides.dialect = None;
    assert!(job.overrides.is_empty());
    assert!(computed(&preview(&s, &r, &job, &mut p)).is_empty());
}
