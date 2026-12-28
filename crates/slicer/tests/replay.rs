use mesh::{Mesh, Plate};
use slicer::{
    Dialect, GcodeStyle, Planning, Report, Sequence, Slicer,
    procedures::{FirmwarePolicy, Procedure, Procedures},
    replay::Severity,
};
use std::sync::atomic::AtomicBool;

const START: &str = "G28\nM190 S55\nM109 S210\nG92 E0\nG1 X239 Y12 Z0.2";
const STOP: &str = "M104 S0\nM140 S0\nM84";
const LAYER: &str = "M73 L{layer_num+1}";

fn vendor(start: &str, layer: &str, end: &str) -> Procedures {
    let mut p = Procedures {
        policy: FirmwarePolicy::X1Carbon { time_lapse: false },
        ..Default::default()
    };
    for (name, body) in [
        ("machine_start_gcode", start),
        ("filament_start_gcode", "; load"),
        ("layer_change_gcode", layer),
        ("filament_end_gcode", "; unload"),
        ("machine_end_gcode", end),
    ] {
        p.hooks.push(Procedure::new(name, "Test", body));
    }
    p
}

fn preview(s: &Slicer, options: Planning, p: Procedures) -> Report {
    let mut plate = Plate::default();
    let a = plate.add("a", Mesh::cuboid([0.; 3], [8., 8., 1.])).unwrap();
    plate.duplicate(a).unwrap();
    let plan = s
        .plan_with(
            &plate,
            Default::default(),
            Default::default(),
            &Default::default(),
            options,
        )
        .with_replay()
        .with_procedures(p);
    s.slice(plan, &AtomicBool::new(false)).unwrap()
}

fn verified(r: &Report) {
    let checks = r.checks().unwrap();
    assert!(!checks.blocked, "{:?}", r.gcode.diagnostics);
    assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
    assert_eq!(checks.checked_moves, r.machine.print.moves.len());
    assert_eq!(checks.checked_commands, r.job.body.steps.len());
    assert!(r.line_state(r.gcode.line_count()).is_none());
    assert_eq!(
        r.line_state(r.gcode.line_count() - 1).unwrap().after.nozzle,
        Some(0.)
    );
}

#[test]
fn round_trip_both_print_orders_and_dialects_at_shifted_origin() {
    let s = Slicer::default();
    for sequence in [Sequence::ByLayer, Sequence::ByObject] {
        for dialect in [Dialect::Marlin, Dialect::Klipper] {
            let mut options = Planning {
                sequence,
                gcode: GcodeStyle::Annotated,
                ..Default::default()
            };
            options.job.firmware.dialect = dialect;
            options.job.firmware.origin_um = [-120_000, -126_000];
            options.job.thermal.nozzle_c = 205;
            options.job.thermal.bed_c = 50;
            options.job.slowdown.min_layer_ms = 30_000;
            let r = preview(&s, options, Procedures::default());
            verified(&r);
            assert_eq!(r.checks().unwrap().unknowns(), 0);
            let mut state = slicer::replay::State::new(if dialect == Dialect::Klipper {
                slicer::replay::language::Dialect::Klipper
            } else {
                Default::default()
            });
            for (i, line) in r.gcode.as_str().lines().enumerate() {
                let step = state.apply(&slicer::replay::language::parse(line));
                let inspected = r.line_state(i).unwrap();
                assert_eq!(step.before, inspected.before);
                assert_eq!(step.after, inspected.after);
                assert_eq!(step.delta_e, inspected.delta_e);
            }
        }
    }
}

#[test]
fn inspect_unknowns_without_losing_source_or_discarding_checked_body() {
    let r = preview(
        &Slicer::default(),
        Planning::default(),
        vendor(START, "M1002 opaque {layer_num+1}", STOP),
    );
    verified(&r);
    let checks = r.checks().unwrap();
    // Those of the spaghetti detector and of the power loss recovery are the printer's own.
    assert_eq!(checks.unknowns(), 5 + 4);
    assert_eq!(checks.issues.len(), 3);
    assert!(checks.issues.iter().all(|issue| issue.severity == Severity::Unknown));
    let issue = checks.issues.iter().find(|issue| issue.count == 5).unwrap();
    assert_eq!(r.gcode.line(issue.line), Some("M1002 opaque 1"));
    assert_eq!(r.procedure_source(issue.line).unwrap().call.occurrence, 0);
    assert!(r.line_state(issue.line).unwrap().delta_e.is_none());
}

