use super::super::graph::Selection;
use super::super::outputs::{Output, feature};
use super::super::sources::setting_sources;
use super::*;
use mesh::{Mesh, Plate, SliceSettings};
use slicer::{Branch, Density, Fingerprint, Report, Strength};
use std::{collections::HashMap, sync::atomic::AtomicBool};
use viewport::Feature;

/// What a feature was in the preview before, and why it is another one now.
fn compared(
    history: &Previous,
    r: &Report,
    b: &Branch,
    f: Feature,
    layer: usize,
) -> (Option<Fingerprint>, Option<String>) {
    let told = history.compare(r, b, Output::Feature(b, f), LayerId(layer)).unwrap();
    (told.before, told.reason)
}

fn digest(r: &Report, b: &Branch, f: Feature, layer: usize) -> Option<Fingerprint> {
    feature(r, b, f, LayerId(layer)).map(|(digest, _)| digest)
}

#[test]
fn footprint_tells_of_changes_that_the_view_is_too_coarse_for() {
    let engine = slicer::Slicer::default();
    let mut options = slicer::Planning {
        slice_closing_radius_um: 49,
        elephant_foot_um: 100,
        ..Default::default()
    };
    options.wall_resolution.max_deviation_um = 12;
    let preview = |left| {
        let mut plate = Plate::default();
        plate
            .add("box", Mesh::cuboid([left, 0., 0.], [20., 20., 2.]))
            .unwrap();
        let plan = engine.plan_with(
            &plate,
            SliceSettings::default(),
            Strength::default(),
            &HashMap::new(),
            options,
        );
        engine.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let before = preview(0.);
    let after = preview(0.00045);
    let history = Previous::capture(Some(&before), &after);
    let b = &after.plan.branches[0];
    for layer in [0, 1] {
        let (previous, why) = compared(&history, &after, b, Feature::Footprint, layer);
        // No setting is another one, but the mesh, which Contours cuts.
        assert_eq!(why.as_deref(), Some("Contours"));
        assert_ne!(previous, digest(&after, b, Feature::Footprint, layer));
    }
    let shown = |r: &Report| r.run.layer_output(&r.plan.branches[0].footprint, LayerId(1)).unwrap().fingerprint();
    assert_eq!(shown(&before), shown(&after));
    // Only the first layer has a run.
    let ran = |layer| b.footprint_stage.address(Some(LayerId(layer)));
    assert!([0, 1].map(|layer| after.run.events.contains_key(&ran(layer))) == [true, false]);
}

/// The first layer gets smaller by its line width. Nothing of that is in the polygons of the view.
#[test]
fn footprint_names_the_setting_that_made_it_run_again() {
    use super::super::cards::card;
    use super::super::graph::combinations::{Local, bench, slice, standard};
    use profiles::OptionKey;
    let engine = slicer::Slicer::default();
    let before = slice(&engine, &bench(), &standard(), &Local::new());
    let mut options = standard();
    OptionKey::FirstWidth.set(&mut options, 0.52);
    let now = slice(&engine, &bench(), &options, &Local::new());
    let previous = Previous::capture(Some(&before), &now);
    let b = &now.plan.branches[0];
    let told = card(&now, b, Selection::Geometry(Feature::Footprint), LayerId(0), Some(&previous));
    assert_eq!(told.value("Changed inputs"), Some("First width"), "{}", told.text());
    assert!(!told.text().contains("cache"), "{}", told.text());
}

#[test]
fn inspector_tracks_width_changes_and_object_precedence_with_the_published_job() {
    let engine = slicer::Slicer::default();
    let mut plate = Plate::default();
    let id = plate.add("first", Mesh::cuboid([0.; 3], [10., 10., 2.])).unwrap();
    let registry = profiles::Registry::native();
    let mut job = registry.initial_job();
    let overrides = HashMap::from([(
        id,
        slicer::Overrides {
            walls: Some(3),
            ..Default::default()
        },
    )]);
    let build = |resolved: &profiles::Resolved| {
        let o = resolved.options;
        let plan = engine.plan_with(&plate, o.slice, o.strength, &overrides, o.planning);
        engine.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let before = registry.resolve(&job).unwrap();
    let prior = build(&before);
    let mut edit = before.options;
    edit.planning.widths.outer_um = 420;
    job.overrides.capture(profiles::OptionKey::OuterWidth, &edit);
    edit.planning.seam_gap_um = 90;
    job.overrides.capture(profiles::OptionKey::SeamGap, &edit);
    let after = registry.resolve(&job).unwrap();
    let report = build(&after);
    let history = Previous::capture(Some(&prior), &report);
    let b = &report.plan.branches[0];
    let (_, why) = compared(&history, &report, b, Feature::Walls, 2);
    assert_eq!(why.as_deref(), Some("Wall seam gap, Outer wall width"));
    let walls = b.studio_stages.iter().position(|stage| stage.name == "Classic walls").unwrap();
    let sources = |card| setting_sources(card, b, LayerId(2), &job, &after, &report);
    let process = &job.process.name;
    let labels = sources(Selection::Studio(walls));
    for line in [
        "Wall loops 3 · Object override".to_owned(),
        "Outer wall width 0.420 mm · Job override".to_owned(),
        format!("Inner wall width 0.450 mm · {process}"),
    ] {
        assert!(labels.contains(&line), "{labels:?}");
    }
    let order = sources(Selection::StudioOrder);
    for line in [
        "Wall seam gap 0.090 mm · Job override".to_owned(),
        format!("Loop direction counterclockwise · {process}"),
    ] {
        assert!(order.contains(&line), "{order:?}");
    }
}

#[test]
fn inspector_compares_the_same_object_and_layer_across_plans() {
    let engine = slicer::Slicer::default();
    let mut plate = Plate::default();
    let first = plate.add("first", Mesh::cuboid([0.; 3], [40., 20., 2.])).unwrap();
    plate
        .add("second", Mesh::cuboid([0.; 3], [20., 20., 2.]))
        .unwrap();
    let preview = |plate: &Plate, strength| {
        let plan = engine.plan(plate, SliceSettings::default(), strength, &HashMap::new());
        engine.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let before = preview(&plate, Strength::default());
    plate.set_visible(first, false);
    let after = preview(
        &plate,
        Strength {
            density: Density::new(30).unwrap(),
            ..Strength::default()
        },
    );
    let history = Previous::capture(Some(&before), &after);
    let b = &after.plan.branches[0];
    assert_eq!(b.id, before.plan.branches[1].id);
    for layer in [4, 5] {
        let (prior, reason) = compared(&history, &after, b, Feature::Infill, layer);
        // The other object is gone, and a brim could have been around both.
        assert_eq!(reason.as_deref(), Some("Sparse infill, Brims"));
        assert_eq!(prior, digest(&before, &before.plan.branches[1], Feature::Infill, layer));
        assert_ne!(prior, digest(&after, b, Feature::Infill, layer));
        // The same stage makes the walls. It ran again, and they stayed the same.
        let (prior, reason) = compared(&history, &after, b, Feature::Walls, layer);
        assert_eq!(reason.as_deref(), Some("Sparse infill, Brims"));
        assert_eq!(prior, digest(&after, b, Feature::Walls, layer));
        let (prior, reason) = compared(&history, &after, b, Feature::Regions, layer);
        assert_eq!((prior, reason), (digest(&after, b, Feature::Regions, layer), None));
    }
    assert_eq!(compared(&history, &after, b, Feature::Infill, 10).0, None);
    let before = preview(&plate, Strength::default());
    let deeper = preview(
        &plate,
        Strength {
            top_layers: 4,
            ..Strength::default()
        },
    );
    let history = Previous::capture(Some(&before), &deeper);
    let b = &deeper.plan.branches[0];
    let reasons = |output: Output| -> Vec<_> {
        let changed = |layer| {
            let told = history.compare(&deeper, b, output, LayerId(layer)).unwrap();
            (Some(output.digest(&deeper, LayerId(layer))) != told.before)
                .then_some((layer, told.reason.unwrap_or_default()))
        };
        (0..10).filter_map(changed).collect()
    };
    let surfaces = b.studio_stages.iter().find(|stage| stage.name == "Surface types").unwrap();
    assert_eq!(reasons(Output::View(surfaces)), []);
    assert_eq!(reasons(Output::Feature(b, Feature::TopSkin)), []);
    // The bridge below the tops begins one layer deeper.
    let deeper = [5, 6].map(|i| (i, "Top layers".to_owned()));
    assert_eq!(reasons(Output::Feature(b, Feature::Infill)), deeper);
}
