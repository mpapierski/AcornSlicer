//! Small synthetic procedures keep the failure cases independent of a
//! locally installed Bambu Studio release.
use mesh::{Mesh, Plate};
use slicer::{
    Planning, Report, Sequence, Slicer, Speed,
    procedures::{FirmwarePolicy, Procedure, Procedures},
    replay::X1cRequirements,
};
use std::sync::atomic::AtomicBool;

#[path = "studio/prints.rs"]
#[allow(dead_code)]
mod prints;

const START: &str = "M220 S100
M221 S100
G29.1 Z0
M190 S55
M1002 judge_flag g29_before_print_flag
M622 J1
G29 A X{first_layer_print_min[0]} Y{first_layer_print_min[1]} I{first_layer_print_size[0]} J{first_layer_print_size[1]}
M623
M1002 judge_flag g29_before_print_flag
M622 J0
G28
M623
G29.1 Z-0.04
T0
M1002 judge_flag extrude_cali_flag
M622 J1
M1002 judge_last_extrude_cali_success
M622 J0
M109 S210
M623
M623
M109 S210
G90
M83
G1 X239 Y12 Z0.2";
const LAYER: &str = "M73 L{layer_num+1}\nM991 S0 P{layer_num}";
const END: &str = "G1 Z{max_layer_z + 0.5}
G1 X65 Y245
M104 S0
M140 S0
M106 S0
M106 P2 S0
M106 P3 S0
M1002 judge_flag timelapse_record_flag
M622 J1
M991 S0 P-1
M623";

fn procedures(start: &str, layer: &str, end: &str) -> Procedures {
    let mut p = Procedures {
        policy: FirmwarePolicy::X1Carbon { time_lapse: false },
        x1c: Some(X1cRequirements { textured_pei: true }),
        ..Default::default()
    };
    for (name, source) in [
        ("machine_start_gcode", start),
        ("filament_start_gcode", "; start"),
        ("layer_change_gcode", layer),
        ("filament_end_gcode", "; end"),
        ("machine_end_gcode", end),
    ] {
        p.hooks.push(Procedure::new(name, "Test", source));
    }
    p
}

fn block() -> Plate {
    let mut p = Plate::new([256.; 2]);
    p.add("block", Mesh::cuboid([0.; 3], [20., 16., 1.])).unwrap();
    p
}

fn run(s: &Slicer, plate: &Plate, settings: Planning, spec: Procedures) -> Report {
    let plan = s
        .plan_with(
            plate,
            Default::default(),
            Default::default(),
            &Default::default(),
            settings,
        )
        .with_procedures(spec)
        .with_replay();
    s.slice(plan, &AtomicBool::new(false)).unwrap()
}

fn valid(report: &Report) {
    let a = report.x1c_audit().unwrap();
    assert_eq!((a.startup_cases, a.shutdown_cases), (8, 2));
    assert_eq!(
        a.layers,
        report
            .run
            .output(&report.plan.procedures.as_ref().unwrap().facts)
            .unwrap()
            .runs
            .len()
    );
    let checks = report.checks().unwrap();
    assert!(!checks.blocked);
    assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
}

