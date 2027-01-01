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

/// The edited settings of all new runs behind a run.
fn settings_behind(trace: &Trace, at: Address) -> u128 {
    let run = &trace.stages.report.run;
    let (mut seen, mut open, mut edited) = (HashSet::from([at]), vec![at], 0);
    while let Some(at) = open.pop() {
        edited |= trace.new_run(at).map_or(0, |(_, edited)| edited);
        let sources = run.sources(trace.stages.nodes[&at.node], at.layer);
        open.extend(sources.into_iter().filter(|&at| seen.insert(at)));
    }
    edited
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
        let moved = if first { settings_behind(trace, at) } else { 0 };
        let stage = (first && moved == 0).then_some((node.id, node.name));
        cause.join(&Cause { edited: edited | moved, stage });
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
            let object = object.map(|object| now.plan.branches[object].id);
            let trace = Trace::new(&previews[i], &runs[1 - i], object, edited);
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

/// The installed presets for the X1 Carbon.
fn x1_carbon() -> Option<(profiles::Registry, profiles::Job)> {
    let path = std::path::Path::new("/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json");
    if !path.is_file() {
        return None;
    }
    let mut registry = profiles::Registry::native();
    registry.import_manifest(path).unwrap();
    let printer = profiles::Id::new("Bambulab", "Bambu Lab X1 Carbon 0.4 nozzle");
    let job = registry.job_for(&printer, None).unwrap();
    Some((registry, job))
}

/// Also for what it does to the scripts of the printer and to the checks of the file, and if it
/// turns a stage on or off.
#[test]
fn every_edit_is_its_own_reason() {
    let Some((registry, job)) = x1_carbon() else { return };
    let mut alone = Plate::new([256.; 2]);
    let part = bench().objects()[0].mesh.as_ref().clone();
    let id = alone.add("part", part).unwrap();
    let mut both = alone.clone();
    both.duplicate(id).unwrap();
    let mut one_by_one = job.clone();
    one_by_one.overrides.sequence = Some(slicer::Sequence::ByObject);
    let mut wrong = Vec::new();
    for (mut plate, job) in [(alone, job), (both, one_by_one)] {
        plate.arrange();
        wrong.extend(edits_without_a_reason(&registry, &job, &plate));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Each setting of the job alone, and what its edit changes without being the reason.
fn edits_without_a_reason(registry: &profiles::Registry, job: &profiles::Job, plate: &Plate) -> Vec<String> {
    use crate::{options::OptionEditor, switches::Pick};
    let options = registry.resolve(job).unwrap().options;
    let engine = Slicer::default();
    let slice = |job: &profiles::Job| {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let mut plate = plate.clone();
        registry.resolve(job).unwrap().update_plate(&mut plate);
        let all = plate_archive::slice_preview(&engine, registry, job, &plate, None, &Default::default(), &stop);
        all.unwrap().report
    };
    let before = slice(job);
    let mut edited = Vec::new();
    for key in OptionKey::ALL {
        let mut values = [1, -1].map(|way| {
            let mut o = options;
            key.step(&mut o, way);
            key.get(&o)
        });
        values.sort_by(f32::total_cmp);
        // Zero turns some stages off.
        for value in values.into_iter().chain([0.]) {
            let (mut o, mut job) = (options, job.clone());
            if (key.spec().min..=key.spec().max).contains(&value) && value != key.get(&options) {
                key.set(&mut o, value);
                job.overrides.capture(key, &o);
                edited.push((format!("{key:?} {value}"), job));
            }
        }
    }
    for switch in Switch::ALL {
        for (name, pick) in Pick::all(switch) {
            let mut job = job.clone();
            pick.put_in_job(&mut job.overrides);
            edited.push((format!("{switch:?} {name}"), job));
        }
    }
    let parts = plate.objects().len();
    let mut wrong = Vec::new();
    for (what, job) in edited {
        let now = slice(&job);
        for (way, before, now) in [("edited", &before, &now), ("undone", &now, &before)] {
            for (at, cause) in Causes::new(before, now).outputs {
                if cause.edited == 0 || cause.stage.is_some() {
                    wrong.push(format!("{parts} parts, {what}, {way}: {at:?} {cause:?}"));
                }
            }
        }
    }
    wrong.sort();
    wrong
}

/// The first check of a file compares the settings with those of the profile, and names none.
#[test]
fn the_check_of_the_profile_names_the_edited_setting() {
    use OptionKey::*;
    let Some((registry, job)) = x1_carbon() else { return };
    let mut options = registry.resolve(&job).unwrap().options;
    let mut plate = Plate::new(options.bed_size);
    plate.add("part", Mesh::cuboid([0.; 3], [20., 20., 2.])).unwrap();
    plate.arrange();
    let engine = Slicer::default();
    let slice = |job: &profiles::Job| {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let all = plate_archive::slice_preview(&engine, &registry, job, &plate, None, &Default::default(), &stop);
        all.unwrap().report
    };
    let before = slice(&job);
    let mut edited = job.clone();
    Infill.set(&mut options, 30.);
    edited.overrides.capture(Infill, &options);
    let now = slice(&edited);
    let gate = now.plan.export.as_ref().unwrap().gates.iter().find(|gate| gate.node.name == "X1C profile");
    let gate = Output::Whole(&gate.unwrap().node);
    let previous = super::super::history::Previous::capture(Some(&before), &now);
    let told = previous.compare(&now, &now.plan.branches[0], gate, LayerId(0)).unwrap();
    assert_eq!(told.reason.as_deref(), Some("Sparse infill"));
}
