use mesh::{Mesh, Plate};
use slicer::{Action, Density, Dependency, LayerId, Overrides, Report, Slicer, Strength};
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

static ACTIVE: AtomicBool = AtomicBool::new(false);

fn plate_with(mesh: Mesh) -> Plate {
    let mut plate = Plate::default();
    plate.add("test", mesh).unwrap();
    plate
}

fn block() -> Plate {
    plate_with(Mesh::cuboid([0.; 3], [20., 20., 2.]))
}

#[test]
fn repeated_sections_share_mask_windows_and_solid_lines_across_roles() {
    let s = Slicer::default();
    let p = plate_with(Mesh::cuboid([0.; 3], [20., 20., 100.]));
    let cold = slice(&s, &p, Strength::default());
    let b = &cold.plan.branches[0];
    for (node, keys) in [
        (&b.regions.node, 1),
        (&b.perimeters.node, 1),
        // Full window, plus one, two or three missing neighbours.
        (&b.top_mask.node, 4),
        (&b.bottom_mask.node, 4),
        // Top, bottom or sparse only.
        (&b.fill_areas.node, 3),
    ] {
        let stats = cold.run.stats(node);
        assert_eq!(
            (stats.logical, stats.unique_keys, stats.computed),
            (500, keys, keys)
        );
    }
    // Both directions, on each of an empty and a filled area.
    let solid = cold.run.stats(&b.top_skin.node).computed + cold.run.stats(&b.bottom_skin.node).computed;
    assert_eq!(solid, 4);
    let warm = slice(&s, &p, Strength::default());
    assert!(warm.run.events.values().all(|e| e.action == Action::Reused));
}

fn slice(s: &Slicer, p: &Plate, strength: Strength) -> Report {
    s.slice(s.plan(p, Default::default(), strength, &HashMap::new()), &ACTIVE)
        .unwrap()
}

#[test]
fn three_skins_each_side_and_only_sparse_in_the_middle() {
    let r = slice(&Slicer::default(), &block(), Strength::default());
    let part = &r.plate.objects[0];
    assert_eq!(r.layers.len(), 10);
    for (i, l) in r.layers.iter().enumerate() {
        assert_eq!(l.walls, 2);
        assert_eq!(l.bottom_skin, if i < 3 { 41 } else { 0 });
        assert_eq!(l.top_skin, if i >= 7 { 41 } else { 0 });
        assert_eq!(l.infill, if (3..7).contains(&i) { 7 } else { 0 });
        let lines = if i < 3 {
            &part.bottom_skin[i]
        } else {
            &part.top_skin[i]
        };
        if !lines.segments.is_empty() {
            let axis = i % 2;
            let cross = 1 - axis;
            let mut last = None;
            for [start, end] in &lines.segments {
                assert_eq!((start[axis], end[axis]), (900, 19100));
                assert_eq!(start[cross], end[cross]);
                if let Some(t) = last {
                    assert!((1..=450).contains(&(start[cross] - t)));
                } else {
                    assert_eq!(start[cross], 1125);
                }
                last = Some(start[cross]);
            }
            assert_eq!(last, Some(18875));
        }
    }
    // Same plate-local paths can have different roles.
    assert!(std::ptr::eq(&*part.bottom_skin[0], &*part.top_skin[8]));
}

#[test]
fn steps_split_each_layer_into_disjoint_solid_and_sparse_areas() {
    // At z=1 the left ledge ends and a right overhang begins.
    let mut step = Mesh::cuboid([0.; 3], [20., 20., 1.]);
    step.positions
        .extend(Mesh::cuboid([10., 0., 1.], [30., 20., 2.]).positions);
    let r = slice(
        &Slicer::default(),
        &plate_with(step),
        Strength {
            top_layers: 2,
            bottom_layers: 1,
            ..Strength::default()
        },
    );
    let b = &r.plan.branches[0];
    let part = &r.plate.objects[0];
    for (i, layer) in r.layers.iter().enumerate().take(8).skip(1) {
        assert_eq!(layer.top_skin > 0, (3..=4).contains(&i));
        assert_eq!(layer.bottom_skin > 0, i == 5);
        assert!(layer.infill > 0);
    }
    for i in 3..=5 {
        let left = i < 5;
        let (skin, area) = if left {
            (&part.top_skin[i], &b.top_area)
        } else {
            (&part.bottom_skin[i], &b.bottom_area)
        };
        let bounds = |port: &slicer::LayerPort<slicer::Regions>| {
            let rings = r.run.layer_output(port, LayerId(i)).unwrap();
            assert_eq!(rings.len(), 1);
            let xs = rings[0].iter().map(|p| p[0]);
            (xs.clone().min().unwrap(), xs.max().unwrap())
        };
        let (solid, sparse) = if left {
            ((900, 10000), (10000, 19100))
        } else {
            ((20000, 29100), (10900, 20000))
        };
        assert_eq!(bounds(area), solid);
        assert_eq!(bounds(&b.sparse_area), sparse);
        for (paths, (min, max)) in [(skin, solid), (&part.infill[i], sparse)] {
            assert!(
                paths
                    .segments
                    .iter()
                    .flatten()
                    .all(|p| (min..=max).contains(&p[0]))
            );
        }
    }
}