#[test]
fn display_tracks_model_time_independently_of_layer_hooks_and_filament_mapping() {
    let s = Slicer::default();
    let plate = block();
    let preview = |options| run(&s, &plate, options, procedures(START, LAYER, END));
    let mut options = Planning::default();
    let base = preview(options);
    valid(&base);
    let updates = base.x1c_progress().unwrap();
    let code = &base.gcode;
    let seconds = base.run.output(&base.plan.timing).unwrap().seconds();
    assert_eq!(updates[0].remaining_minutes, (seconds / 60.).ceil() as u64);
    assert_eq!(updates[0].percent, 0);
    assert_eq!(
        updates.last().unwrap().before_move,
        base.machine.print.moves.len()
    );
    assert!(updates.windows(2).all(|w| {
        let [a, b] = [w[0], w[1]];
        a.before_move < b.before_move
            && a.percent < 100
            && a.remaining_minutes > 0
            && a.percent <= b.percent
            && a.remaining_minutes >= b.remaining_minutes
            && (a.percent, a.remaining_minutes) != (b.percent, b.remaining_minutes)
    }));
    assert!(updates.len() > base.layer_times.len());
    assert_eq!(base.checks().unwrap().checked_progress, updates.len());
    assert_eq!(code.as_str().matches("\nM73 P").count(), updates.len());
    assert_eq!(
        code.as_str().matches("\nM73 L").count(),
        base.layer_times.len()
    );
    assert!(code.as_str().ends_with("M623\nM73 P100 R0\n"));
    for (i, update) in updates.iter().enumerate() {
        let line = code.line_for_progress(i).unwrap();
        assert_eq!(code.progress_for_line(line), Some(i));
        assert_eq!(code.move_for_line(line), None);
        assert_eq!(code.event_for_line(line), None);
        assert_eq!(code.procedure_for_line(line), None);
        assert_eq!(
            code.line(line).unwrap(),
            format!("M73 P{} R{}", update.percent, update.remaining_minutes)
        );
        assert!(matches!(
            base.instruction(line),
            Some(slicer::replay::Instruction::Progress)
        ));
    }

    options.machine.extrusion.filament_diameter_nm = 2_850_000;
    let wider = preview(options);
    valid(&wider);
    assert_eq!(wider.x1c_progress().unwrap(), updates);
    assert_eq!(
        wider
            .run
            .stats(&wider.plan.composition.as_ref().unwrap().progress.node)
            .reused,
        1
    );
    assert_ne!(base.gcode.fingerprint(), wider.gcode.fingerprint());

    options.job.slowdown.min_layer_ms = 120_000;
    options.job.slowdown.min_print_mm_s = Some(Speed::new(15));
    let slow = preview(options);
    valid(&slow);
    assert_eq!(
        slow.run
            .stats(&slow.plan.composition.as_ref().unwrap().progress.node)
            .computed,
        1
    );
    assert_eq!(slow.run.stats(&slow.plan.print.node).computed, 0);
    assert!(slow.x1c_progress().unwrap()[0].remaining_minutes > updates[0].remaining_minutes);
}

#[test]
fn leveling_encloses_models_despite_contact_compensation_and_sequential_order() {
    let s = Slicer::default();
    let mut plate = block();
    let mut settings = Planning {
        elephant_foot_um: 150,
        ..Default::default()
    };
    let spec = procedures(START, LAYER, END);
    let initial = run(&s, &plate, settings, spec.clone());
    valid(&initial);
    assert!(initial.gcode.as_str().contains("G29 A X118 Y120 I20 J16\n"));
    let facts = initial
        .run
        .output(&initial.plan.procedures.as_ref().unwrap().facts)
        .unwrap();
    assert_eq!(
        facts.first_bounds_um,
        Some([[118_150, 120_150], [137_850, 135_850]])
    );

    let id = plate.objects()[0].id;
    let other = plate.duplicate(id).unwrap();
    plate.get_mut(id).unwrap().offset = [55., 100., 0.];
    plate.get_mut(other).unwrap().offset = [150., 120., 0.];
    settings.job.firmware.origin_um = [-5_000, -10_000];
    for sequence in [Sequence::ByLayer, Sequence::ByObject] {
        settings.sequence = sequence;
        let r = run(&s, &plate, settings, spec.clone());
        valid(&r);
        assert!(r.gcode.as_str().contains("G29 A X50 Y90 I115 J36\n"));
        // The rectangle has to reach every object, also those that are printed later.
        let facts = r.run.output(&r.plan.procedures.as_ref().unwrap().facts).unwrap();
        let [min, max] = facts.first_path_um.unwrap();
        assert!(min[0] < 51_000 && max[0] > 164_000, "{sequence:?} · {min:?} {max:?}");
        assert_eq!(r.run.stats(&r.plan.branches[0].perimeters.node).computed, 0);
    }
    plate.set_visible(other, false);
    let hidden = run(&s, &plate, settings, spec);
    valid(&hidden);
    assert!(hidden.gcode.as_str().contains("G29 A X50 Y90 I20 J16\n"));
}

