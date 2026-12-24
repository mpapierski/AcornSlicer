use mesh::{Mesh, Plate};
use profiles::{Job, OptionKey, Registry};
use slicer::{
    Action, LayerId, MoveKind, Report, Sequence, Slicer,
    procedures::{Expansion, HookKind, ProcedurePorts, ScheduledCall},
};
use std::{path::PathBuf, sync::atomic::AtomicBool};

fn plate() -> Plate {
    let mut p = Plate::default();
    p.add("block", Mesh::cuboid([0.; 3], [12., 10., 1.])).unwrap();
    p
}
fn preview(s: &Slicer, r: &Registry, j: &Job, p: &Plate, sequence: Sequence) -> Report {
    let res = r.resolve(j).unwrap();
    let mut o = res.options;
    o.planning.sequence = sequence;
    let plan = s
        .plan_in_area(p, o.slice, o.strength, &Default::default(), o.planning, res.area)
        .with_procedures(res.procedures)
        .with_replay();
    s.slice(plan, &AtomicBool::new(false)).unwrap()
}
fn hook<'a>(r: &'a Report, name: &str) -> &'a ProcedurePorts {
    r.plan
        .procedures
        .as_ref()
        .unwrap()
        .hooks
        .iter()
        .find(|h| h.hook.name.as_ref() == name)
        .unwrap()
}
fn output<'a>(r: &'a Report, name: &str, i: usize) -> &'a str {
    let expansion = hook(r, name).expansion(r, i).unwrap();
    let Expansion::Rendered(e) = expansion else {
        panic!("{name} · {expansion:?}")
    };
    assert!(e.trace.is_some());
    &e.output
}
/// A layer starts before its first move, and its picture comes after the last one. Studio waits
/// for both until the nozzle has left the layer below.
fn announced(r: &Report, call: &ScheduledCall, line: usize) {
    let at = call.before_move;
    let moves = &r.machine.print.by_layer.runs[call.occurrence].moves;
    if r.plan.branches[0].is_native() {
        assert!(moves.contains(&at));
        let leaving = &r.machine.print.moves[moves.start..at];
        assert!(leaving.iter().all(|m| m.kind == MoveKind::Travel));
    } else {
        assert_eq!(at, if call.kind == HookKind::TimeLapse { moves.end } else { moves.start });
    }
    assert!(r.gcode.line_for_move(at).is_none_or(|next| line < next));
    assert!(at == 0 || line > r.gcode.line_for_move(at - 1).unwrap());
}
fn setup() -> (Slicer, Registry, Job, Plate) {
    let mut r = Registry::native();
    let j = r.initial_job();
    let procedures = &mut r.printers.get_mut(&j.printer).unwrap().meta.procedures;
    for (name, src) in [
        ("machine_start_gcode", "M104 S{nozzle_temperature[0]}"),
        ("layer_change_gcode", "L{layer_num+1} Z{layer_z}"),
        ("machine_end_gcode", "Z{max_layer_z+5}"),
    ] {
        procedures.insert(name.into(), src.into());
    }
    (Slicer::default(), r, j, plate())
}

