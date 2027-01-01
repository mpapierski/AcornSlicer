// SPDX-License-Identifier: AGPL-3.0-only
//! What a view can show of the stages: for every layer, without another run of anything.
use super::{
    plan_for_x1_carbon, plate_for_one_by_one, plate_with, plate_with_post, plate_with_several, standard, x1_carbon,
};
use clipper6::{Point, Polygon, SCALING_FACTOR, union_ex};
use mesh::{Mesh, Plate};
use slicer::{
    Drawing, LayerId, LayerPort, LiftKind, Look, MoveKind, OptionKey, Planning, Regions, Report, Shape, Slicer,
    StageView,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;

fn slice(engine: &Slicer, plate: &Plate, planning: Planning) -> Report {
    let plan = plan_for_x1_carbon(engine, plate, standard(), 0.2, planning);
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

fn layers(r: &Report) -> impl Iterator<Item = LayerId> + use<> {
    (0..r.layers.len()).map(LayerId)
}

/// All stages with results, those of the plate last.
fn stages(r: &Report) -> Vec<&StageView> {
    let of_plate = r.plan.studio.all();
    r.plan.branches.iter().flat_map(|b| b.stage_views()).chain(of_plate).collect()
}

fn stage<'a>(r: &'a Report, name: &str) -> &'a StageView {
    stages(r).into_iter().find(|stage| stage.name == name).unwrap_or_else(|| panic!("no {name}"))
}

/// What the outlines with a look cover, in mm². Bridges can overlap.
fn area(drawing: &Drawing, look: Look) -> f64 {
    let unit = |mm: f32| (f64::from(mm) / SCALING_FACTOR).round() as i32;
    let ring = |points: &[[f32; 2]]| -> Polygon {
        points.iter().map(|&[x, y]| Point { x: unit(x), y: unit(y) }).collect::<Vec<_>>().into()
    };
    let rings = drawing.shapes.iter().filter_map(|(own, shape)| match shape {
        Shape::Ring(points) if *own == look => Some(ring(points)),
        _ => None,
    });
    let covered: f64 = union_ex(&rings.collect::<Vec<_>>()).iter().map(|area| area.area()).sum();
    covered * SCALING_FACTOR * SCALING_FACTOR
}

/// What rings in whole micrometres enclose, in mm². Holes go the other way around.
fn enclosed(regions: &Regions) -> f64 {
    let cross = |[a, b]: [slicer::Point; 2]| a[0] * b[1] - a[1] * b[0];
    let twice = |ring: &slicer::Ring| -> i64 {
        let next = ring.iter().cycle().skip(1);
        ring.iter().zip(next).map(|(&a, &b)| cross([a, b])).sum()
    };
    regions.iter().map(twice).sum::<i64>() as f64 / 2e6
}

fn length(shape: &Shape) -> f64 {
    let Shape::Line { points, .. } = shape else { return 0. };
    let one = |ends: &[[f32; 2]]| {
        let [a, b] = [ends[0], ends[1]];
        f64::from(a[0] - b[0]).hypot(f64::from(a[1] - b[1]))
    };
    points.windows(2).map(one).sum()
}

#[test]
fn every_stage_has_a_result_for_the_layers_that_it_ran_for() {
    let r = slice(&Slicer::default(), &plate_with_post(), x1_carbon());
    let [mut names, mut told, mut drawn] = [(); 3].map(|()| BTreeSet::new());
    for stage in stages(&r) {
        names.insert(stage.name);
        for id in layers(&r) {
            let result = stage.result(&r.run, id);
            if let Some(result) = &result {
                told.insert(stage.name);
                assert!(!result.facts().is_empty(), "{} says nothing of layer {}", stage.name, id.0);
                if !result.drawing().shapes.is_empty() {
                    drawn.insert(stage.name);
                }
            }
            // A stage that runs for each layer says what its run gave.
            let own = stage.address(&r.run, id).is_some_and(|at| at.layer == Some(id));
            assert!(!own || result.is_some(), "{} on layer {}", stage.name, id.0);
        }
    }
    assert_eq!(told, names);
    // These have only numbers.
    let without: Vec<_> = names.difference(&drawn).copied().collect();
    assert_eq!(without, ["Layer G-code", "Layer heights", "Part fan"]);
}