#[test]
fn x1c_contract_rejects_bad_conditionals_bounds_trim_notifications_and_park() {
    let s = Slicer::default();
    let plate = block();
    let preview = |spec| run(&s, &plate, Planning::default(), spec);
    let good = preview(procedures(START, LAYER, END));
    valid(&good);
    let changed = |a: &str, b: &str| procedures(&START.replace(a, b), LAYER, END);
    for (spec, reason) in [
        // The linear interpreter sees the nested wait, even when the real
        // branch could skip it. The same applies to the shutdown fan.
        (changed("M109 S210\nG90", "G90"), "temperature waits"),
        (changed("M622 J0\nG28", "M622 J1\nG28"), "homing alternative"),
        (
            changed("I{first_layer_print_size[0]}", "I19.7"),
            "leveling rectangle",
        ),
        (changed("G29.1 Z-0.04", "G29.1 Z0.04"), "trim"),
        (changed("M221 S100", "M221 S125"), "override"),
        (changed("M221 S100", "M221 S100\nM221 S\nM221 Z0"), "endstop"),
        (changed("M622 J0\nM109", "M622 J2\nM109"), "Expected M622"),
        (changed("M623\nM623", "M623"), "Unclosed"),
        (
            procedures(START, LAYER, &format!("{END}\nM73 P100 R0")),
            "Unexpected progress",
        ),
        (
            changed("M622 J0\nM109", "M622 J0\nG92 X0\nM109"),
            "purge handoff",
        ),
        (
            procedures(START, "M73 L{layer_num+1}\nM991 S0 P{layer_num+1}", END),
            "notification pair",
        ),
        (
            procedures(START, LAYER, &END.replace("G1 Z", "G1 X10 Z")),
            "lift clear",
        ),
        (
            procedures(START, LAYER, &END.replace("{max_layer_z + 0.5}", "275")),
            "lift clear",
        ),
        (
            procedures(
                START,
                LAYER,
                &END.replace("M106 P3 S0\n", "")
                    .replace("M622 J1", "M622 J1\nM106 P3 S0"),
            ),
            "fan or heater",
        ),
    ] {
        let r = preview(spec);
        let audit = r.x1c_audit().unwrap();
        assert!(
            audit.issues.iter().any(|i| i.message.contains(reason)),
            "{reason} · {:?}",
            audit.issues
        );
        assert!(r.checks().unwrap().errors() > 0);
        assert_eq!(r.run.stats(&r.plan.print.node).computed, 0);
        for issue in &audit.issues {
            assert!(
                r.procedure_source(issue.line).is_some(),
                "{reason}: {issue:?} {:?}",
                r.gcode.line(issue.line)
            );
        }
    }
    let comment = preview(procedures(START, LAYER, &format!("{END}\n; changed comment")));
    valid(&comment);
    let replay = comment.plan.replay.as_ref().unwrap();
    assert_eq!(comment.run.stats(&replay.x1c.as_ref().unwrap().node).reused, 1);
    assert_eq!(comment.run.stats(&replay.flow.node).reused, 1);
    let mut plain = procedures(&START.replace("G29.1 Z-0.04", ""), LAYER, END);
    plain.x1c.as_mut().unwrap().textured_pei = false;
    valid(&preview(plain));
}

fn dynamics() -> Planning {
    let mut p = Planning {
        support_check: Some(Default::default()),
        ..Planning::default()
    };
    p.profile.controller = Some(slicer::ControllerLimits {
        axes: p.profile.axes,
        e_velocity_mm_s: 30,
        e_acceleration_mm_s2: 5000,
        print_mm_s2: 20000,
        retract_mm_s2: 5000,
        jerk_hundredths: [900, 900, 300, 250],
    });
    p.acceleration = slicer::AccelerationSettings {
        default: 10000,
        first: 500,
        outer: 5000,
        inner: 0,
        top: 2000,
        sparse: 7000,
        travel: 9500,
        first_travel: 6000,
        short_travel: 250,
    };
    p
}

