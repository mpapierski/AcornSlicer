//! What a preview has to show depends on the options, and what the inspector says about it on
//! those of the preview before it. Go through both without a display.
use super::super::cards::{card, run_of, setting_name};
use super::super::history::{Comparison, Previous};
use super::super::outputs::{layers_of, stages};
use super::super::sources::setting_sources;
use super::*;
use profiles::{OptionKey, PrintOptions};
use slicer::{Action, Fingerprint, Overrides, Switch};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

#[path = "../../../../slicer/tests/studio/prints.rs"]
#[allow(dead_code)]
mod prints;

type Plate = mesh::Plate;
pub type Local = HashMap<mesh::ObjectId, Overrides>;

/// A roof over a gap, with a narrow block on top.
pub fn bench() -> Plate {
    let blocks = [
        ([0., 0., 0.], [16., 10., 0.6]),
        ([0., 0., 0.4], [4., 10., 1.6]),
        ([12., 0., 0.4], [16., 10., 1.6]),
        ([0., 0., 1.4], [16., 10., 2.2]),
        ([3., 3., 2.], [12., 4.8, 3.]),
    ];
    let mut whole = mesh::Mesh::new();
    for (min, max) in blocks {
        let block = mesh::Mesh::cuboid(min, max);
        whole.positions.extend(block.positions);
        whole.normals.extend(block.normals);
    }
    let mut plate = Plate::new([256.; 2]);
    plate.add("bench", whole).unwrap();
    plate
}

/// The options of the X1 Carbon's Standard profile, as far as paths depend on them.
pub fn standard() -> PrintOptions {
    PrintOptions {
        planning: prints::x1_carbon(),
        strength: prints::standard(),
        bed_size: [256.; 2],
        ..PrintOptions::default()
    }
}

