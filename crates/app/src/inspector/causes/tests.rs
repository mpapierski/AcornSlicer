use super::super::graph::combinations::{Local, bench, slice, standard};
use super::*;
use mesh::{Mesh, Plate};
use slicer::Slicer;
use std::cell::Cell;

thread_local!(pub static JOINS: Cell<usize> = const { Cell::new(0) });

fn preview(engine: &Slicer, plate: &Plate, edits: &[(OptionKey, f32)]) -> Report {
    let mut o = standard();
    edits.iter().for_each(|&(key, value)| key.set(&mut o, value));
    slice(engine, plate, &o, &Local::new())
}

/// The cause of a new run by the lists of sources.
fn listed(trace: &Trace, at: Address) -> Found {
    let run = &trace.stages.report.run;
    let (mut seen, mut open) = (HashSet::from([at]), vec![at]);
    trace.new_run(at)?;
    let mut cause = Cause::default();
    while let Some(at) = open.pop() {
        let (node, edited) = trace.new_run(at).unwrap();
        let mut sources = run.sources(node, at.layer);
        sources.retain(|&at| trace.new_run(at).is_some());
        let first = edited == 0 && sources.is_empty();
        cause.join(&Cause { edited, stage: first.then_some((node.id, node.name)) });
        open.extend(sources.into_iter().filter(|&at| seen.insert(at)));
    }
    Some(cause)
}

#[test]
fn causes_of_runs_are_those_of_the_lists_of_sources() {
    use OptionKey::*;
    let (engine, mut plate) = (Slicer::default(), bench());
    let id = plate.add("low", Mesh::cuboid([0.; 3], [10., 10., 1.6])).unwrap();
    plate.get_mut(id).unwrap().offset[1] = 20.;
    let mut moved = plate.clone();
    moved.get_mut(id).unwrap().offset[0] += 0.7;
    let before = preview(&engine, &plate, &[]);
    for (plate, edits) in [
        (&plate, &[(Walls, 3.)][..]),
        (&plate, &[(SparsePattern, 2.), (TopWidth, 0.5)]),
        (&plate, &[(LayerHeight, 0.16)]),
        (&moved, &[]),
        (&moved, &[(Infill, 30.)]),
    ] {
        let now = preview(&engine, plate, edits);
        let previews = [&before, &now].map(Stages::new);
        let runs = previews.each_ref().map(Stages::runs);
        let edited = edits.iter().fold(0, |all, &(key, _)| all | bit(key));
        let mut all = Cause::default();
        // The plate is traced through all of its objects.
        for (i, object) in [0, 1].into_iter().flat_map(|i| [Some(0), Some(1), None].map(|object| (i, object))) {
            let trace = Trace {
                stages: &previews[i],
                others: &runs[1 - i],
                object: object.map(|object| now.plan.branches[object].id),
                edited,
            };
            let mut behind = Behind::new(&previews[i].report.run, join);
            for &at in previews[i].report.run.events.keys() {
                let found = behind.run(at, &|behind, at| trace.run(behind, at));
                assert_eq!(found, listed(&trace, at), "{at:?} after {edits:?}");
                all.join(&found.unwrap_or_default());
            }
        }
        // A move has no setting, so only a stage can stand for it.
        assert_eq!(all.edited, edited);
        assert!(all.stage.is_some() || !edits.is_empty(), "{edits:?}");
    }
}

/// Most stages know the place of their layer from the heights of all. That makes the first stage
/// of every layer a source of each of their runs.
#[test]
fn work_for_causes_follows_the_number_of_layers() {
    let engine = Slicer::default();
    let joins = |height| {
        let mut plate = Plate::new([256.; 2]);
        plate.add("tower", Mesh::cuboid([0.; 3], [10., 10., height])).unwrap();
        let before = preview(&engine, &plate, &[]);
        let now = preview(&engine, &plate, &[(OptionKey::Walls, 3.)]);
        JOINS.set(0);
        assert!(!Causes::new(&before, &now).outputs.is_empty());
        JOINS.get()
    };
    let (low, high) = (joins(8.), joins(32.));
    assert!(high < 5 * low, "{low} {high}");
}