/// The areas of the plan, which features show, come from the same stages.
#[test]
fn surfaces_cover_the_areas_that_features_show() {
    let r = slice(&Slicer::default(), &plate_with("shelf", include_bytes!("shelf.stl")), x1_carbon());
    let b = &r.plan.branches[0];
    let mut seen = BTreeSet::new();
    for id in layers(&r) {
        let of = |port: &LayerPort<Regions>| enclosed(r.run.layer_output(port, id).unwrap());
        for (name, look, port) in [
            ("Surface types", Look::Top, &b.top_mask),
            ("Sub-top surfaces", Look::Top, &b.top_area),
            ("Sub-top surfaces", Look::Sparse, &b.sparse_area),
            ("Sub-top surfaces", Look::InnerBridge, b.bridge_areas(true)),
        ] {
            let drawing = stage(&r, name).result(&r.run, id).unwrap().drawing();
            assert!(!drawing.on_plate, "{name}");
            let (drawn, expected) = (area(&drawing, look), of(port));
            // The features have whole micrometres.
            assert!((drawn - expected).abs() < 0.05, "{name}, {look:?} on layer {}: {drawn} {expected}", id.0);
            if drawn > 1. {
                seen.insert((name, look));
            }
        }
    }
    assert_eq!(seen.len(), 4, "{seen:?}");
}

#[test]
fn the_order_and_the_travels_are_those_of_the_print() {
    let r = slice(&Slicer::default(), &plate_with_several(), x1_carbon());
    let print = r.run.output(&r.plan.print).unwrap();
    let mut printed: BTreeMap<(LayerId, bool), f64> = BTreeMap::new();
    let mut bounds = [[f64::MAX; 2], [f64::MIN; 2]];
    for (from, m) in print.segments() {
        let [a, b] = [from, m.to].map(|p| [p[0], p[1]].map(|um| um as f64 / 1000.));
        *printed.entry((m.layer, m.kind == MoveKind::Travel)).or_default() += (a[0] - b[0]).hypot(a[1] - b[1]);
        if m.kind != MoveKind::Travel {
            for i in 0..2 {
                bounds[0][i] = bounds[0][i].min(a[i]).min(b[i]);
                bounds[1][i] = bounds[1][i].max(a[i]).max(b[i]);
            }
        }
    }
    let mut drawn = [[f64::MAX; 2], [f64::MIN; 2]];
    for id in layers(&r) {
        let order = stage(&r, "Print order").result(&r.run, id).unwrap().drawing();
        assert!(order.on_plate);
        // Some paths of a chain put down nothing.
        let paths: Vec<_> = order.shapes.iter().filter(|(look, _)| *look != Look::Travel).collect();
        if paths.is_empty() {
            assert!(!printed.contains_key(&(id, false)), "layer {}", id.0);
            continue;
        }
        let total: f64 = paths.iter().map(|(_, shape)| length(shape)).sum();
        let expected = printed[&(id, false)];
        assert!((total - expected).abs() < 0.01 * expected, "layer {}: {total} {expected}", id.0);
        for (_, shape) in &paths {
            let Shape::Line { points, .. } = shape else { panic!("{shape:?}") };
            for point in points {
                for i in 0..2 {
                    drawn[0][i] = drawn[0][i].min(point[i].into());
                    drawn[1][i] = drawn[1][i].max(point[i].into());
                }
            }
        }
        assert_eq!([paths[0].0, paths[paths.len() - 1].0], [0, 255].map(Look::Share));

        let travels = stage(&r, "Travel moves").result(&r.run, id).unwrap();
        let facts: BTreeMap<_, _> = travels.facts().into_iter().collect();
        let drawing = travels.drawing();
        let count = |look| drawing.shapes.iter().filter(|(own, _)| *own == look).count();
        assert_eq!(facts["Travels"], count(Look::Travel).to_string());
        assert_eq!(facts["Retractions"], count(Look::Retraction).to_string());
        assert!(count(Look::Wipe) >= facts["Wipes"].parse().unwrap(), "{facts:?}");
        // From path to path. Nobody knows here where the nozzle is before the first one.
        for (_, shape) in &drawing.shapes {
            let points = match shape {
                Shape::Line { points, .. } => points,
                Shape::Point(at) => &vec![*at],
                Shape::Ring(_) => panic!("{shape:?}"),
            };
            for point in points {
                let inside = (0..2).all(|i| (bounds[0][i] - 0.002..=bounds[1][i] + 0.002).contains(&point[i].into()));
                assert!(inside, "layer {}: {point:?} {bounds:?}", id.0);
            }
        }
    }
    for (a, b) in bounds.as_flattened().iter().zip(drawn.as_flattened()) {
        assert!((a - b).abs() < 0.002, "{bounds:?} {drawn:?}");
    }
}