pub fn slice(engine: &slicer::Slicer, plate: &Plate, o: &PrintOptions, local: &Local) -> Report {
    let plan = engine.plan_with(plate, o.slice, o.strength, local, o.planning);
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

/// A print with all common stages.
pub fn sliced() -> Report {
    slice(&slicer::Slicer::default(), &bench(), &standard(), &Local::new())
}

/// What a feature is on a layer, or what nothing is.
fn digest(r: &Report, b: &Branch, f: Feature, id: LayerId) -> Fingerprint {
    Output::Feature(b, f).digest(r, id)
}

/// What the inspector says about a feature and the preview before.
fn compared(previous: &Previous, r: &Report, b: &Branch, f: Feature, id: LayerId) -> Comparison {
    previous.compare(r, b, Output::Feature(b, f), id).unwrap()
}

/// Everything that the inspector says about a preview after another one.
fn inspect(before: &Report, now: &Report, what: &str) {
    let registry = profiles::Registry::native();
    let job = registry.initial_job();
    let profile = registry.resolve(&job).unwrap();
    let previous = Previous::capture(Some(before), now);
    let mut stages: BTreeSet<_> = [before, now].iter().flat_map(|r| r.run.events.values()).map(|e| e.node.name).collect();
    // A switch has the name of its stage.
    stages.remove(Switch::ArcFitting.label());
    for b in &now.plan.branches {
        let layout = Layout::new(now, b, 0);
        layout.check();
        let n = layers_of(now, b);
        for key in layout.cards.iter().map(|card| card.key).filter(|key| *key != Other) {
            for i in 0..n {
                let id = LayerId(i);
                let told = card(now, b, key, id, Some(&previous));
                let Some(output) = key.output(now, b) else {
                    assert!(!told.text().is_empty(), "{key:?}");
                    continue;
                };
                // Something is new on the layer if another result is there, or if its stage had to
                // work. Nothing is ever new without a reason.
                let old = told.value("Previous output").unwrap();
                let ran = output.address(now, id).is_some_and(|at| now.run.events[&at].action == Action::Computed);
                let named = told.value("Changed inputs") != Some("None");
                assert!(
                    named || !ran && !old.starts_with("Changed"),
                    "{key:?} is new on layer {} without a reason: {what}\n{}",
                    i + 1,
                    told.text()
                );
                // The plate stays as it is, so there is a setting for everything that is new.
                let mut reasons = told.value("Changed inputs").unwrap().split(", ");
                assert!(reasons.all(|reason| !stages.contains(reason)), "{key:?}: {what}\n{}", told.text());
            }
            for i in [0, 1, n / 2, n - 1] {
                key.label(now, b);
                key.status(now, b, LayerId(i));
                setting_sources(key, b, LayerId(i), &job, &profile, now);
            }
        }
    }
}

const NUMBERS: [(OptionKey, &[f32]); 29] = {
    use OptionKey::*;
    [
        (Walls, &[0., 1., 2., 3.]),
        (TopLayers, &[0., 1., 4.]),
        (BottomLayers, &[0., 1., 3.]),
        (Infill, &[0., 15., 40., 100.]),
        (SparsePattern, &[0., 1., 2.]),
        (InfillDirection, &[0., 45.]),
        (MonotonicTop, &[0., 1., 2.]),
        (MonotonicBottom, &[0., 1.]),
        (MonotonicSubTop, &[0., 1.]),
        (MinimumSparseArea, &[0., 15., 1000.]),
        (SingleTopWall, &[0., 1., 2.]),
        (SingleFirstWall, &[0., 1.]),
        (ThinWalls, &[0., 1.]),
        (OverhangWalls, &[0., 1.]),
        (GapFilter, &[0., 2.]),
        (SliceClosingRadius, &[0., 0.049]),
        (WallResolution, &[0., 0.012]),
        (ElephantFoot, &[0., 0.15]),
        (FirstWidth, &[0., 0.5]),
        (FirstFillWidth, &[0., 0.6]),
        (TopWidth, &[0.42, 0.5]),
        (SparseWidth, &[0.45, 0.6]),
        (BridgeAngle, &[0., 45.]),
        (BridgeFlow, &[0.8, 1., 1.3]),
        (ThickBridges, &[0., 1.]),
        (AutoBrim, &[0., 1.]),
        (GapSpeed, &[0., 250.]),
        (WallSeam, &[0., 1., 2., 3.]),
        (SeamsAvoidOverhangs, &[0., 1.]),
    ]
};

/// Settings that are not numbers, each with one of its values.
const SWITCHES: [fn(&mut PrintOptions, usize); 7] = {
    use slicer::*;
    [
        |o, n| o.planning.sequence = [Sequence::ByLayer, Sequence::ByObject][n % 2],
        |o, n| {
            use VerticalShell::*;
            o.planning.vertical_shell = [Enabled, Partial, Disabled][n % 3];
        },
        |o, n| o.planning.detect_narrow_internal_solid_infill = n % 2 > 0,
        |o, n| o.planning.detect_floating_vertical_shell = n % 2 > 0,
        |o, n| o.planning.reduce_infill_retraction = n % 2 > 0,
        |o, n| o.planning.wipe.enabled = n % 2 > 0,
        |o, n| {
            use HopStrategy::*;
            o.planning.hop.strategy = [Auto, Slope, Spiral, Normal][n % 4];
        },
    ]
};

/// Settings of one object only.
const LOCAL: [fn(&mut Overrides, usize); 12] = {
    use slicer::*;
    [
        |o, n| o.walls = [None, Some(0), Some(1), Some(3)][n % 4],
        |o, n| o.density = [None, Density::new(0), Density::new(100)][n % 3],
        |o, n| o.top_layers = [None, Some(0), Some(2)][n % 3],
        |o, n| o.sparse_pattern = [None, Some(SparsePattern::Gyroid)][n % 2],
        |o, n| o.vertical_shell = [None, Some(VerticalShell::Disabled)][n % 2],
        |o, n| o.detect_narrow_internal_solid_infill = [None, Some(false), Some(true)][n % 3],
        |o, n| o.top_pattern = [None, Some(TopPattern::Rectilinear), Some(TopPattern::Monotonic)][n % 3],
        |o, n| o.monotonic_bottom = [None, Some(false), Some(true)][n % 3],
        |o, n| o.seam = [None, Some(Seam::Rear), Some(Seam::Nearest), Some(Seam::Random)][n % 4],
        |o, n| o.seam_placement_away_from_overhangs = [None, Some(false), Some(true)][n % 3],
        |o, n| o.thick_bridges = [None, Some(true)][n % 2],
        |o, n| o.bridge_flow_permille = [None, Some(700), Some(1200)][n % 3],
    ]
};

/// Slices of random options, each inspected after the one before.
fn walk(base: PrintOptions, steps: usize) {
    let engine = slicer::Slicer::default();
    let mut plate = bench();
    let first = plate.objects()[0].id;
    let second = plate.duplicate(first).unwrap();
    let mut seed = 1_u64;
    let mut random = move |n: usize| {
        seed = seed * 48_271 % 0x7fff_ffff;
        (seed / 7) as usize % n
    };
    let mut before = slice(&engine, &plate, &base, &Local::new());
    inspect(&before, &slice(&engine, &plate, &base, &Local::new()), "nothing changed");
    let (mut o, mut local) = (base, Local::new());
    for step in 0..steps {
        // Start again at times, or the options would stay far from any profile.
        if step % 8 == 0 {
            (o, local) = (base, Local::new());
        }
        let mut what = format!("step {step}");
        for _ in 0..=random(2) {
            match random(NUMBERS.len() + SWITCHES.len() + LOCAL.len()) {
                i if i < NUMBERS.len() => {
                    let (key, values) = NUMBERS[i];
                    let value = values[random(values.len())];
                    key.set(&mut o, value);
                    what += &format!(", {key:?} {value}");
                }
                i if i < NUMBERS.len() + SWITCHES.len() => {
                    let n = random(12);
                    SWITCHES[i - NUMBERS.len()](&mut o, n);
                    what += &format!(", switch {} at {n}", i - NUMBERS.len());
                }
                i => {
                    let (i, n) = (i - NUMBERS.len() - SWITCHES.len(), random(12));
                    LOCAL[i](local.entry(second).or_default(), n);
                    what += &format!(", {i} of an object at {n}");
                }
            }
        }
        let now = slice(&engine, &plate, &o, &local);
        inspect(&before, &now, &what);
        before = now;
    }
}

#[test]
fn any_options_can_be_inspected_after_any_others() {
    walk(PrintOptions::default(), 60);
    walk(standard(), 12);
}

#[test]
fn a_change_with_studio_names_the_edited_setting() {
    use OptionKey::*;
    let (engine, plate, base) = (slicer::Slicer::default(), bench(), standard());
    let before = slice(&engine, &plate, &base, &Local::new());
    let after = |edits: &[(OptionKey, f32)]| {
        let mut o = base;
        edits.iter().for_each(|&(key, value)| key.set(&mut o, value));
        slice(&engine, &plate, &o, &Local::new())
    };
    // The reasons for the layers with another output than before.
    let reasons = |now: &Report, f| {
        let previous = Previous::capture(Some(&before), now);
        let b = &now.plan.branches[0];
        let differs = |id| {
            let told = compared(&previous, now, b, f, id);
            (told.before != Some(digest(now, b, f, id))).then(|| told.reason.unwrap())
        };
        let mut all: Vec<_> = (0..now.layers.len()).map(LayerId).filter_map(differs).collect();
        all.dedup();
        all
    };
    for (key, value, f, reason) in [
        (SparsePattern, 2., Feature::Infill, "Infill pattern"),
        (InfillDirection, 45., Feature::Infill, "Infill direction"),
        (TopWidth, 0.5, Feature::TopSkin, "Top width"),
        (FirstFillWidth, 0.6, Feature::BottomSkin, "First fill width"),
        (MonotonicTop, 2., Feature::TopSkin, "Top pattern"),
        (MonotonicBottom, 0., Feature::BottomSkin, "Monotonic bottom"),
        (Infill, 0., Feature::SparseArea, "Sparse infill"),
        (TopLayers, 0., Feature::TopArea, "Top layers"),
        (WallSeam, 1., Feature::Walls, "Wall seam"),
        (WallSeam, 2., Feature::Walls, "Wall seam"),
        (WallSeam, 3., Feature::Walls, "Wall seam"),
    ] {
        let now = after(&[(key, value)]);
        assert_eq!(reasons(&now, f), [reason], "{key:?}");
    }
    let now = after(&[(InfillDirection, 45.), (SparseWidth, 0.6), (FanMax, 50.)]);
    assert_eq!(reasons(&now, Feature::Infill), ["Sparse width, Infill direction"]);
    assert_eq!(reasons(&after(&[(LayerHeight, 0.16)]), Feature::Contours), ["Layer height"]);
}

#[test]
fn reasons_name_every_edit_that_changes_an_output_of_the_object() {
    use OptionKey::*;
    let (engine, mut plate, base) = (slicer::Slicer::default(), bench(), standard());
    let before = slice(&engine, &plate, &base, &Local::new());
    // Some turn a stage off, so that only the preview before reads the setting.
    let edits = [
        (ElephantFoot, 0.),
        (FirstWidth, 0.),
        (FirstFillWidth, 0.6),
        (TopWidth, 0.5),
        (Walls, 3.),
        (SparsePattern, 2.),
        (InfillDirection, 45.),
        (WallResolution, 0.05),
        (WallSeam, 2.),
        (SeamsAvoidOverhangs, 1.),
    ];
    let after = |edits: &[(OptionKey, f32)]| {
        let mut o = base;
        edits.iter().for_each(|&(key, value)| key.set(&mut o, value));
        slice(&engine, &plate, &o, &Local::new())
    };
    let alone = edits.map(|edit| after(&[edit]));
    let of = |r: &Report, f, id| digest(r, &r.plan.branches[0], f, LayerId(id));
    for i in 0..edits.len() {
        for j in 0..i {
            let now = after(&[edits[i], edits[j]]);
            let previous = Previous::capture(Some(&before), &now);
            for f in Feature::ALL {
                for id in 0..now.layers.len() {
                    let output = of(&now, f, id);
                    if output == of(&before, f, id) {
                        continue;
                    }
                    let told = compared(&previous, &now, &now.plan.branches[0], f, LayerId(id));
                    let reason = told.reason.unwrap_or_else(|| format!("None, was {:?}, is {output}", told.before));
                    for (edit, other) in [(i, j), (j, i)] {
                        let name = setting_name(edits[edit].0);
                        let matters = output != of(&alone[other], f, id);
                        let what = || format!("{f:?} on layer {} after {:?}: {reason}", id + 1, [edits[i], edits[j]]);
                        assert!(!matters || reason.contains(&name), "{}", what());
                    }
                }
            }
        }
    }

    let first = plate.objects()[0].id;
    let second = plate.duplicate(first).unwrap();
    let before = slice(&engine, &plate, &base, &Local::new());
    let mut o = base;
    SparsePattern.set(&mut o, 2.);
    let more_walls = Overrides { walls: Some(3), ..Default::default() };
    let now = slice(&engine, &plate, &o, &[(second, more_walls)].into());
    let previous = Previous::capture(Some(&before), &now);
    let reason =
        |i: usize| compared(&previous, &now, &now.plan.branches[i], Feature::Infill, LayerId(5)).reason.unwrap();
    assert_eq!([reason(0), reason(1)], ["Infill pattern", "Wall loops, Infill pattern"]);
}

/// The reasons for the layers where a stage has another result than before.
fn result_reasons(previous: &Previous, now: &Report, b: &Branch, view: &StageView) -> BTreeSet<Option<String>> {
    let changed = |id| {
        let told = previous.compare(now, b, Output::View(view), id)?;
        (told.before? != Output::View(view).digest(now, id)).then_some(told.reason)
    };
    let layers = if view.object().is_some() { layers_of(now, b) } else { now.layers.len() };
    (0..layers).map(LayerId).filter_map(changed).collect()
}

#[test]
fn a_changed_result_has_the_edited_setting_as_its_reason() {
    type Edit = fn(&mut PrintOptions);
    let switches: [(Switch, Edit, &str); 14] = [
        (Switch::VerticalShells, |o| o.planning.vertical_shell = slicer::VerticalShell::Partial, "Vertical shells"),
        // That takes some stages away.
        (Switch::VerticalShells, |o| o.planning.vertical_shell = slicer::VerticalShell::Disabled, "Fill groups"),
        (Switch::FloatingShells, |o| o.planning.detect_floating_vertical_shell = false, "Fills"),
        (Switch::NarrowFill, |o| o.planning.detect_narrow_internal_solid_infill = false, "Fill groups"),
        (Switch::PrintSequence, |o| o.planning.sequence = slicer::Sequence::ByObject, "Print order"),
        (Switch::ArcFitting, |o| o.planning.curves = slicer::Curves::Lines, "Arc fitting"),
        (Switch::LoopDirection, |o| o.planning.loop_direction = slicer::LoopDirection::Clockwise, "Print order"),
        (Switch::SmoothSpeeds, |o| o.planning.machine.speed.smooth_coefficient_milli = 0, "Path speeds"),
        (Switch::LayerRetraction, |o| o.planning.machine.retraction.on_layer_change = false, "Travel moves"),
        (Switch::InfillRetraction, |o| o.planning.reduce_infill_retraction = false, "Travel moves"),
        (Switch::LiftStrategy, |o| o.planning.hop.strategy = slicer::HopStrategy::Normal, "Travel moves"),
        (Switch::Wipe, |o| o.planning.wipe.enabled = false, "Travel moves"),
        (Switch::FullFanLayer, |o| o.planning.job.fan.full_layer = 4, "Part fan"),
        (Switch::SlowLayerFan, |o| o.planning.job.fan.keeps_running = false, "Part fan"),
    ];
    let numbers: [(OptionKey, Edit, &str); 5] = [
        (OptionKey::MinimumSparseArea, |o| OptionKey::MinimumSparseArea.set(o, 1000.), "Small sparse areas"),
        (OptionKey::TopAreaThreshold, |o| OptionKey::TopAreaThreshold.set(o, 900.), "Open tops"),
        (OptionKey::FanMin, |o| OptionKey::FanMin.set(o, 50.), "Part fan"),
        (OptionKey::HopHeight, |o| OptionKey::HopHeight.set(o, 0.), "Travel moves"),
        (OptionKey::RetractDistance, |o| OptionKey::RetractDistance.set(o, 0.), "Travel moves"),
    ];
    let named = switches.map(|(switch, edit, stage)| (switch.label().to_owned(), edit, stage));
    let edits = named.into_iter().chain(numbers.map(|(key, edit, stage)| (setting_name(key), edit, stage)));
    let engine = slicer::Slicer::default();
    // Its narrow top has fills for narrow areas. The side of the second one slows down gradually,
    // and the third one has narrow fills on sparse infill.
    let mut plate = prints::plate_with("shelf", include_bytes!("../../../../slicer/tests/studio/shelf.stl"));
    for (i, other) in prints::sloped().objects().iter().enumerate() {
        let id = plate.add(&*other.name, other.mesh.as_ref().clone()).unwrap();
        plate.get_mut(id).unwrap().offset[1] += [60., -60.][i];
    }
    let mut base = standard();
    // Slow layers have a fan speed of their own.
    base.planning.job.fan = slicer::FanSettings { min_percent: 30, threshold_ms: 1, ..Default::default() };
    let before = slice(&engine, &plate, &base, &Local::new());
    for (name, edit, stage) in edits {
        let mut o = base;
        edit(&mut o);
        let now = slice(&engine, &plate, &o, &Local::new());
        let previous = Previous::capture(Some(&before), &now);
        let mut changed = BTreeSet::new();
        for b in &now.plan.branches {
            let all = [Some(b.id), None].into_iter().flat_map(|object| stages(&now, object));
            let views = all.filter_map(|(_, output)| if let Output::View(view) = output { Some(view) } else { None });
            for view in views.filter(|view| view.object().is_none_or(|object| object == b.id)) {
                let reasons = result_reasons(&previous, &now, b, view);
                if !reasons.is_empty() {
                    changed.insert(view.name);
                    assert_eq!(reasons, [Some(name.clone())].into(), "{}", view.name);
                }
            }
        }
        assert!(changed.contains(stage), "{name} changes only {changed:?}");
        inspect(&before, &now, &name);
    }
}

/// What the stage of a card reads has a source: a switch, too.
#[test]
fn switches_have_a_value_and_a_source() {
    let engine = slicer::Slicer::default();
    let r = slice(&engine, &bench(), &standard(), &Local::new());
    let registry = profiles::Registry::native();
    let mut job = registry.initial_job();
    let b = &r.plan.branches[0];
    let lines = |key, job: &_| setting_sources(key, b, LayerId(1), job, &registry.resolve(job).unwrap(), &r);
    let process = &job.process.name;
    let order = lines(StudioOrder, &job);
    assert!(order.contains(&format!("Loop direction counterclockwise · {process}")), "{order:?}");
    let groups = b.studio_stages.iter().position(|stage| stage.name == "Fill groups").unwrap();
    let fills = lines(Studio(groups), &job);
    assert!(fills.contains(&format!("Narrow fill on · {process}")), "{fills:?}");
    job.overrides.retract_on_layer_change = Some(true);
    let travels = lines(StudioTravels, &job);
    assert!(travels.contains(&"Layer retraction on · Job override".to_owned()), "{travels:?}");
    // The process of these presets leaves it to the filament.
    let infill = format!("Reduce infill retraction on · {}", job.materials[0].name);
    assert!(travels.contains(&infill), "{travels:?}");
}

/// Two settings only matter to what is around the layers.
#[test]
fn the_scripts_of_the_printer_name_their_settings() {
    let (engine, plate, mut o) = (slicer::Slicer::default(), bench(), standard());
    let before = printed(&engine, &plate, &o);
    o.planning.job.time_lapse = true;
    let r = printed(&engine, &plate, &o);
    let registry = profiles::Registry::native();
    let mut job = registry.initial_job();
    let profile = registry.resolve(&job).unwrap();
    let b = &r.plan.branches[0];
    let lines = |key, job: &_| setting_sources(key, b, LayerId(1), job, &profile, &r);
    assert_eq!(lines(PrinterCommands, &job), [format!("First layer scan on · {}", job.printer.name)]);
    for card in [HookSchedule, Compose] {
        assert_eq!(lines(card, &job), ["Time-lapse on · Slicer default"]);
    }
    job.overrides.time_lapse = Some(true);
    assert_eq!(lines(HookSchedule, &job), ["Time-lapse on · Job override"]);
    let previous = Previous::capture(Some(&before), &r);
    for card in [HookSchedule, Compose, StudioListing, Gcode] {
        let told = previous.compare(&r, b, card.output(&r, b).unwrap(), LayerId(1)).unwrap();
        assert_eq!(told.reason.as_deref(), Some("Time-lapse"), "{card:?}");
    }
}

#[test]
fn the_print_sequence_has_a_source_if_there_are_several_objects() {
    let (engine, mut plate) = (slicer::Slicer::default(), bench());
    let registry = profiles::Registry::native();
    let mut job = registry.initial_job();
    let sources = |r: &Report, card, job: &_| -> Vec<String> {
        let all = setting_sources(card, &r.plan.branches[0], LayerId(1), job, &registry.resolve(job).unwrap(), r);
        all.into_iter().filter(|line| line.starts_with("Print sequence")).collect()
    };
    let alone = slice(&engine, &plate, &standard(), &Local::new());
    // Studio prints it by layer, whatever the setting says.
    assert_eq!(sources(&alone, StudioOrder, &job), [""; 0]);
    plate.duplicate(plate.objects()[0].id).unwrap();
    let r = slice(&engine, &plate, &standard(), &Local::new());
    for card in [StudioOrder, Validation] {
        assert_eq!(sources(&r, card, &job), [format!("Print sequence by layer · {}", job.process.name)]);
    }
    job.overrides.sequence = Some(slicer::Sequence::ByLayer);
    assert_eq!(sources(&r, StudioOrder, &job), ["Print sequence by layer · Job override"]);
}

/// The cards of the plate's stages for an object, each with what it says about the preview before:
/// the digest, and the reason if there is another one now.
fn on_plate<'a>(
    now: &'a Report,
    previous: &'a Previous,
    b: &'a Branch,
) -> impl Iterator<Item = (&'a StageView, LayerId, Option<(Fingerprint, Option<String>)>)> {
    let stages = now.plan.studio.of(b.id).unwrap().all();
    let layers = layers_of(now, b);
    let all = stages.into_iter().flat_map(move |view| (0..layers).map(move |i| (view, LayerId(i))));
    all.map(move |(view, id)| {
        let told = previous.compare(now, b, Output::View(view), id);
        let told = told.and_then(|told| {
            let old = told.before?;
            let differs = old != Output::View(view).digest(now, id);
            Some((old, differs.then(|| told.reason.unwrap_or_else(|| "None".into()))))
        });
        (view, id, told)
    })
}

