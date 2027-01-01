use mesh::{Mesh, Plate};
use slicer::{
    Action, Axis, MachineProfile, MoveKind, Planning, Report, Sequence, Slicer, Speed,
    WarningKind,
};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

#[path = "studio/prints.rs"]
#[allow(dead_code)]
mod prints;

/// Lines that reach into the walls.
fn planning() -> Planning {
    Planning { infill_overlap_percent: 15, ..prints::planning() }
}

fn fixture(gap: f32) -> Plate {
    let mut plate = Plate::default();
    plate.spacing = gap;
    let id = plate.add("first", Mesh::cuboid([0.; 3], [10., 10., 2.])).unwrap();
    plate.duplicate(id).unwrap();
    plate
}

fn preview(s: &Slicer, plate: &Plate, options: Planning) -> Report {
    let plan = s.plan_with(
        plate,
        Default::default(),
        Default::default(),
        &Default::default(),
        options,
    );
    s.slice(plan, &AtomicBool::new(false)).unwrap()
}

fn ran(r: &Report) -> BTreeSet<&'static str> {
    r.run
        .events
        .values()
        .filter(|e| e.action == Action::Computed)
        .map(|e| e.node.name)
        .collect()
}

#[test]
fn profile_edits_reuse_material_and_invalidate_only_affected_leaves() {
    let s = Slicer::default();
    let plate = fixture(5.);
    let run = |options| preview(&s, &plate, options);
    let mut options = Planning { sequence: Sequence::ByObject, ..planning() };
    let initial = run(options);
    options.profile.clearance.radius_um = 1_000;
    let clearance = run(options);
    assert_eq!(ran(&clearance), BTreeSet::from(["Validation"]));
    assert!(clearance.machine.validation.warnings.is_empty());
    assert_eq!(initial.run.value.fingerprint(), clearance.run.value.fingerprint());
    options.profile.axes.acceleration_mm_s2 = [50, 50, 10];
    let slow = run(options);
    // The listing does not change: Studio leaves these limits to the controller.
    let motion = ["Cooled motion", "Layer times", "Cooling", "Timing", "Estimate"];
    let with = |others: &[&'static str]| motion.iter().chain(others).copied().collect::<BTreeSet<_>>();
    assert_eq!(ran(&slow), with(&["Motion limits"]));
    assert!(slow.run.value.seconds() > initial.run.value.seconds());
    assert_eq!(slow.run.value.filament_mm, initial.run.value.filament_mm);
    assert_eq!(
        slow.machine.print.fingerprint(),
        initial.machine.print.fingerprint()
    );
    assert_eq!(
        slow.machine.extrusion.fingerprint(),
        initial.machine.extrusion.fingerprint()
    );
    options.profile.junction_deviation_um = 0;
    let sharp = run(options);
    assert_eq!(ran(&sharp), with(&[]));
    assert!(sharp.run.value.seconds() > slow.run.value.seconds());
    options.machine.retraction.speed_mm_s = 15;
    let retract = run(options);
    let text = ["Travel moves", "Moves of the plan", "Layer G-code"];
    let listing = text.into_iter().chain(["Commands", "Print job", "G-code"]);
    let times = motion.into_iter().filter(|&stage| stage != "Cooled motion");
    assert_eq!(ran(&retract), listing.chain(times).collect());
    assert_eq!(
        retract.machine.retraction.seconds(),
        sharp.machine.retraction.seconds() * 2.
    );
    options.profile = MachineProfile::COMPACT;
    let compact = run(options);
    assert_eq!(ran(&compact), with(&["Motion limits", "Validation"]));
    options.profile = MachineProfile::STANDARD;
    options.machine.retraction.speed_mm_s = 30;
    assert!(ran(&run(options)).is_empty());
}

#[test]
fn validation_is_independent_of_motion_and_unused_clearance() {
    let s = Slicer::default();
    let mut plate = fixture(5.);
    let mut options = planning();
    let initial = preview(&s, &plate, options);
    assert!(initial.machine.validation.warnings.is_empty());
    options.profile.clearance.radius_um = 200_000;
    assert!(ran(&preview(&s, &plate, options)).is_empty());
    plate.bed_size[0] = 100.;
    let outside = preview(&s, &plate, options);
    assert_eq!(ran(&outside), BTreeSet::from(["Validation"]));
    assert!(
        outside
            .machine
            .validation
            .warnings
            .iter()
            .any(|w| w.kind == WarningKind::ExtrusionOutside(Axis::X))
    );
    options.profile.axes.acceleration_mm_s2[0] = 0;
    options.machine.speed.travel_mm_s = Speed::new(0);
    let plan = s.plan_with(
        &plate,
        Default::default(),
        Default::default(),
        &Default::default(),
        options,
    );
    let stop = AtomicBool::new(false);
    let check = s.engine.evaluate(&plan.validation, &stop).unwrap();
    assert!(check.output(&plan.kinematics).is_none());
    assert!(check.output(&plan.speed).is_none());
    assert!(check.output(&plan.extrusion).is_none());
    assert!(s.engine.evaluate(&plan.limits, &stop).is_err());
    options = planning();
    options.profile.build_height_um = 0;
    let plan = s.plan_with(
        &plate,
        Default::default(),
        Default::default(),
        &Default::default(),
        options,
    );
    assert!(s.engine.evaluate(&plan.estimate, &stop).is_ok());
    assert!(s.engine.evaluate(&plan.validation, &stop).is_err());
}

#[test]
fn validation_checks_bead_edges_mesh_bounds_and_lift_above_machine_z() {
    let s = Slicer::default();
    let mut p = Plate::new([10., 10.]);
    let id = p.add("exact fit", Mesh::cuboid([0.; 3], [10., 10., 2.])).unwrap();
    let mut options = planning();
    options.profile.build_height_um = 2000;
    assert_eq!(
        preview(&s, &p, options).machine.validation.warnings[0].kind,
        WarningKind::ParkOutside
    );
    options.job.lifecycle.park_lift_um = 0;
    assert!(preview(&s, &p, options).machine.validation.warnings.is_empty());
    options.hop.height_um = 400;
    let r = preview(&s, &p, options);
    let warnings = &r.machine.validation.warnings;
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].kind, WarningKind::TravelOutside(Axis::Z));
    let i = warnings[0].first_move.unwrap();
    assert_eq!(r.machine.print.moves[i].kind, MoveKind::Travel);
    assert!(r.machine.print.moves[i].to[2] > 2000);
    p.get_mut(id).unwrap().offset[0] -= 0.1;
    let r = preview(&s, &p, options);
    let warnings = &r.machine.validation.warnings;
    assert!(
        warnings
            .iter()
            .any(|w| w.kind == WarningKind::ObjectOutside(Axis::X))
    );
    let edge = warnings
        .iter()
        .find(|w| w.kind == WarningKind::ExtrusionOutside(Axis::X))
        .unwrap();
    let i = edge.first_move.unwrap();
    assert!(r.machine.print.moves[i].to[0] >= 0);
    assert!(r.machine.print.start_of(i).unwrap()[0] >= 0);
}

