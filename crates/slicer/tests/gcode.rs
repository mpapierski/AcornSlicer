use mesh::{Mesh, Plate};
use slicer::{
    Action, Command, CommandStream, FilamentMapping, GcodeStyle, MachineStep, MoveKind, Planning, Report,
    Sequence, Slicer, Travel,
};
use std::sync::atomic::AtomicBool;

fn fixture() -> Plate {
    let mut plate = Plate::default();
    let first = plate.add("first", Mesh::cuboid([0.; 3], [15., 12., 2.])).unwrap();
    plate.duplicate(first).unwrap();
    // A warning must not prevent inspection. Include negative sub-mm
    // coordinates and nonuniform inter-object travels in the round trip.
    plate.get_mut(first).unwrap().offset[0] = -0.6;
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

fn ran(r: &Report) -> Vec<&'static str> {
    let mut computed: Vec<_> = r
        .run
        .events
        .values()
        .filter(|e| e.action == Action::Computed)
        .map(|e| e.node.name)
        .collect();
    computed.sort_unstable();
    computed
}

/// Parse the emitted subset independently, including feed units and signs.
fn check_body(report: &Report) {
    let code = &report.gcode;
    let machine = &report.machine;
    let lines: Vec<_> = code.as_str().lines().collect();
    assert_eq!(lines.len(), code.line_count());
    assert_eq!(
        lines[code.widest_line().unwrap()].len(),
        lines.iter().map(|l| l.len()).max().unwrap()
    );
    assert!(lines[0].contains("Inspection only"));
    let [x, y, z] = machine.print.start.unwrap().map(|um| um as f64 / 1000.);
    let positioning = report
        .job
        .events
        .iter()
        .position(|e| matches!(e.action, slicer::JobAction::Position { .. }))
        .unwrap();
    let line = lines[code.line_for_event(positioning).unwrap()];
    assert_eq!(
        line.split(" ; ").next().unwrap(),
        format!("G1 X{x:.3} Y{y:.3} Z{z:.3} F300")
    );
    assert_eq!(lines[1..4], ["G21", "G90", "M83"]);
    let body_lines: Vec<_> = (0..lines.len())
        .filter(|&line| code.move_for_line(line).is_some())
        .collect();
    for i in 0..4 {
        assert_eq!(code.move_for_line(i), None);
    }
    assert_eq!(machine.print.start, report.commands.start);
    assert_eq!(body_lines.len(), report.commands.steps.len());
    assert_eq!(body_lines.len(), machine.steps().count());
    assert_eq!(code.line(lines.len()), None);
    assert_eq!(code.move_for_line(lines.len()), None);
    assert_eq!(code.line_for_move(machine.print.moves.len()), None);

    let mut index = 0;
    let mut deposited = 0.;
    let mut net_e = 0.;
    let mut events = 0;
    let mut capped = false;
    let diameter_nm = report.plan.planning.machine.extrusion.filament_diameter_nm;
    let area = std::f64::consts::PI * (f64::from(diameter_nm) / 2e6).powi(2);
    for (offset, step) in machine.steps().enumerate() {
        let line = body_lines[offset];
        let text = lines[line];
        assert_eq!(code.line(line), Some(text));
        assert_eq!(code.move_for_line(line), Some(index));
        let (body, comment) = text.split_once(" ; ").unwrap_or((text, ""));
        let mut words = body.split_whitespace();
        assert_eq!(words.next(), Some("G1"));
        let mut axes = [None; 3];
        let (mut e, mut f) = (None, None);
        for word in words {
            let value: f64 = word[1..].parse().unwrap();
            assert!(value.is_finite());
            let destination = match word.as_bytes()[0] {
                b'X' => &mut axes[0],
                b'Y' => &mut axes[1],
                b'Z' => &mut axes[2],
                b'E' => &mut e,
                b'F' => &mut f,
                _ => panic!("unexpected field {word}"),
            };
            assert!(destination.replace(value).is_none());
        }
        let expected = match step {
            MachineStep::Filament(event) => {
                events += 1;
                assert_eq!(axes, [None; 3]);
                assert_eq!(event.before_move, index);
                assert_eq!(code.line_for_move(index), Some(line + 1));
                assert_eq!(f.unwrap(), f64::from(event.speed_mm_s) * 60.);
                assert_eq!(e.unwrap(), event.delta_nm as f64 / 1e6);
                net_e += e.unwrap();
                if event.delta_nm < 0 { "retract" } else { "prime" }
            }
            MachineStep::Motion {
                movement,
                deposit,
                filament_mm,
                rate,
                motion,
                ..
            } => {
                assert_eq!(code.line_for_move(index), Some(line));
                assert_eq!(axes.map(|v| (v.unwrap() * 1000.).round() as i64), movement.to);
                let limit = report.plan.planning.machine.speed.max_flow_mm3_s();
                let expected = if let Some(e) = e {
                    let actual_area = e * area / deposit.length_mm;
                    assert!(actual_area * f.unwrap() / 60. <= limit + 1e-8);
                    motion.feed_mm_s.min(limit / actual_area)
                } else {
                    motion.feed_mm_s
                };
                let error = expected * 60. - f.unwrap();
                assert!((-1e-9..0.001000001).contains(&error), "feed error {error}");
                capped |= motion.feed_mm_s < rate.actual_mm_s;
                index += 1;
                if movement.kind == MoveKind::Travel {
                    assert_eq!(e, None);
                    "travel"
                } else {
                    let Command::Extrude { volume_mm3, .. } = report.commands.steps[offset] else {
                        panic!("expected volumetric extrusion at step {offset}")
                    };
                    assert_eq!(volume_mm3, deposit.volume_mm3);
                    assert_eq!(filament_mm, deposit.volume_mm3 / area);
                    assert!((e.unwrap() - filament_mm).abs() <= 1.001e-6);
                    deposited += e.unwrap();
                    assert_eq!(net_e, 0.);
                    "extrude"
                }
            }
        };
        match report.plan.planning.gcode {
            GcodeStyle::Annotated => assert_eq!(comment, expected),
            GcodeStyle::Plain => assert_eq!(comment, ""),
        }
    }
    assert!(events > 0 && capped);
    assert_eq!(net_e, 0.);
    assert_eq!(index, machine.print.moves.len());
    assert!((deposited - report.run.value.filament_mm).abs() < 5.01e-7);
}