#[test]
fn incomplete_or_state_leaking_templates_cannot_silently_pass() {
    let s = Slicer::default();
    for (start, layer, end, expected) in [
        (
            "G28 X\nM109 S210\nM190 S55",
            LAYER,
            STOP,
            "Missing startup homing",
        ),
        ("G28\nM109 S185\nM190 S55", LAYER, STOP, "Nozzle target"),
        ("G28\nM109 S210", LAYER, STOP, "Bed target"),
        ("G28\nM104 S210\nM140 S55", LAYER, STOP, "temperature wait"),
        (START, "M82", STOP, "Expected relative extrusion"),
        (START, "G91", STOP, "Expected absolute XYZ"),
        (START, "G20", STOP, "Expected millimetres"),
        (START, "G92 X0", STOP, "coordinate origin"),
        (START, "G1 X900", STOP, "Motion discontinuity"),
        (START, "G1 E1\nG92 E0", STOP, "unbalanced filament"),
        (START, "T2", STOP, "Unexpected active tool"),
        (START, "M106 S17", STOP, "Part fan"),
        (START, "G1 XNaN", STOP, "Malformed"),
        (START, LAYER, "M140 S0", "Heaters still targeted"),
    ] {
        let r = preview(&s, Planning::default(), vendor(start, layer, end));
        let c = r.checks().unwrap();
        assert!(!c.blocked);
        assert!(
            c.issues
                .iter()
                .any(|i| i.severity == Severity::Error && i.message.contains(expected)),
            "{expected} · {:?}",
            c.issues
        );
        assert!(c.issues.iter().all(|i| i.line < r.gcode.line_count()));
    }
}

#[test]
fn a_long_hook_can_temporarily_change_state_across_a_block_boundary() {
    let layer = format!("G91\nG1 X1\n{}G1 X-1\nG90\nM83", "; temporary\n".repeat(300));
    let r = preview(
        &Slicer::default(),
        Planning::default(),
        vendor(START, &layer, STOP),
    );
    verified(&r);
}

#[test]
fn shutdown_edits_reuse_prior_blocks_and_restored_state_stops_invalidation() {
    let s = Slicer::default();
    let run = |start: &str, end: &str| preview(&s, Planning::default(), vendor(start, LAYER, end));
    let initial = run(START, STOP);
    verified(&initial);
    let edited = run(START, &format!("; extra line\n{STOP}"));
    verified(&edited);
    let p = edited.plan.replay.as_ref().unwrap();
    assert_eq!(edited.run.stats(&p.flow.node).computed, 0);
    for node in [&p.parse.node, &p.replay.node] {
        let stats = edited.run.stats(node);
        assert_eq!(stats.computed, 1, "{stats:?}");
        assert_eq!(stats.reused, stats.logical - 1);
    }
    assert_eq!(edited.run.stats(&edited.plan.commands.node).computed, 0);
    let undo = run(START, STOP);
    let p = undo.plan.replay.as_ref().unwrap();
    for node in [&p.parse.node, &p.replay.node, &p.check.node] {
        assert_eq!(undo.run.stats(node).computed, 0);
    }
    // A changed incoming fan value must invalidate unchanged blocks, then
    // converge after the first explicit job fan setting.
    let warm = run(&format!("{START}\nM106 S13"), STOP);
    verified(&warm);
    let p = warm.plan.replay.as_ref().unwrap();
    let stats = warm.run.stats(&p.replay.node);
    assert_eq!(warm.run.stats(&p.parse.node).computed, 1);
    assert!(stats.computed > 1 && stats.reused > 1, "{stats:?}");
    let fan = warm.gcode.as_str().lines().position(|l| l == "M107").unwrap();
    assert_eq!(warm.line_state(fan).unwrap().before.fans[0], Some(13));
    assert_eq!(warm.line_state(fan).unwrap().after.fans[0], Some(0));
}

#[test]
fn blocked_and_empty_listings_have_no_fabricated_line_states() {
    let s = Slicer::default();
    let r = preview(&s, Planning::default(), vendor("{missing_input}", LAYER, STOP));
    assert!(r.checks().unwrap().blocked);
    assert_eq!(r.checks().unwrap().checked_commands, 0);
    assert!(r.line_state(0).is_none());
    let p = s
        .plan(
            &Plate::default(),
            Default::default(),
            Default::default(),
            &Default::default(),
        )
        .with_replay();
    let empty = s.slice(p, &AtomicBool::new(false)).unwrap();
    assert!(!empty.checks().unwrap().blocked);
    assert_eq!(empty.checks().unwrap().checked_commands, 0);
    assert!(empty.line_state(0).is_none());
}

