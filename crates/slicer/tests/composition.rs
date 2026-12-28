//! A portable single-tool profile. No vendor files or installed app needed.
use mesh::{Mesh, Plate};
use slicer::{
    Action, Dialect, GcodeStyle, JobAction, JobPhase, Planning, Report, Sequence, Slicer, Speed,
    procedures::{FirmwarePolicy, HookKind::*, Invocation, Procedure, Procedures},
};
use std::sync::atomic::AtomicBool;

/// What Studio writes for the printer between the filament's procedure and the first layer.
const BEFORE_LAYERS: &str = ";VT0 H-1\nG90\nG21\nM83 ; use relative distances for extrusion\n\
    M981 S1 P20000 ;open spaghetti detector\n";
/// And between the last path and the procedure for the end of the filament.
const AFTER_LAYERS: &str = "; close powerlost recovery\nM1003 S0\nM106 S0\n\
    M981 S0 P20000 ; close spaghetti detector\n; FEATURE: Custom\n; MACHINE_END_GCODE_START\n";

fn plate() -> Plate {
    let mut p = Plate::default();
    let a = p.add("first", Mesh::cuboid([0.; 3], [8., 8., 0.6])).unwrap();
    p.duplicate(a).unwrap();
    p
}

fn procedures(time_lapse: bool) -> Procedures {
    let mut p = Procedures {
        policy: FirmwarePolicy::X1Carbon { time_lapse },
        ..Default::default()
    };
    p.variables.scalar("start", "G28\nM109 S215", "Test");
    // Deliberately use a different order than the execution schedule.
    for (name, body) in [
        ("machine_end_gcode", "; stop\nM84"),
        ("machine_pause_gcode", "{unknown_pause_input}"),
        ("change_filament_gcode", "UNSCHEDULED RELOAD"),
        ("time_lapse_gcode", "; photo {layer_num+1} Z{layer_z}"),
        ("filament_end_gcode", "; unload"),
        ("machine_start_gcode", "; µ start\r\n{start}\r\nG91\nM82"),
        (
            "layer_change_gcode",
            "; layer {layer_num+1} of {total_layer_count}\nM73 L{layer_num+1}\n",
        ),
        ("filament_start_gcode", "; load\n"),
    ] {
        let mut h = Procedure::new(name, "Test", body);
        if name == "change_filament_gcode" {
            h.invocation = Invocation::SampleReload(Default::default());
        }
        p.hooks.push(h);
    }
    p
}

fn edit(p: &mut Procedures, name: &str, body: &str) {
    p.hooks
        .iter_mut()
        .find(|h| h.name.as_ref() == name)
        .unwrap()
        .source = body.into();
}

fn preview(s: &Slicer, plate: &Plate, options: Planning, p: Procedures) -> Report {
    let plan = s
        .plan_with(
            plate,
            Default::default(),
            Default::default(),
            &Default::default(),
            options,
        )
        .with_procedures(p);
    s.slice(plan, &AtomicBool::new(false)).unwrap()
}

