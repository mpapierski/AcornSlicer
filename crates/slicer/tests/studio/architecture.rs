// SPDX-License-Identifier: AGPL-3.0-only
//! What the graph of stages promises, on a small part. The `--architecture` mode of the
//! `studio_parity` example checks the same on whole prints and explains the rule for runs
//! that give no other output.
use super::exceptions::may_repeat;
use super::{plate_with, standard, x1_carbon};
use mesh::{Mesh, Plate, SliceSettings};
use slicer::{
    Action, Address, Behind, Event, Fingerprint, LayerId, OptionKey, PrintOptions, Report, Slicer,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::atomic::AtomicBool;

/// The name of a stage, which of the stages with that name it is, and the layer.
type Place = (&'static str, usize, Option<LayerId>);

fn options() -> PrintOptions {
    let mut planning = x1_carbon();
    // Without the channel there is no listing.
    planning.job.firmware.auxiliary_fan_p2 = true;
    planning.job.auxiliary_fan =
        Some(slicer::AuxiliaryFanSettings { off_layers: 1, percent: 70, ..Default::default() });
    PrintOptions {
        slice: SliceSettings { layer_height: 0.2, first_layer_height: 0.2 },
        strength: standard(),
        planning,
        ..Default::default()
    }
}

fn slice(engine: &Slicer, plate: &Plate, o: &PrintOptions) -> Report {
    let mut plate = plate.clone();
    plate.bed_size = o.bed_size;
    let plan = engine.plan_with(&plate, o.slice, o.strength, &Default::default(), o.planning);
    let report = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
    assert!(report.plan.branches.iter().all(slicer::Branch::is_native));
    assert!(!report.gcode.as_str().is_empty(), "{:?}", report.gcode.diagnostics);
    report
}

/// Nodes have other numbers in every plan, but always the same order.
fn places(r: &Report) -> BTreeMap<Place, &Event> {
    let mut nodes: Vec<_> = r.run.events.values().map(|e| (e.node.name, e.node.id)).collect();
    nodes.sort_unstable();
    nodes.dedup();
    let start = |name| nodes.partition_point(|node| node.0 < name);
    let place = |event: &Event| {
        let node = (event.node.name, event.node.id);
        nodes.binary_search(&node).unwrap() - start(node.0)
    };
    let runs = r.run.events.iter();
    runs.map(|(run, event)| ((event.node.name, place(event), run.layer), event)).collect()
}

/// Keys and outputs of all stages, and the listing.
fn assert_same(a: &Report, b: &Report, what: &str) {
    let of = |r| -> Vec<(Place, [Fingerprint; 2])> {
        places(r).into_iter().map(|(place, event)| (place, [event.key, event.output])).collect()
    };
    for (a, b) in of(a).into_iter().zip(of(b)) {
        assert_eq!(a, b, "{what}");
    }
    assert_eq!(of(a).len(), of(b).len(), "{what}");
    assert!(a.gcode.as_str() == b.gcode.as_str(), "{what}: the listing differs");
}

fn ran(r: &Report) -> impl Iterator<Item = &Event> {
    r.run.events.values().filter(|event| event.action != Action::Reused)
}

/// Names of stages that gave the same output again because of a setting that they do not say
/// they read, or for a layer that does not need it.
fn needless(before: &Report, now: &Report, key: OptionKey) -> BTreeSet<&'static str> {
    let old = places(before);
    let named = |r: &Report, event: &Event| {
        let read = |layer| r.plan.setting_inputs(&event.node, LayerId(layer)).numeric.contains(&key);
        read(0) || read(1)
    };
    let fine = |place: &Place, event: &Event| {
        // The edit can switch off what a stage reads.
        let declared = named(now, event) || named(before, old[place]);
        declared && (place.2.is_none() || may_repeat(place.0, key))
    };
    repeated(before, now).into_iter().filter(|(p, e)| !fine(p, e)).map(|(p, _)| p.0).collect()
}

/// Names of stages that ran without another output of a stage before them, and do not say that
/// they read the setting.
fn undeclared(before: &Report, now: &Report, key: OptionKey) -> BTreeSet<&'static str> {
    let (old, runs) = (places(before), places(now));
    let new = new_outputs(&old, &runs);
    let named = |r: &Report, event: &Event, layer: Option<LayerId>| {
        let read = |layer| r.plan.setting_inputs(&event.node, LayerId(layer)).numeric.contains(&key);
        layer.map_or_else(|| read(0) || read(1), |layer| read(layer.0.min(1)))
    };
    let mut fed = fed(now, &new);
    let mut silent = |place: &Place, event: &Event| {
        event.action != Action::Reused
            && !fed(event, place.2)
            && old.get(place).is_some_and(|o| !named(before, o, place.2) && !named(now, event, place.2))
    };
    runs.iter().filter(|&(p, e)| silent(p, e)).map(|(p, _)| p.0).collect()
}