/// The bed can be smaller than the build volume, with parts that belong to the printer.
#[test]
fn validation_checks_the_shape_of_the_bed() {
    use WarningKind::{ExcludedArea, OutsidePrintableArea, OutsideToolReach};
    let s = Slicer::default();
    let mut plate = Plate::new([60.; 2]);
    let id = plate.add("block", Mesh::cuboid([0.; 3], [10., 10., 1.])).unwrap();
    plate.get_mut(id).unwrap().offset = [25., 25.];
    let square = |low: i64, high: i64| vec![[low, low], [high, low], [high, high], [low, high]];
    let area = |printable, excluded, reach| {
        let (slice, own) = (Default::default(), Default::default());
        let area = slicer::PrintArea {
            printable: square(0, printable),
            excluded: vec![square(0, excluded)],
            reach: square(0, reach),
            reach_height_um: None,
        };
        let plan = s.plan_in_area(&plate, slice, Default::default(), &own, planning(), area);
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        r.machine.validation.warnings.iter().map(|w| w.kind).collect::<Vec<_>>()
    };
    // The block is between 25 and 35 mm.
    assert_eq!(area(35_010, 24_990, 35_010), []);
    assert_eq!(area(34_900, 24_990, 35_010), [OutsidePrintableArea]);
    assert_eq!(area(35_010, 25_100, 35_010), [ExcludedArea]);
    assert_eq!(area(35_010, 24_990, 34_900), [OutsideToolReach]);
}

