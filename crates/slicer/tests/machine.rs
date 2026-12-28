use mesh::{Mesh, Plate, SliceSettings};
use pipeline::Stage;
use slicer::{
    Action, Fill, Gap, MachineStep, MoveKind, OwnSpeed, Planning, Report, RetractionSettings,
    Slicer, Speed, Strength, Travel,
};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

fn plate() -> Plate {
    let mut plate = Plate::default();
    plate.add("block", Mesh::cuboid([0.; 3], [12., 12., 2.])).unwrap();
    plate
}

fn preview(s: &Slicer, p: &Plate, options: Planning) -> Report {
    with_strength(s, p, options, Strength::default())
}

fn with_strength(s: &Slicer, p: &Plate, options: Planning, strength: Strength) -> Report {
    let plan = s.plan_with(p, SliceSettings::default(), strength, &Default::default(), options);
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
    options.machine.speed.max_flow_milli = 10_000;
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
    options.machine.extrusion.filament_diameter_nm = 3_500_000;
    let diameter = run(options);
    assert_eq!(ran(&diameter), BTreeSet::from(["Filament", "Estimate", "G-code"]));
    let demand = diameter.machine.extrusion.demand.fingerprint();
    assert_eq!(demand, initial.machine.extrusion.demand.fingerprint());
    assert_eq!(demand, diameter.event(&diameter.plan.speed).unwrap().input);
    near(diameter.run.value.filament_mm * 4., initial.run.value.filament_mm);
    near(diameter.run.value.volume_mm3, initial.run.value.volume_mm3);
    near(diameter.run.value.seconds(), initial.run.value.seconds());
    options.machine.speed.max_flow_milli = 3000;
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
    assert!(limited.machine.kinematics.flow_limited > 0);
    options.machine.speed.travel_mm_s = Speed::new(50);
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
    options.machine.extrusion.multiplier_bp = 11000;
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
    options.machine.extrusion.filament_diameter_nm = 2_000_000;
    options.machine.extrusion.multiplier_bp = 12500;
    options.machine.speed.max_flow_milli = 5000;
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
                    MoveKind::Line(Fill::Bridge | Fill::InternalBridge)
                    | MoveKind::OverhangWall { .. } => {
                        panic!("Bridges disabled in this fixture")
                    }
                    MoveKind::Line(Fill::Sparse) => (4, 80.),
                    MoveKind::Line(Fill::Brim | Fill::Gap | Fill::ThinWall) => {
                        panic!("Classic disabled in this fixture")
                    }
                    MoveKind::Line(Fill::Solid | Fill::VerticalShell | Fill::FloatingShell) => {
                        panic!("Shell paths disabled in this fixture")
                    }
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
                let speed = requested.min(5. / area);
                near(rate.actual_mm_s, speed);
                near(rate.flow_mm3_s, area * speed);
                limited += usize::from(speed < requested);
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
    assert_eq!(r.machine.kinematics.flow_limited, limited);
    near(r.run.value.peaks.flow_mm3_s, 5.);
    near(r.run.value.seconds(), time);
    near(r.run.value.volume_mm3, volume);
    near(r.run.value.filament_mm, volume / std::f64::consts::PI);
}

#[test]
fn retraction_brackets_a_whole_travel_and_ignores_vertical_distance() {
    let transfers = Travel::Lift
        .run(&vec![
            Gap {
                before_deposit: 1,
                from: [1000, 0, 0],
                to: [2200, 1600, 0],
                fill_pair: None,
                top_link: false,
            },
            Gap {
                before_deposit: 2,
                from: [3000, 1600, 0],
                to: [3000, 1600, 3000],
                fill_pair: None,
                top_link: false,
            },
        ])
        .unwrap();
    assert_eq!(
        transfers[0].waypoints().collect::<Vec<_>>(),
        [[1000, 0, 400], [2200, 1600, 400], [2200, 1600, 0]]
    );
    assert_eq!(transfers[1].waypoints().collect::<Vec<_>>(), [[3000, 1600, 3000]]);
    let mut config = RetractionSettings::default();
    let events = config.run(&transfers).unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| (e.before_move, e.delta_nm / 1000))
            .collect::<Vec<_>>(),
        [(1, -800), (4, 800)]
    );
    config.min_travel_um = 2001;
    assert!(config.run(&transfers).unwrap().is_empty());
    config.min_travel_um = 0;
    assert_eq!(&*config.run(&transfers).unwrap(), &*events);
    config.on_layer_change = true;
    config.min_travel_um = 2001;
    let changes = config.run(&transfers).unwrap();
    assert_eq!(
        changes
            .iter()
            .map(|e| (e.before_move, e.delta_nm / 1000))
            .collect::<Vec<_>>(),
        [(5, -800), (6, 800)]
    );
    config.distance_um = 0;
    assert!(config.run(&transfers).unwrap().is_empty());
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
    options.machine.extrusion.filament_diameter_nm = 0;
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
            ..Default::default()
        };
        let original = preview(&s, &p, o);
        let speed = &mut o.machine.speed;
        speed.inner_wall_mm_s = OwnSpeed::At(Speed::new(155));
        speed.first_layer_mm_s = Some(Speed::new(50));
        speed.first_fill_mm_s = Some(Speed::new(105));
        let r = preview(&s, &p, o);
        let computed = ran(&r);
        assert!(computed.contains("Speed"));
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
                    (_, MoveKind::OverhangWall { .. }) => {
                        panic!("Bridges disabled in this fixture")
                    }
                    (_, MoveKind::Wall { depth: 0 }) => 45.,
                    (_, MoveKind::Wall { .. }) => {
                        inner.insert(m.object);
                        near(rate.actual_mm_s, 12. / 0.09);
                        155.
                    }
                    (_, MoveKind::Line(Fill::Sparse)) => 80.,
                    (_, MoveKind::Line(_)) => 35.,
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