/// The runs that gave another output than before.
fn new_outputs(old: &BTreeMap<Place, &Event>, runs: &BTreeMap<Place, &Event>) -> HashSet<Address> {
    let same = |place: &Place, event: &Event| old.get(place).is_some_and(|o| o.output == event.output);
    runs.iter().filter(|(p, e)| !same(p, e)).map(|(p, e)| e.node.address(p.2)).collect()
}

/// Whether a stage before a run gave another output than before.
fn fed<'a>(
    now: &'a Report,
    new: &'a HashSet<Address>,
) -> impl FnMut(&Event, Option<LayerId>) -> bool + 'a {
    let mut behind = Behind::new(&now.run, |any, other| *any |= other);
    move |event, layer| behind.sources(&event.node, layer, &|_, run| new.contains(&run))
}

/// Runs with the same output as before that only a setting can have caused.
fn repeated<'a>(before: &'a Report, now: &'a Report) -> Vec<(Place, &'a Event)> {
    let (old, runs) = (places(before), places(now));
    let same = |place: &Place, event: &Event| old.get(place).is_some_and(|o| o.output == event.output);
    let new = new_outputs(&old, &runs);
    let mut fed = fed(now, &new);
    let mut by_settings = |place: &Place, event: &Event| {
        !fed(event, place.2) || old[place].input == event.input
    };
    let again = |place: &Place, event: &Event| event.action != Action::Reused && same(place, event);
    let runs = runs.iter().filter(|&(p, e)| again(p, e) && by_settings(p, e));
    runs.map(|(place, event)| (*place, *event)).collect()
}

fn part() -> Plate {
    plate_with("shelf", include_bytes!("shelf.stl"))
}

#[test]
fn threads_do_not_change_any_stage() {
    let plate = part();
    let with = |threads| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| slice(&Slicer::default(), &plate, &options()))
    };
    let one = with(1);
    assert!(one.run.events.len() > 100);
    for threads in [3, 8] {
        assert_same(&one, &with(threads), &format!("{threads} threads"));
    }
}

#[test]
fn edits_run_what_reads_them_and_undoing_them_runs_nothing() {
    let (engine, plate) = (Slicer::default(), part());
    let first = slice(&engine, &plate, &options());
    for (key, factor) in [
        (OptionKey::WallSpeed, 0.75),
        (OptionKey::InnerWallSpeed, 0.75),
        (OptionKey::SmallLoopRadius, 8.),
        (OptionKey::InfillSpeed, 0.75),
        (OptionKey::TravelSpeed, 0.8),
        (OptionKey::Infill, 2.),
        (OptionKey::SparsePattern, 2.),
        (OptionKey::InfillDirection, 45.),
        (OptionKey::OuterAccel, 0.8),
        (OptionKey::MaxFlow, 0.6),
        (OptionKey::MinLayerTime, 2.),
        (OptionKey::RetractDistance, 1.25),
        (OptionKey::WipeDistance, 0.5),
        (OptionKey::SeamGap, 1.5),
    ] {
        let mut edited = options();
        let value = key.get(&edited);
        key.set(&mut edited, if value == 0. { factor } else { value * factor });
        assert_ne!(key.get(&edited), value, "{key:?}");
        let warm = slice(&engine, &plate, &edited);
        assert!(ran(&warm).next().is_some(), "{key:?} changes nothing");
        assert_same(&warm, &slice(&Slicer::default(), &plate, &edited), &format!("{key:?}"));
        assert_eq!(needless(&first, &warm, key), BTreeSet::new(), "{key:?}");
        assert_eq!(undeclared(&first, &warm, key), BTreeSet::new(), "{key:?}");
        let undone = slice(&engine, &plate, &options());
        assert_eq!(ran(&undone).count(), 0, "{key:?}");
        assert_same(&first, &undone, &format!("{key:?}, undone"));
    }
}

/// A block with a side that leans out, where the walls are overhangs and slow down gradually.
fn leaning() -> Plate {
    let mut mesh = Mesh::cuboid([0.; 3], [16., 16., 3.]);
    mesh.positions.iter_mut().filter(|p| p[0] > 0. && p[2] > 0.).for_each(|p| p[0] += 3.5);
    let mut plate = Plate::new([256.; 2]);
    plate.add("leaning", mesh).unwrap();
    plate
}

/// A key without something that its stage reads would bring back an old result. A stage that
/// does not say what it reads, or that has a setting in its key where it does not matter, would
/// run again without a reason.
fn edit_every_setting(edits: &[(OptionKey, f32)]) {
    let mut start = options();
    edits.iter().for_each(|&(key, value)| key.set(&mut start, value));
    edit_every_setting_of(start);
}