#[test]
fn diameter_edits_only_change_deposited_e_and_material_totals() {
    let s = Slicer::default();
    let plate = fixture();
    let mut options = Planning {
        travel: Travel::Lift,
        gcode: GcodeStyle::Annotated,
        ..Default::default()
    };
    options.profile.axes.velocity_mm_s = [30, 60, 3];
    let initial = preview(&s, &plate, options);
    check_body(&initial);
    let mut wider = options;
    wider.machine.extrusion.filament_diameter_nm = 2_850_000;
    let changed = preview(&s, &plate, wider);
    check_body(&changed);
    assert_eq!(ran(&changed), ["Estimate", "Filament", "G-code"]);
    assert_eq!(
        initial.machine.extrusion.fingerprint(),
        changed.machine.extrusion.fingerprint()
    );
    assert_eq!(initial.commands.fingerprint(), changed.commands.fingerprint());
    assert_eq!(
        initial.event(&initial.plan.timing).unwrap().key,
        changed.event(&changed.plan.timing).unwrap().key
    );
    assert_eq!(initial.run.value.seconds(), changed.run.value.seconds());
    assert_eq!(initial.run.value.volume_mm3, changed.run.value.volume_mm3);
    let scale = (1.75_f64 / 2.85).powi(2);
    assert!((initial.run.value.filament_mm * scale - changed.run.value.filament_mm).abs() < 1e-9);
    assert!((initial.run.value.peak_filament_mm * scale - changed.run.value.peak_filament_mm).abs() < 1e-9);
    assert_ne!(initial.gcode.as_str(), changed.gcode.as_str());
    assert_eq!(initial.gcode.line_count(), changed.gcode.line_count());
    for (line, (before, after)) in initial
        .gcode
        .as_str()
        .lines()
        .zip(changed.gcode.as_str().lines())
        .enumerate()
    {
        assert_eq!(
            initial.gcode.move_for_line(line),
            changed.gcode.move_for_line(line)
        );
        if before.ends_with("; extrude")
            || initial
                .gcode
                .event_for_line(line)
                .is_some_and(|e| matches!(initial.job.events[e].action, slicer::JobAction::Prime { .. }))
        {
            fn without_e(s: &str) -> impl Iterator<Item = &str> {
                s.split_whitespace().filter(|w| !w.starts_with('E'))
            }
            assert!(without_e(before).eq(without_e(after)));
        } else {
            assert_eq!(
                before,
                after,
                "travel, retract, prime or header changed at line {}",
                line + 1
            );
        }
    }
    let restored = preview(&s, &plate, options);
    assert!(ran(&restored).is_empty());
    assert_eq!(initial.gcode.fingerprint(), restored.gcode.fingerprint());
    let cold = preview(&Slicer::default(), &plate, wider);
    assert_eq!(changed.gcode.as_str(), cold.gcode.as_str());
}