#[test]
fn infill_exceptions_only_remove_eligible_pairs_and_reuse_local_geometry() {
    let s = Slicer::default();
    let mut plate = plate();
    let id = plate.objects()[0].id;
    let mut options = Planning::default();
    // Keep sparse gaps on this rectangle to exercise the retraction exception.
    let strength = Strength {
        infill_connections: slicer::InfillConnections::Separate,
        ..Default::default()
    };
    options.machine.retraction.on_layer_change = true;
    let before = with_strength(&s, &plate, options, strength);
    options.reduce_infill_retraction = true;
    let after = with_strength(&s, &plate, options, strength);
    let links = |r: &Report, i: usize| {
        r.run
            .stats(&r.plan.branches[i].infill_links.as_ref().unwrap().node)
            .computed
    };
    let ret = &after.machine.retraction;
    assert!(!ret.skipped.is_empty());
    assert_eq!(before.machine.retraction.len(), ret.len() + 2 * ret.skipped.len());
    assert_eq!(
        before.machine.print.fingerprint(),
        after.machine.print.fingerprint()
    );
    assert_eq!(
        before.machine.extrusion.fingerprint(),
        after.machine.extrusion.fingerprint()
    );
    assert_eq!(after.run.stats(&after.plan.print.node).computed, 0);
    assert!(links(&after, 0) > 0);
    let expected = before
        .machine
        .retraction
        .as_chunks::<2>()
        .0
        .iter()
        .filter(|pair| !ret.skipped.contains(&pair[0].before_move))
        .flatten()
        .copied()
        .collect::<Vec<_>>();
    assert_eq!(&expected[..], &ret[..]);
    for &i in &ret.skipped {
        let m = &after.machine.print.moves;
        assert_eq!(m[i].kind, MoveKind::Travel);
        for side in [i - 1, i + 1] {
            assert!(matches!(m[side].kind, MoveKind::Line(_)));
            assert_eq!(m[side].layer, m[i].layer);
            assert_eq!(m[side].object, m[i].object);
        }
    }
    plate.get_mut(id).unwrap().offset[0] += 5.;
    let moved = with_strength(&s, &plate, options, strength);
    assert_eq!(links(&moved, 0), 0);
    assert_eq!(moved.machine.retraction.skipped, ret.skipped);
    options.machine.retraction.min_travel_um = 50_000;
    let high = with_strength(&s, &plate, options, strength);
    let b = &high.plan.branches[0];
    assert_eq!(
        high.run
            .stats(&b.internal_regions.as_ref().unwrap().node)
            .computed,
        0
    );
    assert_eq!(
        high.run
            .stats(&b.infill_crossings.as_ref().unwrap().node)
            .computed,
        0
    );
    assert!(links(&high, 0) > 0);
    assert!(high.machine.retraction.skipped.is_empty());
    assert_eq!(
        high.machine.retraction.len() / 2,
        high.plate.objects[0].walls.len() - 1
    );
    options.machine.retraction.min_travel_um = 2000;
    options.machine.retraction.speed_mm_s = 25;
    plate.duplicate(id).unwrap();
    let two = with_strength(&s, &plate, options, strength);
    // Copies can have different fill adjacencies. Every eligible
    // gap over this fixture's threshold must be skipped on its own visit.
    let check_skips = |r: &Report| {
        let expected = r
            .plan
            .branches
            .iter()
            .enumerate()
            .map(|(slot, b)| {
                let links = b.infill_links.as_ref().unwrap();
                (0..r.plate.objects[slot].order.len())
                    .map(|i| {
                        r.run
                            .layer_output(links, slicer::LayerId(i))
                            .unwrap()
                            .eligible
                            .len()
                    })
                    .sum::<usize>()
            })
            .sum::<usize>();
        assert!(expected > 0);
        assert_eq!(r.machine.retraction.skipped.len(), expected);
    };
    check_skips(&two);
    for b in &two.plan.branches {
        assert_eq!(
            two.run
                .stats(&b.route_candidates.as_ref().unwrap().node)
                .computed,
            0
        );
    }
    let overrides = [(
        id,
        slicer::Overrides {
            density: slicer::Density::new(0),
            ..Default::default()
        },
    )]
    .into();
    let plan = s.plan_with(
        &plate,
        Default::default(),
        strength,
        &overrides,
        options,
    );
    let changed = s.slice(plan, &AtomicBool::new(false)).unwrap();
    let unchanged = changed.plan.branches[1].route_candidates.as_ref().unwrap();
    assert_eq!(changed.run.stats(&unchanged.node).computed, 0);
    check_skips(&changed);
    assert!(
        changed
            .machine
            .retraction
            .skipped
            .iter()
            .all(|&i| changed.machine.print.moves[i].object != id)
    );
    options.travel = Travel::Lift;
    let lift = with_strength(&s, &plate, options, strength);
    assert!(lift.plan.branches.iter().all(|b| b.infill_links.is_none()));
    assert!(lift.machine.retraction.skipped.is_empty());
    options.travel = Travel::Direct;
    options.machine.retraction.distance_um = 0;
    let disabled = with_strength(&s, &plate, options, strength);
    assert!(disabled.machine.retraction.is_empty());
    assert!(disabled.machine.retraction.skipped.is_empty());
}