/// What a stage of the plate gave for an object.
fn gave(r: &Report, b: &Branch, name: &str, id: LayerId) -> Fingerprint {
    let stages = r.plan.studio.of(b.id).unwrap().all();
    Output::View(stages.into_iter().find(|view| view.name == name).unwrap()).digest(r, id)
}

/// Every object has its own stages then, so another number of objects does not change whose they are.
#[test]
fn objects_printed_one_by_one_are_compared_with_themselves() {
    let (engine, plate) = (slicer::Slicer::default(), prints::plate_for_one_by_one());
    let mut o = standard();
    o.planning.sequence = slicer::Sequence::ByObject;
    let before = slice(&engine, &plate, &o, &Local::new());
    let [first, second, third] = [0, 1, 2].map(|i| plate.objects()[i].id);
    // The last one alone is printed by layer.
    for gone in [&[first][..], &[second], &[third], &[first, second]] {
        for removed in [true, false] {
            let mut fewer = plate.clone();
            for &id in gone {
                if removed {
                    fewer.remove(id);
                } else {
                    fewer.set_visible(id, false);
                }
            }
            let now = slice(&engine, &fewer, &o, &Local::new());
            assert_eq!(now.plan.branches.len(), 3 - gone.len());
            let previous = Previous::capture(Some(&before), &now);
            for b in &now.plan.branches {
                for (view, id, told) in on_plate(&now, &previous, b) {
                    let what = format!("{} of {:?} on layer {} without {gone:?}", view.name, b.id, id.0);
                    let (old, reason) = told.unwrap_or_else(|| panic!("{what} has no digest"));
                    assert_eq!(old, gave(&before, b, view.name, id), "{what}");
                    // Whatever is gone, the speeds of an object are its own.
                    assert!(view.name != "Path speeds" || reason.is_none(), "{what}: {reason:?}");
                    assert_ne!(reason.as_deref(), Some("None"), "{what}");
                }
            }
            // An object that comes back has nothing to compare with.
            let previous = Previous::capture(Some(&now), &before);
            for b in &before.plan.branches {
                let known = !gone.contains(&b.id);
                assert!(on_plate(&before, &previous, b).all(|(_, _, told)| told.is_some() == known), "{gone:?}");
            }
        }
    }
}

