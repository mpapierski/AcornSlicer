use mesh::{Mesh, Plate, SliceSettings};
use slicer::{Fill, MachineStep, MoveKind, OwnSpeed, Planning, Report, Slicer, Speed};
use std::collections::BTreeSet;
use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

#[path = "studio/prints.rs"]
#[allow(dead_code)]
mod prints;
use prints::{planning, ran, slice, strength};

fn plate() -> Plate {
    let mut plate = Plate::default();
    plate.add("block", Mesh::cuboid([0.; 3], [12., 12., 2.])).unwrap();
    plate
}

fn preview(s: &Slicer, p: &Plate, options: Planning) -> Report {
    slice(s, p, strength(15), options)
}

/// A line with round edges, in mm².
fn area(width_mm: f64, height_mm: f64) -> f64 {
    height_mm * (width_mm - height_mm * (1. - PI / 4.))
}

fn near(a: f64, b: f64) {
    within(a, b, 1e-9 * b.abs().max(1.));
}

fn within(a: f64, b: f64, error: f64) {
    assert!((a - b).abs() <= error, "{a} ≠ {b}");
}

/// What runs after an edit of speeds, and these.
fn after_speeds(others: &[&'static str]) -> BTreeSet<&'static str> {
    let all = [
        "Commands", "Cooled motion", "Cooling", "Estimate", "G-code", "Layer G-code", "Layer times",
        "Print job", "Timing",
    ];
    all.iter().chain(others).copied().collect()
}

#[test]
fn edits_and_undo_follow_only_the_consumed_projections() {
    let s = Slicer::default();
    let p = plate();
    let mut options = planning();
    let run = |options| preview(&s, &p, options);
    let initial = run(options);
    options.machine.extrusion.filament_diameter_nm = 3_500_000;
    let diameter = run(options);
    assert_eq!(ran(&diameter), BTreeSet::from(["Estimate", "Filament", "G-code", "Layer G-code"]));
    let demand = diameter.machine.extrusion.demand.fingerprint();
    assert_eq!(demand, initial.machine.extrusion.demand.fingerprint());
    near(diameter.run.value.filament_mm * 4., initial.run.value.filament_mm);
    near(diameter.run.value.volume_mm3, initial.run.value.volume_mm3);
    near(diameter.run.value.seconds(), initial.run.value.seconds());
    options.machine.speed.max_flow_milli = 3000;
    let limited = run(options);
    assert_eq!(ran(&limited), after_speeds(&["Path speeds", "Speed"]));
    assert!(limited.run.value.seconds() > diameter.run.value.seconds());
    assert!(limited.machine.kinematics.flow_limited > 0);
    options.machine.speed.travel_mm_s = Speed::new(50);
    let slower = run(options);
    assert_eq!(ran(&slower), after_speeds(&["Moves of the plan", "Speed", "Travel moves"]));
    assert!(slower.run.value.seconds() > limited.run.value.seconds());
    options.machine.retraction.distance_um = 0;
    let disabled = run(options);
    assert_eq!(ran(&disabled), after_speeds(&["Moves of the plan", "Travel moves"]));
    assert!(disabled.machine.retraction.is_empty());
    assert!(disabled.run.value.seconds() < slower.run.value.seconds());
    near(disabled.run.value.filament_mm, slower.run.value.filament_mm);
    options.machine.retraction.min_travel_um = 0;
    let still_disabled = run(options);
    assert_eq!(ran(&still_disabled), BTreeSet::from(["Moves of the plan", "Travel moves"]));
    options.machine.extrusion.multiplier_bp = 11000;
    let more = run(options);
    let mut extruded = after_speeds(&["Extrusion", "Filament", "Speed"]);
    // The speeds stay, and so does the time of each layer.
    assert!(["Cooling", "Layer times"].into_iter().all(|stage| extruded.remove(stage)));
    assert_eq!(ran(&more), extruded);
    near(more.run.value.volume_mm3, initial.run.value.volume_mm3 * 1.1);
    assert_eq!(
        more.machine.print.fingerprint(),
        initial.machine.print.fingerprint()
    );
    let cold = preview(&Slicer::default(), &p, options);
    assert_eq!(cold.run.value.fingerprint(), more.run.value.fingerprint());
    let undo = run(planning());
    assert!(ran(&undo).is_empty());
    assert_eq!(undo.run.value.fingerprint(), initial.run.value.fingerprint());
}

#[test]
fn resolved_steps_have_physical_units_and_balanced_filament_commands() {
    let s = Slicer::default();
    let mut options = planning();
    options.hop.height_um = 400;
    options.machine.extrusion.filament_diameter_nm = 2_000_000;
    options.machine.extrusion.multiplier_bp = 12500;
    options.machine.speed.max_flow_milli = 5000;
    let plan = s.plan_with(
        &plate(),
        SliceSettings {
            first_layer_height: 0.3,
            layer_height: 0.16,
        },
        strength(15),
        &Default::default(),
        options,
    );
    let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
    let mut count = 0;
    let mut net_e = 0;
    let mut volume = 0.;
    let mut time = 0.;
    let mut limited = 0;
    let mut roles = [false; 7];
    for step in r.machine.steps() {
        match step {
            MachineStep::Filament(e) => {
                assert_eq!(e.before_move, count);
                assert_eq!(
                    r.machine.print.moves[count].kind == MoveKind::Travel,
                    e.delta_nm < 0
                );
                assert_eq!(e.speed_mm_s, 30);
                net_e += e.delta_nm / 1000;
                assert!(net_e == -800 || net_e == 0);
                time += 0.8 / 30.;
            }
            MachineStep::Motion {
                from,
                movement: m,
                deposit,
                filament_mm,
                rate,
                motion,
            } => {
                assert_eq!(r.machine.print.start_of(count), Some(from));
                let (role, requested) = match m.kind {
                    MoveKind::Travel => (0, 150.),
                    MoveKind::Wall { .. } => (1, 45.),
                    MoveKind::Line(Fill::Bottom) => (2, 35.),
                    MoveKind::Line(Fill::Top) => (3, 35.),
                    MoveKind::Line(Fill::Sparse) => (4, 80.),
                    MoveKind::Line(Fill::Solid) => (5, 35.),
                    MoveKind::Line(Fill::InternalBridge) => (6, 25.),
                    kind => panic!("{kind:?} in a block"),
                };
                roles[role] = true;
                assert_eq!(rate.requested_mm_s, requested);
                let length = (0..3)
                    .map(|i| ((from[i] - m.to[i]) as f64).powi(2))
                    .sum::<f64>()
                    .sqrt()
                    / 1000.;
                near(deposit.length_mm, length);
                let area = if m.kind == MoveKind::Travel {
                    0.
                } else {
                    assert_eq!(net_e, 0);
                    let width = m.width_um as f64 / 1000.;
                    // Bridges over infill are round.
                    let height = match m.kind {
                        MoveKind::Line(Fill::InternalBridge) => width,
                        _ if m.layer.0 == 0 => 0.3,
                        _ => 0.16,
                    };
                    1.25 * area(width, height)
                };
                // The plan has the width, and both ends on each axis, in whole micrometres.
                let rounding = 0.001;
                within(deposit.volume_mm3, area * length, rounding * (area * 1.5 + 0.2 * length));
                near(filament_mm, deposit.volume_mm3 / PI);
                // The limit of the flow does not know the multiplier.
                let speed = requested.min(5. * 1.25 / area);
                within(rate.actual_mm_s, speed, rounding * speed);
                within(rate.flow_mm3_s, area * speed, rounding * area * speed);
                limited += usize::from(rate.actual_mm_s < requested);
                volume += deposit.volume_mm3;
                assert!(motion.feed_mm_s <= rate.actual_mm_s + 1e-9);
                assert!(motion.peak_mm_s <= motion.feed_mm_s + 1e-9);
                assert!(motion.seconds + 1e-9 >= length / motion.feed_mm_s);
                near(motion.seconds, r.machine.kinematics.moves[count].seconds);
                time += motion.seconds;
                count += 1;
            }
        }
    }
    assert!(roles.iter().all(|v| *v));
    assert_eq!(net_e, 0);
    assert_eq!(count, r.machine.print.moves.len());
    assert!(!r.machine.retraction.is_empty());
    assert_eq!(r.machine.kinematics.flow_limited, limited);
    within(r.run.value.peaks.flow_mm3_s, 5. * 1.25, 1e-6);
    near(r.run.value.seconds(), time);
    near(r.run.value.volume_mm3, volume);
    near(r.run.value.filament_mm, volume / std::f64::consts::PI);
}

#[test]
fn empty_and_invalid_inputs_and_intermediate_requests() {
    let s = Slicer::default();
    let empty = preview(&s, &Plate::default(), planning());
    assert_eq!(empty.machine.steps().count(), 0);
    assert_eq!(empty.run.value.seconds(), 0.);
    assert_eq!(empty.run.value.filament_mm, 0.);
    assert_eq!(empty.run.value.volume_mm3, 0.);
    let p = plate();
    let mut options = planning();
    let build = |o| s.plan_with(&p, Default::default(), strength(15), &Default::default(), o);
    let stop = AtomicBool::new(false);
    options.machine.extrusion.filament_diameter_nm = 0;
    let plan = build(options);
    let independent = s.engine.evaluate(&plan.retraction, &stop).unwrap();
    assert!(independent.output(&plan.extrusion).is_none());
    assert!(independent.output(&plan.speed).is_none());
    assert!(s.engine.evaluate(&plan.filament, &stop).is_err());
    assert!(s.engine.evaluate(&plan.gcode, &stop).is_err());
    assert!(s.engine.evaluate(&plan.estimate, &stop).is_err());
    assert!(s.slice(plan, &stop).is_err());
    options.machine.extrusion = Default::default();
    options.machine.extrusion.multiplier_bp = 0;
    let plan = build(options);
    assert!(s.engine.evaluate(&plan.extrusion, &stop).is_err());
    assert!(s.engine.evaluate(&plan.commands, &stop).is_err());
    options.machine.extrusion = Default::default();
    options.machine.speed.max_flow_milli = 0;
    assert!(s.slice(build(options), &stop).is_err());
    options.machine.speed = Default::default();
    options.machine.retraction.speed_mm_s = 0;
    assert!(s.slice(build(options), &stop).is_err());
}

#[test]
fn bed_contact_and_inner_wall_speeds_follow_each_object_and_reuse_geometry() {
    let mut p = Plate::default();
    let id = p.add("block", Mesh::cuboid([0.; 3], [12., 12., 2.])).unwrap();
    p.duplicate(id).unwrap();
    for sequence in [slicer::Sequence::ByLayer, slicer::Sequence::ByObject] {
        let s = Slicer::default();
        let mut o = Planning {
            sequence,
            ..planning()
        };
        let original = preview(&s, &p, o);
        let speed = &mut o.machine.speed;
        speed.inner_wall_mm_s = OwnSpeed::At(Speed::new(155));
        speed.first_layer_mm_s = Some(Speed::new(50));
        speed.first_fill_mm_s = Some(Speed::new(105));
        let r = preview(&s, &p, o);
        let computed = ran(&r);
        assert!(computed.contains("Path speeds"));
        assert!(!computed.contains("Extrusion") && !computed.contains("Travel"));
        assert_eq!(
            r.machine.print.fingerprint(),
            original.machine.print.fingerprint()
        );
        assert_eq!(
            r.machine.extrusion.fingerprint(),
            original.machine.extrusion.fingerprint()
        );
        let mut bottom = BTreeSet::new();
        let mut inner = BTreeSet::new();
        for step in r.machine.steps() {
            if let MachineStep::Motion {
                movement: m, rate, ..
            } = step
            {
                let expected = match (m.layer.0, m.kind) {
                    (_, MoveKind::Travel) => 150.,
                    (0, MoveKind::Line(Fill::Bottom)) => {
                        bottom.insert(m.object);
                        105.
                    }
                    (0, _) => 50.,
                    (_, MoveKind::Wall { depth: 0 }) => 45.,
                    (_, MoveKind::Wall { .. }) => {
                        inner.insert(m.object);
                        within(rate.actual_mm_s, 12. / area(0.45, 0.2), 1e-5);
                        155.
                    }
                    (_, MoveKind::Line(Fill::Sparse)) => 80.,
                    (_, MoveKind::Line(Fill::InternalBridge)) => 25.,
                    (_, MoveKind::Line(Fill::Solid | Fill::Top)) => 35.,
                    (_, kind) => panic!("{kind:?} in a block"),
                };
                assert_eq!(rate.requested_mm_s, expected);
                assert!(rate.flow_mm3_s <= 12.);
            }
        }
        assert_eq!(bottom.len(), 2);
        assert_eq!(bottom, inner);
        assert!(ran(&preview(&s, &p, original.plan.planning)).is_empty());
    }
}

/// The player shows both speeds of a move. They differ only where the filament melts too slowly.
#[test]
fn walls_over_air_ask_for_their_own_speed() {
    // From a height of 1 mm on it reaches 10 mm further.
    let mut ledge = Mesh::cuboid([0.; 3], [12., 12., 1.]);
    for &[a, b, c] in Mesh::cuboid([0., 0., 1.], [22., 12., 2.]).positions.as_chunks().0 {
        ledge.push_triangle(a, b, c);
    }
    let mut plate = Plate::default();
    plate.add("ledge", ledge).unwrap();
    let mut options = planning();
    options.machine.speed.overhang_wall_mm_s = Some(Speed::new(11));
    options.machine.speed.overhang_bands_mm_s = [41, 31, 21, 16].map(Speed::new);
    let speed = options.machine.speed.bridge_mm_s.mm_s();
    for smooth in [0, 150_000] {
        options.machine.speed.smooth_coefficient_milli = smooth;
        let r = preview(&Slicer::default(), &plate, options);
        let mut over_air = 0;
        for step in r.machine.steps() {
            let MachineStep::Motion { movement: m, rate, .. } = step else { continue };
            if matches!(m.kind, MoveKind::OverhangWall { .. }) {
                let asked = rate.requested_mm_s;
                assert_eq!(asked, rate.actual_mm_s, "{:?} on layer {}", m.kind, m.layer.0);
                over_air += usize::from(asked == 11. || asked == speed);
            }
        }
        assert!(over_air > 0, "smoothing {smooth}");
        assert_eq!(r.machine.kinematics.flow_limited, 0);
    }
}