#[test]
fn holes_and_wall_clearance_survive_solid_fill_at_zero_infill() {
    let mut tube = Mesh::cuboid([0.; 3], [20., 20., 2.]);
    for &[a, b, c] in Mesh::cuboid([6., 6., 0.], [14., 14., 2.])
        .positions
        .as_chunks::<3>()
        .0
    {
        tube.push_triangle(c, b, a);
    }
    let r = slice(
        &Slicer::default(),
        &plate_with(tube),
        Strength {
            density: Density::new(0).unwrap(),
            ..Strength::default()
        },
    );
    assert!(r.layers.iter().all(|l| l.infill == 0));
    let part = &r.plate.objects[0];
    for lines in [&part.bottom_skin[0], &part.top_skin[8]] {
        assert!(lines.segments.iter().any(|[_, b]| b[0] == 5100));
        assert!(lines.segments.iter().any(|[a, _]| a[0] == 14900));
        for [start, end] in &lines.segments {
            assert!(start[0] >= 900 && end[0] <= 19100);
            if (5101..14900).contains(&start[1]) {
                assert!(end[0] <= 5100 || start[0] >= 14900);
            }
        }
    }
}

#[test]
fn overlap_is_printed_once_and_zero_disables_either_side() {
    let p = plate_with(Mesh::cuboid([0.; 3], [20., 20., 0.2]));
    let s = Slicer::default();
    for (top, bottom) in [(3, 3), (3, 0), (0, 3), (0, 0)] {
        let r = slice(
            &s,
            &p,
            Strength {
                top_layers: top,
                bottom_layers: bottom,
                ..Strength::default()
            },
        );
        let l = &r.layers[0];
        assert_eq!(l.top_skin > 0, top > 0);
        assert_eq!(l.bottom_skin > 0, top == 0 && bottom > 0);
        assert_eq!(l.infill > 0, top == 0 && bottom == 0);
        assert!(l.top_skin + l.bottom_skin <= 41);
    }
}

#[test]
fn internal_air_gap_exposes_both_surfaces_even_when_material_resumes() {
    let mut mesh = Mesh::cuboid([0.; 3], [20., 20., 1.]);
    mesh.positions
        .extend(Mesh::cuboid([0., 0., 1.2], [20., 20., 2.2]).positions);
    let r = slice(
        &Slicer::default(),
        &plate_with(mesh),
        Strength {
            top_layers: 2,
            bottom_layers: 2,
            ..Strength::default()
        },
    );
    for (i, l) in r.layers.iter().enumerate() {
        assert_eq!(l.bottom_skin > 0, [0, 1, 6, 7].contains(&i));
        assert_eq!(l.top_skin > 0, [3, 4, 9, 10].contains(&i));
        assert_eq!(l.infill > 0, [2, 8].contains(&i));
    }
    assert_eq!(r.layers[5].walls, 0);
}

#[test]
fn mask_requests_follow_only_the_selected_direction_and_never_compute_walls() {
    let s = Slicer::default();
    let plan = s.plan(
        &block(),
        Default::default(),
        Strength {
            top_layers: 3,
            bottom_layers: 2,
            ..Strength::default()
        },
        &HashMap::new(),
    );
    let b = &plan.branches[0];
    for (port, wanted) in [(&b.top_mask, 4..8), (&b.bottom_mask, 2..5)] {
        let run = s.engine.evaluate(&port.at(LayerId(4)), &ACTIVE).unwrap();
        let Dependency::Window(spec) = port.node.inputs[0].dependency else {
            panic!()
        };
        assert_eq!(spec.inputs(LayerId(4), 10), wanted);
        for i in 0..10 {
            assert_eq!(
                run.layer_output(&b.regions, LayerId(i)).is_some(),
                wanted.contains(&i)
            );
        }
        assert_eq!(run.stats(&b.perimeters.node).logical, 0);
        assert!(run.output(&plan.plate).is_none());
    }
}

