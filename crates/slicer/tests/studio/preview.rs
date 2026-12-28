// SPDX-License-Identifier: AGPL-3.0-only
//! What the views and the archive tell about a print with Bambu Studio's algorithms: it comes
//! from the stages that decide on the print, and nothing works for it unseen.
use super::prints::{plan_with_templates, plate_with, standard};
use mesh::{Mesh, Plate};
use slicer::{Action, LayerId, Planning, Report, Routing, Slicer, area_mm2};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

fn slice(engine: &Slicer, plate: &Plate, edit: impl FnOnce(&mut Planning)) -> Report {
    let plan = plan_with_templates(engine, plate, standard(), true, edit).with_replay();
    let report = engine.slice(plan, &AtomicBool::new(false)).unwrap();
    assert!(report.gcode.diagnostics.is_empty(), "{:?}", report.gcode.diagnostics);
    report
}

fn joint() -> Plate {
    plate_with("joint", include_bytes!("joint.stl"))
}

fn alone(mesh: Mesh) -> Plate {
    let mut plate = Plate::new([256.; 2]);
    plate.add("part", mesh).unwrap();
    plate
}

fn disc() -> Mesh {
    let at = |i: usize, z| {
        let turn = std::f64::consts::TAU * (i % 96) as f64 / 96.;
        [8. * turn.cos() as f32, 8. * turn.sin() as f32, z]
    };
    let mut mesh = Mesh::new();
    for i in 0..96 {
        let ([a, b], [c, d]) = ([0., 1.].map(|z| at(i, z)), [0., 1.].map(|z| at(i + 1, z)));
        for [p, q, r] in [[a, c, d], [a, d, b], [[0.; 3], c, a], [[0., 0., 1.], b, d]] {
            mesh.push_triangle(p, q, r);
        }
    }
    mesh
}

/// How often stages with this name ran, and how often they did not have to.
fn runs(r: &Report, name: &str) -> [usize; 2] {
    let events = || r.run.events.values().filter(|event| event.node.name == name);
    let reused = events().filter(|event| event.action == Action::Reused).count();
    [events().count() - reused, reused]
}

const DRAWN: [&str; 4] = ["Drawn insides", "Drawn masks", "Drawn fill areas", "Drawn overhangs"];

/// Each area for the views is made once, by a stage that the panel shows.
#[test]
fn areas_are_drawn_by_stages_of_their_layers() {
    let (engine, plate) = (Slicer::default(), joint());
    let first = slice(&engine, &plate, |_| {});
    let layers = first.layers.len();
    for name in DRAWN {
        let [ran, reused] = runs(&first, name);
        assert!(ran > 0 && ran + reused == layers, "{name}: {ran} and {reused} of {layers}");
    }
    assert_eq!(runs(&first, "Body replay"), [1, 0]);
    // What does not change an area does not draw it again.
    let slower = slice(&engine, &plate, |p| p.machine.speed.infill_mm_s = slicer::Speed::new(100));
    for name in DRAWN {
        assert_eq!(runs(&slower, name), [0, layers], "{name}");
    }
    assert_eq!(runs(&slower, "Body replay"), [1, 0]);
    let undone = slice(&engine, &plate, |_| {});
    for name in DRAWN {
        assert_eq!(runs(&undone, name), [0, layers], "{name}");
    }
    assert_eq!(runs(&undone, "Body replay"), [0, 1]);
}

/// Stages that only the paths of the µm grid need, or that decide on nothing any more.
#[test]
fn plans_with_the_ports_have_no_work_of_the_older_order() {
    let r = slice(&Slicer::default(), &joint(), |_| {});
    for name in ["Hop areas", "Top moves", "Kinematics", "Slowdown", "Timing"] {
        assert_eq!(runs(&r, name), [0, 0], "{name}");
    }
    assert!(r.plan.branches[0].exposed_tops.is_none());
    assert!(r.plan.nominal.is_none());
    assert!(r.layer_times.iter().all(|layer| layer.nominal_ms.is_none() && layer.duration_ms > 0));
    // The older order still has all of them.
    let older = slice(&Slicer::default(), &joint(), |p| p.routing = Routing::Shorter);
    assert!(!older.plan.branches[0].is_native());
    assert!(older.plan.branches[0].exposed_tops.is_some());
    for name in ["Hop areas", "Top moves", "Kinematics", "Slowdown", "Timing"] {
        assert_ne!(runs(&older, name), [0, 0], "{name}");
    }
    assert!(older.layer_times.iter().all(|layer| layer.nominal_ms.is_some()));
}