#[test]
fn acceleration_by_feature_and_xy_transfer_matches_emitted_modal_state() {
    use slicer::{Fill, MoveKind, Travel};
    let mut plate = Plate::new([256.; 2]);
    plate.add("tall", Mesh::cuboid([0.; 3], [20., 16., 3.])).unwrap();
    let s = Slicer::default();
    for travel in [Travel::Direct, Travel::Lift] {
        let p = Planning { travel, ..dynamics() };
        let r = run(&s, &plate, p, procedures(START, LAYER, END));
        valid(&r);
        let audit = r.controller_audit().unwrap();
        assert_eq!(audit.setup_commands, 4);
        assert!(audit.transitions > 0);
        assert_eq!(audit.moves, r.machine.print.moves.len());
        let plan = r.run.output(&r.plan.acceleration.as_ref().unwrap().plan).unwrap();
        let mut counts = [0usize; 5];
        for (i, (from, m)) in r.machine.print.segments().enumerate() {
            let rate = plan.mm_s2[i];
            let line = r.gcode.line_for_move(i).unwrap();
            let state = r.line_state(line).unwrap().before;
            assert_eq!(state.controller.print, Some(rate));
            assert_eq!(state.controller.travel, Some(rate));
            assert_eq!(state.controller.retract, Some(5000));
            let expected = match m.kind {
                MoveKind::Travel if m.layer.0 == 0 => 6000,
                MoveKind::Travel => {
                    if rate == 250 {
                        counts[0] += 1;
                    }
                    assert!([9500, 250, 2000].contains(&rate));
                    if from[..2] == m.to[..2] {
                        assert!(r.machine.limits[i].acceleration_mm_s2 <= 150.);
                    }
                    continue;
                }
                _ if m.layer.0 == 0 => 500,
                MoveKind::Wall { depth: 0 } => {
                    counts[1] += 1;
                    5000
                }
                MoveKind::Line(Fill::Sparse) => {
                    counts[2] += 1;
                    7000
                }
                MoveKind::Line(Fill::Top) if m.layer.0 == 14 => {
                    counts[3] += 1;
                    2000
                }
                MoveKind::Line(Fill::Top) => {
                    counts[4] += 1;
                    10000
                }
                _ => 10000,
            };
            assert_eq!(rate, expected);
            assert!(r.machine.limits[i].acceleration_mm_s2 <= f64::from(rate));
        }
        assert!(counts.into_iter().all(|n| n > 0), "{counts:?}");
    }
}

#[test]
fn changing_role_acceleration_reuses_geometry_and_recomputes_only_affected_outputs() {
    let s = Slicer::default();
    let plate = block();
    let slice = |settings| run(&s, &plate, settings, procedures(START, LAYER, END));
    let p = dynamics();
    let a = slice(p);
    valid(&a);
    let mut slow = p;
    slow.acceleration.outer = 50;
    let b = slice(slow);
    valid(&b);
    let branch = b.plan.acceleration.as_ref().unwrap();
    assert_eq!(b.run.stats(&branch.exposed.node).reused, 1);
    assert_eq!(b.run.stats(&branch.plan.node).computed, 1);
    for node in [
        &b.plan.print.node,
        &b.plan.speed.node,
        &b.plan.extrusion.node,
        &b.plan.commands.node,
        &b.plan.composition.as_ref().unwrap().viewer.as_ref().unwrap().node,
        &b.plan.job.node,
    ] {
        assert_eq!(b.run.stats(node).reused, 1, "{}", node.name);
    }
    assert!(a.run.value.seconds() < b.run.value.seconds());
    assert_ne!(a.gcode.fingerprint(), b.gcode.fingerprint());
    assert_eq!(a.run.value.filament_mm, b.run.value.filament_mm);
    let restored = slice(p);
    assert_eq!(restored.run.stats(&restored.plan.gcode.node).reused, 1);
    let mut no_sparse = p;
    no_sparse.acceleration.sparse = 99;
    let unused = slice(no_sparse);
    assert_eq!(unused.run.stats(&unused.plan.limits.node).reused, 1);
    assert_eq!(unused.run.stats(&unused.plan.gcode.node).reused, 1);
}

