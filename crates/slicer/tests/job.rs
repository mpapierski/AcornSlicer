//! End-to-end tests for the machine-independent job, the time model and lowering.
use mesh::{Mesh, Plate};
use slicer::{
    Action, Dialect, FanSettings, Firmware, Heater, JobAction, JobPhase, MoveKind, Planning, Report,
    Sequence, Slicer, Speed, ThermalSettings,
};
use std::sync::atomic::AtomicBool;

fn fixture(height: f32, duplicate: bool) -> Plate {
    let mut plate = Plate::default();
    let a = plate.add("a", Mesh::cuboid([0.; 3], [7., 7., height])).unwrap();
    if duplicate {
        plate.duplicate(a).unwrap();
    }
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
fn edits_and_undo_follow_only_the_consumed_projections() {
    let s = Slicer::default();
    let plate = fixture(1., false);
    let mut o = Planning::default();
    let base = preview(&s, &plate, o);
    o.job.thermal.nozzle_c = 222;
    let warmer = preview(&s, &plate, o);
    assert_eq!(computed(&warmer), ["G-code", "Print job", "Thermal"]);
    assert!(warmer.gcode.as_str().contains("M104 S222\n"));
    o.job.thermal.first_bed_c = 65;
    let bed = preview(&s, &plate, o);
    assert_eq!(computed(&bed), ["G-code", "Print job", "Thermal"]);
    assert!(bed.gcode.as_str().contains("M190 S65\n"));
    o.job.fan.max_percent = 50;
    let fan = preview(&s, &plate, o);
    assert_eq!(computed(&fan), ["Cooling", "G-code", "Print job"]);
    assert!(fan.gcode.as_str().contains("M106 S128\n"));
    o.job.lifecycle.prime_hundredths = 0;
    let dry = preview(&s, &plate, o);
    assert_eq!(computed(&dry), ["G-code", "Lifecycle", "Print job"]);
    assert!(
        !dry.job
            .events
            .iter()
            .any(|e| matches!(e.action, JobAction::Prime { .. }))
    );
    o.job.firmware.dialect = Dialect::Klipper;
    let klipper = preview(&s, &plate, o);
    assert_eq!(computed(&klipper), ["G-code"]);
    assert_eq!(klipper.job.fingerprint(), dry.job.fingerprint());
    assert_eq!(klipper.commands.fingerprint(), base.commands.fingerprint());
    assert_eq!(klipper.run.value.fingerprint(), base.run.value.fingerprint());
    assert!(
        klipper
            .gcode
            .as_str()
            .contains("SET_HEATER_TEMPERATURE HEATER=extruder TARGET=222\n")
    );
    assert!(klipper.gcode.as_str().contains("TURN_OFF_HEATERS\n"));
    assert!(!klipper.gcode.as_str().contains("G21\n"));
    o.job.firmware.dialect = Dialect::Marlin;
    let restored = preview(&s, &plate, o);
    assert!(computed(&restored).is_empty());
    assert_eq!(restored.gcode.as_str(), dry.gcode.as_str());
    assert!(computed(&preview(&s, &plate, Planning::default())).is_empty());
}

#[test]
fn events_are_ordered_and_mapped_separately_from_filament_moves() {
    use JobAction::*;
    let s = Slicer::default();
    let mut o = Planning::default();
    o.job.thermal = ThermalSettings {
        first_nozzle_c: 235,
        nozzle_c: 220,
        first_bed_c: 70,
        bed_c: 55,
    };
    let r = preview(&s, &fixture(1., false), o);
    let events = &r.job.events;
    let actions: Vec<_> = events.iter().map(|e| e.action).collect();
    let mut park = r.machine.print.moves.last().unwrap().to;
    park[2] += 2000;
    assert_eq!(
        actions,
        [
            Temperature {
                heater: Heater::Bed,
                celsius: 70,
                wait: true
            },
            Temperature {
                heater: Heater::Nozzle,
                celsius: 235,
                wait: true
            },
            Fan { percent: 0 },
            Home,
            Position {
                to: r.commands.start.unwrap()
            },
            Prime { hundredths_mm3: 100 },
            Temperature {
                heater: Heater::Bed,
                celsius: 55,
                wait: false
            },
            Temperature {
                heater: Heater::Nozzle,
                celsius: 220,
                wait: false
            },
            Fan { percent: 100 },
            Park { to: park },
            FinishMoves,
            Fan { percent: 0 },
            HeatersOff,
            MotorsOff
        ]
    );
    let code = &r.gcode;
    let mut last = 0;
    for (i, event) in events.iter().enumerate() {
        let line = code.line_for_event(i).unwrap();
        assert!(line > last);
        last = line;
        assert_eq!(code.event_for_line(line), Some(i));
        assert_eq!(code.move_for_line(line), None);
        let (phase, boundary) = match i {
            0..=5 => (JobPhase::Startup, 0),
            6..=8 => (JobPhase::Layer, r.cooling.controls[1].run.moves.start),
            _ => (JobPhase::Shutdown, r.machine.print.moves.len()),
        };
        assert_eq!((event.phase, event.before_move), (phase, boundary));
        if let Some(prev) = boundary.checked_sub(1) {
            assert!(code.line_for_move(prev).unwrap() < line);
        }
        if let Some(next) = code.line_for_move(boundary) {
            assert!(line < next);
        }
    }
    let off = code.line_for_event(12).unwrap();
    assert_eq!(code.line(off), Some("M104 S0"));
    assert_eq!(code.line(off + 1), Some("M140 S0"));
    assert_eq!(code.event_for_line(off + 1), Some(12));
    assert_eq!(code.line_for_event(events.len()), None);
    assert_eq!(code.event_for_line(code.line_count()), None);
    let prime = code.line_for_event(5).unwrap();
    assert_eq!(
        code.line(prime).unwrap(),
        format!("G1 E{:.6} F60", r.machine.filament.mapping.length_mm(1.))
    );
    assert_eq!(code.line(last), Some("M84"));
    for line in 4..code.line_count() {
        assert_ne!(
            code.event_for_line(line).is_some(),
            code.move_for_line(line).is_some()
        );
    }
}

#[test]
fn layer_boundaries_follow_execution_even_for_two_single_layer_objects() {
    let s = Slicer::default();
    let mut o = Planning::default();
    o.job.thermal.first_nozzle_c = 230;
    for (height, count) in [(0.2, 1), (1., 5)] {
        let plate = fixture(height, true);
        for sequence in [Sequence::ByLayer, Sequence::ByObject] {
            o.sequence = sequence;
            let r = preview(&s, &plate, o);
            let n = if sequence == Sequence::ByLayer {
                count
            } else {
                count * 2
            };
            assert_eq!(r.cooling.controls.len(), n);
            let mut end = 0;
            for (i, c) in r.cooling.controls.iter().enumerate() {
                assert_eq!(c.run.layer.0, i % count);
                assert_eq!(c.run.moves.start, end);
                end = c.run.moves.end;
                assert_eq!(r.thermal[i].nozzle_c, if i % count == 0 { 230 } else { 210 });
                assert_eq!(c.fan_percent, if i % count == 0 { 0 } else { 100 });
                let object = r.machine.print.moves[c.run.moves.start].object;
                for m in c.run.moves.clone() {
                    assert_eq!(r.cooling.index_at(m), Some(i));
                    assert_eq!(r.machine.print.moves[m].layer, c.run.layer);
                    if sequence == Sequence::ByObject {
                        assert_eq!(r.machine.print.moves[m].object, object);
                    }
                }
            }
            assert_eq!(r.cooling.index_at(end), None);
            assert_eq!(end, r.machine.print.moves.len());
            assert_eq!(
                r.job
                    .events
                    .iter()
                    .filter(|e| matches!(e.action, JobAction::Home))
                    .count(),
                1
            );
            let restarted = sequence == Sequence::ByObject && count > 1;
            assert_eq!(r.gcode.as_str().contains("M104 S230\n"), restarted);
        }
    }
}

#[test]
fn minimum_time_resolves_motion_at_the_floor_then_waits_with_a_real_stop() {
    let s = Slicer::default();
    let plate = fixture(0.6, true);
    let mut o = Planning::default();
    let base = preview(&s, &plate, o);
    o.job.slowdown.min_layer_ms = 120_000;
    o.job.slowdown.min_print_mm_s = Some(Speed::new(15));
    let r = preview(&s, &plate, o);
    assert_eq!(
        computed(&r),
        [
            "Commands",
            "Cooling",
            "Estimate",
            "G-code",
            "Layer times",
            "Print job",
            "Slowdown",
            "Timing"
        ]
    );
    let motion = &r.machine.kinematics;
    assert!(motion.slowed_moves > 0);
    assert_eq!(
        r.machine.extrusion.fingerprint(),
        base.machine.extrusion.fingerprint()
    );
    assert_eq!(
        r.machine.retraction.fingerprint(),
        base.machine.retraction.fingerprint()
    );
    assert_eq!(r.machine.print.fingerprint(), base.machine.print.fingerprint());
    assert_eq!(r.run.value.filament_mm, base.run.value.filament_mm);
    for (i, m) in motion.moves.iter().enumerate() {
        let nominal = base.machine.kinematics.moves[i].feed_mm_s;
        let expected = if r.machine.print.moves[i].kind == MoveKind::Travel {
            nominal
        } else {
            nominal.min(15.)
        };
        assert_eq!(m.feed_mm_s, expected);
        assert!(m.peak_mm_s <= m.feed_mm_s + 1e-8);
        if i > 0 {
            assert_eq!(m.entry_mm_s, motion.moves[i - 1].exit_mm_s);
        }
    }
    let mut waits = 0.;
    for (i, control) in r.cooling.controls.iter().enumerate() {
        let ms = control.dwell_ms;
        waits += ms as f64 / 1000.;
        let end = control.run.moves.end;
        assert!(ms > 0);
        assert!((120000..=120001).contains(&r.layer_times[i].duration_ms));
        assert_eq!(motion.moves[end - 1].exit_mm_s, 0.);
        let (index, _) = r
            .job
            .events
            .iter()
            .enumerate()
            .find(|(_, e)| e.before_move == end && e.action == JobAction::Dwell { ms })
            .unwrap();
        let line = r.gcode.line_for_event(index).unwrap();
        assert_eq!(r.gcode.line(line).unwrap(), format!("G4 P{ms}"));
    }
    assert_eq!(r.machine.kinematics.waiting_seconds(), waits);
    let target = r.cooling.controls.len() as f64 * 120.;
    assert!((target..target + 0.004).contains(&r.run.value.seconds()));
    o.job.slowdown.min_layer_ms = 130_000;
    let longer = preview(&s, &plate, o);
    assert_eq!(
        computed(&longer),
        [
            "Cooling",
            "Estimate",
            "G-code",
            "Layer times",
            "Print job",
            "Slowdown",
            "Timing"
        ]
    );
    assert_eq!(longer.commands.fingerprint(), r.commands.fingerprint());
    assert!(computed(&preview(&s, &plate, Planning::default())).is_empty());
}

#[test]
fn fan_curve_and_moderate_slowdown_reuse_nominal_motion() {
    let s = Slicer::default();
    let plate = fixture(0.2, false);
    let mut o = Planning::default();
    let base = preview(&s, &plate, o);
    let ms = base.layer_times[0].duration_ms as u32;
    o.job.fan = FanSettings {
        first_layers: 0,
        first_percent: 0,
        min_percent: 20,
        max_percent: 80,
        threshold_ms: 2 * ms,
        ..Default::default()
    };
    let middle = preview(&s, &plate, o);
    assert_eq!(middle.cooling.controls[0].fan_percent, 50);
    o.job.fan.threshold_ms = ms / 2;
    let long = preview(&s, &plate, o);
    assert_eq!(long.cooling.controls[0].fan_percent, 20);
    o.job.slowdown.min_layer_ms = 1;
    let unchanged = preview(&s, &plate, o);
    assert_eq!(computed(&unchanged), ["Cooling", "Slowdown"]);
    assert_eq!(unchanged.gcode.fingerprint(), long.gcode.fingerprint());
    o.job.slowdown.min_print_mm_s = Some(Speed::new(1));
    o.job.slowdown.min_layer_ms = ms * 2;
    let slower = preview(&s, &plate, o);
    assert_eq!(slower.cooling.controls[0].dwell_ms, 0);
    assert!(slower.machine.kinematics.slowed_moves > 0);
    assert!(slower.layer_times[0].duration_ms >= u64::from(ms) * 2);
    assert_eq!(slower.cooling.controls[0].fan_percent, 80);
    assert_eq!(slower.run.stats(&slower.plan.nominal.as_ref().unwrap().node).computed, 0);
}

#[test]
fn incompatible_emitters_preserve_the_inspectable_job_and_do_not_leak_partial_text() {
    let plate = fixture(1., false);
    let s = Slicer::default();
    let mut o = Planning::default();
    let base = preview(&s, &plate, o);
    o.job.firmware = Firmware {
        dialect: Dialect::Unsupported,
        heated_bed: false,
        part_fan: false,
        relative_e: false,
        ..Default::default()
    };
    let blocked = preview(&s, &plate, o);
    assert_eq!(computed(&blocked), ["G-code"]);
    assert_eq!(blocked.job.fingerprint(), base.job.fingerprint());
    assert_eq!(blocked.gcode.diagnostics.len(), 4);
    assert!(blocked.gcode.as_str().is_empty());
    assert_eq!(blocked.gcode.line_for_move(0), None);
    o.job.firmware = Firmware {
        heated_bed: false,
        part_fan: false,
        ..Default::default()
    };
    o.job.thermal.first_bed_c = 0;
    o.job.thermal.bed_c = 0;
    o.job.fan.max_percent = 0;
    let passive = preview(&s, &plate, o);
    assert!(passive.gcode.diagnostics.is_empty());
    assert!(passive.gcode.as_str().contains("M109 S210"));
    for code in ["M140", "M190", "M106", "M107"] {
        assert!(!passive.gcode.as_str().contains(code));
    }
    o.job.thermal.first_nozzle_c = 0;
    let missing = preview(&s, &plate, o);
    assert_eq!(missing.gcode.line_count(), 0);
    assert!(missing.gcode.diagnostics[0].contains("nozzle"));
    let empty = preview(&s, &Plate::default(), o);
    assert!(empty.job.events.is_empty());
    assert!(empty.gcode.diagnostics.is_empty());
    assert!(empty.gcode.as_str().is_empty());
}

#[test]
fn bed_origin_is_applied_once_at_lowering_including_lifecycle_moves() {
    let s = Slicer::default();
    let plate = fixture(0.6, false);
    let mut o = Planning::default();
    let base = preview(&s, &plate, o);
    o.job.firmware.origin_um = [-100_000, -90_000];
    let shifted = preview(&s, &plate, o);
    assert_eq!(computed(&shifted), ["G-code"]);
    assert_eq!(base.job.fingerprint(), shifted.job.fingerprint());
    let check = |line: usize, [x, y, z]: [i64; 3]| {
        let prefix = format!(
            "G1 X{:.3} Y{:.3} Z{:.3}",
            (x - 100000) as f64 / 1000.,
            (y - 90000) as f64 / 1000.,
            z as f64 / 1000.
        );
        assert!(shifted.gcode.line(line).unwrap().starts_with(&prefix));
    };
    for (i, m) in shifted.machine.print.moves.iter().enumerate() {
        check(shifted.gcode.line_for_move(i).unwrap(), m.to);
    }
    for (i, e) in shifted.job.events.iter().enumerate() {
        if let JobAction::Position { to } | JobAction::Park { to } = e.action {
            check(shifted.gcode.line_for_event(i).unwrap(), to);
        }
    }
}

#[test]
fn continuing_at_the_floor_reports_a_shortfall_without_forcing_a_stop() {
    let slicer = Slicer::default();
    let plate = fixture(0.6, false);
    let mut options = Planning::default();
    options.job.slowdown.min_layer_ms = 60_000;
    options.job.slowdown.min_print_mm_s = Some(Speed::new(20));
    let waited = preview(&slicer, &plate, options);
    assert!(
        waited
            .cooling
            .controls
            .iter()
            .all(|c| c.dwell_ms > 0 && c.shortfall_ms == 0)
    );
    options.job.slowdown.at_floor = slicer::CoolingAtFloor::Continue;
    let moving = preview(&slicer, &plate, options);
    assert_eq!(
        moving.machine.print.fingerprint(),
        waited.machine.print.fingerprint()
    );
    assert_eq!(moving.run.stats(&moving.plan.nominal.as_ref().unwrap().node).reused, 1);
    assert_eq!(moving.run.stats(&moving.plan.kinematics.node).computed, 1);
    assert_eq!(moving.commands.fingerprint(), waited.commands.fingerprint());
    assert!(moving.machine.kinematics.waits.is_empty());
    assert!(!moving.gcode.as_str().contains("G4 "));
    assert_eq!(moving.machine.kinematics.waiting_seconds(), 0.);
    for (time, c) in moving.layer_times.iter().zip(&moving.cooling.controls) {
        assert!(c.shortfall_ms > 0);
        assert_eq!(time.duration_ms + u64::from(c.shortfall_ms), 60_000);
        assert_eq!(time.dwell_ms, 0);
        assert_eq!(c.fan_percent, if c.run.layer.0 == 0 { 0 } else { 100 });
    }
    options.job.slowdown.at_floor = slicer::CoolingAtFloor::Dwell;
    let restored = preview(&slicer, &plate, options);
    assert_eq!(restored.gcode.fingerprint(), waited.gcode.fingerprint());
    assert!(computed(&restored).is_empty());
}