fn edit_every_setting_of(start: PrintOptions) {
    let (engine, plate) = (Slicer::default(), leaning());
    let first = slice(&engine, &plate, &start);
    // Studio's algorithms have one choice for these.
    let fixed = [OptionKey::InfillConnectionLength, OptionKey::BridgeAngle, OptionKey::BridgeFlow];
    for key in OptionKey::ALL.into_iter().filter(|key| !fixed.contains(key)) {
        let mut edited = start;
        let value = key.get(&edited);
        let other = if value == 0. { 1. } else if value == 1. { 0. } else { value * 0.6 };
        key.set(&mut edited, other);
        assert_ne!(key.get(&edited), value, "{key:?}");
        let warm = slice(&engine, &plate, &edited);
        assert_same(&warm, &slice(&Slicer::default(), &plate, &edited), &format!("{key:?}"));
        assert_eq!(needless(&first, &warm, key), BTreeSet::new(), "{key:?}");
        assert_eq!(undeclared(&first, &warm, key), BTreeSet::new(), "{key:?}");
    }
}

#[test]
fn an_edit_of_any_setting_equals_a_cold_slice() {
    edit_every_setting(&[]);
}

#[test]
fn an_edit_of_a_hollow_part_equals_a_cold_slice() {
    edit_every_setting(&[(OptionKey::Infill, 0.)]);
}

#[test]
fn an_edit_of_turned_gyroids_equals_a_cold_slice() {
    edit_every_setting(&[(OptionKey::SparsePattern, 2.), (OptionKey::InfillDirection, 45.)]);
}

#[test]
fn an_edit_without_top_layers_equals_a_cold_slice() {
    edit_every_setting(&[(OptionKey::TopLayers, 0.)]);
}

#[test]
fn an_edit_without_hops_equals_a_cold_slice() {
    edit_every_setting(&[(OptionKey::HopHeight, 0.)]);
}

#[test]
fn an_edit_without_wipes_equals_a_cold_slice() {
    let mut start = options();
    start.planning.wipe.enabled = false;
    edit_every_setting_of(start);
}

/// The nozzle then wipes only once between layers, for the scan of the first.
#[test]
fn an_edit_without_retraction_between_layers_equals_a_cold_slice() {
    let mut start = options();
    start.planning.machine.retraction.on_layer_change = false;
    edit_every_setting_of(start);
}

#[test]
fn an_edit_without_a_default_acceleration_equals_a_cold_slice() {
    edit_every_setting(&[(OptionKey::DefaultAccel, 0.)]);
}

/// Where stages with this name ran.
fn runs(r: &Report, name: &str) -> Vec<Option<LayerId>> {
    let all: Vec<_> = r.run.events.iter().filter(|(_, event)| event.node.name == name).collect();
    assert!(!all.is_empty(), "no stage {name}");
    let ran = all.into_iter().filter(|(_, event)| event.action != Action::Reused);
    ran.map(|(run, _)| run.layer).collect()
}

#[test]
fn stages_do_not_see_settings_of_others() {
    let (engine, plate) = (Slicer::default(), part());
    slice(&engine, &plate, &options());
    let after = |edit: &dyn Fn(&mut PrintOptions)| {
        let mut edited = options();
        edit(&mut edited);
        slice(&engine, &plate, &edited)
    };
    // The order reads the speeds of walls, which cut the loops that speed up gradually. The
    // width of a brim reads the fastest speed.
    for key in [OptionKey::InfillSpeed, OptionKey::TravelSpeed] {
        let r = after(&|o| key.set(o, key.get(o) * 0.5));
        for name in ["Fills", "Print order", "Brims"] {
            assert_eq!(runs(&r, name), [], "{key:?}: {name}");
        }
    }
    // Which loops are small only matters after that.
    let r = after(&|o| OptionKey::SmallLoopRadius.set(o, 8.));
    assert_eq!(runs(&r, "Print order"), []);
    assert!(!runs(&r, "Path speeds").is_empty());
    // Only layers with sparse infill read its density and width. The first one is solid.
    let bed = Some(LayerId(0));
    let sparse = after(&|o| o.planning.widths.sparse_um = 480);
    let dense = after(&|o| o.strength.density = slicer::Density::new(30).unwrap());
    for r in [&sparse, &dense] {
        for name in ["Fill groups", "Fills"] {
            assert!(!runs(r, name).is_empty(), "{name}");
            assert!(!runs(r, name).contains(&bed), "{name}");
        }
        for name in ["Surface types", "Shell surfaces", "External surfaces", "Seam candidates"] {
            assert_eq!(runs(r, name), [], "{name}");
        }
    }
    // The first layer has lines of its own width.
    let first = after(&|o| o.planning.widths.first_um = Some(520));
    for name in ["Surface types", "Classic walls", "Shell surfaces"] {
        assert_eq!(runs(&first, name), [bed], "{name}");
    }
}