#[test]
fn selective_stages_do_not_feed_generic_gcode() {
    let (s, mut r, mut j, p) = setup();
    let a = preview(&s, &r, &j, &p, Sequence::ByLayer);
    assert_eq!(output(&a, "machine_start_gcode", 0), "M104 S210");
    assert_eq!(output(&a, "layer_change_gcode", 0), "L1 Z0.2");
    assert_eq!(output(&a, "machine_end_gcode", 0), "Z6");
    let cold = hook(&a, "layer_change_gcode");
    assert_eq!(a.run.stats(&cold.expand.node).computed, 5);
    let mut o = r.resolve(&j).unwrap().options;
    o.planning.job.thermal.nozzle_c = 246;
    j.overrides.capture(OptionKey::Nozzle, &o);
    let b = preview(&s, &r, &j, &p, Sequence::ByLayer);
    let start = hook(&b, "machine_start_gcode");
    assert_eq!(output(&b, "machine_start_gcode", 0), "M104 S246");
    assert_eq!(b.event(&start.compile).unwrap().action, Action::Reused);
    assert_eq!(b.event(&start.bind).unwrap().action, Action::Reused);
    assert_eq!(b.run.stats(&start.project.node).computed, 1);
    assert_eq!(b.run.stats(&start.expand.node).computed, 1);
    for name in ["layer_change_gcode", "machine_end_gcode"] {
        let other = hook(&b, name);
        assert_eq!(b.run.stats(&other.project.node).computed, 0);
        assert_eq!(b.run.stats(&other.expand.node).computed, 0);
    }
    assert_eq!(b.commands.fingerprint(), a.commands.fingerprint());
    assert!(
        b.plan
            .procedures
            .as_ref()
            .unwrap()
            .variables
            .get("nozzle_temperature")
            .unwrap()
            .origin
            .contains("Job override")
    );
    r.printers
        .get_mut(&j.printer)
        .unwrap()
        .meta
        .procedures
        .insert("machine_start_gcode".into(), "G28 ; synthetic hook".into());
    let c = preview(&s, &r, &j, &p, Sequence::ByLayer);
    assert_eq!(c.gcode.fingerprint(), b.gcode.fingerprint());
    assert_eq!(c.job.fingerprint(), b.job.fingerprint());
    assert_eq!(c.event(&c.plan.gcode).unwrap().action, Action::Reused);
    assert_eq!(
        c.event(&hook(&c, "machine_start_gcode").compile).unwrap().action,
        Action::Computed
    );
    assert_eq!(c.run.stats(&hook(&c, "layer_change_gcode").expand.node).reused, 5);
    j.overrides.reset(OptionKey::Nozzle);
    r.printers.get_mut(&j.printer).unwrap().meta.procedures.insert(
        "machine_start_gcode".into(),
        "M104 S{nozzle_temperature[0]}".into(),
    );
    let d = preview(&s, &r, &j, &p, Sequence::ByLayer);
    assert!(d.run.events.values().all(|e| e.action == Action::Reused));
}

#[test]
fn only_the_old_form_shows_the_density_in_percent() {
    let (s, mut r, j, p) = setup();
    r.printers.get_mut(&j.printer).unwrap().meta.procedures.insert(
        "layer_change_gcode".into(),
        "[sparse_infill_density] {sparse_infill_density} [filament_flow_ratio] [layer_height]".into(),
    );
    let report = preview(&s, &r, &j, &p, Sequence::ByLayer);
    assert_eq!(output(&report, "layer_change_gcode", 0), "15% 15 1 0.2");
}

