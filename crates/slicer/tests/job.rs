//! End-to-end tests for the machine-independent job, the time model and lowering.
use mesh::{Mesh, Plate};
use slicer::{
    Action, Dialect, FanSettings, Firmware, Heater, JobAction, JobPhase, LayerId, MoveKind, Planning,
    Report, Sequence, Slicer, Speed, ThermalSettings,
};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

#[path = "studio/prints.rs"]
#[allow(dead_code)]
mod prints;
use prints::{planning, ran, strength};

fn fixture(height: f32, duplicate: bool) -> Plate {
    let mut plate = Plate::default();
    let a = plate.add("a", Mesh::cuboid([0.; 3], [7., 7., height])).unwrap();
    if duplicate {
        plate.duplicate(a).unwrap();
    }
    plate
}

/// The first layer is without the fan. All others are long enough for its lowest speed.
fn settings() -> Planning {
    let mut p = planning();
    p.job.fan.min_percent = 100;
    p
}

fn preview(s: &Slicer, plate: &Plate, options: Planning) -> Report {
    prints::slice(s, plate, strength(15), options)
}

#[test]
fn edits_and_undo_follow_only_the_consumed_projections() {
    let s = Slicer::default();
    let plate = fixture(1., false);
    let mut o = settings();
    let base = preview(&s, &plate, o);
    o.job.thermal.nozzle_c = 222;
    let warmer = preview(&s, &plate, o);
    assert_eq!(Vec::from_iter(ran(&warmer)), ["G-code", "Print job", "Thermal"]);
    assert!(warmer.gcode.as_str().contains("M104 S222\n"));
    o.job.thermal.first_bed_c = 65;
    let bed = preview(&s, &plate, o);
    assert_eq!(Vec::from_iter(ran(&bed)), ["G-code", "Print job", "Thermal"]);
    assert!(bed.gcode.as_str().contains("M190 S65\n"));
    o.job.fan.min_percent = 50;
    let fan = preview(&s, &plate, o);
    assert_eq!(Vec::from_iter(ran(&fan)), ["Cooling", "G-code", "Part fan", "Print job"]);
    assert!(fan.gcode.as_str().contains("M106 S128\n"));
    o.job.lifecycle.prime_hundredths = 0;
    let dry = preview(&s, &plate, o);
    assert_eq!(Vec::from_iter(ran(&dry)), ["G-code", "Lifecycle", "Print job"]);
    assert!(
        !dry.job
            .events
            .iter()
            .any(|e| matches!(e.action, JobAction::Prime { .. }))
    );
    o.job.firmware.dialect = Dialect::Klipper;
    let klipper = preview(&s, &plate, o);
    assert_eq!(Vec::from_iter(ran(&klipper)), ["G-code"]);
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
    assert!(ran(&restored).is_empty());
    assert_eq!(restored.gcode.as_str(), dry.gcode.as_str());
    assert!(ran(&preview(&s, &plate, settings())).is_empty());
}

#[test]
fn the_fan_runs_again_only_on_layers_that_ask_for_another_speed() {
    let s = Slicer::default();
    let plate = fixture(1., false);
    let mut o = settings();
    preview(&s, &plate, o);
    // Every layer with the fan takes too long for its highest speed.
    o.job.fan.max_percent = 90;
    assert!(ran(&preview(&s, &plate, o)).is_empty());
    o.job.fan.first_percent = 20;
    let first = preview(&s, &plate, o);
    let runs = first.run.events.iter().filter(|(_, event)| event.action == Action::Computed);
    let layers = runs.filter(|(_, event)| event.node.name == "Part fan").map(|(at, _)| at.layer);
    // The second turns the fan on, from where the first leaves it.
    assert_eq!(BTreeSet::from_iter(layers), [0, 1].map(|layer| Some(LayerId(layer))).into());
    o.job.fan.first_percent = 101;
    let plan = s.plan_with(&plate, Default::default(), strength(15), &Default::default(), o);
    let refused = s.slice(plan, &AtomicBool::new(false)).err().unwrap();
    assert!(refused.contains("between 0 and 100%"), "{refused}");
}

#[test]
fn events_are_ordered_and_mapped_separately_from_filament_moves() {
    use JobAction::*;
    let s = Slicer::default();
    let mut o = settings();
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
            Fan { percent: 100 },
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
    let mut o = settings();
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
            // Studio sets it for every object after the first, also if it is set already.
            let restarted = sequence == Sequence::ByObject;
            assert_eq!(r.gcode.as_str().contains("M104 S230\n"), restarted);
        }
    }
}