#[test]
fn unsafe_machine_overrides_cannot_produce_a_listing() {
    let s = Slicer::default();
    let mut p = dynamics();
    let slice = |o| run(&s, &block(), o, procedures(START, LAYER, END));
    p.profile.axes.velocity_mm_s[1] += 1;
    let mut retraction = dynamics();
    retraction.machine.retraction.speed_mm_s = 31;
    let mut disabled = dynamics();
    disabled.acceleration.default = 0;
    for o in [p, retraction, disabled] {
        let r = slice(o);
        assert!(r.gcode.as_str().is_empty());
        assert!(r.checks().unwrap().blocked);
        assert!(r.checked_x1c_preview().is_err());
        assert!(!r.gcode.diagnostics.is_empty());
    }
    let mut capped = dynamics();
    capped.acceleration.first = 80000;
    let r = slice(capped);
    valid(&r);
    assert!(r.gcode.as_str().contains("M204 S20000\n"));
    assert!(!r.gcode.as_str().contains("M204 S80000"));
}

#[test]
fn viewer_annotations_follow_deposited_planes_and_preserve_move_indices() {
    use slicer::MoveKind;
    let s = Slicer::default();
    let mut p = dynamics();
    p.travel = slicer::Travel::Lift;
    p.acceleration.top = 0;
    let mut r = run(&s, &block(), p, procedures(START, LAYER, END));
    valid(&r);
    let without_checks = Planning {
        support_check: None,
        ..p
    };
    let unchecked = run(&s, &block(), without_checks, procedures(START, LAYER, END));
    assert!(
        unchecked
            .checked_x1c_preview()
            .unwrap_err()
            .contains("shell and layer support checks")
    );
    let text = r.checked_x1c_preview().unwrap();
    let tags = r.x1c_viewer_tags().unwrap();
    assert_eq!((tags.layers, tags.max_z_um), (5, 1000));
    assert_eq!(text.matches("; CHANGE_LAYER\n").count(), tags.layers);
    assert_eq!(text.matches("; LINE_WIDTH: ").count(), tags.widths);
    assert_eq!(text.matches("; FEATURE: ").count(), tags.features + 2);
    assert!(text.contains("; FEATURE: Top surface\n"));
    assert!(text.contains("; FEATURE: Internal solid infill\n"));
    let mut z = 0;
    let mut height = 0;
    let mut width = 0;
    let um = |s: &str| (s.parse::<f64>().unwrap() * 1000.).round() as i64;
    let mut moves = 0;
    for (n, line) in text.lines().enumerate() {
        if let Some(v) = line.strip_prefix("; Z_HEIGHT: ") {
            z = um(v);
        }
        if let Some(v) = line.strip_prefix("; LAYER_HEIGHT: ") {
            height = um(v);
        }
        if let Some(v) = line.strip_prefix("; LINE_WIDTH: ") {
            width = um(v);
        }
        if r.gcode.line_for_move(moves) == Some(n) {
            assert_eq!(r.gcode.move_for_line(n), Some(moves));
            let m = &r.machine.print.moves[moves];
            if m.kind != MoveKind::Travel {
                assert_eq!((z, height, width), (m.to[2], i64::from(m.height_um), m.width_um));
            }
            moves += 1;
        }
    }
    assert_eq!(moves, r.machine.print.moves.len());
    r.open_contours = 1;
    assert!(r.checked_x1c_preview().is_err());
    r.open_contours = 0;
    r.truncated = true;
    assert!(r.checked_x1c_preview().is_err());
    let missing = run(&s, &block(), Planning::default(), procedures(START, LAYER, END));
    assert!(missing.checked_x1c_preview().is_err());
    r.truncated = false;
    r.gcode = missing.gcode.clone();
    assert!(
        r.checked_x1c_preview()
            .unwrap_err()
            .contains("changed after replay")
    );
    let failed = run(
        &s,
        &block(),
        p,
        procedures(START, LAYER, &END.replace("M104 S0", "M104 S1")),
    );
    assert!(failed.checked_x1c_preview().is_err());
}

