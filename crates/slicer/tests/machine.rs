use mesh::{Mesh, ObjectId, Plate, SliceSettings};
use pipeline::Stage;
use slicer::{
    Action, Fill, LayerId, MachineStep, Move, MoveKind, Planning, PrintPlan, Report, RetractionSettings,
    Slicer, Strength, Travel,
};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

fn plate() -> Plate {
    let mut plate = Plate::default();
    plate.add("block", Mesh::cuboid([0.; 3], [12., 12., 2.])).unwrap();
    plate
}

fn preview(s: &Slicer, p: &Plate, options: Planning) -> Report {
    let plan = s.plan_with(
        p,
        SliceSettings::default(),
        Strength::default(),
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

fn near(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-9 * b.abs().max(1.), "{a} ≠ {b}");
}

#[test]
fn a_nonbinding_material_flow_limit_stops_at_speed() {
    let s = Slicer::default();
    let plate = plate();
    let mut options = Planning::default();
    let base = preview(&s, &plate, options);
    // At 0.45 × 0.20 mm and 80 mm/s even infill only needs 7.2 mm³/s.
    options.machine.speed.max_flow_hundredths = 1000;
    let changed = preview(&s, &plate, options);
    assert_eq!(ran(&changed), BTreeSet::from(["Speed"]));
    assert_eq!(changed.commands.fingerprint(), base.commands.fingerprint());
    assert_eq!(changed.gcode.fingerprint(), base.gcode.fingerprint());
}

#[test]
fn edits_and_undo_follow_only_the_consumed_projections() {
    let s = Slicer::default();
    let p = plate();
    let mut options = Planning::default();
    let run = |options| preview(&s, &p, options);
    let initial = run(options);
    options.machine.extrusion.filament_diameter_um = 3500;
    let diameter = run(options);
    assert_eq!(ran(&diameter), BTreeSet::from(["Filament", "Estimate", "G-code"]));
    let demand = diameter.machine.extrusion.demand.fingerprint();
    assert_eq!(demand, initial.machine.extrusion.demand.fingerprint());
    assert_eq!(demand, diameter.event(&diameter.plan.speed).unwrap().input);
    near(diameter.run.value.filament_mm * 4., initial.run.value.filament_mm);
    near(diameter.run.value.volume_mm3, initial.run.value.volume_mm3);
    near(diameter.run.value.seconds(), initial.run.value.seconds());
    options.machine.speed.max_flow_hundredths = 300;
    let limited = run(options);
    assert_eq!(
        ran(&limited),
        BTreeSet::from([
            "Commands",
            "Cooling",
            "Estimate",
            "G-code",
            "Kinematics",
            "Layer times",
            "Print job",
            "Speed",
            "Timing"
        ])
    );
    assert!(limited.run.value.seconds() > diameter.run.value.seconds());
    assert!(limited.run.value.limited_moves > 0);
    options.machine.speed.travel_mm_s = 50;
    let slower = run(options);
    assert_eq!(
        ran(&slower),
        BTreeSet::from([
            "Commands",
            "Cooling",
            "Estimate",
            "G-code",
            "Kinematics",
            "Layer times",
            "Print job",
            "Speed",
            "Timing"
        ])
    );
    assert!(slower.run.value.seconds() > limited.run.value.seconds());
    options.machine.retraction.distance_um = 0;
    let disabled = run(options);
    assert_eq!(
        ran(&disabled),
        BTreeSet::from([
            "Commands",
            "Cooling",
            "Estimate",
            "G-code",
            "Kinematics",
            "Layer times",
            "Print job",
            "Retraction",
            "Timing"
        ])
    );
    assert!(disabled.machine.retraction.is_empty());
    assert!(disabled.run.value.seconds() < slower.run.value.seconds());
    near(disabled.run.value.filament_mm, slower.run.value.filament_mm);
    options.machine.retraction.min_travel_um = 0;
    let still_disabled = run(options);
    assert_eq!(ran(&still_disabled), BTreeSet::from(["Retraction"]));
    options.machine.extrusion.multiplier_permille = 1100;
    let more = run(options);
    assert_eq!(
        ran(&more),
        BTreeSet::from([
            "Commands",
            "Cooling",
            "Estimate",
            "Extrusion",
            "Filament",
            "G-code",
            "Kinematics",
            "Layer times",
            "Print job",
            "Speed",
            "Timing"
        ])
    );
    near(more.run.value.volume_mm3, initial.run.value.volume_mm3 * 1.1);
    assert_eq!(
        more.machine.print.fingerprint(),
        initial.machine.print.fingerprint()
    );
    let cold = preview(&Slicer::default(), &p, options);
    assert_eq!(cold.run.value.fingerprint(), more.run.value.fingerprint());
    let undo = run(Planning::default());
    assert!(ran(&undo).is_empty());
    assert_eq!(undo.run.value.fingerprint(), initial.run.value.fingerprint());
}

#[test]
fn resolved_steps_have_physical_units_and_balanced_filament_commands() {
    let s = Slicer::default();
    let mut options = Planning {
        travel: Travel::Lift,
        ..Default::default()
    };
    options.machine.extrusion.filament_diameter_um = 2000;
    options.machine.extrusion.multiplier_permille = 1250;
    options.machine.speed.max_flow_hundredths = 500;
    let plan = s.plan_with(
        &plate(),
        SliceSettings {
            first_layer_height: 0.3,
            layer_height: 0.16,
        },
        Strength::default(),
        &Default::default(),
        options,
    );
    let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
    let mut count = 0;
    let mut net_e = 0;
    let mut volume = 0.;
    let mut time = 0.;
    let mut limited = 0;
    let mut roles = [false; 5];
    for step in r.machine.steps() {
        match step {
            MachineStep::Filament(e) => {
                assert_eq!(e.before_move, count);
                assert_eq!(
                    r.machine.print.moves[count].kind == MoveKind::Travel,
                    e.delta_um < 0
                );
                assert_eq!(e.speed_mm_s, 30);
                net_e += e.delta_um;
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
                    MoveKind::Travel => (0, 150),
                    MoveKind::Wall { .. } => (1, 45),
                    MoveKind::Line(Fill::Bottom) => (2, 35),
                    MoveKind::Line(Fill::Top) => (3, 35),
                    MoveKind::Line(Fill::Sparse) => (4, 80),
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
                    0.45 * (if m.layer.0 == 0 { 0.3 } else { 0.16 }) * 1.25
                };
                near(deposit.volume_mm3, area * length);
                near(filament_mm, area * length / std::f64::consts::PI);
                let speed = (requested as f64).min(5. / area);
                near(rate.actual_mm_s, speed);
                near(rate.flow_mm3_s, area * speed);
                limited += usize::from(speed < requested as f64);
                volume += area * length;
                assert!(motion.feed_mm_s <= speed + 1e-9);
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
    assert_eq!(r.run.value.limited_moves, limited);
    near(r.run.value.peak_flow_mm3_s, 5.);
    near(r.run.value.seconds(), time);
    near(r.run.value.volume_mm3, volume);
    near(r.run.value.filament_mm, volume / std::f64::consts::PI);
}

#[test]
fn retraction_brackets_a_whole_travel_and_ignores_vertical_distance() {
    let mut print = PrintPlan {
        start: Some([0; 3]),
        ..Default::default()
    };
    let wall = MoveKind::Wall { depth: 0 };
    let travel = MoveKind::Travel;
    for (to, kind) in [
        ([1000, 0, 0], wall),
        ([1000, 0, 400], travel),
        ([2200, 1600, 400], travel),
        ([2200, 1600, 0], travel),
        ([3000, 1600, 0], wall),
        ([3000, 1600, 3000], travel),
        ([4000, 1600, 3000], wall),
    ] {
        print.moves.push(Move {
            to,
            kind,
            object: ObjectId(1),
            layer: LayerId(0),
            width_um: 450,
            height_um: 200,
        });
    }
    let mut config = RetractionSettings::default();
    let events = config.run(&print).unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| (e.before_move, e.delta_um))
            .collect::<Vec<_>>(),
        [(1, -800), (4, 800)]
    );
    config.min_travel_um = 2001;
    assert!(config.run(&print).unwrap().is_empty());
    config.min_travel_um = 0;
    assert_eq!(&*config.run(&print).unwrap(), &*events);
}

#[test]
fn empty_and_invalid_inputs_and_intermediate_requests() {
    let s = Slicer::default();
    let empty = preview(&s, &Plate::default(), Planning::default());
    assert_eq!(empty.machine.steps().count(), 0);
    assert_eq!(empty.run.value.seconds(), 0.);
    assert_eq!(empty.run.value.filament_mm, 0.);
    assert_eq!(empty.run.value.volume_mm3, 0.);
    let p = plate();
    let mut options = Planning::default();
    let build = |o| s.plan_with(&p, Default::default(), Default::default(), &Default::default(), o);
    let stop = AtomicBool::new(false);
    options.machine.extrusion.filament_diameter_um = 0;
    let plan = build(options);
    let independent = s.engine.evaluate(&plan.retraction, &stop).unwrap();
    assert!(independent.output(&plan.extrusion).is_none());
    assert!(independent.output(&plan.speed).is_none());
    assert!(s.engine.evaluate(&plan.commands, &stop).is_ok());
    assert!(s.engine.evaluate(&plan.timing, &stop).is_ok());
    assert!(s.engine.evaluate(&plan.filament, &stop).is_err());
    assert!(s.engine.evaluate(&plan.gcode, &stop).is_err());
    assert!(s.engine.evaluate(&plan.estimate, &stop).is_err());
    assert!(s.slice(plan, &stop).is_err());
    options.machine.extrusion = Default::default();
    options.machine.extrusion.multiplier_permille = 0;
    let plan = build(options);
    assert!(s.engine.evaluate(&plan.extrusion, &stop).is_err());
    assert!(s.engine.evaluate(&plan.commands, &stop).is_err());
    options.machine.extrusion = Default::default();
    options.machine.speed.max_flow_hundredths = 0;
    assert!(s.slice(build(options), &stop).is_err());
    options.machine.speed = Default::default();
    options.machine.retraction.speed_mm_s = 0;
    assert!(s.slice(build(options), &stop).is_err());
}