/// Studio goes on at the slowest speed if a layer is still too short then. It never waits.
#[test]
fn short_layers_slow_down_to_the_slowest_speed_and_tell_what_is_missing() {
    let s = Slicer::default();
    let plate = fixture(0.6, true);
    let mut o = settings();
    let base = preview(&s, &plate, o);
    o.job.slowdown.min_layer_ms = 120_000;
    o.job.slowdown.min_print_mm_s = Some(Speed::new(15));
    let r = preview(&s, &plate, o);
    // The paths, their material and the retractions stay.
    let again = ["Travel", "Extrusion", "Filament", "Moves of the plan", "Path speeds"];
    assert!(again.iter().all(|stage| !ran(&r).contains(stage)), "{:?}", ran(&r));
    assert_eq!(r.machine.print.fingerprint(), base.machine.print.fingerprint());
    assert_eq!(r.run.value.filament_mm, base.run.value.filament_mm);
    let motion = &r.machine.kinematics;
    assert!(motion.slowed_moves > 0);
    for (i, m) in motion.moves.iter().enumerate() {
        let before = base.machine.kinematics.moves[i].feed_mm_s;
        let travels = r.machine.print.moves[i].kind == MoveKind::Travel;
        assert_eq!(m.feed_mm_s, if travels { before } else { before.min(15.) });
        assert!(m.peak_mm_s <= m.feed_mm_s + 1e-8);
        if i > 0 {
            assert_eq!(m.entry_mm_s, motion.moves[i - 1].exit_mm_s);
        }
    }
    let missing = |r: &Report, target| {
        for (time, c) in r.layer_times.iter().zip(&r.cooling.controls) {
            assert!(c.shortfall_ms > 0);
            assert_eq!(time.duration_ms + u64::from(c.shortfall_ms), target);
        }
    };
    missing(&r, 120_000);
    assert!(!r.gcode.as_str().contains("G4 "));
    // A longer target asks for the same speeds.
    o.job.slowdown.min_layer_ms = 130_000;
    let longer = preview(&s, &plate, o);
    assert_eq!(longer.commands.fingerprint(), r.commands.fingerprint());
    missing(&longer, 130_000);
    assert!(ran(&preview(&s, &plate, settings())).is_empty());
}

/// The fan follows the time of the layer as Studio's cooling expects it, without accelerations.
#[test]
fn a_shorter_layer_has_a_faster_fan_and_slows_down_no_more_than_it_has_to() {
    let s = Slicer::default();
    let plate = fixture(0.2, false);
    let mut o = settings();
    o.machine.retraction.distance_um = 0;
    let base = preview(&s, &plate, o);
    let travel = o.machine.speed.travel_mm_s.mm_s();
    let time = |r: &Report| {
        let moves = r.machine.kinematics.moves.iter().zip(&r.machine.extrusion.deposits);
        let printed: f64 = moves.map(|(m, d)| d.length_mm / m.feed_mm_s).sum();
        // It counts the way from the corner of the bed as well.
        let first = r.machine.print.start.unwrap().map(|um| um as f64 / 1000.);
        printed + first.iter().map(|mm| mm * mm).sum::<f64>().sqrt() / travel
    };
    let ms = (time(&base) * 1000.) as u32;
    o.job.fan = FanSettings {
        first_layers: 0,
        first_percent: 0,
        min_percent: 20,
        max_percent: 81,
        threshold_ms: 2 * ms,
        ..Default::default()
    };
    let middle = preview(&s, &plate, o);
    // In the middle between both, without the half percent.
    assert_eq!(middle.cooling.controls[0].fan_percent, 50);
    o.job.fan.threshold_ms = ms / 2;
    let long = preview(&s, &plate, o);
    assert_eq!(long.cooling.controls[0].fan_percent, 20);
    o.job.slowdown.min_layer_ms = 1;
    let unchanged = preview(&s, &plate, o);
    assert_eq!(unchanged.gcode.fingerprint(), long.gcode.fingerprint());
    o.job.slowdown.min_print_mm_s = Some(Speed::new(1));
    o.job.slowdown.min_layer_ms = ms * 2;
    o.job.fan.threshold_ms = ms * 4;
    let slower = preview(&s, &plate, o);
    assert!(slower.machine.kinematics.slowed_moves > 0);
    // Studio also counts some milliseconds for lines that only set a speed.
    let missing = f64::from(ms) / 500. - time(&slower);
    assert!((0. ..0.05).contains(&missing), "{missing}");
    // The time after the slowdown counts. It is a thousandth longer than asked for.
    assert_eq!(slower.cooling.controls[0].fan_percent, 80);
    assert!(!ran(&slower).contains("Path speeds"));
}

#[test]
fn incompatible_emitters_preserve_the_inspectable_job_and_do_not_leak_partial_text() {
    let plate = fixture(1., false);
    let s = Slicer::default();
    let mut o = settings();
    let base = preview(&s, &plate, o);
    o.job.firmware = Firmware {
        dialect: Dialect::Unsupported,
        heated_bed: false,
        part_fan: false,
        relative_e: false,
        ..Default::default()
    };
    let blocked = preview(&s, &plate, o);
    assert_eq!(Vec::from_iter(ran(&blocked)), ["G-code"]);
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
    o.job.fan.min_percent = 0;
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
    let mut o = settings();
    o.curves = slicer::Curves::Lines;
    let base = preview(&s, &plate, o);
    o.job.firmware.origin_um = [-100_000, -90_000];
    let shifted = preview(&s, &plate, o);
    // Studio rounds on the machine, so the plan depends on it, but its coordinates are the bed's.
    assert_eq!(base.job.fingerprint(), shifted.job.fingerprint());
    let check = |line: usize, [x, y, z]: [i64; 3]| {
        let words = shifted.gcode.line(line).unwrap().split_whitespace();
        let mut found = 0;
        for word in words.skip(1) {
            let um = match &word[..1] {
                "X" => x - 100_000,
                "Y" => y - 90_000,
                "Z" => z,
                _ => continue,
            };
            assert_eq!(word[1..].parse::<f64>().unwrap(), um as f64 / 1000.);
            found += 1;
        }
        found
    };
    let mut lines = 0;
    for (i, m) in shifted.machine.print.moves.iter().enumerate() {
        lines += check(shifted.gcode.line_for_move(i).unwrap(), m.to).min(1);
    }
    // No line of a move is without its place.
    assert_eq!(lines, shifted.machine.print.moves.len());
    for (i, e) in shifted.job.events.iter().enumerate() {
        if let JobAction::Position { to } | JobAction::Park { to } = e.action {
            assert_eq!(check(shifted.gcode.line_for_event(i).unwrap(), to), 3);
        }
    }
}
