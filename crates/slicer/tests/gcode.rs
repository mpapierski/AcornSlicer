use mesh::{Mesh, Plate};
use slicer::{
    Command, CommandStream, Curves, FilamentMapping, GcodeStyle, HopStrategy, JobAction, MachineStep,
    MoveKind, Planning, Report, Sequence, Slicer,
};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

#[path = "studio/prints.rs"]
#[allow(dead_code)]
mod prints;
use prints::{planning, ran, strength};

fn fixture() -> Plate {
    let mut plate = Plate::default();
    let first = plate.add("first", Mesh::cuboid([0.; 3], [15., 12., 2.])).unwrap();
    let second = plate.duplicate(first).unwrap();
    // A warning must not prevent inspection. Include negative sub-mm
    // coordinates and nonuniform inter-object travels in the round trip.
    plate.get_mut(first).unwrap().offset[0] = -0.6;
    plate.get_mut(second).unwrap().offset[0] = 150.3;
    plate
}

/// Every travel between objects and layers lifts, straight up, and every move is a line.
fn settings() -> Planning {
    let mut p = Planning { curves: Curves::Lines, ..planning() };
    p.hop.height_um = 400;
    p.hop.strategy = HopStrategy::Normal;
    p.machine.retraction.on_layer_change = true;
    p
}

fn preview(s: &Slicer, plate: &Plate, options: Planning) -> Report {
    prints::slice(s, plate, strength(15), options)
}