/// The head hits what is there on its way to another part as well.
#[test]
fn validation_checks_the_ways_over_an_excluded_corner() {
    let s = Slicer::default();
    let corner = vec![[0, 0], [25_000, 0], [25_000, 25_000], [0, 25_000]];
    let area = slicer::PrintArea { excluded: vec![corner], ..Default::default() };
    let slice = |places: &[[f64; 2]]| {
        let mut plate = Plate::new([60.; 2]);
        for _ in places {
            plate.add("block", Mesh::cuboid([0.; 3], [10., 10., 1.])).unwrap();
        }
        let ids: Vec<_> = plate.objects().iter().map(|object| object.id).collect();
        for (id, &place) in ids.into_iter().zip(places) {
            plate.get_mut(id).unwrap().offset = place;
        }
        let (slice, own) = (Default::default(), Default::default());
        let plan = s.plan_in_area(&plate, slice, Default::default(), &own, planning(), area.clone());
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    // From wherever to wherever the nozzle goes between these, it goes over the corner.
    let beside = [[26., 0.5], [0.5, 26.]];
    for place in beside {
        assert_eq!(slice(&[place]).machine.validation.warnings, []);
    }
    let r = slice(&beside);
    let warnings: Vec<_> = r.machine.validation.warnings.iter().map(|w| w.kind).collect();
    assert_eq!(warnings, [WarningKind::ExcludedArea; 2]);
    for warning in &r.machine.validation.warnings {
        assert_eq!(r.machine.print.moves[warning.first_move.unwrap()].kind, MoveKind::Travel);
    }
}

#[test]
fn moves_stop_for_filament_events_and_obey_all_projected_limits() {
    let mut options = planning();
    options.hop.height_um = 400;
    options.wipe.enabled = true;
    let report = preview(&Slicer::default(), &fixture(5.), options);
    let machine = &report.machine;
    let mut previous = 0.;
    let mut seconds = 0.;
    for (i, m) in machine.kinematics.moves.iter().enumerate() {
        let l = machine.limits[i];
        assert_eq!(previous, m.entry_mm_s);
        assert!(m.peak_mm_s >= m.entry_mm_s - 1e-8 && m.peak_mm_s >= m.exit_mm_s - 1e-8);
        assert!(m.peak_mm_s <= l.velocity_mm_s + 1e-8);
        assert!(m.peak_mm_s <= machine.speed[i].actual_mm_s + 1e-8);
        let ramps = (2. * m.peak_mm_s.powi(2) - m.entry_mm_s.powi(2) - m.exit_mm_s.powi(2))
            / (2. * l.acceleration_mm_s2);
        assert!(ramps <= l.length_mm + 1e-8);
        previous = m.exit_mm_s;
        seconds += m.seconds;
    }
    assert_eq!(previous, 0.);
    for e in machine.retraction.iter() {
        assert_eq!(machine.kinematics.moves[e.before_move].entry_mm_s, 0.);
    }
    assert_eq!(seconds, report.run.output(&report.plan.timing).unwrap().motion_seconds);
    assert!(machine.kinematics.axis_limited > 0);
    assert!(machine.kinematics.acceleration_limited > 0);
}