/// The plate has stages for each object in one of the two previews, and the same for all in the other.
#[test]
fn every_object_tells_that_the_print_sequence_changed() {
    let (engine, plate) = (slicer::Slicer::default(), prints::plate_for_one_by_one());
    let [by_layer, by_object] = [slicer::Sequence::ByLayer, slicer::Sequence::ByObject].map(|sequence| {
        let mut o = standard();
        o.planning.sequence = sequence;
        slice(&engine, &plate, &o, &Local::new())
    });
    for (before, now) in [(&by_layer, &by_object), (&by_object, &by_layer)] {
        let previous = Previous::capture(Some(before), now);
        for b in &now.plan.branches {
            let mut changed = BTreeSet::new();
            for (view, id, told) in on_plate(now, &previous, b) {
                let what = format!("{} of {:?} on layer {}", view.name, b.id, id.0);
                let (old, reason) = told.unwrap_or_else(|| panic!("{what} has no digest"));
                assert_eq!(old, gave(before, b, view.name, id), "{what}");
                if let Some(reason) = reason {
                    assert_eq!(reason, "Print sequence", "{what}");
                    changed.insert(view.name);
                }
            }
            assert!(changed.contains("Print order") && changed.contains("Layer G-code"), "{changed:?}");
            assert!(!changed.contains("Brims"), "The brims are the same");
            // Above the object there are only the layers of others, which it had nothing to do with.
            for view in now.plan.studio.of(b.id).unwrap().all() {
                let mut above = (layers_of(now, b)..now.layers.len()).map(LayerId);
                let told = |id| previous.compare(now, b, Output::View(view), id).is_some_and(|told| told.before.is_some());
                assert!(view.object().is_some() || !above.any(told), "{}", view.name);
            }
        }
    }
}

