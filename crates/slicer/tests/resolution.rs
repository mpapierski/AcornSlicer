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