#[test]
fn purge_transfer_separates_axes_balances_e_and_obeys_profile_limits() {
    let s = Slicer::default();
    let mut o = Planning::default();
    o.profile.axes.velocity_mm_s = [190, 130, 9];
    o.job.firmware.origin_um = [-105_000, -103_000];
    o.machine.retraction.distance_um = 650;
    o.machine.retraction.speed_mm_s = 25;
    o.gcode = GcodeStyle::Annotated;
    let unknown = preview(&s, o, vendor("G28\nM190 S55\nM109 S210", LAYER, STOP));
    assert!(
        unknown
            .checks()
            .unwrap()
            .issues
            .iter()
            .any(|e| e.severity == Severity::Unknown && e.message.contains("Unknown position"))
    );
    let spec = vendor(START, LAYER, STOP);
    let r = preview(&s, o, spec.clone());
    verified(&r);
    let index = r
        .job
        .events
        .iter()
        .position(|event| matches!(event.action, slicer::JobAction::Position { .. }))
        .unwrap();
    let start = r.gcode.line_for_event(index).unwrap();
    let [x, y, z] = r.job.body.start.unwrap();
    let x = (x - 105_000) as f64 / 1000.;
    let y = (y - 103_000) as f64 / 1000.;
    assert_eq!(z, 200);
    for (i, (xyz, delta, feed)) in [
        ([239., 12., 0.2], -0.65, 1500.),
        ([239., 12., 0.4], 0., 540.),
        ([x, y, 0.4], 0., 7800.),
        ([x, y, 0.2], 0., 540.),
        ([x, y, 0.2], 0.65, 1500.),
    ]
    .into_iter()
    .enumerate()
    {
        let step = r.line_state(start + i).unwrap();
        assert_eq!(step.after.xyz, xyz.map(Some));
        assert_eq!(step.after.feed, Some(feed));
        assert_eq!(step.delta_e, Some(delta));
        assert_eq!(r.gcode.event_for_line(start + i), Some(index));
        assert_eq!(r.gcode.move_for_line(start + i), None);
    }
    o.job.approach.lift_um = 350;
    let higher = preview(&s, o, spec.clone());
    verified(&higher);
    assert_eq!(higher.line_state(start + 1).unwrap().after.xyz[2], Some(0.55));
    assert_eq!(r.job.fingerprint(), higher.job.fingerprint());
    assert_eq!(
        higher.event(&higher.plan.job).unwrap().action,
        slicer::Action::Reused
    );
    assert_eq!(
        higher
            .event(&higher.plan.composition.as_ref().unwrap().compose)
            .unwrap()
            .action,
        slicer::Action::Computed
    );
    o.machine.retraction.distance_um = 0;
    let plain = preview(&s, o, spec.clone());
    verified(&plain);
    assert_eq!(plain.gcode.event_for_line(start + 2), Some(index));
    assert_ne!(plain.gcode.event_for_line(start + 3), Some(index));
    let unsafe_start = vendor(&format!("{START}\nG1 X239 Y12 Z0.8"), LAYER, STOP);
    let blocked = preview(&s, o, unsafe_start);
    assert!(
        blocked
            .checks()
            .unwrap()
            .issues
            .iter()
            .any(|e| e.severity == Severity::Error && e.message.contains("clear the end"))
    );
    o.job.approach.lift_um = o.profile.build_height_um;
    let outside = preview(&s, o, spec);
    assert!(outside.gcode.as_str().is_empty() && outside.checks().unwrap().blocked);
}

#[test]
fn auxiliary_fan_is_independent_of_motion_and_restarts_by_object() {
    let s = Slicer::default();
    let mut options = Planning {
        sequence: Sequence::ByObject,
        ..Default::default()
    };
    let spec = vendor(START, LAYER, "M106 P2 S0\nM104 S0\nM140 S0\nM84");
    let a = preview(&s, options, spec.clone());
    verified(&a);
    options.job.firmware.auxiliary_fan_p2 = true;
    options.job.auxiliary_fan = Some(slicer::AuxiliaryFanSettings {
        off_layers: 1,
        percent: 70,
        ..Default::default()
    });
    let b = preview(&s, options, spec.clone());
    verified(&b);
    assert_eq!(b.commands.fingerprint(), a.commands.fingerprint());
    assert_eq!(b.run.stats(&b.plan.layer_times.node).reused, 1);
    assert_eq!(b.run.stats(&b.plan.cooling.node).computed, 1);
    let pwm: Vec<_> = b
        .gcode
        .as_str()
        .lines()
        .filter_map(|s| s.strip_prefix("M106 P2 S"))
        .collect();
    // The printer's own line follows the paths, and then the procedure for the end.
    assert_eq!(pwm, ["0", "178", "0", "178", "0", "0"]);
    for c in &b.cooling.controls {
        let expected = if c.run.layer.0 == 0 { 0 } else { 178 };
        for i in c.run.moves.clone() {
            let at = b.gcode.line_for_move(i).unwrap();
            assert_eq!(b.line_state(at).unwrap().before.fans[2], Some(expected));
        }
    }
    options.job.auxiliary_fan.as_mut().unwrap().off_layers = 2;
    let c = preview(&s, options, spec);
    verified(&c);
    assert_eq!(c.cooling.controls[1].auxiliary_percent, Some(0));
    assert_eq!(c.cooling.controls[2].auxiliary_percent, Some(70));
    let bad = preview(&s, options, vendor(START, "M106 P2 S7", STOP));
    assert!(
        bad.checks()
            .unwrap()
            .issues
            .iter()
            .any(|e| e.message.contains("Auxiliary fan"))
    );
    let marlin = preview(&s, options, Procedures::default());
    verified(&marlin);
    assert_eq!(marlin.job.fingerprint(), c.job.fingerprint());
    assert!(marlin.gcode.as_str().contains("M106 P2 S178"));
    options.job.firmware.auxiliary_fan_p2 = false;
    let blocked = preview(&s, options, Procedures::default());
    assert!(
        blocked
            .gcode
            .diagnostics
            .iter()
            .any(|e| e.contains("Auxiliary cooling"))
    );
    assert!(blocked.gcode.as_str().is_empty());
}