/// Studio's paths say how much of each wall is over air. The preview needs all of them checked, or it
/// would compare no walls with no walls.
#[test]
fn a_preview_needs_every_wall_over_air_checked() {
    use pipeline::{Artifact, Port};
    use slicer::replay::FlowAudit;
    let mut part = Mesh::new();
    let corners = |half: f32, z: f32| [[half, half, z], [-half, half, z], [-half, -half, z], [half, -half, z]];
    let (bottom, top) = (corners(5., 0.), corners(6.5, 3.));
    for i in 0..4 {
        let j = (i + 1) % 4;
        part.push_triangle(bottom[i], bottom[j], top[j]);
        part.push_triangle(bottom[i], top[j], top[i]);
    }
    for [a, b, c] in [[0, 1, 2], [0, 2, 3]] {
        part.push_triangle(top[a], top[b], top[c]);
        part.push_triangle(bottom[a], bottom[c], bottom[b]);
    }
    let mut plate = Plate::new([256.; 2]);
    plate.add("wider", part).unwrap();
    let s = Slicer::default();
    let settings = Planning { support_check: Some(Default::default()), ..prints::x1_carbon() };
    let plan = || {
        prints::plan_for_x1_carbon(&s, &plate, prints::standard(), 0.2, settings)
            .with_procedures(procedures(START, LAYER, END))
            .with_replay()
    };
    let cancel = AtomicBool::new(false);
    let gate = |plan: slicer::Plan| {
        let gate = plan.x1c_preview_gate().unwrap();
        (*s.engine.evaluate(&gate, &cancel).unwrap().value).clone()
    };
    assert_eq!(gate(plan()), Ok(()));
    let report = s.slice(plan(), &cancel).unwrap();
    valid(&report);
    report.checked_x1c_preview().unwrap();
    let flow = report.flow_audit().unwrap();
    assert!(flow.overhang_walls > 50);
    for overhang_walls in [0, flow.overhang_walls - 1] {
        let mut plan = plan();
        let audit = FlowAudit { overhang_walls, issues: Vec::new(), ..*flow };
        plan.replay.as_mut().unwrap().flow = Port::source("Fewer walls checked", Artifact::new(audit));
        assert_eq!(gate(plan), Err("Incomplete X1C preview checks".into()));
    }
}

#[test]
fn nozzle_offset_only_changes_machine_motion_and_approach() {
    let slicer = Slicer::default();
    let plate = block();
    let spec = procedures(START, LAYER, END);
    let mut settings = Planning::default();
    settings.job.firmware.origin_um = [-1000, 3000];
    let a = run(&slicer, &plate, settings, spec.clone());
    settings.job.firmware.tool_offset_um = [-250, 2000];
    let b = run(&slicer, &plate, settings, spec);
    valid(&a);
    valid(&b);
    assert_eq!(a.job.fingerprint(), b.job.fingerprint());
    assert_eq!(a.machine.print.fingerprint(), b.machine.print.fingerprint());
    assert_eq!(
        b.run
            .stats(&b.plan.procedures.as_ref().unwrap().facts.node)
            .reused,
        1
    );
    assert_eq!(a.plate_layout(), b.plate_layout());
    for r in [&a, &b] {
        assert!(r.gcode.as_str().contains("G29 A X117 Y123 I20 J16\n"));
        assert!(r.gcode.as_str().contains("G1 X239 Y12 Z0.2\n"));
        assert!(r.gcode.as_str().contains("G1 X65 Y245\n"));
    }
    let machine = |p: [i64; 3]| {
        format!(
            "X{:.3} Y{:.3}",
            (p[0] - 750) as f64 / 1000.,
            (p[1] + 1000) as f64 / 1000.
        )
    };
    let start = machine(b.machine.print.start.unwrap());
    assert!(b.gcode.as_str().contains(&format!("G1 {start} F")));
    for (i, m) in b.machine.print.moves.iter().enumerate() {
        let line = b.gcode.line(b.gcode.line_for_move(i).unwrap()).unwrap();
        assert!(line.contains(&machine(m.to)), "{line}");
    }
}