fn computed(r: &Report) -> Vec<&'static str> {
    let mut names: Vec<_> = r
        .run
        .events
        .values()
        .filter(|e| e.action == Action::Computed)
        .map(|e| e.node.name)
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn calls_follow_real_runs_and_their_sources_in_both_print_orders() {
    let s = Slicer::default();
    for sequence in [Sequence::ByLayer, Sequence::ByObject] {
        let mut o = Planning {
            sequence,
            ..Default::default()
        };
        o.job.thermal.first_nozzle_c = 215;
        o.job.thermal.nozzle_c = 205;
        o.job.slowdown.min_layer_ms = 25_000;
        o.job.slowdown.min_print_mm_s = Some(Speed::new(100));
        o.job.firmware.origin_um = [-100_000, -101_000];
        let r = preview(&s, &plate(), o, procedures(true));
        let code = &r.gcode;
        let text = code.as_str();
        assert!(code.diagnostics.is_empty(), "{:?}", code.diagnostics);
        let start = "; µ start\nG28\nM109 S215\nG91\nM82\n; MACHINE_START_GCODE_END\n; load\n";
        assert!(text.contains(&format!("{start}{BEFORE_LAYERS}")));
        assert!(text.ends_with(&format!("\n{AFTER_LAYERS}; unload\n; stop\nM84\nM73 P100 R0\n")));
        assert!(!text.contains("UNSCHEDULED"));
        for command in ["G28\n", "M109 S215\n", "M84\n"] {
            assert_eq!(text.matches(command).count(), 1);
        }
        assert!(!text.contains("M190 "));
        assert!(text.contains("M104 S205\n"));
        assert!(text.contains("G4 P"));
        let plan = r.plan.composition.as_ref().unwrap();
        let calls = r.run.output(&plan.schedule).unwrap();
        let runs = match sequence {
            Sequence::ByLayer => &r.machine.print.by_layer.runs,
            Sequence::ByObject => &r.machine.print.by_object.runs,
        };
        assert_eq!(runs.len(), if sequence == Sequence::ByLayer { 3 } else { 6 });
        assert_eq!(calls.len(), 4 + 2 * runs.len());
        let mut emitted = Vec::new();
        for (line, entry) in code.procedure_lines() {
            if emitted.last() != Some(&entry.call) {
                emitted.push(entry.call);
            }
            assert_eq!(code.move_for_line(line), None);
            assert_eq!(code.event_for_line(line), None);
            let source = r.procedure_source(line).unwrap();
            let hook = &r.plan.procedures.as_ref().unwrap().hooks[source.hook];
            assert_eq!(hook.hook.name.as_ref(), entry.call.kind.name());
            assert_eq!(source.call, entry.call);
            match code.line(line).unwrap() {
                "G28" | "M109 S215" => assert_eq!(source.line, 1),
                "G91" => assert_eq!(source.line, 2),
                "M82" => assert_eq!(source.line, 3),
                line if line.starts_with("M73 L") => assert_eq!(source.line, 1),
                _ => {}
            }
        }
        assert_eq!(&emitted, &**calls);
        let mut previous_end = 0;
        for (i, run) in runs.iter().enumerate() {
            let start = calls[2 + 2 * i];
            let end = calls[3 + 2 * i];
            assert_eq!(
                (start.kind, start.occurrence, start.before_move),
                (LayerChange, i, run.moves.start)
            );
            assert_eq!(
                (end.kind, end.occurrence, end.before_move),
                (TimeLapse, i, run.moves.end)
            );
            assert_eq!(end.anchor_move(), run.moves.end - 1);
            let start_line = code.procedure_lines().find(|(_, e)| e.call == start).unwrap().0;
            let end_line = code.procedure_lines().find(|(_, e)| e.call == end).unwrap().0;
            assert!(previous_end < start_line);
            assert!(start_line < code.line_for_move(run.moves.start).unwrap());
            assert!(end_line > code.line_for_move(run.moves.end - 1).unwrap());
            assert!(
                code.line(start_line)
                    .unwrap()
                    .starts_with(&format!("; layer {} of ", i + 1))
            );
            assert!(
                code.line(end_line)
                    .unwrap()
                    .starts_with(&format!("; photo {} Z", i + 1))
            );
            // Studio adds a line end to those of a layer, also to one that has its own.
            let size = |call| code.procedure_lines().filter(|(_, e)| e.call == call).count();
            assert_eq!((size(start), size(end)), (3, 1));
            assert_eq!(code.line(start_line + 2), Some(""));
            assert_eq!(r.procedure_source(start_line + 2).unwrap().line, 1);
            previous_end = end_line;
        }
        for (i, event) in r.job.events.iter().enumerate() {
            let retained = event.phase == JobPhase::Layer
                || (event.phase == JobPhase::Startup
                    && matches!(event.action, JobAction::Position { .. } | JobAction::Fan { .. }));
            assert_eq!(code.line_for_event(i).is_some(), retained);
            if let Some(line) = code.line_for_event(i) {
                assert_eq!(code.event_for_line(line), Some(i));
                assert_eq!(code.move_for_line(line), None);
                if matches!(event.action, JobAction::Dwell { .. }) {
                    let next = code.procedure_for_line(line + 1).unwrap();
                    assert_eq!(
                        (next.call.kind, next.call.before_move),
                        (TimeLapse, event.before_move)
                    );
                }
            }
        }
        for i in 0..r.machine.print.moves.len() {
            let xyz = code.line_for_move(i).unwrap();
            assert_eq!(code.move_for_line(xyz), Some(i));
            if let Some(before) = code.line(xyz - 1).filter(|s| s.starts_with("G1 E")) {
                assert_eq!(code.move_for_line(xyz - 1), Some(i), "{before}");
            }
        }
    }
}

#[test]
fn a_procedure_before_a_layer_follows_all_of_the_last_one() {
    let mut spec = procedures(true);
    spec.hooks.push(Procedure::new("before_layer_change_gcode", "Test", "; before {layer_num+1}"));
    let r = preview(&Slicer::default(), &plate(), Planning::default(), spec);
    assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
    let text = r.gcode.as_str();
    let places = [
        "; load", "detector\n; before 1\n", "; layer 1 of", "; photo 1", "; before 2\n",
        "; layer 2 of", "; photo 2", "; before 3\n", "; layer 3 of", "; photo 3", "; unload",
    ];
    let places = places.map(|line| text.find(line));
    assert!(places[0].is_some() && places.is_sorted(), "{places:?}");
}

