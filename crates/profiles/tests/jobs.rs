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
    assert_eq!(r.resolve(&job).unwrap().options, PrintOptions::default());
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
    assert!(computed(&petg).contains("Speed"));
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
    assert_eq!(r.resolve(&x).unwrap().options.planning.routing, slicer::Routing::Studio);
    let mut shorter = x.clone();
    shorter.overrides.routing = Some(slicer::Routing::Shorter);
    for x in [x, shorter] {
        switch_printers(&r, x, &a, &b);
    }
}

fn switch_printers(r: &Registry, x: Job, a: &Id, b: &Id) {
    let mut h = r.job_for(b, Some(&x)).unwrap();
    assert_eq!(h.overrides.routing, x.overrides.routing);
    assert_eq!(h.materials.len(), 2);
    assert!(!r.printers[a].meta.procedures.is_empty());
    let mut p = plate();
    let s = Slicer::default();
    let first = preview(&s, r, &x, &mut p);
    let second = preview(&s, r, &h, &mut p);
    let native = first.plan.branches.iter().all(slicer::Branch::is_native);
    assert_eq!(native, x.overrides.routing.is_none());
    eprintln!("X1C → H2C · {:?}", computed(&second));
    // Machine-specific wiping and lift policy can change XYZ travel. The
    // placed deposits and their original gaps must be identical.
    let deposits = |r: &slicer::Report| r.run.output(&r.plan.deposits).unwrap().fingerprint();
    assert_eq!(deposits(&first), deposits(&second));
    if first.plan.planning.wipe != second.plan.planning.wipe {
        assert!(computed(&second).contains(if native { "Travel moves" } else { "Wipe paths" }));
    }
    assert!(computed(&second).contains("Validation"));
    // Studio orders the paths by their speeds and after the wipes, but only at the plate.
    let same: &[_] = if native {
        assert!(computed(&second).contains("Print order"));
        &[&second.plan.branches[0].perimeters.node]
    } else {
        &[&second.plan.plate.node, &second.plan.schedule.node, &second.plan.deposits.node]
    };
    for node in same {
        assert_eq!(second.run.stats(node).computed, 0);
    }
    let mut other = h.clone();
    other.active_tool = 1 - h.active_tool;
    let swapped = preview(&s, r, &other, &mut p);
    // The other tool has another area, where Studio's brims end. These are far from its edges and stay
    // the same.
    let bounded: &[_] = if native { &["Brims", "Validation"] } else { &["Validation"] };
    assert_eq!(computed(&swapped), bounded.iter().copied().collect());
    let petg = r
        .materials_for(b)
        .find(|m| r.materials[*m].data.kind == "PETG")
        .unwrap();
    h.materials[h.active_tool] = petg.clone();
    let third = preview(&s, r, &h, &mut p);
    eprintln!("PLA → PETG · {:?}", computed(&third));
    assert_eq!(deposits(&first), deposits(&third));
    assert_eq!(third.run.stats(&third.plan.deposits.node).computed, 0);
    if second.plan.planning.check_infill_links() == third.plan.planning.check_infill_links()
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
    let returned = r.job_for(a, Some(&h)).unwrap();
    assert_eq!(r.materials[&returned.materials[0]].data.kind, "PETG");
    assert!(computed(&preview(&s, r, &x, &mut p)).is_empty());
}

#[test]
fn role_widths_are_scoped_to_their_layer_and_projected_into_moves() {
    let r = Registry::native();
    let mut job = r.initial_job();
    let mut options = PrintOptions::default();
    let mut p = plate();
    let s = Slicer::default();
    preview(&s, &r, &job, &mut p);
    options.planning.widths.first_um = Some(500);
    job.overrides.capture(OptionKey::FirstWidth, &options);
    let first = preview(&s, &r, &job, &mut p);
    let b = &first.plan.branches[0];
    assert_eq!(first.run.stats(&b.perimeters.node).computed, 1);
    assert_eq!(
        first.layer_event(&b.perimeters, LayerId(1)).unwrap().action,
        Action::Reused
    );
    options.planning.widths.outer_um = 420;
    job.overrides.capture(OptionKey::OuterWidth, &options);
    let outer = preview(&s, &r, &job, &mut p);
    let b = &outer.plan.branches[0];
    assert_eq!(
        outer.layer_event(&b.perimeters, LayerId(0)).unwrap().action,
        Action::Reused
    );
    assert_eq!(outer.run.stats(&b.regions.node).computed, 0);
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
    assert_eq!(computed(&second), BTreeSet::from(["Validation"]));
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
    assert_eq!(
        r.resolve(&r.initial_job()).unwrap().options,
        PrintOptions::default()
    );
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