#[test]
fn cold_layout_requests_only_contact_regions_even_with_empty_schedules() {
    let engine = Slicer::default();
    let mut plate = block();
    let empty = plate.add("thin", Mesh::cuboid([0.; 3], [3., 3., 0.01])).unwrap();
    let build = |plate: &Plate| {
        engine
            .plan_with(
                plate,
                Default::default(),
                Default::default(),
                &Default::default(),
                dynamics(),
            )
            .with_procedures(procedures(START, LAYER, END))
    };
    let plan = build(&plate);
    let cancel = AtomicBool::new(false);
    let layout = plan.composition.as_ref().unwrap().layout.as_ref().unwrap();
    let run = engine.engine.evaluate(layout, &cancel).unwrap();
    assert_eq!(run.value.contacts.len(), 1);
    assert_eq!(run.value.missing, [empty]);
    for b in &plan.branches {
        assert_eq!(run.stats(&b.regions.node).logical, usize::from(b.id != empty));
        for n in [
            &b.perimeters.node,
            &b.infill.node,
            &b.order.node,
            &plan.plate.node,
            &plan.print.node,
        ] {
            assert_eq!(run.stats(n).logical, 0, "{}", n.name);
        }
    }
    let id = plate.objects()[0].id;
    plate.get_mut(id).unwrap().offset[0] += 5.;
    let moved = build(&plate);
    let after = engine
        .engine
        .evaluate(
            moved.composition.as_ref().unwrap().layout.as_ref().unwrap(),
            &cancel,
        )
        .unwrap();
    assert_eq!(
        after.value.contacts[0].min[0],
        run.value.contacts[0].min[0] + 5000
    );
    assert_eq!(after.stats(&moved.branches[0].regions.node).reused, 1);
}