/// Four sides and a point, whose highest layers are too small for a wall.
fn pyramid(height: f32) -> mesh::Mesh {
    let half = 0.56 * height;
    let corner = [[-half, -half, 0.], [half, -half, 0.], [half, half, 0.], [-half, half, 0.]];
    let mut mesh = mesh::Mesh::new();
    for i in 0..4 {
        mesh.push_triangle(corner[i], corner[(i + 1) % 4], [0., 0., height]);
    }
    mesh.push_triangle(corner[0], corner[2], corner[1]);
    mesh.push_triangle(corner[0], corner[3], corner[2]);
    mesh
}

/// Studio's order has them, too, also at the end of the print.
#[test]
fn a_layer_without_paths_shows_its_own_run() {
    let engine = slicer::Slicer::default();
    let mut o = standard();
    o.planning.brim.auto = false;
    o.planning.sequence = slicer::Sequence::ByObject;
    for objects in [1, 2] {
        let mut plate = Plate::new([256.; 2]);
        for i in 0..objects {
            let id = plate.add("pyramid", pyramid(3.04)).unwrap();
            plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[40. + 120. * i as f64, 60.]);
        }
        let r = slice(&engine, &plate, &o, &Local::new());
        let last = &r.cooling.controls.last().unwrap().run;
        assert_eq!(last.moves, r.machine.print.moves.len()..r.machine.print.moves.len());
        let runs = r.cooling.controls.len() / objects;
        for (slot, b) in r.plan.branches.iter().enumerate() {
            for i in 0..layers_of(&r, b) {
                // They come one object after another. The layers above the last run are too small
                // even for areas.
                let own = (i < runs).then_some(slot * runs + i);
                assert_eq!(run_of(&r, Some(b.id), LayerId(i)), own);
                let time = card(&r, b, LayerTimes, LayerId(i), None);
                assert_eq!(time.value("This layer, cooled").is_some(), own.is_some(), "{}", time.text());
            }
        }
    }
}