#[test]
fn round_trip_both_schedules_including_lifts_and_filament_only_lines() {
    let s = Slicer::default();
    let plate = fixture();
    for sequence in [Sequence::ByLayer, Sequence::ByObject] {
        for gcode in [GcodeStyle::Plain, GcodeStyle::Annotated] {
            let mut options = Planning {
                sequence,
                gcode,
                travel: Travel::Lift,
                ..Default::default()
            };
            options.machine.speed.max_flow_milli = 3010;
            options.profile.axes.velocity_mm_s = [30, 60, 3];
            let report = preview(&s, &plate, options);
            assert!(!report.machine.validation.warnings.is_empty());
            assert!(report.gcode.as_str().contains("X-0."));
            check_body(&report);
        }
    }
}

#[test]
fn formatting_timing_and_validation_do_not_invalidate_the_motion_body() {
    let s = Slicer::default();
    let plate = fixture();
    let mut options = Planning::default();
    let base = preview(&s, &plate, options);
    options.gcode = GcodeStyle::Annotated;
    let annotated = preview(&s, &plate, options);
    assert_eq!(ran(&annotated), ["G-code"]);
    assert_eq!(annotated.commands.fingerprint(), base.commands.fingerprint());
    assert_ne!(annotated.gcode.fingerprint(), base.gcode.fingerprint());
    assert_eq!(
        annotated.event(&annotated.plan.gcode).unwrap().input,
        slicer::Fingerprint::of(&(&base.job, &base.machine.filament.mapping))
    );
    options.profile.axes.acceleration_mm_s2 = [120, 120, 20];
    let timing = preview(&s, &plate, options);
    assert_eq!(
        ran(&timing),
        [
            "Cooling",
            "Estimate",
            "Kinematics",
            "Layer times",
            "Motion limits",
            "Timing"
        ]
    );
    assert_ne!(timing.run.value.seconds(), annotated.run.value.seconds());
    assert_eq!(timing.gcode.fingerprint(), annotated.gcode.fingerprint());
    options.profile.build_height_um = 800;
    let invalid = preview(&s, &plate, options);
    assert_eq!(ran(&invalid), ["Validation"]);
    assert_eq!(invalid.gcode.fingerprint(), annotated.gcode.fingerprint());
    options.profile.axes.velocity_mm_s = [10, 10, 3];
    let capped = preview(&s, &plate, options);
    assert_eq!(
        ran(&capped),
        [
            "Commands",
            "Cooling",
            "Estimate",
            "G-code",
            "Kinematics",
            "Layer times",
            "Motion limits",
            "Print job",
            "Timing"
        ]
    );
    assert_ne!(capped.commands.fingerprint(), base.commands.fingerprint());
    let undo = preview(&s, &plate, Planning::default());
    assert!(ran(&undo).is_empty());
    let cold = preview(&Slicer::default(), &plate, Planning::default());
    assert_eq!(cold.gcode.as_str(), base.gcode.as_str());
    assert_eq!(cold.gcode.fingerprint(), undo.gcode.fingerprint());
}