/// Several steps of such a print have the same layer. Each object has its own stages for them.
#[test]
fn objects_printed_one_by_one_show_their_own_paths() {
    let plate = plate_for_one_by_one();
    let planning = Planning { sequence: slicer::Sequence::ByObject, ..x1_carbon() };
    let r = slice(&Slicer::default(), &plate, planning);
    let mut printed: BTreeMap<_, f64> = BTreeMap::new();
    for (from, m) in r.run.output(&r.plan.print).unwrap().segments() {
        if m.kind != MoveKind::Travel {
            let [x, y] = [0, 1].map(|i| (from[i] - m.to[i]) as f64 / 1000.);
            *printed.entry((m.object, m.layer)).or_default() += x.hypot(y);
        }
    }
    let studio = &r.plan.studio;
    assert_eq!(studio.all().count(), 6 * plate.objects().len());
    let mut heights = BTreeSet::new();
    for b in &r.plan.branches {
        let stages = studio.of(b.id).unwrap();
        let height = r.run.output(&b.cut).unwrap().layers.len();
        heights.insert(height);
        for id in layers(&r) {
            let Some(order) = stages.order.result(&r.run, id) else {
                assert!(id.0 >= height && !printed.contains_key(&(b.id, id)));
                let told = |view: &&&StageView| view.result(&r.run, id).is_some();
                assert_eq!(stages.all().iter().filter(told).count(), 0, "above the object");
                continue;
            };
            assert!(id.0 < height);
            let shapes = order.drawing().shapes;
            let paths = shapes.iter().filter(|(look, _)| *look != Look::Travel);
            let total: f64 = paths.map(|(_, shape)| length(shape)).sum();
            // Some parts have layers without paths.
            let expected = printed.get(&(b.id, id)).copied().unwrap_or_default();
            assert!((total - expected).abs() <= 0.01 * expected, "layer {}: {total} {expected}", id.0);
        }
    }
    assert_eq!(heights.len(), 2, "{heights:?}");
}