#[test]
fn settings_reach_only_layers_that_need_them() {
    let (engine, plate) = (Slicer::default(), part());
    let first = slice(&engine, &plate, &options());
    let after = |key: OptionKey, value: f32| {
        let mut edited = options();
        key.set(&mut edited, value);
        slice(&engine, &plate, &edited)
    };
    // 1 mm takes five layers of 0.2 mm, however few there have to be.
    for layers in [4., 3.] {
        assert_eq!(ran(&after(OptionKey::TopLayers, layers)).count(), 0, "{layers} top layers");
    }
    for (key, value, stages) in [
        (OptionKey::MinimumSparseArea, 10., ["Fill surfaces", "External surfaces"]),
        (OptionKey::GapFilter, 1., ["Open tops", "Classic walls"]),
        (OptionKey::InfillOverlap, 25., ["Open tops", "Classic walls"]),
    ] {
        let r = after(key, value);
        stages.iter().for_each(|name| assert_eq!(runs(&r, name), [], "{key:?}: {name}"));
    }
    // The walls only depend on what the layer above leaves open.
    let r = after(OptionKey::TopAreaThreshold, 100.);
    let tops = |r: &Report| {
        let tops = r.run.events.iter().filter(|(_, event)| event.node.name == "Open tops");
        tops.map(|(run, event)| (run.layer, event.output)).collect::<BTreeMap<_, _>>()
    };
    let (old, new) = (tops(&first), tops(&r));
    let open: Vec<_> = new.keys().copied().filter(|layer| old[layer] != new[layer]).collect();
    assert_eq!(runs(&r, "Classic walls"), open);
    assert!(!open.is_empty() && open.len() < new.len() / 2, "{open:?}");
}

/// Nothing gets sparse infill at 0%.
#[test]
fn sparse_infill_of_a_hollow_part_has_no_settings() {
    let (engine, plate) = (Slicer::default(), part());
    let mut hollow = options();
    hollow.strength.density = slicer::Density::new(0).unwrap();
    slice(&engine, &plate, &hollow);
    for (key, value) in [
        (OptionKey::SparsePattern, 2.),
        (OptionKey::SparseWidth, 0.6),
        (OptionKey::InfillDirection, 45.),
    ] {
        let mut edited = hollow;
        key.set(&mut edited, value);
        let r = slice(&engine, &plate, &edited);
        for name in ["Fill groups", "Infill below bridges"] {
            assert_eq!(runs(&r, name), [], "{key:?}: {name}");
        }
        // Solid infill has a direction as well.
        assert_eq!(runs(&r, "Fills").is_empty(), key != OptionKey::InfillDirection, "{key:?}");
    }
}

#[test]
fn stages_name_what_they_read_through_others() {
    let mut o = options();
    o.strength.sparse_pattern = slicer::SparsePattern::Gyroid;
    let r = slice(&Slicer::default(), &part(), &o);
    let mut nodes: Vec<_> = r.run.events.values().map(|event| &event.node).collect();
    nodes.dedup_by_key(|node| node.id);
    let keys = |name| {
        let node = nodes.iter().find(|node| node.name == name).unwrap();
        r.plan.setting_inputs(node, LayerId(1)).numeric
    };
    use OptionKey::*;
    for (stage, read) in [
        ("Bottom repair", &[ElephantFoot, FirstLayerHeight][..]),
        ("Infill below bridges", &[Infill, SparsePattern, SparseWidth, InfillDirection, FirstLayerHeight]),
        ("Seam candidates", &[OuterWidth, LayerHeight, FirstLayerHeight]),
        ("Fills", &[InfillDirection, FirstLayerHeight, LayerHeight]),
    ] {
        let keys = keys(stage);
        assert!(read.iter().all(|key| keys.contains(key)), "{stage}: {keys:?}");
    }
}

#[test]
fn moving_a_part_keeps_its_paths() {
    let engine = Slicer::default();
    let mut plate = part();
    let small = plate.add("box", Mesh::cuboid([0.; 3], [12., 12., 2.])).unwrap();
    slice(&engine, &plate, &options());
    plate.get_mut(small).unwrap().offset[0] += 7.3;
    let moved = slice(&engine, &plate, &options());
    for stage in moved.plan.branches.iter().flat_map(|b| &b.studio_stages) {
        assert_eq!(moved.run.stats(stage).computed, 0, "{}", stage.name);
    }
    // The box is only on the lowest layers. The part above it prints as before.
    let order = runs(&moved, "Print order");
    assert!(!order.is_empty() && order.iter().all(|layer| layer.is_some_and(|l| l.0 <= 10)));
    assert_same(&moved, &slice(&Slicer::default(), &plate, &options()), "moved");
}
