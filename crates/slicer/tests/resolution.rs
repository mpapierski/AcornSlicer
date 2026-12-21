use mesh::{Mesh, Plate};
use slicer::{Planning, Slicer, WallResolution};
use std::sync::atomic::AtomicBool;

fn cylinder() -> Mesh {
    let mut m = Mesh::new();
    let point = |i, z| {
        let (s, c) = (std::f32::consts::TAU * (i % 360) as f32 / 360.).sin_cos();
        [c * 10., s * 10., z]
    };
    for i in 0..360 {
        let (a, b, c, d) = (point(i, 0.), point(i + 1, 0.), point(i + 1, 2.), point(i, 2.));
        m.push_triangle(a, b, c);
        m.push_triangle(a, c, d);
        m.push_triangle([0., 0., 0.], b, a);
        m.push_triangle([0., 0., 2.], d, c);
    }
    m
}

#[test]
fn wall_resolution_reuses_fill_geometry_and_switching_back_is_warm() {
    let s = Slicer::default();
    let mut plate = Plate::default();
    let id = plate.add("cylinder", cylinder()).unwrap();
    plate.duplicate(id).unwrap();
    let preview = |um| {
        let plan = s
            .plan_with(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
                Planning {
                    wall_resolution: WallResolution { max_deviation_um: um },
                    ..Default::default()
                },
            )
            .with_replay();
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let original = preview(0);
    let reduced = preview(12);
    assert!(reduced.machine.print.moves.len() < original.machine.print.moves.len() / 2);
    assert_eq!(reduced.checks().unwrap().errors(), 0);
    assert_eq!(reduced.machine.print.travels, original.machine.print.travels);
    let mut computed = 0;
    for b in &reduced.plan.branches {
        for node in [
            &b.cut.node,
            &b.regions.node,
            &b.perimeters.node,
            &b.top_mask.node,
            &b.bottom_mask.node,
            &b.fill_areas.node,
            &b.top_skin.node,
            &b.bottom_skin.node,
            &b.infill.node,
        ] {
            assert_eq!(reduced.run.stats(node).computed, 0, "{}", node.name);
        }
        assert_ne!(b.walls.node.id, b.raw_walls.node.id);
        computed += reduced.run.stats(&b.walls.node).computed;
    }
    assert!(computed > 0 && computed <= 10);
    for um in [0, 12] {
        let undo = preview(um);
        let expected = if um == 0 { &original } else { &reduced };
        assert_eq!(undo.gcode.fingerprint(), expected.gcode.fingerprint());
        assert!(undo.run.stage_stats().all(|stats| stats.computed == 0));
    }
}

#[test]
fn classic_sparse_fits_preserve_free_ends_and_ignore_plate_and_routing_edits() {
    use slicer::{InfillConnections, LayerId, OptionKey, Routing, Strength};
    let engine = Slicer::default();
    let mut plate = Plate::default();
    let id = plate.add("cylinder", cylinder()).unwrap();
    let slice = |plate: &Plate, routing, connections, percent| {
        let options = Planning {
            routing,
            classic: Some(Default::default()),
            wall_resolution: WallResolution {
                max_deviation_um: 12,
            },
            infill_overlap_percent: 15,
            ..Default::default()
        };
        let strength = Strength {
            infill_connections: connections,
            density: slicer::Density::new(percent).unwrap(),
            ..Default::default()
        };
        let plan = engine.plan_with(
            plate,
            Default::default(),
            strength,
            &Default::default(),
            options,
        );
        let report = engine
            .slice(plan.with_replay(), &AtomicBool::new(false))
            .unwrap();
        assert_eq!(report.checks().unwrap().errors(), 0);
        report
    };
    let initial = slice(&plate, Routing::Shorter, InfillConnections::Studio, 15);
    let branch = &initial.plan.branches[0];
    let layer = LayerId(4);
    let wall_contours = branch.wall_contours.as_ref().unwrap();
    let contours = initial.run.layer_output(wall_contours, layer).unwrap();
    assert!(contours.section_loops > 0);
    assert!(!contours.curves.is_empty());
    let before = initial
        .run
        .layer_output(branch.sparse_walks.as_ref().unwrap(), layer)
        .unwrap();
    assert!(before.on_lattice);
    let walk_key = before.fingerprint();
    let before = &before.paths;
    let after = initial
        .run
        .layer_output(&branch.connected_infill, layer)
        .unwrap();
    assert!(before.turns > 0);
    assert_eq!(before.turns, after.turns);
    assert_eq!(before.chains.len(), after.chains.len());
    assert_ne!(before.chains, after.chains);
    for (a, b) in before.chains.iter().zip(&after.chains) {
        assert_eq!((a.first(), a.last()), (b.first(), b.last()));
    }
    assert_eq!(
        initial.plate.objects[0].connected_infill[4].fingerprint(),
        after.fingerprint()
    );
    let keys = initial
        .plan
        .setting_inputs(&branch.connected_infill.node, layer)
        .numeric;
    assert!(keys.contains(&OptionKey::WallResolution));
    assert!(keys.contains(&OptionKey::InfillOverlap));
    // Our >80% cap is evaluated before simplification.
    for density in [0, 80, 81, 100] {
        let dense = slice(&plate, Routing::Shorter, InfillConnections::Studio, density);
        let b = &dense.plan.branches[0];
        let raw = dense
            .run
            .layer_output(b.sparse_walks.as_ref().unwrap(), layer)
            .unwrap();
        let fitted = dense.run.layer_output(&b.connected_infill, layer).unwrap();
        assert_eq!(raw.on_lattice, (1..100).contains(&density));
        assert_ne!(raw.fingerprint(), walk_key);
        let raw = &raw.paths;
        assert_eq!(raw.turns, fitted.turns);
        assert_eq!(raw.chains.len(), fitted.chains.len());
    }
    let limited = slice(
        &plate,
        Routing::Shorter,
        InfillConnections::Limited(2000),
        15,
    );
    let b = &limited.plan.branches[0];
    assert!(b.sparse_walks.is_none());
    assert_eq!(
        limited
            .run
            .stats(&b.sparse_contours.as_ref().unwrap().node)
            .computed,
        0
    );
    plate.get_mut(id).unwrap().offset[0] += 12.;
    let edited = slice(&plate, Routing::Studio, InfillConnections::Studio, 15);
    let b = &edited.plan.branches[0];
    assert_eq!(
        edited
            .run
            .stats(&b.sparse_walks.as_ref().unwrap().node)
            .computed,
        0
    );
    let wall_contours = b.wall_contours.as_ref().unwrap();
    assert_eq!(edited.run.stats(&wall_contours.node).computed, 0);
    assert_eq!(
        edited
            .run
            .layer_output(wall_contours, layer)
            .unwrap()
            .fingerprint(),
        contours.fingerprint()
    );
    assert_eq!(edited.run.stats(&b.connected_infill.node).computed, 0);
    assert_eq!(
        edited.plate.objects[0].connected_infill[4].fingerprint(),
        after.fingerprint()
    );
}