#[test]
fn one_cross_section_edit_propagates_only_through_the_reverse_windows() {
    let s = Slicer::default();
    let settings = Strength {
        top_layers: 2,
        bottom_layers: 1,
        ..Strength::default()
    };
    let before = slice(&s, &block(), settings);
    let mut shape = Mesh::cuboid([0.; 3], [20., 20., 2.]);
    // A one-layer cavity at index 5. Layers 3 and 4 need new roofs, 6 a floor.
    for &[a, b, c] in Mesh::cuboid([5., 5., 1.02], [15., 15., 1.18])
        .positions
        .as_chunks::<3>()
        .0
    {
        shape.push_triangle(c, b, a);
    }
    let p = plate_with(shape);
    let after = slice(&s, &p, settings);
    let b = &after.plan.branches[0];
    for i in 0..10 {
        for (port, changed) in [(&b.top_mask, 3..=5), (&b.bottom_mask, 5..=6)] {
            let e = after.layer_event(port, LayerId(i)).unwrap();
            assert_eq!(e.action == Action::Computed, changed.contains(&i), "mask at {i}");
        }
        assert_eq!(
            after.layer_event(&b.perimeters, LayerId(i)).unwrap().action == Action::Computed,
            i == 5
        );
        assert_eq!(
            before.layers[i].top_skin != after.layers[i].top_skin,
            (3..=4).contains(&i)
        );
        assert_eq!(
            before.layers[i].bottom_skin != after.layers[i].bottom_skin,
            i == 6
        );
    }
    let cold = slice(&Slicer::default(), &p, settings);
    assert_eq!(cold.plate.fingerprint(), after.plate.fingerprint());
    assert_eq!(
        cold.machine.print.fingerprint(),
        after.machine.print.fingerprint()
    );
}

#[test]
fn edits_are_scoped_to_their_stage_and_object_and_undo_is_warm() {
    let s = Slicer::default();
    let mut p = block();
    let id = p.duplicate(p.objects()[0].id).unwrap();
    let defaults = Strength::default();
    let before = slice(&s, &p, defaults);
    let mut overrides = HashMap::new();
    let preview = |options: &HashMap<_, _>| {
        s.slice(s.plan(&p, Default::default(), defaults, options), &ACTIVE)
            .unwrap()
    };
    overrides.insert(
        id,
        Overrides {
            top_layers: Some(4),
            ..Overrides::default()
        },
    );
    let changed = preview(&overrides);
    let a = &changed.plan.branches[0];
    let b = &changed.plan.branches[1];
    assert_eq!(changed.run.stats(&a.top_mask.node).computed, 0);
    assert!(changed.run.stats(&b.top_mask.node).computed > 0);
    for node in [
        &b.cut.node,
        &b.regions.node,
        &b.perimeters.node,
        &b.bottom_mask.node,
        &b.bottom_skin.node,
    ] {
        assert_eq!(changed.run.stats(node).computed, 0, "{}", node.name);
    }
    assert!(changed.plate.objects[0].top_skin[6].segments.is_empty());
    assert!(!changed.plate.objects[1].top_skin[6].segments.is_empty());
    overrides.get_mut(&id).unwrap().density = Density::new(35);
    let density = preview(&overrides);
    assert!(
        density
            .run
            .events
            .values()
            .filter(|e| e.action == Action::Computed)
            .all(|e| matches!(
                e.node.name,
                "Infill"
                    | "Connect infill"
                    | "Order paths"
                    | "Route candidates"
                    | "Select routes"
                    | "Plate"
                    | "Deposits"
                    | "Transfers"
                    | "Travel"
                    | "Extrusion"
                    | "Speed"
                    | "Retraction"
                    | "Estimate"
                    | "Timing"
                    | "Filament"
                    | "Commands"
                    | "Cooling"
                    | "Layer times"
                    | "Lifecycle"
                    | "Print job"
                    | "G-code"
                    | "Kinematics"
                    | "Motion limits"
                    | "Validation"
            ))
    );
    overrides.get_mut(&id).unwrap().walls = Some(3);
    let walls = preview(&overrides);
    for b in &walls.plan.branches {
        for node in [&b.top_mask.node, &b.bottom_mask.node] {
            assert_eq!(walls.run.stats(node).computed, 0);
        }
    }
    let undo = slice(&s, &p, defaults);
    assert_eq!(before.plate.fingerprint(), undo.plate.fingerprint());
    assert_eq!(
        before.machine.print.fingerprint(),
        undo.machine.print.fingerprint()
    );
    assert!(undo.run.events.values().all(|e| e.action == Action::Reused));
}