/// A layer without bridges still says that it had some before the edit, and which edit it was.
#[test]
fn a_card_tells_when_an_edit_takes_the_result_of_a_layer_away() {
    let engine = slicer::Slicer::default();
    let plate = prints::plate_with("shelf", include_bytes!("../../../../slicer/tests/studio/shelf.stl"));
    let [with, without] = [15., 100_000.].map(|area| {
        let mut o = standard();
        OptionKey::MinimumSparseArea.set(&mut o, area);
        slice(&engine, &plate, &o, &Local::new())
    });
    for name in ["Bridges over infill", "Bridge clusters"] {
        for (before, now) in [(&with, &without), (&without, &with)] {
            let previous = Previous::capture(Some(before), now);
            let told = |r: &Report, layer, previous| {
                let b = &r.plan.branches[0];
                let stage = b.studio_stages.iter().position(|stage| stage.name == name).unwrap();
                card(r, b, Studio(stage), LayerId(layer), previous)
            };
            let layers = now.layers.len();
            let mut changed = 0;
            for layer in 0..layers {
                let (had, has) = (told(before, layer, None), told(now, layer, Some(&previous)));
                if had.value("Result") == has.value("Result") {
                    continue;
                }
                changed += 1;
                assert_eq!(had.value("Result").or(has.value("Result")), Some("Nothing on this layer"));
                assert!(has.value("Layer output").is_some());
                assert!(has.value("Previous output").unwrap().starts_with("Changed"), "{}", has.text());
                assert_eq!(has.value("Changed inputs"), Some("Minimum sparse area"), "{name}");
            }
            assert!(changed > 0, "{name}");
            let above = told(now, layers, Some(&previous)).text();
            assert!(above.contains("No object at this layer") && !above.contains("Layer output"), "{above}");
        }
    }
}