/// On the way to the next layer the nozzle goes up as well, but that is no lift.
#[test]
fn travels_have_the_lifts_of_the_plan() {
    use slicer::HopStrategy::{Normal, Slope, Spiral};
    type Edit = fn(&mut Planning);
    let edits: [(&str, Edit); 10] = [
        ("automatic", |_| {}),
        ("spiral", |p| p.hop.strategy = Spiral),
        ("slope", |p| p.hop.strategy = Slope),
        ("normal", |p| p.hop.strategy = Normal),
        ("not between layers", |p| p.machine.retraction.on_layer_change = false),
        ("normal, not between layers", |p| {
            p.hop.strategy = Normal;
            p.machine.retraction.on_layer_change = false;
        }),
        ("lower than a layer", |p| p.hop.height_um = 100),
        ("not in the first layers", |p| p.hop.above_um = 1000),
        ("above the print", |p| p.hop.above_um = 200_000),
        ("off", |p| p.hop.height_um = 0),
    ];
    let (engine, plate) = (Slicer::default(), plate_with_several());
    for (what, edit) in edits {
        let mut planning = x1_carbon();
        edit(&mut planning);
        let r = slice(&engine, &plate, planning);
        let deposits = r.run.output(&r.plan.deposits).unwrap();
        let mut planned: BTreeMap<_, usize> = BTreeMap::new();
        for transfer in r.run.output(&r.plan.transfers).unwrap().iter() {
            let label = match transfer.kind {
                LiftKind::Direct => continue,
                LiftKind::Spiral => "Spiral lifts",
                LiftKind::Slope => "Sloped lifts",
                LiftKind::Normal => "Straight lifts",
            };
            let layer = deposits.deposits[transfer.gap.before_deposit].layer;
            *planned.entry((layer, label)).or_default() += 1;
        }
        let travels = stage(&r, "Travel moves");
        let facts = layers(&r).flat_map(|id| travels.facts(&r.run, id).into_iter().map(move |fact| (id, fact)));
        let lifts = facts.filter(|(_, (label, _))| label.ends_with("lifts"));
        let told: BTreeMap<_, usize> =
            lifts.map(|(id, (label, count))| ((id, label), count.parse().unwrap())).collect();
        assert_eq!(told, planned, "{what}");
        assert_eq!(told.is_empty(), ["above the print", "off"].contains(&what), "{what}");
    }
}

/// A brim is only on the first layer, and seams are on the walls.
#[test]
fn brims_and_seams_are_where_they_are_printed() {
    let r = slice(&Slicer::default(), &plate_with_post(), x1_carbon());
    let brims = stage(&r, "Brims");
    let first = brims.result(&r.run, LayerId(0)).unwrap();
    assert!(brims.event(&r.run, LayerId(1)).is_some() && brims.result(&r.run, LayerId(1)).is_none());
    let loops: BTreeMap<_, _> = first.facts().into_iter().collect();
    assert_eq!(loops["Loops"], first.drawing().shapes.len().to_string());
    assert!(!first.drawing().shapes.is_empty());

    // The views have them on the plate, wherever the bed starts for the machine.
    let mut planning = x1_carbon();
    planning.job.firmware.origin_um = [-110_000, 5_000];
    let elsewhere = slice(&Slicer::default(), &plate_with_post(), planning);
    for name in ["Brims", "Print order"] {
        let corners = |r: &Report| {
            let shapes = stage(r, name).result(&r.run, LayerId(0)).unwrap().drawing().shapes;
            // The brims are around everything else.
            let paths = shapes.into_iter().filter(|(look, _)| *look != Look::Travel);
            let points = paths.flat_map(|(_, shape)| match shape {
                Shape::Line { points, .. } => points,
                _ => panic!("{shape:?}"),
            });
            let corners = points.map(|p| [p, p]).reduce(|[low, high], [_, p]| {
                [[0, 1].map(|i| low[i].min(p[i])), [0, 1].map(|i| high[i].max(p[i]))]
            });
            corners.unwrap()
        };
        let [here, there] = [&r, &elsewhere].map(corners);
        let same = here.iter().flatten().zip(there.iter().flatten()).all(|(a, b)| (a - b).abs() < 0.002);
        assert!(same, "{name}: {here:?} {there:?}");
    }

    let r = slice(&Slicer::default(), &plate_with("shelf", include_bytes!("shelf.stl")), x1_carbon());
    for id in layers(&r) {
        let walls = stage(&r, "Classic walls").result(&r.run, id).unwrap().drawing();
        let outer: Vec<_> = walls.shapes.iter().filter(|(look, _)| *look == Look::OuterWall).collect();
        let near = |at: [f32; 2]| {
            outer.iter().any(|(_, shape)| match shape {
                Shape::Line { points, .. } => points.windows(2).any(|ends| {
                    let [a, b] = [ends[0], ends[1]];
                    let d = [b[0] - a[0], b[1] - a[1]];
                    let squared = d[0] * d[0] + d[1] * d[1];
                    let t = ((at[0] - a[0]) * d[0] + (at[1] - a[1]) * d[1]) / squared.max(f32::EPSILON);
                    let t = t.clamp(0., 1.);
                    (a[0] + t * d[0] - at[0]).hypot(a[1] + t * d[1] - at[1]) < 0.01
                }),
                _ => false,
            })
        };
        let candidates = stage(&r, "Seam candidates").result(&r.run, id).unwrap().drawing();
        for (_, shape) in &candidates.shapes {
            let Shape::Point(at) = shape else { panic!("{shape:?}") };
            assert!(near(*at), "layer {}: {at:?}", id.0);
        }
        let seams = stage(&r, "Aligned seams").result(&r.run, id).unwrap();
        let facts: BTreeMap<_, _> = seams.facts().into_iter().collect();
        assert_eq!(facts["Seams"], seams.drawing().shapes.len().to_string());
        assert!(seams.drawing().shapes.len() <= candidates.shapes.len());
    }
}

