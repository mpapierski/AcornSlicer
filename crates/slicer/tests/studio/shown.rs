// SPDX-License-Identifier: AGPL-3.0-only
//! What the views and the archive tell about a print with Bambu Studio's algorithms: it comes
//! from the stages that decide on the print, and nothing works for it unseen.
use super::prints::{plan_with_templates, plate_with, standard};
use mesh::Plate;
use slicer::{Action, Planning, Report, Slicer};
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

/// How often stages with this name ran, and how often they did not have to.
fn runs(r: &Report, name: &str) -> [usize; 2] {
    let events = || r.run.events.values().filter(|event| event.node.name == name);
    let reused = events().filter(|event| event.action == Action::Reused).count();
    [events().count() - reused, reused]
}

const DRAWN: [&str; 3] = ["Drawn insides", "Drawn masks", "Drawn fill areas"];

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
