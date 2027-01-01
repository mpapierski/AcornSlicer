//! Small synthetic procedures keep the failure cases independent of a
//! locally installed Bambu Studio release.
use mesh::{Mesh, Plate};
use slicer::{
    Action, Planning, Report, Sequence, Slicer, Speed,
    procedures::{FirmwarePolicy, Procedure, Procedures},
    replay::X1cRequirements,
};
use std::collections::BTreeSet;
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
        policy: FirmwarePolicy::X1Carbon,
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

/// Names of the stages that ran.
fn ran(r: &Report) -> BTreeSet<&'static str> {
    r.run.events.values().filter(|e| e.action != Action::Reused).map(|e| e.node.name).collect()
}

/// With the limits of the controller, which Studio needs for the times, and with hops, without which
/// the nozzle would leave the purge line at its height.
fn settings() -> Planning {
    let mut p = prints::planning();
    p.hop.height_um = 400;
    p.machine.retraction.on_layer_change = true;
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
fn display_tracks_the_time_of_the_listing() {
    let s = Slicer::default();
    let plate = block();
    let preview = |options| run(&s, &plate, options, procedures(START, LAYER, END));
    let mut options = settings();
    let base = preview(options);
    valid(&base);
    let updates = base.x1c_progress().unwrap();
    let code = &base.gcode;
    let total = base.x1c_time().unwrap().seconds()[1];
    // `time_in_minutes()`: whole minutes, with half a second more.
    assert_eq!(updates[0].remaining_minutes, ((total + 0.5) / 60.) as u64);
    assert_eq!(updates[0].percent, 0);
    assert_eq!(
        updates.last().unwrap().before_move,
        base.machine.print.moves.len()
    );
    assert!(updates.array_windows().all(|[a, b]| {
        a.before_move <= b.before_move
            && a.percent < 100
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

    options.job.slowdown.min_layer_ms = 120_000;
    options.job.slowdown.min_print_mm_s = Some(Speed::new(15));
    let slow = preview(options);
    valid(&slow);
    assert!(ran(&slow).contains("Print time"));
    assert!(!ran(&slow).contains("Print order") && !ran(&slow).contains("Travel moves"));
    assert!(slow.x1c_progress().unwrap()[0].remaining_minutes > updates[0].remaining_minutes);
}

#[test]
fn leveling_encloses_models_despite_contact_compensation_and_sequential_order() {
    let s = Slicer::default();
    let mut plate = block();
    let mut settings = Planning { elephant_foot_um: 150, ..settings() };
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
    plate.get_mut(id).unwrap().offset = [55., 100.];
    plate.get_mut(other).unwrap().offset = [150., 120.];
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
        assert!(!ran(&r).contains("Classic walls"));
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
    let preview = |spec| run(&s, &plate, settings(), spec);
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

/// The last script of the printer knows how far the nozzle can still go up. Park lift is for
/// printers without such a script.
#[test]
fn the_lift_at_the_end_is_that_of_the_script() {
    use slicer::{OptionKey, WarningKind};
    let (s, plate) = (Slicer::default(), block());
    let mut options = settings();
    options.profile.build_height_um = 1500;
    assert!(options.job.lifecycle.park_lift_um > 500);
    let parks = |r: &Report| {
        let warnings = &r.machine.validation.warnings;
        assert!(warnings.iter().all(|w| w.kind == WarningKind::ParkOutside), "{warnings:?}");
        let reads = r.setting_inputs(&r.plan.validation.node, slicer::LayerId(0)).numeric;
        assert_eq!(reads.contains(&OptionKey::ParkLift), !warnings.is_empty());
        warnings.len()
    };
    let scripts = run(&s, &plate, options, procedures(START, LAYER, END));
    valid(&scripts);
    assert_eq!(parks(&scripts), 0);
    // The check of the script stays.
    let high = run(&s, &plate, options, procedures(START, LAYER, &END.replace("+ 0.5", "+ 1.5")));
    assert!(high.x1c_audit().unwrap().issues.iter().any(|issue| issue.message.contains("lift clear")));
    // Nobody looks at the script of another printer.
    let mut unknown = procedures(START, LAYER, END);
    unknown.x1c = None;
    assert_eq!(parks(&run(&s, &plate, options, unknown)), 1);
    // Without that script, and for a printer that has none, the nozzle goes up by Park lift.
    let mut without = procedures(START, LAYER, END);
    without.hooks.retain(|hook| &*hook.name != "machine_end_gcode");
    assert_eq!(parks(&run(&s, &plate, options, without)), 1);
    let mut generic = procedures(START, LAYER, END);
    generic.policy = FirmwarePolicy::Generic;
    assert_eq!(parks(&run(&s, &plate, options, generic)), 1);
}

/// The words of the window, for the reason and not for what follows from it.
#[test]
fn a_refused_plate_says_what_is_wrong_with_the_object() {
    let refused = |size: [f32; 3]| {
        let mut plate = Plate::new([256.; 2]);
        plate.add("bar", Mesh::cuboid([0.; 3], size)).unwrap();
        plate.arrange();
        let r = run(&Slicer::default(), &plate, settings(), procedures(START, LAYER, END));
        r.checked_x1c_preview().err()
    };
    assert_eq!(refused([20., 16., 1.]), None);
    let why = refused([300., 16., 1.]).unwrap();
    assert_eq!(why, "bar · larger than the printer in X, or outside of it. Move it, or make it smaller.");
}

#[test]
fn acceleration_by_feature_and_xy_transfer_matches_emitted_modal_state() {
    use slicer::{Fill, HopStrategy::*, MoveKind, Sequence::*};
    let mut plate = Plate::new([256.; 2]);
    let low = plate.add("low", Mesh::cuboid([0.; 3], [20., 16., 3.])).unwrap();
    plate.add("tall", Mesh::cuboid([0.; 3], [13., 14., 4.])).unwrap();
    // Its layers begin with an outer wall, far from the line before.
    plate.add("thin", Mesh::cuboid([0.; 3], [1.2, 14., 3.])).unwrap();
    plate.arrange();
    let s = Slicer::default();
    for (strategy, sequence) in [(Normal, ByLayer), (Auto, ByLayer), (Spiral, ByObject)] {
        let mut p = Planning { sequence, ..settings() };
        p.hop.strategy = strategy;
        let r = run(&s, &plate, p, procedures(START, LAYER, END));
        valid(&r);
        let audit = r.controller_audit().unwrap();
        assert_eq!(audit.setup_commands, 4);
        assert!(audit.transitions > 0);
        assert_eq!(audit.moves, r.machine.print.moves.len());
        let plan = r.run.output(r.plan.acceleration.as_ref().unwrap()).unwrap();
        let print = &r.machine.print;
        let mut counts = [0_usize; 7];
        // Where the line before ended, and its layer.
        let mut last = ([0; 3], 0);
        for (i, (from, m)) in print.segments().enumerate() {
            let rate = plan.mm_s2[i];
            let line = r.gcode.line_for_move(i).unwrap();
            let state = r.line_state(line).unwrap().before;
            assert_eq!(state.controller.print, Some(rate));
            assert_eq!(state.controller.travel, Some(rate));
            assert_eq!(state.controller.retract, Some(5000));
            let mut count = |feature: usize, expected: u32| {
                counts[feature] += 1;
                expected
            };
            let top = if m.object == low { 14 } else { 19 };
            let expected = match m.kind {
                MoveKind::Travel => {
                    if from[..2] == m.to[..2] {
                        assert!(r.machine.limits[i].acceleration_mm_s2 <= 150.);
                    }
                    let next = i + print.moves[i..].iter().position(|m| m.kind != MoveKind::Travel).unwrap();
                    let (to, next) = (print.moves[next - 1].to, &print.moves[next]);
                    let way = [0, 1].map(|axis| (to[axis] - last.0[axis]) as f64);
                    // Nearer than travels with a retraction.
                    let near = way[0].hypot(way[1]) < f64::from(p.machine.retraction.min_travel_um);
                    match next.kind {
                        // Until the nozzle goes down on another object, the layer is the one before.
                        _ if next.layer.0 == 0 && (last.1 == 0 || m.to[2] == to[2]) => 6000,
                        MoveKind::Wall { depth: 0 } if near => count(5, 250),
                        MoveKind::Wall { depth: 0 } => count(6, 9500),
                        _ => 9500,
                    }
                }
                _ if m.layer.0 == 0 => 500,
                MoveKind::Wall { depth: 0 } => count(0, 5000),
                MoveKind::Line(Fill::Sparse) => count(1, 7000),
                MoveKind::Line(Fill::Top) => {
                    assert_eq!(m.layer.0, top);
                    count(2, 2000)
                }
                MoveKind::Line(Fill::Solid) => count(3, 10000),
                _ => count(4, 10000),
            };
            assert_eq!(rate, expected, "{i}: {m:?}");
            assert!(r.machine.limits[i].acceleration_mm_s2 <= f64::from(rate));
            if m.kind != MoveKind::Travel {
                last = (m.to, m.layer.0);
            }
        }
        assert!(counts.into_iter().all(|n| n > 0), "{counts:?}");
    }
}

#[test]
fn changing_role_acceleration_reuses_geometry_and_recomputes_only_affected_outputs() {
    let s = Slicer::default();
    let plate = block();
    let slice = |settings| run(&s, &plate, settings, procedures(START, LAYER, END));
    let p = settings();
    let a = slice(p);
    valid(&a);
    let mut slow = p;
    slow.acceleration.outer = 50;
    let b = slice(slow);
    valid(&b);
    for stage in ["Classic walls", "Fills", "Print order", "Deposits", "Path speeds", "Extrusion"] {
        assert!(!ran(&b).contains(stage), "{stage}");
    }
    assert!(a.run.value.seconds() < b.run.value.seconds());
    assert!(a.x1c_time().unwrap().seconds()[1] < b.x1c_time().unwrap().seconds()[1]);
    assert_ne!(a.gcode.fingerprint(), b.gcode.fingerprint());
    assert_eq!(a.run.value.filament_mm, b.run.value.filament_mm);
    let restored = slice(p);
    assert!(ran(&restored).is_empty());
    // Of the five layers all are solid.
    let mut no_sparse = p;
    no_sparse.acceleration.sparse = 99;
    let unused = slice(no_sparse);
    assert_eq!(unused.run.stats(&unused.plan.limits.node).reused, 1);
    assert_eq!(unused.run.stats(&unused.plan.gcode.node).reused, 1);
}

#[test]
fn unsafe_machine_overrides_cannot_produce_a_listing() {
    let s = Slicer::default();
    let mut p = settings();
    let slice = |o| run(&s, &block(), o, procedures(START, LAYER, END));
    p.profile.axes.velocity_mm_s[1] += 1;
    let mut retraction = settings();
    retraction.machine.retraction.speed_mm_s = 31;
    let mut disabled = settings();
    disabled.acceleration.default = 0;
    for o in [p, retraction, disabled] {
        let r = slice(o);
        assert!(r.gcode.as_str().is_empty());
        assert!(r.checks().unwrap().blocked);
        assert!(r.checked_x1c_preview().is_err());
        assert!(!r.gcode.diagnostics.is_empty());
    }
    let mut capped = settings();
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
    let mut p = settings();
    p.acceleration.top = 0;
    let mut r = run(&s, &block(), p, procedures(START, LAYER, END));
    valid(&r);
    let text = r.checked_x1c_preview().unwrap();
    let tags = r.x1c_viewer_tags().unwrap();
    assert_eq!((tags.layers, tags.max_z_um), (5, 1000));
    assert_eq!(text.matches("; CHANGE_LAYER\n").count(), tags.layers);
    assert_eq!(text.matches("; LINE_WIDTH: ").count(), tags.widths);
    assert_eq!(text.matches("; FEATURE: ").count(), tags.features);
    // Around the procedures at the start and the end.
    assert_eq!(text.matches("; FEATURE: Custom\n").count(), 2);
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
    let missing = run(&s, &block(), prints::planning(), procedures(START, LAYER, END));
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
    let settings = prints::x1_carbon();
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
    let mut settings = settings();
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
    // A line leaves out what does not change.
    let reaches = |r: &Report, line: usize, to: [i64; 3], offset: [i64; 2]| {
        let text = r.gcode.line(line).unwrap();
        for (axis, letter) in ['X', 'Y'].into_iter().enumerate() {
            let word = text.split(' ').find_map(|word| word.strip_prefix(letter));
            if let Some(word) = word {
                let expected = (to[axis] + [-1000, 3000][axis] - offset[axis]) as f64 / 1000.;
                assert!((word.parse::<f64>().unwrap() - expected).abs() < 1.5e-3, "{text} {to:?}");
            }
        }
        text.contains(" X") && text.contains(" Y")
    };
    for (r, offset) in [(&a, [0, 0]), (&b, [-250, 2000])] {
        let moves = r.machine.print.moves.iter().enumerate();
        let both = moves.filter(|(i, m)| reaches(r, r.gcode.line_for_move(*i).unwrap(), m.to, offset));
        assert!(both.count() > r.machine.print.moves.len() / 2);
    }
}

#[test]
fn cold_layout_requests_only_contact_regions_even_with_empty_schedules() {
    let engine = Slicer::default();
    let mut plate = block();
    let empty = plate.add("thin", Mesh::cuboid([0.; 3], [3., 3., 0.01])).unwrap();
    let cancel = AtomicBool::new(false);
    let layout = |plate: &Plate| {
        let own = Default::default();
        let plan = engine.plan_with(plate, Default::default(), Default::default(), &own, settings());
        let plan = plan.with_procedures(procedures(START, LAYER, END));
        let layout = plan.composition.as_ref().unwrap().layout.as_ref().unwrap();
        engine.engine.evaluate(layout, &cancel).unwrap()
    };
    let run = layout(&plate);
    assert_eq!(run.value.contacts.len(), 1);
    assert_eq!(run.value.missing, [empty]);
    // No walls, no fills and no order, and other layers only for the repair near the bed.
    let names: BTreeSet<_> = run.events.values().map(|e| e.node.name).collect();
    let regions = ["Bottom repair", "Contours", "Island rings", "Islands", "Layer heights", "Regions"];
    assert_eq!(names, regions.into_iter().chain(["Plate layout", "Slice closing"]).collect());
    let others = run.events.iter().filter(|(run, _)| run.layer.is_some_and(|layer| layer.0 > 0));
    assert!(others.map(|(_, e)| e.node.name).all(|name| name == "Slice closing"));
    let id = plate.objects()[0].id;
    plate.get_mut(id).unwrap().offset[0] += 5.;
    let after = layout(&plate);
    assert_eq!(
        after.value.contacts[0].min[0],
        run.value.contacts[0].min[0] + 5000
    );
    let ran = after.events.values().filter(|e| e.action == Action::Computed);
    assert_eq!(ran.map(|e| e.node.name).collect::<Vec<_>>(), ["Plate layout"]);
}

#[test]
fn settings_and_cached_replay_projections_are_visible_to_headless_callers() {
    use slicer::{LayerId, OptionKey::*};
    let engine = Slicer::default();
    let plate = block();
    let mut p = settings();
    p.widths.first_um = Some(500);
    let build = |p| run(&engine, &plate, p, procedures(START, LAYER, END));
    let first = build(p);
    let names = |keys: &[slicer::OptionKey]| -> BTreeSet<_> {
        keys.iter().map(|key| format!("{key:?}")).collect()
    };
    let inputs = |name, layer| {
        let mut stages = first.plan.branches[0].stage_views();
        let stage = stages.find(|stage| stage.name == name).unwrap();
        names(&first.plan.setting_inputs(stage, LayerId(layer)).numeric)
    };
    // The first layer has widths and a height of its own, and the same walls for all else.
    let [lowest, others] = [0, 1].map(|layer| inputs("External walls", layer));
    assert_eq!(&lowest - &others, names(&[FirstWidth, FirstLayerHeight]));
    assert_eq!(&others - &lowest, names(&[OuterWidth, LayerHeight]));
    // Widths are in the flows of the areas.
    assert!(inputs("Fill groups", 1).is_superset(&names(&[Infill, SparseWidth, SolidWidth, TopWidth])));
    assert_eq!(inputs("Fills", 1), names(&[InfillDirection, SparsePattern]));
    let check = &first.plan.replay.as_ref().unwrap().flow.node;
    let check = first.plan.setting_inputs(check, LayerId(1)).numeric;
    assert!([BridgeFlow, BridgeSpeed, OverhangWallSpeed, MaxFlow].iter().all(|key| check.contains(key)));
    let warm = build(p);
    assert!(ran(&warm).is_empty());
    let words = warm.controller_words().unwrap();
    assert_eq!(
        words.setup_count(),
        warm.controller_audit().unwrap().setup_commands
    );
    assert_eq!(words.change_count(), warm.controller_audit().unwrap().transitions);
    assert_eq!(words.unexpected_count(), 0);
    let lines = warm.hook_lines().unwrap();
    assert!(lines.line_count() > lines.fixed.len());

    // This thin block is all solid, so nothing needs the width of sparse lines.
    p.widths.sparse_um += 25;
    assert!(ran(&build(p)).is_empty());
}