/// A stage that has nothing to do in an object still has its own name and settings, and does not
/// show those of the stage before it.
#[test]
fn a_stage_without_work_has_its_own_card() {
    let mut plate = Plate::new([256.; 2]);
    plate.add("low", mesh::Mesh::cuboid([0.; 3], [20., 20., 1.])).unwrap();
    let r = slice(&slicer::Slicer::default(), &plate, &standard(), &Local::new());
    let b = &r.plan.branches[0];
    let mut without = BTreeSet::new();
    for (i, view) in b.studio_stages.iter().enumerate() {
        let told = card(&r, b, Studio(i), LayerId(2), None);
        assert_eq!(producer(Studio(i).port(&r, b)).name, view.name);
        assert_eq!(told.value("Result of"), None, "{}", told.text());
        if r.run.stats(producer(Studio(i).port(&r, b))).logical == 0 {
            without.insert(view.name);
            assert!(told.text().contains("Nothing in the object needs this stage."), "{}", told.text());
            assert_eq!(Studio(i).status(&r, b, LayerId(2)).0, "Not needed", "{}", view.name);
        }
    }
    assert!(without.contains("Bridges over infill"), "{without:?}");
}

/// One object after another has a run of its own for a layer, and the moves of the others at that
/// height are not in it.
#[test]
fn accelerations_are_those_of_the_shown_run() {
    let mut plate = Plate::new([256.; 2]);
    for height in [1., 2.] {
        plate.add("block", mesh::Mesh::cuboid([0.; 3], [10., 10., height])).unwrap();
    }
    plate.arrange();
    for sequence in [slicer::Sequence::ByLayer, slicer::Sequence::ByObject] {
        let mut o = standard();
        o.planning.sequence = sequence;
        let r = slice(&slicer::Slicer::default(), &plate, &o, &Local::new());
        let moves = &r.machine.print.moves;
        for b in &r.plan.branches {
            let by_layer = sequence == slicer::Sequence::ByLayer;
            let own = moves.iter().filter(|m| m.layer == LayerId(2) && (by_layer || m.object == b.id)).count();
            let told = card(&r, b, Acceleration, LayerId(2), None).text();
            let counts = told.lines().filter_map(|line| line.split_once(" mm/s² · ")?.1.split(' ').next());
            let all: usize = counts.map(|count| count.replace(',', "").parse::<usize>().unwrap()).sum();
            assert_eq!(all, own, "{sequence:?}\n{told}");
        }
    }
}

/// Stages without a card, each with the reason. A stage that is new has to get one or the other.
const WITHOUT_CARD: [(&str, &str); 7] = [
    ("Island rings", "The islands as rings, which Regions and Footprint show in whole micrometres"),
    ("Islands", "The outlines after Bottom repair, which Regions shows"),
    ("Leveling area", "Print facts shows it"),
    ("Outline for the print head", "Validation says which objects the head or the rods could hit"),
    ("Speed", "The one after the slowdown. Cooled motion shows what it makes of it"),
    ("Peaks", "Cooled motion and the colours of the paths show them"),
    ("Body replay", "The arcs of the listing as short lines, which the checks of the listing read"),
];