/// The upper half reaches 10 mm beyond the lower one. Studio takes 30% of a line as supported.
#[test]
fn the_areas_shown_for_lifts_are_those_that_decide() {
    let mut mesh = Mesh::cuboid([0.; 3], [10., 10., 1.]);
    for &[a, b, c] in Mesh::cuboid([0., 0., 1.], [20., 10., 2.]).positions.as_chunks().0 {
        mesh.push_triangle(a, b, c);
    }
    let plate = alone(mesh);
    let r = slice(&Slicer::default(), &plate, |_| {});
    let b = &r.plan.branches[0];
    let stage = b.hop_stage.as_ref().unwrap();
    assert_eq!(stage.name, "Overhangs under travels");
    assert_eq!(r.run.stats(stage).logical, r.layers.len());
    let shown = b.hop_areas.as_ref().unwrap();
    for i in 0..r.layers.len() {
        let area = area_mm2(r.run.layer_output(shown, LayerId(i)).unwrap());
        let expected = if i == 5 { (10. - 0.3 * 0.42) * 10. } else { 0. };
        assert!((area - expected).abs() < 0.05, "layer {i}: {area} mm²");
    }
    // Without a lift by areas there is nothing to show.
    let spiral = slice(&Slicer::default(), &plate, |p| p.hop.strategy = slicer::HopStrategy::Spiral);
    assert!(spiral.plan.branches[0].hop_areas.is_none());
}

/// Minutes that the printer counts down from, by its first mark.
fn first_mark(r: &Report) -> u64 {
    let mut lines = r.gcode.as_str().lines();
    lines.find_map(|line| line.strip_prefix("M73 P0 R")).unwrap().parse().unwrap()
}

#[test]
fn a_print_has_one_time() {
    let engine = Slicer::default();
    let r = slice(&engine, &joint(), |_| {});
    let seconds = r.run.value.seconds();
    let [before, total] = r.x1c_time().unwrap().seconds();
    assert_eq!(seconds, total);
    assert!(before > 0. && before < total);
    assert_eq!(((seconds + 0.5) / 60.) as u64, first_mark(&r));
    assert_eq!(r.x1c_progress().unwrap()[0].remaining_minutes, first_mark(&r));
    // What the views need of our own motion stays.
    let peaks = r.run.value.peaks;
    assert!(peaks.flow_mm3_s > 0. && peaks.average_mm_s > 0.);
    // Without the printer's procedures there is only the time of the moves.
    let plan = plan_with_templates(&engine, &joint(), standard(), true, |_| {});
    let plan = plan.with_procedures(Default::default());
    let moves = engine.slice(plan, &AtomicBool::new(false)).unwrap();
    assert!(moves.x1c_time().is_none());
    let timing = moves.run.output(&moves.plan.timing).unwrap();
    assert_eq!(moves.run.value.seconds(), timing.seconds());
    assert!(timing.seconds() > 0. && timing.seconds() < seconds);
}

/// Labels can go on from layer to layer, so that a plan of moves has others than the listing.
#[test]
fn labels_and_arcs_are_those_of_the_listing() {
    let block = Mesh::cuboid([0.; 3], [12., 9., 1.]);
    for (plate, arcs) in [(joint(), None), (alone(disc()), Some(true)), (alone(block), Some(false))] {
        let r = slice(&Slicer::default(), &plate, |p| p.brim.auto = false);
        let mut counts = BTreeMap::new();
        for (i, line) in r.gcode.as_str().lines().enumerate() {
            if r.gcode.procedure_for_line(i).is_none() {
                let start = line.split([':', 'X']).next().unwrap();
                *counts.entry(start).or_insert(0) += 1;
            }
        }
        let count = |start| counts.get(start).copied().unwrap_or(0);
        let tags = r.x1c_viewer_tags().unwrap();
        assert_eq!(tags.features, count("; FEATURE"));
        assert_eq!(tags.widths, count("; LINE_WIDTH"));
        assert_eq!(tags.layers, count("; CHANGE_LAYER"));
        assert_eq!(tags.arcs, count("G2 ") + count("G3 "));
        assert_eq!(tags.layers, r.layers.len());
        assert_eq!(tags.max_z_um, 200 * tags.layers as i64);
        assert!(tags.features > 0 && tags.widths > 0);
        if let Some(arcs) = arcs {
            assert_eq!(tags.arcs > 0, arcs);
        }
    }
}
