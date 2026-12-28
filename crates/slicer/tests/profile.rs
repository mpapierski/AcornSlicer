use mesh::{Mesh, Plate};
use slicer::{
    Action, Axis, MachineProfile, MoveKind, Planning, Report, Sequence, Slicer, Speed, Travel,
    WarningKind,
};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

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
    let mut options = Planning {
        sequence: Sequence::ByObject,
        ..Default::default()
    };
    let initial = run(options);
    options.profile.clearance.radius_um = 1_000;
    let clearance = run(options);
    assert_eq!(ran(&clearance), BTreeSet::from(["Validation"]));
    assert!(clearance.machine.validation.warnings.is_empty());
    assert_eq!(initial.run.value.fingerprint(), clearance.run.value.fingerprint());
    options.profile.axes.acceleration_mm_s2 = [50, 50, 10];
    let slow = run(options);
    assert_eq!(
        ran(&slow),
        BTreeSet::from([
            "Cooling",
            "Estimate",
            "Kinematics",
            "Layer times",
            "Motion limits",
            "Timing"
        ])
    );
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
    assert_eq!(
        ran(&sharp),
        BTreeSet::from(["Cooling", "Estimate", "Kinematics", "Layer times", "Timing"])
    );
    assert!(sharp.run.value.seconds() > slow.run.value.seconds());
    options.machine.retraction.speed_mm_s = 15;
    let retract = run(options);
    assert_eq!(
        ran(&retract),
        BTreeSet::from([
            "Commands",
            "Cooling",
            "Estimate",
            "G-code",
            "Layer times",
            "Print job",
            "Retraction",
            "Timing"
        ])
    );
    assert_eq!(
        retract.machine.retraction.seconds(),
        sharp.machine.retraction.seconds() * 2.
    );
    options.profile = MachineProfile::COMPACT;
    let compact = run(options);
    assert_eq!(
        ran(&compact),
        BTreeSet::from([
            "Commands",
            "Cooling",
            "Estimate",
            "G-code",
            "Kinematics",
            "Layer times",
            "Motion limits",
            "Print job",
            "Timing",
            "Validation"
        ])
    );
    options.profile = MachineProfile::STANDARD;
    options.machine.retraction.speed_mm_s = 30;
    assert!(ran(&run(options)).is_empty());
}