/// The digest tells which layers an edit changed.
#[test]
fn a_digest_differs_only_where_the_result_does() {
    let (engine, plate) = (Slicer::default(), plate_with("shelf", include_bytes!("shelf.stl")));
    let first = slice(&engine, &plate, x1_carbon());
    let mut options = slicer::PrintOptions { planning: x1_carbon(), ..Default::default() };
    OptionKey::TopAreaThreshold.set(&mut options, 100.);
    let now = slice(&engine, &plate, options.planning);
    let mut changed = BTreeSet::new();
    for pair in stages(&first).into_iter().zip(stages(&now)) {
        for id in layers(&now) {
            let results = (pair.0.result(&first.run, id), pair.1.result(&now.run, id));
            let (Some(old), Some(new)) = results else { continue };
            // The numbers of layers and the speeds are drawn on what other stages gave.
            let own = !["Bridge clusters", "Path speeds"].contains(&pair.1.name);
            if own && old.drawing() != new.drawing() || old.facts() != new.facts() {
                assert_ne!(old.digest, new.digest, "{} on layer {}", pair.1.name, id.0);
            }
            if old.digest != new.digest {
                changed.insert(id);
            }
        }
    }
    assert!(!changed.is_empty() && changed.len() < now.layers.len(), "{changed:?}");
    let open = |r: &Report, id| {
        area(&stage(r, "Open tops").result(&r.run, id).unwrap().drawing(), Look::Top)
    };
    assert!(layers(&now).any(|id| open(&now, id) > open(&first, id)));
    // Nothing before the walls reads the threshold.
    for id in layers(&now) {
        let digest = |r: &Report| stage(r, "Surface types").result(&r.run, id).unwrap().digest;
        assert_eq!(digest(&first), digest(&now));
    }
}

/// The upper half reaches 10 mm beyond the lower one. Studio takes 30% of a line as supported.
#[test]
fn the_areas_shown_for_lifts_are_those_that_decide() {
    let mut mesh = Mesh::cuboid([0.; 3], [10., 10., 1.]);
    for &[a, b, c] in Mesh::cuboid([0., 0., 1.], [20., 10., 2.]).positions.as_chunks().0 {
        mesh.push_triangle(a, b, c);
    }
    let mut plate = Plate::new([256.; 2]);
    plate.add("step", mesh).unwrap();
    let r = slice(&Slicer::default(), &plate, x1_carbon());
    let overhangs = stage(&r, "Overhangs under travels");
    for id in layers(&r) {
        let area = area(&overhangs.result(&r.run, id).unwrap().drawing(), Look::Overhang);
        let expected = if id.0 == 5 { (10. - 0.3 * 0.42) * 10. } else { 0. };
        assert!((area - expected).abs() < 0.05, "layer {}: {area} mm²", id.0);
    }
}