#[test]
fn only_required_calls_can_block_and_no_partial_listing_escapes() {
    let s = Slicer::default();
    let p = plate();
    let run = |spec| preview(&s, &p, Planning::default(), spec);
    let mut spec = procedures(false);
    edit(&mut spec, "time_lapse_gcode", "{unknown_camera_input}");
    let base = run(spec.clone());
    assert!(!base.gcode.as_str().is_empty());
    spec.policy = FirmwarePolicy::X1Carbon { time_lapse: true };
    let failed = run(spec.clone());
    assert!(failed.gcode.as_str().is_empty());
    assert_eq!(failed.gcode.diagnostics.len(), 1);
    assert!(failed.gcode.diagnostics[0].contains("unknown_camera_input"));
    assert_eq!(failed.job.fingerprint(), base.job.fingerprint());
    assert!(
        failed
            .run
            .output(&failed.plan.composition.as_ref().unwrap().compose)
            .unwrap()
            .retained_events
            .is_empty()
    );
    spec.hooks.retain(|h| h.name.as_ref() != "machine_start_gcode");
    edit(&mut spec, "layer_change_gcode", "{1/(layer_num-1)}");
    edit(&mut spec, "machine_end_gcode", "{if true}");
    let broken = run(spec);
    assert!(broken.gcode.as_str().is_empty());
    let issues = broken.gcode.diagnostics.join("\n");
    for name in [
        "machine_start_gcode",
        "layer_change_gcode",
        "machine_end_gcode",
        "time_lapse_gcode",
    ] {
        assert!(issues.contains(name), "{issues}");
    }
    assert!(issues.contains("occurrence 2"), "{issues}");
    let missing = Procedures {
        policy: FirmwarePolicy::X1Carbon { time_lapse: false },
        ..Default::default()
    };
    let none = run(missing.clone());
    assert!(none.gcode.as_str().is_empty());
    assert_eq!(none.gcode.diagnostics.len(), 5);
    let empty = preview(&s, &Plate::default(), Planning::default(), missing);
    assert!(empty.gcode.as_str().is_empty());
    assert!(empty.x1c_progress().unwrap().is_empty());
    assert!(empty.gcode.diagnostics.is_empty());
    let mut duplicate = procedures(false);
    duplicate
        .hooks
        .push(Procedure::new("machine_start_gcode", "other", "G28"));
    assert!(run(duplicate).gcode.diagnostics[0].contains("Multiple definitions"));
}

#[test]
fn inactive_edits_and_policy_switches_have_precise_cache_boundaries() {
    let s = Slicer::default();
    let p = plate();
    let mut spec = procedures(false);
    let mut o = Planning::default();
    let base = preview(&s, &p, o, spec.clone());
    edit(&mut spec, "time_lapse_gcode", "; photo {layer_num+1}");
    edit(&mut spec, "machine_pause_gcode", "M0");
    spec.hooks.reverse();
    let b = preview(&s, &p, o, spec.clone());
    assert_eq!(b.gcode.fingerprint(), base.gcode.fingerprint());
    assert_eq!(b.event(&b.plan.gcode).unwrap().action, Action::Reused);
    assert_eq!(
        b.event(&b.plan.composition.as_ref().unwrap().compose)
            .unwrap()
            .action,
        Action::Reused
    );
    let first = base.gcode.procedure_lines().next().unwrap().0;
    assert_ne!(
        base.procedure_source(first).unwrap().hook,
        b.procedure_source(first).unwrap().hook
    );
    spec.policy = FirmwarePolicy::X1Carbon { time_lapse: true };
    let timed = preview(&s, &p, o, spec.clone());
    assert_eq!(computed(&timed), ["Compose", "G-code", "Hook schedule"]);
    assert_eq!(timed.commands.fingerprint(), base.commands.fingerprint());
    assert_eq!(timed.job.fingerprint(), base.job.fingerprint());
    edit(&mut spec, "machine_start_gcode", "G28\n; edited");
    let edited = preview(&s, &p, o, spec.clone());
    assert_eq!(
        computed(&edited),
        ["Bind", "Compile", "Compose", "Expand", "G-code", "Project"]
    );
    o.gcode = GcodeStyle::Annotated;
    let annotated = preview(&s, &p, o, spec.clone());
    assert_eq!(computed(&annotated), ["G-code"]);
    assert!(annotated.gcode.as_str().contains("G28\n; edited\n; MACHINE_START_GCODE_END\n; load\n"));
    spec.policy = FirmwarePolicy::Generic;
    for dialect in [Dialect::Marlin, Dialect::Klipper] {
        o.job.firmware.dialect = dialect;
        let generic = preview(&s, &p, o, spec.clone());
        assert_eq!(computed(&generic), ["G-code"]);
        assert!(generic.plan.composition.is_none());
        assert!(generic.x1c_progress().is_none());
        assert!(!generic.gcode.as_str().contains("M73 P"));
        assert_eq!(generic.gcode.procedure_lines().count(), 0);
        assert!(generic.gcode.as_str().contains("generic"));
    }
    let restored = preview(&s, &p, Planning::default(), procedures(false));
    assert!(computed(&restored).is_empty());
}