#[test]
fn only_observed_seed_and_schema_changes_invalidate_hooks() {
    let (s, mut r, j, p) = setup();
    let meta = &mut r.printers.get_mut(&j.printer).unwrap().meta;
    meta.procedures
        .insert("random_gcode".into(), "{random(0,100)}".into());
    meta.procedures.insert("legacy_gcode".into(), "[temp_1]".into());
    let preview = |seed, exact| {
        let mut res = r.resolve(&j).unwrap();
        let vars = &mut res.procedures.variables;
        vars.state.seed = seed;
        vars.array("temp", [210, 230], "test").unwrap();
        if exact {
            vars.scalar("temp_1", 250, "exact setting");
        }
        let o = res.options;
        let plan = s
            .plan_in_area(&p, o.slice, o.strength, &Default::default(), o.planning, res.area)
            .with_procedures(res.procedures);
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let missing = preview(None, false);
    let failed = hook(&missing, "random_gcode").expansion(&missing, 0).unwrap();
    assert_eq!(failed.errors()[0].code, gcode_template::ErrorCode::MissingSeed);
    let a = preview(Some(42), false);
    assert_eq!(output(&a, "legacy_gcode", 0), "230");
    let b = preview(Some(7), false);
    let random = hook(&b, "random_gcode");
    assert_eq!(b.event(&random.bind).unwrap().action, Action::Reused);
    assert_eq!(b.run.stats(&random.expand.node).computed, 1);
    assert_eq!(
        b.run.stats(&hook(&b, "layer_change_gcode").project.node).reused,
        5
    );
    let c = preview(Some(42), true);
    assert_eq!(output(&c, "random_gcode", 0), output(&a, "random_gcode", 0));
    assert_eq!(c.run.stats(&hook(&c, "random_gcode").expand.node).reused, 1);
    assert_eq!(output(&c, "legacy_gcode", 0), "250");
    let legacy = hook(&c, "legacy_gcode");
    assert_eq!(c.event(&legacy.compile).unwrap().action, Action::Reused);
    assert_eq!(c.event(&legacy.bind).unwrap().action, Action::Computed);
}

#[test]
fn object_order_uses_print_occurrences_and_reuses_an_unchanged_prefix() {
    let (s, r, j, mut p) = setup();
    let a = preview(&s, &r, &j, &p, Sequence::ByObject);
    let first_id = p.objects()[0].id;
    let second_id = p.duplicate(first_id).unwrap();
    let b = preview(&s, &r, &j, &p, Sequence::ByObject);
    let h = hook(&b, "layer_change_gcode");
    assert_eq!(h.occurrence(&b, LayerId(0), first_id), Some(0));
    assert_eq!(h.occurrence(&b, LayerId(0), second_id), Some(5));
    assert_eq!(output(&b, "layer_change_gcode", 5), "L6 Z0.2");
    assert_eq!(b.run.stats(&h.expand.node).reused, 5);
    assert_eq!(b.run.stats(&h.expand.node).computed, 5);
    assert_eq!(
        output(&a, "layer_change_gcode", 4),
        output(&b, "layer_change_gcode", 4)
    );
    let c = preview(&s, &r, &j, &p, Sequence::ByLayer);
    assert_eq!(c.run.stats(&hook(&c, "layer_change_gcode").expand.node).reused, 5);
}

#[test]
fn unavailable_values_and_compile_errors_are_local_and_inspectable() {
    let (s, mut r, j, p) = setup();
    let meta = &mut r.printers.get_mut(&j.printer).unwrap().meta;
    meta.procedures.insert(
        "machine_start_gcode".into(),
        "{curr_bed_type}{foo} {bar} {wipe_tower_center_pos_x} {layer_num}".into(),
    );
    meta.procedures
        .insert("machine_end_gcode".into(), "{if true}".into());
    r.materials
        .get_mut(&j.materials[0])
        .unwrap()
        .meta
        .procedures
        .insert("filament_start_gcode".into(), "{filament_type[0]}".into());
    r.processes
        .get_mut(&j.process)
        .unwrap()
        .meta
        .procedures
        .insert("pause_gcode".into(), "X{1/0}".into());
    let a = preview(&s, &r, &j, &p, Sequence::ByLayer);
    let h = hook(&a, "machine_start_gcode");
    let errors = h.expansion(&a, 0).unwrap().errors();
    assert_eq!(errors.len(), 5);
    for name in [
        "curr_bed_type",
        "foo",
        "bar",
        "wipe_tower_center_pos_x",
        "layer_num",
    ] {
        assert!(errors.iter().any(|e| &h.hook.source[e.span.range()] == name));
    }
    assert!(
        !hook(&a, "machine_end_gcode")
            .expansion(&a, 0)
            .unwrap()
            .errors()
            .is_empty()
    );
    assert!(matches!(
        hook(&a, "pause_gcode").expansion(&a, 0),
        Some(Expansion::Failed(_))
    ));
    assert_eq!(output(&a, "filament_start_gcode", 0), "PLA");
    assert_eq!(output(&a, "layer_change_gcode", 0), "L1 Z0.2");
    assert!(!a.gcode.as_str().is_empty());
}

#[test]
fn missing_inactive_temperature_does_not_hide_the_active_one() {
    let (s, mut r, mut j, p) = setup();
    let printer = r.printers.get_mut(&j.printer).unwrap();
    printer.data.tools.push(printer.data.tools[0].clone());
    printer.meta.procedures.insert(
        "filament_test_gcode".into(),
        "{nozzle_temperature[current_extruder]} T{filament_map[current_extruder]}".into(),
    );
    let other = profiles::Id::new("Built-in", "PETG");
    j.materials.push(other.clone());
    let mat = &mut r.materials.get_mut(&other).unwrap().data;
    mat.nozzle_c = None;
    mat.first_nozzle_c = None;
    let a = preview(&s, &r, &j, &p, Sequence::ByLayer);
    assert_eq!(output(&a, "machine_start_gcode", 0), "M104 S210");
    assert_eq!(output(&a, "filament_test_gcode", 0), "210 T1");
    j.active_tool = 1;
    let b = preview(&s, &r, &j, &p, Sequence::ByLayer);
    let err = hook(&b, "filament_test_gcode").expansion(&b, 0).unwrap().errors();
    assert!(err[0].message.contains("nozzle_temperature[1]"));
    r.materials.get_mut(&other).unwrap().data.nozzle_c = Some(240);
    let c = preview(&s, &r, &j, &p, Sequence::ByLayer);
    assert_eq!(output(&c, "filament_test_gcode", 0), "240 T2");
    assert_eq!(
        c.run.stats(&hook(&c, "machine_start_gcode").expand.node).reused,
        1
    );
}

#[test]
fn reload_follows_the_active_slot_without_adding_a_print_event() {
    let (s, mut r, mut j, p) = setup();
    let printer = r.printers.get_mut(&j.printer).unwrap();
    printer.data.tools.push(printer.data.tools[0].clone());
    j.materials.push(profiles::Id::new("Built-in", "PETG"));
    j.active_tool = 1;
    let before = preview(&s, &r, &j, &p, Sequence::ByLayer);
    let name = "change_filament_gcode";
    r.printers.get_mut(&j.printer).unwrap().meta.procedures.insert(
        name.into(),
        "{previous_extruder}>{next_extruder} Z{z_after_toolchange} T{new_filament_temp}".into(),
    );
    let after = preview(&s, &r, &j, &p, Sequence::ByLayer);
    let target = r.resolve(&j).unwrap().options.planning.job.thermal.first_nozzle_c;
    assert_eq!(output(&after, name, 0), format!("1>1 Z0.2 T{target}"));
    assert_eq!(before.commands.fingerprint(), after.commands.fingerprint());
    assert_eq!(before.job.fingerprint(), after.job.fingerprint());
    assert_eq!(before.gcode.fingerprint(), after.gcode.fingerprint());
    assert_eq!(after.event(&after.plan.gcode).unwrap().action, Action::Reused);

    let empty = preview(&s, &r, &j, &Plate::default(), Sequence::ByLayer);
    let errors = hook(&empty, name).expansion(&empty, 0).unwrap().errors();
    assert!(errors.iter().any(|e| e.message.contains("z_after_toolchange")));
    assert!(errors.iter().any(|e| e.message.contains("new_filament_temp")));
}

#[test]
fn placement_affects_machine_space_extents_but_not_unchanged_layers() {
    let (s, mut r, j, mut p) = setup();
    let printer = r.printers.get_mut(&j.printer).unwrap();
    printer.data.machine.origin_um = [-100_000, -110_000];
    let bounds = concat!(
        "{first_layer_print_min[0]} {first_layer_print_min[1]} ",
        "{first_layer_print_size[0]} {first_layer_print_size[1]}",
    );
    printer
        .meta
        .procedures
        .insert("bounds_gcode".into(), bounds.into());
    let a = preview(&s, &r, &j, &p, Sequence::ByLayer);
    // Studio puts this part 0.00001 mm beside the centre of the bed in Y.
    assert_eq!(output(&a, "bounds_gcode", 0), "4 -4.99999 12 10");
    let id = p.objects()[0].id;
    p.get_mut(id).unwrap().offset[0] += 10.;
    let b = preview(&s, &r, &j, &p, Sequence::ByLayer);
    assert_eq!(output(&b, "bounds_gcode", 0), "14 -4.99999 12 10");
    assert_eq!(b.run.stats(&hook(&b, "bounds_gcode").expand.node).computed, 1);
    assert_eq!(
        b.run.stats(&hook(&b, "layer_change_gcode").project.node).reused,
        5
    );
    assert_eq!(b.run.stats(&b.plan.branches[0].perimeters.node).computed, 0);
    let empty = preview(&s, &r, &j, &Plate::default(), Sequence::ByLayer);
    assert_eq!(
        empty
            .run
            .stats(&hook(&empty, "layer_change_gcode").expand.node)
            .logical,
        0
    );
    assert!(
        !hook(&empty, "bounds_gcode")
            .expansion(&empty, 0)
            .unwrap()
            .errors()
            .is_empty()
    );
}

#[test]
fn installed_jobs_inspect_procedures() {
    use slicer::procedures::HookKind::*;
    let supplied = std::env::var_os("SLICER_BBL_MANIFEST");
    let path = supplied
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| "/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json".into());
    if !path.is_file() && supplied.is_none() {
        return;
    }
    let mut r = Registry::default();
    r.import_manifest(&path).unwrap();
    let s = Slicer::default();
    let models = ["Bambu Lab X1 Carbon 0.4 nozzle", "Bambu Lab H2C 0.4 nozzle"];
    let orders = [None, Some(slicer::Routing::Shorter)];
    for (model, order) in models.into_iter().flat_map(|model| orders.map(|order| (model, order))) {
        let Some(id) = r.printers.keys().find(|id| id.name.as_ref() == model) else {
            continue;
        };
        let mut j = r.job_for(id, None).unwrap();
        j.overrides.time_lapse = Some(false);
        j.overrides.routing = order;
        let p = if let Some(path) = std::env::var_os("SLICER_TEST_STL") {
            let mesh = mesh::parse_stl(&std::fs::read(path).unwrap()).unwrap();
            let mut plate = Plate::default();
            r.resolve(&j).unwrap().update_plate(&mut plate);
            plate.add("model", mesh).unwrap();
            plate
        } else {
            plate()
        };
        let a = preview(&s, &r, &j, &p, Sequence::ByLayer);
        assert_eq!(a.plan.planning.bead_shape, slicer::BeadShape::Rounded);
        assert!(a.plan.planning.bridges.enabled);
        assert_eq!(a.plan.planning.section_xy, slicer::SectionXY::Centered);
        assert_eq!(a.plan.planning.section_z, slicer::SectionZ::Centered);
        assert_eq!(a.plan.planning.plane_side, mesh::PlaneSide::Below);
        if model.contains("X1 Carbon") {
            assert_eq!(a.plan.planning.bridges.nozzle_um, 400);
            assert_eq!(a.plan.planning.machine.speed.bridge_mm_s, slicer::Speed::new(50));
            assert!(!a.plan.planning.bridges.thick_external);
            assert_eq!(a.plan.planning.bridges.flow_permille, 1000);
        }
        let flow = a.flow_audit().unwrap();
        assert_eq!(flow.moves, a.machine.print.moves.len());
        assert_eq!(flow.deposits, flow.moves - a.machine.print.travels);
        let native = a.plan.branches.iter().all(slicer::Branch::is_native);
        assert_eq!(native, j.overrides.routing.is_none());
        // Studio writes E with five decimals.
        assert!(flow.max_error_pm <= if native { 5000 } else { 500 });
        assert!(
            flow.peak_encoded_flow_micros
                <= u64::from(a.plan.planning.machine.speed.max_flow_milli) * 1000
        );
        let checks = a.checks().unwrap();
        assert!(!checks.blocked, "{:?}", a.gcode.diagnostics);
        assert_eq!(checks.checked_moves, a.machine.print.moves.len());
        assert_eq!(checks.checked_commands, a.job.body.steps.len());
        assert_eq!(checks.errors(), 0, "{model} · {:?}", checks.issues);
        let procedures = a.plan.procedures.as_ref().unwrap();
        let count = a.run.output(&procedures.facts).unwrap().runs.len();
        assert_eq!(count, a.machine.print.by_layer.runs.len());
        assert!(count > 0);
        for h in &procedures.hooks {
            let calls = a.run.output(&h.expand).unwrap();
            let rendered = calls
                .iter()
                .filter(|e| matches!(***e, Expansion::Rendered(_)))
                .count();
            eprintln!("{model} · {} · {rendered}/{} rendered", h.hook.name, calls.len());
            if model.contains("X1 Carbon") {
                let expected = match h.hook.name.as_ref() {
                    "layer_change_gcode" | "time_lapse_gcode" => count,
                    _ => 1,
                };
                assert_eq!(calls.len(), expected, "{}", h.hook.name);
                assert_eq!(
                    rendered,
                    expected,
                    "{} · {:?}",
                    h.hook.name,
                    calls.iter().find(|e| !e.errors().is_empty()).map(|e| e.errors())
                );
            }
            assert!(a.run.output(&h.compile).unwrap().is_ok());
        }
        for i in 0..count {
            let layer = output(&a, "layer_change_gcode", i);
            assert!(layer.contains(&format!("M73 L{}", i + 1)));
            assert!(layer.contains(&format!("{}/{count}", i + 1)));
        }
        let start = hook(&a, "machine_start_gcode");
        assert!(start.hook.origin.contains("machine_start_gcode"));
        let values = &a.run.output(&start.inputs).unwrap()[0].values;
        assert!(values.contains_key("first_layer_print_min"));
        assert!(values.contains_key("nozzle_temperature_initial_layer"));
        if model.contains("X1 Carbon") {
            let limits = a.controller_audit().expect("Installed motion controls");
            assert_eq!(limits.setup_commands, 4);
            assert_eq!(limits.moves, a.machine.print.moves.len());
            assert!(limits.issues.is_empty());
            assert!(a.gcode.as_str().contains("M201 X20000 Y20000 Z500 E5000\nM203 X500 Y500 Z20 E30\nM204 P20000 R5000 T20000\nM205 X9.00 Y9.00 Z3.00 E2.50\n"));
            let audit = a.x1c_audit().expect("Installed X1C 0.4 mm checks");
            assert_eq!(
                (audit.startup_cases, audit.shutdown_cases, audit.layers),
                (8, 2, count)
            );
            assert!(audit.issues.is_empty());
            let listing = a.plan.composition.as_ref().expect("X1 Carbon profile policy");
            let schedule = a.run.output(&listing.schedule).unwrap();
            assert_eq!(schedule.len(), count + 4);
            assert!(a.gcode.diagnostics.is_empty(), "{:?}", a.gcode.diagnostics);
            // Only marks of the time come between the vendor's lines.
            for (kind, name) in [
                (MachineStart, "machine_start_gcode"),
                (MachineEnd, "machine_end_gcode"),
            ] {
                let lines: Vec<_> = a
                    .gcode
                    .procedure_lines()
                    .filter(|(_, p)| p.call.kind == kind)
                    .map(|(line, _)| line)
                    .collect();
                let text: Vec<_> = lines.iter().map(|&line| a.gcode.line(line).unwrap()).collect();
                assert_eq!(text.join("\n").trim_end(), output(&a, name, 0).trim_end());
                assert!(
                    (lines[0]..=*lines.last().unwrap())
                        .all(|line| lines.contains(&line) || a.gcode.progress_for_line(line).is_some())
                );
            }
            assert!(a.gcode.as_str().ends_with("\nM73 P100 R0\n"));
            let mut layers = 0;
            for (line, entry) in a.gcode.procedure_lines() {
                let source = a.procedure_source(line).expect("vendor source mapping");
                assert_eq!(source.call, entry.call);
                assert!(a.gcode.move_for_line(line).is_none());
                assert!(a.gcode.event_for_line(line).is_none());
                assert!(!matches!(entry.call.kind, TimeLapse));
                if entry.call.kind == LayerChange && a.gcode.line(line).unwrap().starts_with("M73 L") {
                    assert_eq!(entry.call.occurrence, layers);
                    announced(&a, &entry.call, line);
                    layers += 1;
                }
            }
            assert_eq!(layers, count);
            eprintln!(
                "{model} · {} calls · {} mapped vendor lines · {} total lines",
                schedule.len(),
                a.gcode.procedure_lines().count(),
                a.gcode.line_count()
            );
            let mut capture = j.clone();
            capture.overrides.time_lapse = None;
            let t = preview(&s, &r, &capture, &p, Sequence::ByLayer);
            let timed = t.plan.composition.as_ref().unwrap();
            let checks = t.checks().unwrap();
            assert_eq!(checks.checked_commands, t.job.body.steps.len());
            assert_eq!(checks.errors(), 0, "{model} time-lapse · {:?}", checks.issues);
            assert_eq!(t.run.output(&timed.schedule).unwrap().len(), count * 2 + 4);
            assert!(t.gcode.diagnostics.is_empty(), "{:?}", t.gcode.diagnostics);
            let mut snapshots = std::collections::BTreeSet::new();
            for (line, entry) in t
                .gcode
                .procedure_lines()
                .filter(|(_, l)| l.call.kind == TimeLapse)
            {
                announced(&t, &entry.call, line);
                assert_eq!(t.procedure_source(line).unwrap().call, entry.call);
                snapshots.insert(entry.call.occurrence);
            }
            assert_eq!(snapshots.len(), count);
            eprintln!(
                "{model} · time-lapse on · {} calls · {} snapshots · {} total lines",
                t.run.output(&timed.schedule).unwrap().len(),
                snapshots.len(),
                t.gcode.line_count()
            );
            assert_eq!(t.run.stats(&t.plan.job.node).reused, 1);
            assert_eq!(
                t.run.stats(&hook(&t, "time_lapse_gcode").expand.node).reused,
                count
            );
            let mut generic = j.clone();
            generic.overrides.dialect = Some(slicer::Dialect::Marlin);
            let g = preview(&s, &r, &generic, &p, Sequence::ByLayer);
            assert!(g.plan.composition.is_none());
            assert!(g.controller_audit().is_none());
            assert!(!g.gcode.as_str().contains("M204"));
            assert_eq!(g.machine.print.fingerprint(), a.machine.print.fingerprint());
            if !native {
                // Studio rounds moves with the offset of the nozzle, which only the X1C has.
                assert_eq!(g.job.fingerprint(), a.job.fingerprint());
            }
            assert_eq!(g.gcode.procedure_lines().count(), 0);
            assert!(g.gcode.as_str().contains("generic Marlin"));
            for name in [
                "machine_start_gcode",
                "layer_change_gcode",
                "machine_end_gcode",
                "change_filament_gcode",
                "machine_pause_gcode",
                "time_lapse_gcode",
                "filament_end_gcode",
                "filament_start_gcode",
            ] {
                assert!(
                    procedures.hooks.iter().any(|h| h.hook.name.as_ref() == name),
                    "Missing {name}"
                );
            }
            assert!(!output(&a, "change_filament_gcode", 0).is_empty());
            let text = output(&a, "machine_start_gcode", 0);
            assert!(!text.is_empty());
            eprintln!(
                "{model} · {count} printed layers · {} bytes of startup text",
                text.len()
            );
            for name in [
                "curr_bed_type",
                "flush_temperatures",
                "flush_volumetric_speeds",
                "outer_wall_volumetric_speed",
                "default_acceleration",
                "outer_wall_acceleration",
            ] {
                if let Some(v) = values.get(name) {
                    eprintln!("  {name} = {}", v.display());
                }
            }
            assert!(!output(&a, "machine_end_gcode", 0).is_empty());
            let high_temp = profiles::BedSurface::HighTemp;
            if r.materials[&j.materials[j.active_tool]]
                .data
                .surfaces
                .contains_key(&high_temp)
                && start
                    .hook
                    .source
                    .contains("curr_bed_type==\"Textured PEI Plate\"")
                && r.resolve(&j).unwrap().bed_surface == Some(profiles::BedSurface::TexturedPei)
            {
                let mut other = j.clone();
                other.overrides.bed_surface = Some(high_temp);
                let c = preview(&s, &r, &other, &p, Sequence::ByLayer);
                let updated = output(&c, "machine_start_gcode", 0);
                assert_ne!(text, updated);
                assert_eq!(c.run.stats(&c.plan.print.node).reused, 1);
                assert_eq!(
                    c.run.stats(&hook(&c, "layer_change_gcode").expand.node).reused,
                    count
                );
                if start
                    .hook
                    .source
                    .contains("G29.1 Z{-0.04} ; for Textured PEI Plate")
                {
                    assert!(text.contains("G29.1 Z-0.04 ; for Textured PEI Plate"));
                    assert!(!updated.contains("G29.1 Z-0.04 ; for Textured PEI Plate"));
                }
            }
        } else {
            assert!(a.plan.composition.is_none());
        }
        let b = preview(&s, &r, &j, &p, Sequence::ByLayer);
        let misses = b
            .run
            .events
            .values()
            .filter(|e| e.action != Action::Reused)
            .map(|e| e.node.name)
            .collect::<std::collections::BTreeSet<_>>();
        assert!(misses.is_empty(), "Unexpected misses for {model} · {misses:?}");
    }
}