#[test]
fn local_exposure_survives_placement_routing_and_other_object_edits() {
    use slicer::{Density, Fill, MoveKind, Overrides, Travel};
    let engine = Slicer::default();
    let mut plate = block();
    let id = plate
        .add("second", Mesh::cuboid([0.; 3], [13., 14., 4.]))
        .unwrap();
    plate.arrange();
    let mut p = dynamics();
    let eval = |plate: &Plate, settings, overrides: &std::collections::HashMap<_, _>| {
        let plan = engine.plan_with(plate, Default::default(), Default::default(), overrides, settings);
        engine.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let mut overrides = std::collections::HashMap::new();
    let before = eval(&plate, p, &overrides);
    plate.get_mut(id).unwrap().offset[0] += 5.;
    let moved = eval(&plate, p, &overrides);
    let exposures = |r: &Report| {
        r.run
            .output(&r.plan.acceleration.as_ref().unwrap().exposed)
            .unwrap()
            .fingerprint()
    };
    assert_eq!(exposures(&before), exposures(&moved));
    for b in &moved.plan.branches {
        let stats = moved.run.stats(&b.exposed_tops.as_ref().unwrap().node);
        assert!(stats.logical > 0);
        assert_eq!(stats.computed, 0);
    }
    p.travel = Travel::Lift;
    p.sequence = Sequence::ByObject;
    p.routing = slicer::Routing::Scanlines;
    let rerouted = eval(&plate, p, &overrides);
    for b in &rerouted.plan.branches {
        assert_eq!(
            rerouted
                .run
                .stats(&b.exposed_tops.as_ref().unwrap().node)
                .computed,
            0
        );
    }
    let indices = rerouted
        .run
        .output(&rerouted.plan.acceleration.as_ref().unwrap().exposed)
        .unwrap();
    assert!(!indices.is_empty());
    for (i, m) in rerouted.machine.print.moves.iter().enumerate() {
        let expected =
            m.kind == MoveKind::Line(Fill::Top) && m.layer.0 == if m.object == id { 19 } else { 4 };
        assert_eq!(indices.binary_search(&i).is_ok(), expected);
    }
    overrides.insert(
        id,
        Overrides {
            density: Density::new(30),
            ..Default::default()
        },
    );
    let edited = eval(&plate, p, &overrides);
    let a = &edited.plan.branches[0];
    for n in [
        &a.order.node,
        &a.infill.node,
        &a.exposed_tops.as_ref().unwrap().node,
    ] {
        assert_eq!(edited.run.stats(n).computed, 0);
    }
    let restored = eval(&plate, p, &Default::default());
    assert!(restored.run.stage_stats().all(|s| s.computed == 0));
}

#[test]
fn settings_and_cached_replay_projections_are_visible_to_headless_callers() {
    use slicer::{LayerId, OptionKey::*};
    let engine = Slicer::default();
    let plate = block();
    let mut p = dynamics();
    p.bridges.enabled = true;
    p.widths.first_um = Some(500);
    p.bead_shape = slicer::BeadShape::Rounded;
    let build = |p| run(&engine, &plate, p, procedures(START, LAYER, END));
    let first = build(p);
    let b = &first.plan.branches[0];
    let bridges = b.bridges.as_ref().unwrap();
    let settings = first
        .plan
        .setting_inputs(&bridges.candidates.node, LayerId(0));
    assert_eq!(
        settings.numeric,
        [
            Infill,
            SolidWidth,
            Walls,
            OuterWidth,
            InnerWidth,
            LayerHeight
        ]
    );
    assert!(settings.bead);
    let inputs = |node| first.plan.setting_inputs(node, LayerId(1)).numeric;
    assert_eq!(
        inputs(&bridges.guide_lines.node),
        [Infill, SparseWidth, LayerHeight]
    );
    assert_eq!(
        inputs(&bridges.areas.node),
        [BridgeAngle, BridgeFlow, LayerHeight]
    );
    assert_eq!(inputs(&bridges.proposed.node), [BridgeFlow]);
    assert_eq!(inputs(&bridges.air_draft.node), [SolidWidth, LayerHeight]);
    assert_eq!(
        first.plan.setting_inputs(&b.infill.node, LayerId(0)).numeric,
        [Infill, FirstWidth, FirstLayerHeight]
    );
    assert_eq!(
        first.plan.setting_inputs(&b.infill.node, LayerId(1)).numeric,
        [Infill, SparseWidth, LayerHeight]
    );
    for node in [
        &first.plan.extrusion.node,
        &first.plan.replay.as_ref().unwrap().flow.node,
    ] {
        let inputs = first.plan.setting_inputs(node, LayerId(1));
        assert!(inputs.bead);
        assert!(inputs.numeric.contains(&BridgeFlow));
    }
    let warm = build(p);
    let replay = warm.plan.replay.as_ref().unwrap();
    let words = warm.controller_words().unwrap();
    assert_eq!(
        words.setup_count(),
        warm.controller_audit().unwrap().setup_commands
    );
    assert_eq!(words.change_count(), warm.controller_audit().unwrap().transitions);
    assert_eq!(words.unexpected_count(), 0);
    let lines = warm.hook_lines().unwrap();
    assert!(lines.line_count() > lines.fixed.len());
    for n in [
        &replay.controller_words.as_ref().unwrap().node,
        &replay.hook_lines.as_ref().unwrap().node,
    ] {
        assert_eq!(warm.run.stats(n).reused, 1);
    }
    p.widths.sparse_um += 25;
    let wider = build(p);
    let next = wider.plan.branches[0].bridges.as_ref().unwrap();
    // This thin block has no internal bridge candidates. A different
    // sparse pitch changes the grid, but never reaches bridge expansion.
    assert_ne!(
        bridges.guide_lines.node.settings,
        next.guide_lines.node.settings
    );
    assert!(wider.run.stats(&next.guide_lines.node).computed > 0);
    assert_eq!(wider.run.stats(&next.candidates.node).computed, 0);
    assert_eq!(wider.run.stats(&next.areas.node).computed, 0);
}