#[test]
fn validation_is_independent_of_motion_and_unused_clearance() {
    let s = Slicer::default();
    let mut plate = fixture(5.);
    let mut options = Planning::default();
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
    options = Planning::default();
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
fn sequential_clearance_links_to_descent_and_respects_order_height_and_spacing() {
    let s = Slicer::default();
    let mut plate = fixture(5.);
    let (a, b) = (plate.objects()[0].id, plate.objects()[1].id);
    let mut options = Planning {
        sequence: Sequence::ByObject,
        ..Default::default()
    };
    let near = preview(&s, &plate, options);
    let warnings = &near.machine.validation.warnings;
    assert_eq!(warnings.len(), 1);
    let w = &warnings[0];
    assert_eq!(w.kind, WarningKind::Toolhead { obstacle: a });
    assert_eq!(w.object, b);
    assert!(w.occurrences > 1);
    let i = w.first_move.unwrap();
    let print = &near.machine.print;
    assert_eq!(print.moves[i].object, b);
    assert_eq!(print.moves[i].kind, MoveKind::Travel);
    assert!(print.start_of(i).unwrap()[2] > print.moves[i].to[2]);
    plate.get_mut(b).unwrap().offset[0] += 30.;
    assert!(
        preview(&s, &plate, options)
            .machine
            .validation
            .warnings
            .is_empty()
    );
    options.profile.clearance.gantry_height_um = 1_000;
    let gantry = preview(&s, &plate, options);
    assert_eq!(gantry.machine.validation.warnings.len(), 1);
    assert_eq!(
        gantry.machine.validation.warnings[0].kind,
        WarningKind::Gantry { obstacle: a }
    );
    plate.set_visible(a, false);
    assert!(
        preview(&s, &plate, options)
            .machine
            .validation
            .warnings
            .is_empty()
    );
}

/// Studio prints no such plates, also where the paths leave more room than the models do.
#[test]
fn sequential_clearance_finds_all_that_studio_refuses() {
    let s = Slicer::default();
    let mut plate = Plate::default();
    let first = plate.add("first", Mesh::cuboid([0.; 3], [10., 10., 2.07])).unwrap();
    // Wide only above the first one, which the nozzle passes far below.
    let mut table = Mesh::cuboid([-3., -3., 0.], [3., 3., 6.]);
    for &[a, b, c] in Mesh::cuboid([-18., -18., 6.], [18., 18., 7.]).positions.as_chunks().0 {
        table.push_triangle(a, b, c);
    }
    let second = plate.add("table", table).unwrap();
    let mut place = |x, y| {
        for (id, x, y) in [(first, 20., 20.), (second, x, y)] {
            plate.get_mut(id).unwrap().offset = [x, y, 0.];
        }
        plate.clone()
    };
    let run = |plate: &Plate, edit: &dyn Fn(&mut slicer::ToolheadClearance)| {
        let mut options = Planning { sequence: Sequence::ByObject, ..Default::default() };
        edit(&mut options.profile.clearance);
        preview(&s, plate, options)
    };
    let found = |plate: &Plate, edit: &dyn Fn(&mut slicer::ToolheadClearance)| {
        let r = run(plate, edit);
        let warnings = r.machine.validation.warnings.iter();
        let clearance = warnings.filter(|w| {
            matches!(w.kind, WarningKind::Toolhead { .. } | WarningKind::Gantry { .. })
        });
        clearance.map(|w| (w.object, w.kind, w.first_move.is_some())).collect::<Vec<_>>()
    };
    let head = WarningKind::Toolhead { obstacle: first };
    let rods = WarningKind::Gantry { obstacle: first };
    // 19.7 mm between the hulls and 34.7 mm between the paths, for a head of 20 mm.
    assert_eq!(found(&place(67.7, 25.), &|_| {}), [(second, head, false)]);
    assert_eq!(found(&place(67.9, 25.), &|_| {}), []);
    // The model ends above the last layer, and the rods are the height of the first one higher.
    let far = place(100., 25.);
    assert_eq!(found(&far, &|c| c.gantry_height_um = 2050), [(second, rods, true)]);
    assert_eq!(found(&far, &|c| c.gantry_height_um = 2070), []);
    // A lid that is lower than the rods, for all objects. They only meet those beside them.
    let behind = place(100., 100.);
    assert_eq!(found(&behind, &|c| c.lid_height_um = 2000), [(second, rods, false)]);
    assert_eq!(found(&far, &|c| c.lid_height_um = 2000), []);

    // The outlines do not depend on the places.
    let moved = run(&place(110., 100.), &|_| {});
    assert!(!ran(&moved).contains("Outline for the print head"));
}

#[test]
fn validation_checks_bead_edges_mesh_bounds_and_lift_above_machine_z() {
    let s = Slicer::default();
    let mut p = Plate::new([10., 10.]);
    let id = p.add("exact fit", Mesh::cuboid([0.; 3], [10., 10., 2.])).unwrap();
    let mut options = Planning::default();
    options.profile.build_height_um = 2000;
    assert_eq!(
        preview(&s, &p, options).machine.validation.warnings[0].kind,
        WarningKind::ParkOutside
    );
    options.job.lifecycle.park_lift_um = 0;
    assert!(preview(&s, &p, options).machine.validation.warnings.is_empty());
    options.travel = Travel::Lift;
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

#[test]
fn moves_stop_for_filament_events_and_obey_all_projected_limits() {
    let report = preview(
        &Slicer::default(),
        &fixture(5.),
        Planning {
            travel: Travel::Lift,
            ..Default::default()
        },
    );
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

#[test]
fn thin_parts_still_need_clearance_and_mesh_only_problems_remain_visible() {
    let s = Slicer::default();
    let mut p = Plate::default();
    let first = p.add("thin", Mesh::cuboid([0.; 3], [10., 10., 0.2])).unwrap();
    let second = p.duplicate(first).unwrap();
    let options = Planning {
        sequence: Sequence::ByObject,
        ..Default::default()
    };
    let r = preview(&s, &p, options);
    let w = &r.machine.validation.warnings[0];
    assert_eq!(w.kind, WarningKind::Toolhead { obstacle: first });
    assert_eq!(w.object, second);
    assert_ne!(
        r.machine.print.moves[w.first_move.unwrap()].kind,
        MoveKind::Travel
    );
    p.get_mut(second).unwrap().offset[1] = -1.;
    let disabled = slicer::Strength {
        walls: 0,
        top_layers: 0,
        bottom_layers: 0,
        density: slicer::Density::new(0).unwrap(),
        ..Default::default()
    };
    let plan = s.plan_with(&p, Default::default(), disabled, &Default::default(), options);
    let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
    assert!(r.machine.print.moves.is_empty());
    assert_eq!(r.machine.validation.warnings.len(), 1);
    let w = &r.machine.validation.warnings[0];
    assert_eq!(w.kind, WarningKind::ObjectOutside(Axis::Y));
    assert_eq!(w.first_move, None);
}