/// An X1 Carbon print with everything that can follow it.
fn printed(engine: &slicer::Slicer, plate: &Plate, o: &PrintOptions) -> Report {
    let mut templates = prints::templates();
    templates.x1c = Some(slicer::replay::X1cRequirements { textured_pei: true });
    let plan = prints::plan_for_x1_carbon(engine, plate, o.strength, 0.2, o.planning);
    let plan = plan.with_procedures(templates).with_replay();
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

/// The names of all stages that ran without a card.
fn hidden(r: &Report) -> Vec<&'static str> {
    let hooks = r.plan.procedures.as_ref().unwrap().hooks.len();
    let mut shown = BTreeSet::new();
    for b in &r.plan.branches {
        for hook in 0..hooks {
            for key in cards(r, b, hook).filter(|key| *key != Other) {
                let mut nodes = vec![key.port(r, b)];
                if let Geometry(f) = key {
                    // What the viewport draws.
                    nodes.extend(f.regions(b).map(|p| &*p.node));
                }
                shown.extend(nodes.into_iter().map(|node| producer(node).id));
            }
        }
    }
    let ran = r.run.events.values().map(|event| &event.node);
    let hidden = ran.filter(|node| !shown.contains(&node.id)).map(|node| (node.id, node.name));
    hidden.collect::<BTreeSet<_>>().into_iter().map(|(_, name)| name).collect()
}

/// Those of them that are not on the list.
pub fn unexplained(r: &Report) -> Vec<&'static str> {
    hidden(r).into_iter().filter(|name| WITHOUT_CARD.iter().all(|(other, _)| other != name)).collect()
}

#[test]
fn every_stage_of_an_x1_carbon_print_has_a_card() {
    use OptionKey::*;
    // Options turn stages on and off.
    let edits: [&[(OptionKey, f32)]; 11] = [
        &[],
        &[(ElephantFoot, 0.)],
        &[(Infill, 0.)],
        &[(Infill, 100.)],
        &[(Walls, 1.)],
        &[(TopLayers, 0.)],
        &[(HopHeight, 0.)],
        &[(SlowShortLayers, 0.)],
        &[(Walls, 0.)],
        &[(SliceClosingRadius, 0.)],
        &[(WallResolution, 0.), (Infill, 0.)],
    ];
    let engine = slicer::Slicer::default();
    let by_layer = (prints::plate_with_several(), slicer::Sequence::ByLayer);
    let by_object = (prints::plate_for_one_by_one(), slicer::Sequence::ByObject);
    let mut used = BTreeSet::new();
    let prints = edits.iter().flat_map(|edit| [(edit, &by_layer), (edit, &by_object)]);
    for (edit, (plate, sequence)) in prints {
        let mut o = standard();
        o.planning.sequence = *sequence;
        edit.iter().for_each(|&(key, value)| key.set(&mut o, value));
        let r = printed(&engine, plate, &o);
        assert_eq!(unexplained(&r), [""; 0], "{edit:?}, {sequence:?}");
        let hidden = hidden(&r);
        // Only one of the two speeds may hide.
        assert_eq!(hidden.iter().filter(|name| **name == "Speed").count(), 1, "{edit:?}, {sequence:?}");
        used.extend(hidden);
    }
    assert_eq!(used, WITHOUT_CARD.iter().map(|&(name, _)| name).collect());
}

/// Cards that hide the paths behind the result of their stage have something to draw there.
#[test]
fn cards_draw_what_their_stages_gave() {
    let engine = slicer::Slicer::default();
    let mut draws = HashMap::new();
    for (plate, sequence) in [
        (prints::plate_with_post(), slicer::Sequence::ByLayer),
        (prints::plate_for_one_by_one(), slicer::Sequence::ByObject),
    ] {
        let mut o = standard();
        o.planning.sequence = sequence;
        let r = slice(&engine, &plate, &o, &Local::new());
        for b in &r.plan.branches {
            for key in cards(&r, b, 0) {
                let Some(view) = key.view(&r, b) else { continue };
                // Another object can be higher, and the stages of the plate go on there.
                let of_object = sequence == slicer::Sequence::ByObject
                    || matches!(key, Studio(_) | LayerHeights | BottomRepair);
                let height = layers_of(&r, b);
                for i in 0..r.layers.len() {
                    let told = card(&r, b, key, LayerId(i), None).value("Layer output").is_some();
                    assert_eq!(told, i < height || !of_object, "{} on layer {i}", view.name);
                }
                let results = (0..r.layers.len()).filter_map(|i| view.result(&r.run, LayerId(i)));
                let any = results.fold(false, |any, result| any | !result.drawing().shapes.is_empty());
                *draws.entry(view.name).or_insert(false) |= any;
                // Only a card with a drawing takes the paths away.
                assert!(!any || key.has_drawing(), "{}", view.name);
            }
        }
    }
    draws.retain(|_, any| !*any);
    let without: BTreeSet<_> = draws.into_keys().collect();
    assert_eq!(without, ["Layer G-code", "Layer heights", "Part fan"].into());
}