#[test]
fn geometry_commands_gcode_and_checks_can_be_requested_independently() {
    let s = Slicer::default();
    let plan = s.plan(
        &fixture(),
        Default::default(),
        Default::default(),
        &Default::default(),
    );
    let stop = AtomicBool::new(false);
    let print = s.engine.evaluate(&plan.print, &stop).unwrap();
    assert!(print.output(&plan.commands).is_none());
    let commands = s.engine.evaluate(&plan.commands, &stop).unwrap();
    assert!(commands.output(&plan.gcode).is_none());
    assert!(commands.output(&plan.job).is_none());
    assert!(commands.output(&plan.thermal).is_none());
    assert!(commands.output(&plan.lifecycle).is_none());
    assert!(commands.output(&plan.filament).is_none());
    assert!(commands.output(&plan.timing).is_none());
    assert!(commands.output(&plan.estimate).is_none());
    assert!(commands.output(&plan.validation).is_none());
    let job = s.engine.evaluate(&plan.job, &stop).unwrap();
    assert!(job.output(&plan.gcode).is_none());
    assert!(job.output(&plan.filament).is_none());
    assert!(job.output(&plan.cooling).is_some());
    let body = s.engine.evaluate(&plan.gcode, &stop).unwrap();
    let mapping = &body.output(&plan.filament).unwrap().mapping;
    let manual = slicer::Firmware::default()
        .emit(
            &job.value,
            mapping,
            GcodeStyle::Plain,
            &plan.planning.machine.speed,
        )
        .unwrap();
    assert_eq!(manual.as_str(), body.value.as_str());
    assert_eq!(body.stats(&plan.commands.node).reused, 1);
    assert!(body.output(&plan.filament).is_some());
    assert!(body.output(&plan.timing).is_none());
    assert!(body.output(&plan.estimate).is_none());
    assert!(body.output(&plan.validation).is_none());
    let material = s.engine.evaluate(&plan.filament, &stop).unwrap();
    assert!(material.output(&plan.commands).is_none());
    assert!(material.output(&plan.speed).is_none());
    assert!(material.output(&plan.kinematics).is_none());
    let empty = preview(&s, &Plate::default(), Planning::default());
    assert!(empty.commands.steps.is_empty());
    assert!(empty.gcode.as_str().is_empty());
    assert_eq!(empty.gcode.widest_line(), None);
    assert_eq!(empty.gcode.move_for_line(0), None);
}

#[test]
fn small_relative_extrusions_carry_rounding_and_invalid_commands_fail() {
    let mapping = FilamentMapping::new(2_000_000).unwrap();
    let mut body = CommandStream {
        start: Some([-1, 0, 100]),
        steps: (0..1000)
            .map(|x| Command::Extrude {
                to: [x, 0, 100],
                feed_mm_s: 15.,
                volume_mm3: 0.0000014 * std::f64::consts::PI,
            })
            .collect(),
        notation: Default::default(),
    };
    let code = GcodeStyle::Plain
        .emit(&body, &mapping, &Default::default())
        .unwrap();
    assert_eq!(code.line(1), Some("; Assumed start X-0.001 Y0.000 Z0.100"));
    assert_eq!(code.as_str().matches("E0.000002 ").count(), 400);
    assert_eq!(code.as_str().matches("E0.000001 ").count(), 600);
    body.steps[0] = Command::Travel {
        to: [0; 3],
        feed_mm_s: 0.,
    };
    assert!(
        GcodeStyle::Plain
            .emit(&body, &mapping, &Default::default())
            .is_err()
    );
    body.steps[0] = Command::Extrude {
        to: [0; 3],
        feed_mm_s: 1.,
        volume_mm3: f64::NAN,
    };
    assert!(
        GcodeStyle::Plain
            .emit(&body, &mapping, &Default::default())
            .is_err()
    );
    body.start = None;
    assert!(
        GcodeStyle::Plain
            .emit(&body, &mapping, &Default::default())
            .is_err()
    );
}
