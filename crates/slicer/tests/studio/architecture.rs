// SPDX-License-Identifier: AGPL-3.0-only
//! What the graph of stages promises, on a small part. The `--architecture` mode of the
//! `studio_parity` example checks the same on whole prints and explains the rule for runs
//! that give no other output.
use super::exceptions::may_repeat;
use super::prints::{sloped, templates, x1_carbon_job};
use super::{leaning, plan_for_x1_carbon, plate_with, standard, x1_carbon};
use mesh::{Mesh, Plate, SliceSettings};
use slicer::{
    Action, Address, Behind, Dependency, Event, Fingerprint, LayerId, OptionKey, PrintOptions, Report,
    Sequence, SettingInputs, Slicer, Switch, VerticalShell,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::atomic::AtomicBool;

/// The name of a stage, which of the stages with that name it is, and the layer.
type Place = (&'static str, usize, Option<LayerId>);

/// A setting that a stage can say it reads.
#[derive(Clone, Copy, Debug)]
enum Named {
    Key(OptionKey),
    Switch(Switch),
}

impl From<OptionKey> for Named {
    fn from(key: OptionKey) -> Self {
        Self::Key(key)
    }
}

impl From<Switch> for Named {
    fn from(switch: Switch) -> Self {
        Self::Switch(switch)
    }
}

impl Named {
    fn is_in(self, inputs: &SettingInputs) -> bool {
        match self {
            Self::Key(key) => inputs.numeric.contains(&key),
            Self::Switch(switch) => inputs.switches.contains(&switch),
        }
    }
}

fn options() -> PrintOptions {
    let mut planning = x1_carbon();
    // Without the channel there is no listing.
    planning.job.firmware.auxiliary_fan_p2 = true;
    planning.job.auxiliary_fan =
        Some(slicer::AuxiliaryFanSettings { off_layers: 1, percent: 70, ..Default::default() });
    // At its lowest speed on all layers but the first, so that each switch for it matters.
    planning.job.fan.min_percent = 40;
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
    finish(engine, plan)
}

fn finish(engine: &Slicer, plan: slicer::Plan) -> Report {
    let report = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
    assert!(!report.gcode.as_str().is_empty(), "{:?}", report.gcode.diagnostics);
    report
}

/// The same with the procedures of a printer around the layers.
fn slice_with_procedures(engine: &Slicer, plate: &Plate, o: &PrintOptions) -> Report {
    let plan = plan_for_x1_carbon(engine, plate, o.strength, o.slice.layer_height, o.planning);
    finish(engine, plan.with_procedures(templates()))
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
fn needless(before: &Report, now: &Report, edited: impl Into<Named>) -> BTreeSet<&'static str> {
    let (old, edited) = (places(before), edited.into());
    let named = |r: &Report, event: &Event| {
        let read = |layer| edited.is_in(&r.plan.setting_inputs(&event.node, LayerId(layer)));
        read(0) || read(1)
    };
    let may_repeat = |stage| match edited {
        Named::Key(key) => may_repeat(stage, key),
        // Few layers are without solid areas, and all others have the switch in their key.
        Named::Switch(_) => true,
    };
    let fine = |place: &Place, event: &Event| {
        // The edit can switch off what a stage reads.
        let declared = named(now, event) || named(before, old[place]);
        declared && (place.2.is_none() || may_repeat(place.0))
    };
    repeated(before, now).into_iter().filter(|(p, e)| !fine(p, e)).map(|(p, _)| p.0).collect()
}

/// Names of stages that ran without another output of a stage before them, and do not say that
/// they read the setting.
fn undeclared(before: &Report, now: &Report, edited: impl Into<Named>) -> BTreeSet<&'static str> {
    let (old, runs, edited) = (places(before), places(now), edited.into());
    let new = new_outputs(&old, &runs);
    let named = |r: &Report, event: &Event, layer: Option<LayerId>| {
        let read = |layer| edited.is_in(&r.setting_inputs(&event.node, layer));
        layer.map_or_else(|| read(LayerId(0)) || read(LayerId(1)), read)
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

/// Has all kinds of paths except brims.
fn joint() -> Plate {
    plate_with("joint", include_bytes!("joint.stl"))
}

#[test]
fn threads_do_not_change_any_stage() {
    for (name, plate) in [("shelf", part()), ("joint", joint())] {
        let with = |threads| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            pool.install(|| slice(&Slicer::default(), &plate, &options()))
        };
        let one = with(1);
        assert!(one.run.events.len() > 100);
        for threads in [3, 8] {
            assert_same(&one, &with(threads), &format!("{name}, {threads} threads"));
        }
    }
}

type Slice<'a> = &'a dyn Fn(&Slicer, &PrintOptions) -> Report;

/// A slice after an edit, with what is left from before. It has to equal a cold one, and undoing
/// the edit runs nothing.
fn warm(slice: Slice, engine: &Slicer, first: &Report, options: [&PrintOptions; 2], what: &str) -> Report {
    let [start, edited] = options;
    let warm = slice(engine, edited);
    assert!(ran(&warm).next().is_some(), "{what} changes nothing");
    assert_same(&warm, &slice(&Slicer::default(), edited), what);
    let undone = slice(engine, start);
    assert_eq!(ran(&undone).count(), 0, "{what}");
    assert_same(first, &undone, &format!("{what}, undone"));
    warm
}

/// Settings and what they are multiplied by, or their new value if they are zero. The check gets
/// the slices before and after each edit.
fn edit_numbers(
    slice: Slice,
    start: &PrintOptions,
    edits: &[(OptionKey, f32)],
    check: impl Fn(&Report, &Report, OptionKey),
) {
    let engine = Slicer::default();
    let first = slice(&engine, start);
    for &(key, factor) in edits {
        let mut edited = *start;
        let value = key.get(&edited);
        key.set(&mut edited, if value == 0. { factor } else { value * factor });
        assert_ne!(key.get(&edited), value, "{key:?}");
        check(&first, &warm(slice, &engine, &first, [start, &edited], &format!("{key:?}")), key);
    }
}

#[test]
fn edits_run_what_reads_them_and_undoing_them_runs_nothing() {
    let plate = part();
    let edits = [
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
    ];
    edit_numbers(&|engine, o| slice(engine, &plate, o), &options(), &edits, |first, warm, key| {
        assert_eq!(needless(first, warm, key), BTreeSet::new(), "{key:?}");
        assert_eq!(undeclared(first, warm, key), BTreeSet::new(), "{key:?}");
    });
}

/// The listing has the limit of the flow in its key, also if nothing on the way there is as fast.
#[test]
fn a_listing_names_the_limit_of_the_flow() {
    let mut start = options();
    OptionKey::MaxFlow.set(&mut start, 200.);
    let edits = [(OptionKey::MaxFlow, 2.)];
    edit_numbers(&|engine, o| slice(engine, &part(), o), &start, &edits, |first, warm, key| {
        assert_eq!(first.gcode.as_str(), warm.gcode.as_str());
        assert_eq!(undeclared(first, warm, key), BTreeSet::new());
    });
}

type Turn = (&'static str, fn(&mut PrintOptions));

/// Settings without an `OptionKey`, or with one that is no number.
const TURNS: [Turn; 12] = [
    ("Narrow solid infill", |o| o.planning.detect_narrow_internal_solid_infill = false),
    ("Retraction on layer change", |o| o.planning.machine.retraction.on_layer_change = false),
    ("Thin walls", |o| o.planning.classic.detect_thin_wall = true),
    ("Reduce infill retraction", |o| o.planning.reduce_infill_retraction = false),
    ("Loop direction", |o| o.planning.loop_direction = slicer::LoopDirection::Clockwise),
    ("Smoothing", |o| o.planning.machine.speed.smooth_coefficient_milli = 0),
    // Without any the stages do not get the speeds, which are in the key as well.
    ("Less smoothing", |o| o.planning.machine.speed.smooth_coefficient_milli = 80_000),
    ("Wipe", |o| o.planning.wipe.enabled = false),
    ("Hops", |o| o.planning.hop.strategy = slicer::HopStrategy::Normal),
    ("Fan for overhangs", |o| {
        let fan = slicer::OverhangFan { degree: Some(2), percent: 90, lead_ms: 0 };
        o.planning.job.fan.overhang = Some(fan);
    }),
    ("Top shell", |o| o.planning.top_shell_thickness_um = 1400),
    ("Bottom shell", |o| o.planning.bottom_shell_thickness_um = 1000),
];

fn turn_switches(slice: Slice, start: &PrintOptions, switches: &[Turn]) {
    let engine = Slicer::default();
    let first = slice(&engine, start);
    for (name, turn) in switches {
        let mut edited = *start;
        turn(&mut edited);
        let warm = warm(slice, &engine, &first, [start, &edited], name);
        assert!(warm.gcode.as_str() != first.gcode.as_str(), "{name} does not change the listing");
    }
}

#[test]
fn switches_run_what_reads_them_and_turning_them_back_runs_nothing() {
    let plate = joint();
    let slice = |engine: &Slicer, o: &PrintOptions| slice(engine, &plate, o);
    turn_switches(&slice, &options(), &TURNS);
}

/// The listing that the printer runs, with the procedures around the layers and the checks of
/// both.
#[test]
fn edits_of_a_listing_with_procedures_equal_a_cold_slice() {
    let plate = joint();
    let slice = |engine: &Slicer, o: &PrintOptions| slice_with_procedures(engine, &plate, o);
    let mut start = PrintOptions { planning: x1_carbon_job(), ..options() };
    start.planning.job.time_lapse = true;
    // So that the fan can turn up for overhangs.
    start.planning.job.fan.max_percent = 80;
    start.planning.job.fan.min_percent = 40;
    let edits = [
        (OptionKey::WallSpeed, 0.75),
        (OptionKey::Infill, 2.),
        (OptionKey::MaxFlow, 0.6),
        (OptionKey::Nozzle, 0.9),
        (OptionKey::FirstBed, 1.1),
        (OptionKey::FirstFan, 50.),
        (OptionKey::FanMin, 0.8),
        (OptionKey::AuxiliaryFan, 0.5),
        (OptionKey::MinLayerTime, 2.),
        (OptionKey::RetractDistance, 1.25),
        (OptionKey::HopHeight, 1.5),
        (OptionKey::DefaultAccel, 0.8),
        (OptionKey::MaxX, 0.8),
        (OptionKey::LayerHeight, 0.8),
    ];
    edit_numbers(&slice, &start, &edits, |first, warm, key| {
        assert_eq!(needless(first, warm, key), BTreeSet::new(), "{key:?}");
        assert_eq!(undeclared(first, warm, key), BTreeSet::new(), "{key:?}");
    });
    turn_switches(&slice, &start, &TURNS);
    turn_switches(&slice, &start, &[("Time-lapse", |o| o.planning.job.time_lapse = false)]);
    // Other procedures leave the paths alone, and their speeds.
    let engine = Slicer::default();
    slice(&engine, &start);
    start.planning.job.time_lapse = false;
    let without = slice(&engine, &start);
    let ran_without: BTreeSet<_> = ran(&without).map(|event| event.node.name).collect();
    assert!(ran_without.contains("Listing") && !ran_without.contains("Layer G-code"), "{ran_without:?}");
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
    edit_every_setting_with(start, &leaning());
}

/// Another value of a setting. One or zero turn many off or on.
fn other_value(key: OptionKey, o: &PrintOptions) -> f32 {
    match key.get(o) {
        0. => 1.,
        // Bridges have to be made of something.
        1. if key == OptionKey::BridgeFlow => 0.8,
        1. => 0.,
        value => value * 0.6,
    }
}

fn edit_every_setting_with(start: PrintOptions, plate: &Plate) {
    let engine = Slicer::default();
    let first = slice(&engine, plate, &start);
    for key in OptionKey::ALL {
        let mut edited = start;
        key.set(&mut edited, other_value(key, &start));
        assert_ne!(key.get(&edited), key.get(&start), "{key:?}");
        let warm = slice(&engine, plate, &edited);
        assert_same(&warm, &slice(&Slicer::default(), plate, &edited), &format!("{key:?}"));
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
fn an_edit_of_thick_bridges_equals_a_cold_slice() {
    use OptionKey::{BridgeAngle, BridgeFlow, ThickBridges};
    edit_every_setting(&[(ThickBridges, 1.), (BridgeFlow, 0.9), (BridgeAngle, 30.)]);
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
fn an_edit_without_walls_equals_a_cold_slice() {
    edit_every_setting(&[(OptionKey::Walls, 0.)]);
}

#[test]
fn an_edit_of_walls_that_ignore_overhangs_equals_a_cold_slice() {
    edit_every_setting(&[(OptionKey::OverhangWalls, 0.)]);
}

#[test]
fn an_edit_of_the_finest_slices_equals_a_cold_slice() {
    edit_every_setting(&[(OptionKey::SliceClosingRadius, 0.), (OptionKey::WallResolution, 0.)]);
}

/// Studio has nothing finer than 1 µm.
#[test]
fn no_resolution_is_the_finest_one() {
    let (engine, plate) = (Slicer::default(), part());
    let with = |um| {
        let mut o = options();
        o.planning.wall_resolution.max_deviation_um = um;
        slice(&engine, &plate, &o)
    };
    let finest = with(1);
    assert_same(&finest, &with(0), "0");
    assert_eq!(ran(&with(0)).count(), 0);
    assert!(finest.gcode.as_str() != with(2).gcode.as_str());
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

#[test]
fn an_edit_with_partial_vertical_shells_equals_a_cold_slice() {
    let mut start = options();
    start.planning.vertical_shell = VerticalShell::Partial;
    edit_every_setting_of(start);
}

#[test]
fn an_edit_without_vertical_shells_equals_a_cold_slice() {
    let mut start = options();
    start.planning.vertical_shell = VerticalShell::Disabled;
    // Otherwise the thickness decides how far a top reaches.
    start.planning.top_shell_thickness_um = 0;
    edit_every_setting_of(start);
}

#[test]
fn an_edit_of_a_hollow_part_without_vertical_shells_equals_a_cold_slice() {
    let mut start = options();
    start.planning.vertical_shell = VerticalShell::Disabled;
    // Otherwise the thickness decides how far a top reaches.
    start.planning.top_shell_thickness_um = 0;
    OptionKey::Infill.set(&mut start, 0.);
    edit_every_setting_of(start);
}

/// A top right above a bottom needs no more solid layers, however many there could be. The plate
/// hangs in the air, so that there are layers on both sides.
#[test]
fn an_edit_of_a_thin_plate_without_vertical_shells_equals_a_cold_slice() {
    let mut mesh = Mesh::cuboid([0.; 3], [14., 14., 4.]);
    mesh.positions.extend(Mesh::cuboid([20., 0., 2.], [34., 14., 2.4]).positions);
    let (engine, mut plate) = (Slicer::default(), Plate::new([256.; 2]));
    plate.add("plate", mesh).unwrap();
    let mut start = options();
    start.planning.vertical_shell = VerticalShell::Disabled;
    start.planning.top_shell_thickness_um = 0;
    let first = slice(&engine, &plate, &start);
    for (key, value) in [(OptionKey::TopLayers, 3.), (OptionKey::BottomLayers, 1.), (OptionKey::Infill, 0.)] {
        let mut edited = start;
        assert_ne!(key.get(&edited), value, "{key:?}");
        key.set(&mut edited, value);
        let warm = slice(&engine, &plate, &edited);
        assert_same(&warm, &slice(&Slicer::default(), &plate, &edited), &format!("{key:?}"));
        assert_eq!(needless(&first, &warm, key), BTreeSet::new(), "{key:?}");
        assert_eq!(undeclared(&first, &warm, key), BTreeSet::new(), "{key:?}");
    }
}

#[test]
fn an_edit_without_detection_of_floating_shells_equals_a_cold_slice() {
    let mut start = options();
    start.planning.detect_floating_vertical_shell = false;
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

type Edit = fn(&mut PrintOptions);

/// The switches of these prints with another value for each.
const SWITCHES: [(Switch, Edit); Switch::ALL.len()] = [
    (Switch::VerticalShells, |o| o.planning.vertical_shell = VerticalShell::Partial),
    (Switch::FloatingShells, |o| o.planning.detect_floating_vertical_shell = false),
    (Switch::NarrowFill, |o| o.planning.detect_narrow_internal_solid_infill = false),
    (Switch::PrintSequence, |o| o.planning.sequence = Sequence::ByObject),
    (Switch::ArcFitting, |o| o.planning.curves = slicer::Curves::Lines),
    (Switch::LoopDirection, |o| o.planning.loop_direction = slicer::LoopDirection::Clockwise),
    (Switch::SmoothSpeeds, |o| o.planning.machine.speed.smooth_coefficient_milli = 0),
    (Switch::LayerRetraction, |o| o.planning.machine.retraction.on_layer_change = false),
    (Switch::InfillRetraction, |o| o.planning.reduce_infill_retraction = false),
    (Switch::LiftStrategy, |o| o.planning.hop.strategy = slicer::HopStrategy::Normal),
    (Switch::Wipe, |o| o.planning.wipe.enabled = false),
    (Switch::FirstLayerScan, |o| o.planning.job.firmware.scan_first_layer = false),
    (Switch::OverhangFan, |o| {
        o.planning.job.fan.overhang =
            Some(slicer::OverhangFan { degree: Some(2), percent: 90, lead_ms: 1000 });
    }),
    (Switch::FullFanLayer, |o| o.planning.job.fan.full_layer = 4),
    (Switch::SlowLayerFan, |o| o.planning.job.fan.keeps_running = false),
    (Switch::TimeLapse, |o| o.planning.job.time_lapse = true),
];

#[test]
fn an_edit_of_any_switch_equals_a_cold_slice() {
    assert_eq!(SWITCHES.map(|(switch, _)| switch), Switch::ALL);
    let (engine, plate, base) = (Slicer::default(), sloped(), options());
    let slice = |engine: &Slicer, o: &PrintOptions| slice_with_procedures(engine, &plate, o);
    let first = slice(&engine, &base);
    for (switch, edit) in SWITCHES {
        let mut edited = base;
        edit(&mut edited);
        assert_ne!(switch.value(&edited.planning), switch.value(&base.planning), "{switch:?}");
        let warm = slice(&engine, &edited);
        assert!(ran(&warm).next().is_some(), "{switch:?} changes nothing");
        assert_same(&warm, &slice(&Slicer::default(), &edited), &format!("{switch:?}"));
        assert_eq!(needless(&first, &warm, switch), BTreeSet::new(), "{switch:?}");
        assert_eq!(undeclared(&first, &warm, switch), BTreeSet::new(), "{switch:?}");
    }
}

/// Stages that have a switch in their key although it changed nothing here, and when it does.
const WITHOUT_EFFECT: [(&str, Switch, &str); 3] = [
    ("Classic walls", Switch::ArcFitting, "Walls keep more points for arcs, if a curve has them"),
    ("Print order", Switch::LayerRetraction, "Another path can be the nearest from where a wipe ends"),
    ("Print order", Switch::Wipe, "As above"),
];

/// A stage that only reports a setting, or hands it on, would run again without a reason.
#[test]
fn a_stage_with_a_switch_in_its_key_gives_something_else() {
    let base = options();
    // Whether one of the runs with the same input as before gave something else.
    let mut changes = BTreeMap::<(&str, Switch), bool>::new();
    for plate in [sloped(), joint()] {
        let engine = Slicer::default();
        let first = slice_with_procedures(&engine, &plate, &base);
        let old = places(&first);
        for (switch, edit) in SWITCHES {
            let mut edited = base;
            edit(&mut edited);
            let now = slice_with_procedures(&engine, &plate, &edited);
            for (place, event) in places(&now) {
                let before = old.get(&place).filter(|old| old.input == event.input && old.key != event.key);
                if let Some(before) = before {
                    *changes.entry((place.0, switch)).or_default() |= before.output != event.output;
                }
            }
        }
    }
    let without: Vec<_> = changes.into_iter().filter(|(_, changed)| !changed).map(|(at, _)| at).collect();
    assert_eq!(without, WITHOUT_EFFECT.map(|(stage, switch, _)| (stage, switch)));
}

/// No wall of a box gets another speed on its way, so how it would do that is in no key.
#[test]
fn smooth_speeds_run_nothing_where_no_speed_changes() {
    let (engine, mut plate) = (Slicer::default(), Plate::new([256.; 2]));
    plate.add("box", Mesh::cuboid([0.; 3], [20., 20., 4.])).unwrap();
    slice(&engine, &plate, &options());
    for milli in [0, 80_000] {
        let mut edited = options();
        assert_ne!(edited.planning.machine.speed.smooth_coefficient_milli, milli);
        edited.planning.machine.speed.smooth_coefficient_milli = milli;
        let edited = slice(&engine, &plate, &edited);
        let names: BTreeSet<_> = ran(&edited).map(|event| event.node.name).collect();
        assert_eq!(names, BTreeSet::new(), "{milli}");
    }
}

/// The checks and the listing get the same from the stages before them after most of these edits,
/// so that only their own keys can make them run again.
#[test]
fn an_edit_of_a_print_of_one_layer_equals_a_cold_slice() {
    let mut plate = Plate::new([256.; 2]);
    let id = plate.add("low", Mesh::cuboid([0.; 3], [10., 10., 0.2])).unwrap();
    plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[120.; 2]);
    let with = |mut start: PrintOptions, key: OptionKey, value| {
        assert_ne!(key.get(&start), value, "{key:?}");
        key.set(&mut start, value);
        start
    };
    let starts = [
        ("standard", options()),
        ("no walls", with(options(), OptionKey::Walls, 0.)),
        ("no retraction", with(options(), OptionKey::RetractDistance, 0.)),
    ];
    for (from, start) in starts {
        let check = |edited: PrintOptions, edit: Named, name: String| {
            let what = format!("{from}: {name}");
            // Another edit can give a stage the same key.
            let engine = Slicer::default();
            let [first, warm] = [start, edited].map(|o| slice(&engine, &plate, &o));
            assert_same(&warm, &slice(&Slicer::default(), &plate, &edited), &what);
            assert_eq!(needless(&first, &warm, edit), BTreeSet::new(), "{what}");
            assert_eq!(undeclared(&first, &warm, edit), BTreeSet::new(), "{what}");
        };
        for (switch, edit) in SWITCHES {
            let mut edited = start;
            edit(&mut edited);
            check(edited, switch.into(), format!("{switch:?}"));
        }
        // No filament is left for the wipe, and no slowdown asks where walls have contact.
        for (key, value) in [(OptionKey::BeforeWipe, 100.), (OptionKey::OverhangWallSpeed, 0.)] {
            check(with(start, key, value), key.into(), format!("{key:?}"));
        }
    }
}

/// A stage that ran because of a switch has another text than before.
#[test]
fn texts_of_stages_name_the_switches_in_their_keys() {
    let (engine, plate, base) = (Slicer::default(), sloped(), options());
    let first = slice_with_procedures(&engine, &plate, &base);
    let texts = |r: &Report, name: &str| -> BTreeSet<String> {
        let events = r.run.events.values().filter(|event| event.node.name == name);
        events.map(|event| event.node.settings.clone()).collect()
    };
    let stages = [
        ("External walls", &[Switch::ArcFitting][..]),
        ("Classic walls", &[Switch::ArcFitting]),
        ("Arc fitting", &[Switch::ArcFitting]),
        ("Vertical shells", &[Switch::VerticalShells]),
        ("Fill groups", &[Switch::NarrowFill]),
        ("Fills", &[Switch::FloatingShells]),
        ("Print order", &[
            Switch::PrintSequence, Switch::LoopDirection, Switch::SmoothSpeeds, Switch::LayerRetraction,
            Switch::Wipe,
        ]),
        ("Travel moves", &[
            Switch::LayerRetraction, Switch::InfillRetraction, Switch::LiftStrategy, Switch::Wipe,
            Switch::FirstLayerScan,
        ]),
        ("Layer G-code", &[Switch::OverhangFan]),
        ("Part fan", &[Switch::OverhangFan, Switch::FullFanLayer, Switch::SlowLayerFan]),
        ("Printer commands", &[Switch::FirstLayerScan]),
        ("Hook schedule", &[Switch::TimeLapse]),
        ("Compose", &[Switch::TimeLapse]),
    ];
    let before = stages.map(|(stage, _)| texts(&first, stage));
    for (switch, edit) in SWITCHES {
        let mut edited = base;
        edit(&mut edited);
        let now = slice_with_procedures(&engine, &plate, &edited);
        for ((stage, switches), before) in stages.iter().zip(&before) {
            assert_eq!(before.len(), 1, "{stage}");
            let named = switches.contains(&switch);
            assert_eq!(texts(&now, stage) != *before, named, "{stage}: {switch:?}");
            assert!(!named || !runs(&now, stage).is_empty(), "{stage} does not read {switch:?}");
            let node = &now.run.events.values().find(|event| event.node.name == *stage).unwrap().node;
            let declared = [0, 1].map(|layer| now.setting_inputs(node, LayerId(layer)).switches);
            assert_eq!(declared.concat().contains(&switch), named, "{stage} says another thing about {switch:?}");
        }
    }
}

#[test]
fn an_edit_with_seams_near_the_nozzle_equals_a_cold_slice() {
    edit_every_setting(&[(OptionKey::WallSeam, 1.), (OptionKey::SeamsAvoidOverhangs, 1.)]);
}

#[test]
fn an_edit_with_seams_at_the_back_equals_a_cold_slice() {
    edit_every_setting(&[(OptionKey::WallSeam, 2.)]);
}

#[test]
fn an_edit_with_random_seams_equals_a_cold_slice() {
    edit_every_setting(&[(OptionKey::WallSeam, 3.)]);
}

/// A leaning block and a lower box, one after the other.
fn one_by_one() -> (PrintOptions, Plate) {
    let mut start = options();
    start.planning.sequence = Sequence::ByObject;
    let mut plate = leaning();
    plate.add("box", Mesh::cuboid([0.; 3], [12., 12., 1.])).unwrap();
    let ids: Vec<_> = plate.objects().iter().map(|object| object.id).collect();
    for (id, x) in ids.into_iter().zip([60., 170.]) {
        plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[x, 120.]);
    }
    (start, plate)
}

#[test]
fn an_edit_of_objects_printed_one_by_one_equals_a_cold_slice() {
    let (start, plate) = one_by_one();
    edit_every_setting_with(start, &plate);
}

/// Each setting changes, and then changes back while the next ones in the list have other values,
/// too. Most neighbours belong together. An edit of one setting alone does not show a key without
/// something that its stage reads, if that only matters together with another setting.
#[test]
fn a_walk_through_all_settings_equals_cold_slices() {
    const TOGETHER: usize = 3;
    let switches = SWITCHES.map(|(switch, _)| Named::Switch(switch));
    let all: Vec<_> = OptionKey::ALL.map(Named::from).into_iter().chain(switches).collect();
    let windows = (1..=all.len() + TOGETHER).flat_map(|end| {
        let from = |others| end.saturating_sub(others).min(all.len())..end.min(all.len());
        [from(TOGETHER + 1), from(TOGETHER)]
    });
    let mut windows: Vec<_> = windows.collect();
    windows.dedup();
    let (engine, (start, mut plate)) = (Slicer::default(), one_by_one());
    let last = plate.objects()[1].id;
    for (i, window) in windows.into_iter().enumerate() {
        let mut edited = start;
        for &setting in &all[window.clone()] {
            match setting {
                Named::Key(key) => {
                    let value = match key {
                        // The loops of these parts are no smaller.
                        OptionKey::SmallLoopRadius => 8.,
                        // So that layers reach it as they slow down.
                        OptionKey::MinPrintSpeed => 40.,
                        _ => other_value(key, &start),
                    };
                    key.set(&mut edited, value);
                }
                Named::Switch(switch) => SWITCHES[switch as usize].1(&mut edited),
            }
        }
        if i % 8 == 7 {
            plate.get_mut(last).unwrap().offset[1] += 1.3;
        }
        let [warm, cold] = [&engine, &Slicer::default()].map(|engine| slice(engine, &plate, &edited));
        assert_same(&warm, &cold, &format!("{:?}", &all[window]));
    }
}

/// Moving the second object leaves the first as it was, also its paths on the plate.
#[test]
fn moving_an_object_keeps_those_that_are_printed_before_it() {
    let engine = Slicer::default();
    let (start, mut plate) = one_by_one();
    slice(&engine, &plate, &start);
    let last = plate.objects()[1].id;
    plate.get_mut(last).unwrap().offset[1] += 7.3;
    let moved = slice(&engine, &plate, &start);
    for stage in moved.plan.branches.iter().flat_map(|b| &b.studio_stages) {
        assert_eq!(moved.run.stats(stage).computed, 0, "{}", stage.name);
    }
    // The first has 15 layers, and the box five.
    let order = runs(&moved, "Print order");
    assert!(!order.is_empty() && order.iter().all(|layer| layer.is_some_and(|l| l.0 >= 15)), "{order:?}");
    assert_same(&moved, &slice(&Slicer::default(), &plate, &start), "moved");
}

/// Studio prints a single object by layer.
#[test]
fn an_object_alone_is_the_same_print_in_any_sequence() {
    let plate = joint();
    for with_procedures in [false, true] {
        let engine = Slicer::default();
        let slice = |sequence| {
            let planning = slicer::Planning { sequence, ..x1_carbon_job() };
            let plan = plan_for_x1_carbon(&engine, &plate, standard(), 0.2, planning);
            finish(&engine, if with_procedures { plan.with_procedures(templates()) } else { plan })
        };
        let by_layer = slice(Sequence::ByLayer);
        let by_object = slice(Sequence::ByObject);
        let ran: Vec<_> = ran(&by_object).map(|event| event.node.name).collect();
        assert_eq!(ran, [""; 0]);
        assert!(by_layer.gcode.as_str() == by_object.gcode.as_str());
    }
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
    // The widest line decides which layers near the bed need a repair. That is the one of the first
    // layer, as long as it is wider.
    for (outer_um, ran) in [(440, &[][..]), (520, &[None])] {
        let outer = after(&|o| o.planning.widths.outer_um = outer_um);
        assert_eq!(runs(&outer, "Bottom repair"), ran, "{outer_um}");
    }
}

/// Only seams above each other need the whole object.
#[test]
fn random_seams_and_those_near_the_nozzle_belong_to_their_layer() {
    let (engine, plate) = (Slicer::default(), part());
    let slice = |seam, first_um| {
        let mut o = options();
        o.planning.seam = seam;
        o.planning.widths.first_um = Some(first_um);
        slice(&engine, &plate, &o)
    };
    let bed = Some(LayerId(0));
    for (seam, stages) in [
        (slicer::Seam::Random, &["Seam candidates", "Random seams"][..]),
        (slicer::Seam::Nearest, &["Seam candidates"]),
    ] {
        slice(seam, 500);
        let edited = slice(seam, 520);
        stages.iter().for_each(|name| assert_eq!(runs(&edited, name), [bed], "{seam:?}: {name}"));
        assert!(edited.run.events.values().all(|event| event.node.name != "Aligned seams"));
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

/// The part leans out, so that each choice makes other areas solid.
#[test]
fn vertical_shells_change_only_what_follows_them() {
    let (engine, plate) = (Slicer::default(), leaning());
    let first = slice(&engine, &plate, &options());
    let mut listings = vec![first.gcode.as_str().to_owned()];
    for mode in [VerticalShell::Partial, VerticalShell::Disabled] {
        let mut edited = options();
        edited.planning.vertical_shell = mode;
        let warm = slice(&engine, &plate, &edited);
        assert_same(&warm, &slice(&Slicer::default(), &plate, &edited), mode.as_str());
        for name in ["Classic walls", "Surface types", "Fill surfaces", "Seam candidates", "Aligned seams"] {
            assert_eq!(runs(&warm, name), [], "{}: {name}", mode.as_str());
        }
        assert!(!listings.contains(&warm.gcode.as_str().to_owned()), "{}", mode.as_str());
        listings.push(warm.gcode.as_str().to_owned());
        assert_eq!(ran(&slice(&engine, &plate, &options())).count(), 0, "{}, undone", mode.as_str());
    }
    // More layers at the top do not concern the shells above bottoms, nor layers far from a top.
    let mut few = options();
    few.planning.vertical_shell = VerticalShell::Disabled;
    few.planning.top_shell_thickness_um = 0;
    few.strength.top_layers = 2;
    slice(&engine, &plate, &few);
    few.strength.top_layers = 3;
    let more = slice(&engine, &plate, &few);
    assert_eq!(runs(&more, "Shells above bottoms"), []);
    let tops = runs(&more, "Shells below tops");
    assert!(!tops.is_empty() && tops.len() < 6, "{tops:?}");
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

/// Only a stage has runs. What just picks or joins results tells the inspector where to look.
#[test]
fn only_stages_have_runs() {
    let r = slice(&Slicer::default(), &part(), &options());
    let mut open: Vec<&slicer::Node> = r.run.events.values().map(|event| &*event.node).collect();
    assert!(open.iter().all(|node| node.is_stage));
    let (mut seen, mut picks) = (HashSet::new(), 0);
    while let Some(node) = open.pop() {
        if seen.insert(node.id) {
            picks += usize::from(!node.is_stage);
            assert!(node.is_stage || r.run.stats(node).logical == 0, "{}", node.name);
            open.extend(node.inputs.iter().map(|input| &**input));
        }
    }
    assert!(picks > 0);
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
        (
            "Seam candidates",
            &[OuterWidth, LayerHeight, FirstLayerHeight, WallSeam, SeamsAvoidOverhangs],
        ),
        ("Aligned seams", &[WallSeam]),
        ("Surface visibility", &[WallSeam]),
        ("Fills", &[InfillDirection, FirstLayerHeight, LayerHeight]),
    ] {
        let keys = keys(stage);
        assert!(read.iter().all(|key| keys.contains(key)), "{stage}: {keys:?}");
    }
}

/// A width of zero leads to another setting. The stage asks for both, so an edit of either has to
/// be its reason.
#[test]
fn stages_name_a_width_of_zero_and_what_it_leads_to() {
    use OptionKey::*;
    let mut o = options();
    FirstWidth.set(&mut o, 0.);
    FirstFillWidth.set(&mut o, 0.);
    let r = slice(&Slicer::default(), &part(), &o);
    let keys = |name, layer| {
        let node = r.run.events.values().map(|event| &event.node).find(|node| node.name == name).unwrap();
        r.plan.setting_inputs(node, LayerId(layer)).numeric
    };
    for (stage, read) in [
        ("Footprint", &[FirstWidth, OuterWidth][..]),
        ("Classic walls", &[FirstWidth, OuterWidth, InnerWidth]),
        ("Fill groups", &[FirstFillWidth, FirstWidth, SolidWidth, TopWidth]),
    ] {
        let [first, above] = [0, 1].map(|layer| keys(stage, layer));
        assert!(read.iter().all(|key| first.contains(key)), "{stage}: {first:?}");
        assert!(![FirstWidth, FirstFillWidth].iter().any(|key| above.contains(key)), "{stage}: {above:?}");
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

/// Studio's stages and all that they read.
fn object_stages(r: &Report) -> BTreeMap<u64, &slicer::Node> {
    let mut out = BTreeMap::new();
    let mut open: Vec<_> = r.plan.branches.iter().flat_map(|b| &b.studio_stages).map(|node| &**node).collect();
    while let Some(node) = open.pop() {
        if out.insert(node.id, node).is_none() {
            open.extend(node.inputs.iter().map(|node| &**node));
        }
    }
    out
}

/// A layer sees those around it as far as shells reach, and no farther. Only seams look at all of
/// the mesh.
#[test]
fn an_edit_of_the_mesh_keeps_the_stages_of_distant_layers() {
    let print = |boxes: &[[[f32; 3]; 2]]| {
        let mut mesh = Mesh::new();
        for &[min, max] in boxes {
            for &[a, b, c] in Mesh::cuboid(min, max).positions.as_chunks().0 {
                mesh.push_triangle(a, b, c);
            }
        }
        let mut plate = Plate::new([256.; 2]);
        plate.add("post", mesh).unwrap();
        plate
    };
    // 70 layers.
    let base = [[0.; 3], [20., 20., 6.]];
    let post = |top| [[4., 4., 6.], [16., 16., top]];
    let start = print(&[base, post(14.)]);
    let engine = Slicer::default();
    let first = slice(&engine, &start, &options());
    // Shells have five layers, the next stages see their neighbours, and theirs again.
    const REACH: usize = 8;
    for (what, plate, layers) in [
        ("a box on the side", print(&[base, post(14.), [[15., 6., 10.], [18., 14., 11.]]]), 50..55),
        ("one more layer", print(&[base, post(14.2)]), 70..71),
    ] {
        let warm = slice(&engine, &plate, &options());
        assert_same(&warm, &slice(&Slicer::default(), &plate, &options()), what);
        let near = layers.start - REACH..layers.end + REACH;
        let stages = object_stages(&warm);
        let mut there = BTreeSet::new();
        for (run, event) in &warm.run.events {
            // The ordinal of an item is no layer.
            let layers = stages.get(&run.node).filter(|node| node.dependency != Dependency::Each);
            let (Some(node), Some(layer)) = (layers, run.layer) else { continue };
            if event.action != Action::Reused && node.name != "Seam candidates" {
                assert!(near.contains(&layer.0), "{what}: {}, layer {}", node.name, layer.0);
                there.insert(node.name);
            }
        }
        assert!(there.contains("Fills"), "{what}: {there:?}");
        let undone = slice(&engine, &start, &options());
        assert_eq!(ran(&undone).count(), 0, "{what}");
        assert_same(&first, &undone, &format!("{what}, undone"));
    }
}