/// Parse the emitted subset independently, including feed units, signs and all that lines leave
/// out because it stays.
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
    let start = machine.print.start.unwrap();
    let [x, y, z] = start.map(|um| um as f64 / 1000.);
    let events = &report.job.events;
    let position = events.iter().position(|e| matches!(e.action, JobAction::Position { .. })).unwrap();
    let positioning = code.line_for_event(position).unwrap();
    assert_eq!(
        lines[positioning].split(" ; ").next().unwrap(),
        format!("G1 X{x:.3} Y{y:.3} Z{z:.3} F300")
    );
    assert_eq!(lines[1..4], ["G21", "G90", "M83"]);
    assert!((0..=positioning).all(|line| code.move_for_line(line).is_none()));
    assert_eq!(machine.print.start, report.commands.start);
    assert_eq!(report.commands.steps.len(), machine.steps().count());
    assert_eq!(code.line(lines.len()), None);
    assert_eq!(code.move_for_line(lines.len()), None);
    assert_eq!(code.line_for_move(machine.print.moves.len()), None);

    let mut steps = machine.steps().enumerate();
    let (mut at, mut feed) = (start, 300.);
    let mut index = 0;
    let mut deposited = 0.;
    let mut net_e = 0.;
    let mut pulls = 0;
    let mut capped = false;
    let speeds = &report.plan.planning.machine;
    let diameter_nm = speeds.extrusion.filament_diameter_nm;
    let area = std::f64::consts::PI * (f64::from(diameter_nm) / 2e6).powi(2);
    // The last digits of a length of filament, and of a feed: Studio does not write a new one if
    // whole millimetres per minute stay.
    let (rounded_e, rounded_f) = (0.500_001e-5, 1.);
    let of_moves = (positioning + 1..lines.len()).filter(|&line| code.move_for_line(line).is_some());
    for line in of_moves {
        let text = lines[line];
        assert_eq!(code.line(line), Some(text));
        let (body, comment) = text.split_once(" ; ").unwrap_or((text, ""));
        let mut words = body.split_whitespace();
        assert_eq!(words.next(), Some("G1"), "{text}");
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
        feed = f.unwrap_or(feed);
        if axes == [None; 3] && e.is_none() {
            assert!(f.is_some(), "{text}");
            continue;
        }
        let (ordinal, step) = steps.next().unwrap();
        assert_eq!(code.move_for_line(line), Some(index));
        let expected = match step {
            MachineStep::Filament(event) => {
                pulls += 1;
                assert_eq!(axes, [None; 3]);
                assert_eq!(event.before_move, index);
                assert!(code.line_for_move(index).unwrap() > line);
                assert_eq!(feed, f64::from(event.speed_mm_s) * 60.);
                assert_eq!(e.unwrap(), event.delta_nm as f64 / 1e6);
                net_e += e.unwrap();
                if event.delta_nm < 0 { "retract" } else { "prime" }
            }
            MachineStep::Motion { movement, deposit, filament_mm, rate, motion, .. } => {
                assert_eq!(code.line_for_move(index), Some(line));
                for (at, axis) in at.iter_mut().zip(axes) {
                    *at = axis.map_or(*at, |v| (v * 1000.).round() as i64);
                }
                assert_eq!(at, movement.to);
                let error = rate.actual_mm_s * 60. - feed;
                assert!(error.abs() < rounded_f, "feed error {error}");
                // Studio leaves the limits of the axes to the printer. They only cost time.
                assert!(motion.feed_mm_s <= rate.actual_mm_s + 1e-9);
                capped |= motion.feed_mm_s < rate.actual_mm_s;
                index += 1;
                if movement.kind == MoveKind::Travel {
                    assert_eq!(e, None);
                    "travel"
                } else {
                    let Command::Extrude { volume_mm3, .. } = report.commands.steps[ordinal] else {
                        panic!("expected volumetric extrusion at step {ordinal}")
                    };
                    let e = e.unwrap();
                    assert_eq!(volume_mm3, deposit.volume_mm3);
                    assert_eq!(filament_mm, deposit.volume_mm3 / area);
                    assert!((e - filament_mm).abs() <= rounded_e);
                    // Both ends are in whole micrometres, on each axis.
                    let length = deposit.length_mm + 0.0015;
                    let flow = (e - rounded_e) * area / length * (feed - rounded_f) / 60.;
                    assert!(flow <= speeds.speed.max_flow_mm3_s(), "{text}: {flow} mm³/s");
                    deposited += e;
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
    assert!(steps.next().is_none());
    assert!(pulls > 0 && capped);
    assert_eq!(net_e, 0.);
    assert_eq!(index, machine.print.moves.len());
    let error = deposited - report.run.value.filament_mm;
    assert!(error.abs() < rounded_e * machine.print.moves.len() as f64);
}

#[test]
fn diameter_edits_only_change_deposited_e_and_material_totals() {
    let s = Slicer::default();
    let plate = fixture();
    let mut options = Planning { gcode: GcodeStyle::Annotated, ..settings() };
    options.profile.axes.velocity_mm_s = [30, 60, 3];
    let initial = preview(&s, &plate, options);
    check_body(&initial);
    let mut wider = options;
    wider.machine.extrusion.filament_diameter_nm = 2_850_000;
    let changed = preview(&s, &plate, wider);
    check_body(&changed);
    let text = ["Estimate", "Filament", "G-code", "Layer G-code", "Part fan"];
    assert_eq!(ran(&changed), BTreeSet::from(text));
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
                .is_some_and(|e| matches!(initial.job.events[e].action, JobAction::Prime { .. }))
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
            let mut options = Planning { sequence, gcode, ..settings() };
            options.machine.speed.max_flow_milli = 3010;
            options.profile.axes.velocity_mm_s = [30, 60, 3];
            let report = preview(&s, &plate, options);
            assert!(!report.machine.validation.warnings.is_empty());
            assert!(report.gcode.as_str().contains("X-."));
            check_body(&report);
        }
    }
}

#[test]
fn formatting_timing_and_validation_do_not_invalidate_the_motion_body() {
    let s = Slicer::default();
    let plate = fixture();
    let mut options = settings();
    let base = preview(&s, &plate, options);
    options.gcode = GcodeStyle::Annotated;
    let annotated = preview(&s, &plate, options);
    assert_eq!(ran(&annotated), BTreeSet::from(["G-code"]));
    assert_ne!(annotated.gcode.fingerprint(), base.gcode.fingerprint());
    assert_eq!(
        annotated.event(&annotated.plan.gcode).unwrap().input,
        slicer::Fingerprint::of(&(&base.job, &base.machine.filament.mapping))
    );
    let times =
        BTreeSet::from(["Cooled motion", "Cooling", "Estimate", "Layer times", "Motion limits", "Timing"]);
    let mut before = annotated.run.value.seconds();
    for limits in [[120; 3], [10; 3]] {
        options.profile.axes.acceleration_mm_s2 = [120, 120, 20];
        options.profile.axes.velocity_mm_s = limits;
        let slower = preview(&s, &plate, options);
        assert_eq!(ran(&slower), times);
        assert!(slower.run.value.seconds() > before);
        before = slower.run.value.seconds();
        assert_eq!(slower.gcode.fingerprint(), annotated.gcode.fingerprint());
    }
    options.profile.build_height_um = 800;
    let invalid = preview(&s, &plate, options);
    assert_eq!(ran(&invalid), BTreeSet::from(["Validation"]));
    let undo = preview(&s, &plate, settings());
    assert!(ran(&undo).is_empty());
    let cold = preview(&Slicer::default(), &plate, settings());
    assert_eq!(cold.gcode.as_str(), base.gcode.as_str());
    assert_eq!(cold.gcode.fingerprint(), undo.gcode.fingerprint());
}

#[test]
fn geometry_commands_gcode_and_checks_can_be_requested_independently() {
    let s = Slicer::default();
    let plan =
        s.plan_with(&fixture(), Default::default(), strength(15), &Default::default(), settings());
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
    let empty = preview(&s, &Plate::default(), settings());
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
