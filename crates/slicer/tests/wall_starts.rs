use mesh::{Mesh, Plate};
use slicer::{
    LayerId, LocalPath, MoveKind, OptionKey, Planning, PrintOptions, Report, Routing, Seam, Slicer,
    Speed, Strength, WallBand,
};
use std::sync::atomic::AtomicBool;

fn preview(s: &Slicer, plate: &Plate, options: Planning) -> Report {
    let plan = s.plan_with(
        plate,
        Default::default(),
        Strength::default(),
        &Default::default(),
        options,
    );
    s.slice(plan.with_replay(), &AtomicBool::new(false))
        .unwrap()
}

#[test]
fn gap_is_local_to_wall_starts_and_actual_deposits() {
    let mut shape = Mesh::cuboid([0.; 3], [24., 20., 2.]);
    let hole = Mesh::cuboid([8., 4., 0.], [16., 16., 2.]);
    for &[a, b, c] in hole.positions.as_chunks::<3>().0 {
        shape.push_triangle(c, b, a);
    }
    let mut plate = Plate::default();
    let id = plate.add("tube", shape).unwrap();
    let s = Slicer::default();
    let mut options = PrintOptions::default();
    options.planning.support_check = Some(Default::default());
    assert_eq!(OptionKey::SeamGap.get(&options), 0.);
    let base = preview(&s, &plate, options.planning);
    let layer = LayerId(4);
    let prior = &base.plate.objects[0];
    assert_eq!(prior.wall_starts[layer.0].len(), 4);
    for (wall, start) in prior.walls[layer.0]
        .loops
        .iter()
        .zip(prior.wall_starts[layer.0].iter())
    {
        assert_eq!(start.entry, start.exit);
        assert_eq!(start.segments, wall.points.len());
        assert_eq!(wall.points[start.edge], start.entry);
    }
    OptionKey::SeamGap.set(&mut options, 0.0607);
    assert_eq!(options.planning.seam_gap_um, 61);
    assert_eq!(OptionKey::SeamGap.get(&options), 0.061);
    let r = preview(&s, &plate, options.planning);
    let b = &r.plan.branches[0];
    let part = &r.plate.objects[0];
    let starts = r.run.layer_output(&b.wall_starts, layer).unwrap();
    assert_eq!(
        r.plan.setting_inputs(&b.wall_starts.node, layer).numeric,
        [OptionKey::WallSeam, OptionKey::SeamGap]
    );
    assert!(
        r.plan
            .setting_inputs(&b.order.node, layer)
            .numeric
            .is_empty()
    );
    assert!(starts.changed);
    assert_eq!(
        starts.loops.fingerprint(),
        part.wall_starts[layer.0].fingerprint()
    );
    assert_eq!(prior.walls.fingerprint(), part.walls.fingerprint());
    assert_eq!(
        part.wall_starts[layer.0].fingerprint(),
        part.wall_starts[0].fingerprint()
    );
    for (old, start) in prior.wall_starts[layer.0].iter().zip(starts.loops.iter()) {
        assert_eq!((old.entry, old.edge), (start.entry, start.edge));
        assert_eq!(
            start.entry[0].abs_diff(start.exit[0]) + start.entry[1].abs_diff(start.exit[1]),
            61
        );
    }
    for node in [
        &b.perimeters.node,
        &b.walls.node,
        &b.wall_nesting.as_ref().unwrap().node,
        &b.interior.node,
        &b.fill_areas.node,
        &b.top_skin.node,
        &b.bottom_skin.node,
        &b.connected_infill.node,
        &b.solids.seamed.node,
        &r.plan.schedule.node,
    ] {
        assert_eq!(r.run.stats(node).computed, 0, "{}", node.name);
    }
    assert_eq!(r.run.stats(&b.wall_starts.node).computed, 1);
    for node in [
        &b.order.node,
        &b.support.as_ref().unwrap().islands.node,
        &r.plan.deposits.node,
    ] {
        assert!(r.run.stats(node).computed > 0, "{}", node.name);
    }
    assert!(r.run.value.filament_mm < base.run.value.filament_mm);
    assert!(r.flow_audit().unwrap().issues.is_empty());

    options.planning.routing = Routing::Scanlines;
    options.planning.machine.speed.wall_mm_s = Speed::new(50);
    plate.get_mut(id).unwrap().offset[0] += 1.234;
    plate.duplicate(id).unwrap();
    let moved = preview(&s, &plate, options.planning);
    for b in &moved.plan.branches {
        assert_eq!(moved.run.stats(&b.wall_starts.node).computed, 0);
        assert_eq!(
            moved
                .run
                .stats(&b.support.as_ref().unwrap().islands.node)
                .computed,
            0
        );
    }
    options.planning.seam = Seam::Front;
    let front = preview(&s, &plate, options.planning);
    let first = &front.plate.objects[0].wall_starts[0][0];
    assert_eq!((first.entry, first.exit), ([225, 225], [225, 286]));
    let cold = preview(&Slicer::default(), &plate, options.planning);
    assert_eq!(front.gcode.fingerprint(), cold.gcode.fingerprint());
}

#[test]
fn clipping_through_a_span_rekeys_its_survivor_and_loses_the_landing() {
    let mut slab = Mesh::cuboid([0.; 3], [12., 15., 0.6]);
    for part in [
        Mesh::cuboid([22., 0., 0.], [34., 15., 0.6]),
        Mesh::cuboid([0., 0., 0.6], [34., 15., 1.2]),
    ] {
        slab.positions.extend(part.positions);
        slab.normals.extend(part.normals);
    }
    let mut plate = Plate::default();
    let id = plate.add("bridge", slab).unwrap();
    plate.get_mut(id).unwrap().offset = [1.234, 2.345, 0.];
    let s = Slicer::default();
    let mut options = Planning::default();
    options.machine.speed.wall_mm_s = Speed::new(200);
    options.machine.speed.overhang_wall_mm_s = Some(Speed::new(10));
    options.machine.speed.overhang_bands_mm_s = [0, 50, 30, 10].map(Speed::new);
    options.machine.speed.bridge_mm_s = Speed::new(50);
    let base = preview(&s, &plate, options);
    // Remove the complete left shoulder plus part of the rear span.
    options.seam_gap_um = 13000;
    let r = preview(&s, &plate, options);
    let b = &r.plan.branches[0];
    let part = &r.plate.objects[0];
    let bands = b.wall_bands.as_ref().unwrap();
    assert_eq!(r.run.stats(&bands.node).computed, 0);
    let layer = LayerId(3);
    let starts = r.run.layer_output(&b.wall_starts, layer).unwrap();
    let original = r.run.layer_output(bands, layer).unwrap();
    assert!(original.splits >= 8);
    assert!(starts.limits.len() < original.limits.len());
    let changes = r.run.output(&r.plan.overhangs).unwrap();
    let spans = |r: &Report| {
        r.run
            .output(&r.plan.overhangs)
            .unwrap()
            .iter()
            .filter(|change| change.band == WallBand::Span)
            .count()
    };
    assert_eq!(spans(&base), 4);
    assert_eq!(spans(&r), 2);
    let mut clipped = 0;
    for (i, paths) in part.order.iter().enumerate() {
        let layer = LayerId(i);
        let audit = r
            .run
            .layer_output(&b.support.as_ref().unwrap().islands, layer)
            .unwrap();
        let geometry = r.run.layer_output(&b.wall_starts, layer).unwrap();
        let mut deposits = 0;
        let mut actual = Vec::new();
        for (index, (from, m)) in r.machine.print.segments().enumerate() {
            if m.layer != layer || m.kind == MoveKind::Travel {
                continue;
            }
            deposits += 1;
            if !matches!(m.kind, MoveKind::Wall { .. }) {
                continue;
            }
            let segment = [from, m.to].map(|[x, y, _]| [x - 1234, y - 2345]);
            actual.push(segment);
            if geometry.limits.contains(&(segment, WallBand::Span))
                && !original.limits.contains(&(segment, WallBand::Span))
                && i == 3
            {
                let w = changes.iter().find(|w| w.index == index).unwrap();
                assert_eq!(w.band, WallBand::Unsupported);
                assert_eq!(r.machine.speed[index].requested_mm_s, 10.);
                clipped += 1;
            }
        }
        let mut expected = Vec::new();
        for &path in paths.iter() {
            if let LocalPath::Wall { index, seam } = path {
                let start = geometry.loops[index];
                assert_eq!(start.edge, seam);
                expected.extend(start.pieces(&part.walls[i].loops[index]));
            }
        }
        assert_eq!(actual, expected);
        assert_eq!(deposits, audit.deposits);
        assert!(audit.overhangs.iter().all(|edge| actual.contains(edge)));
        assert!(
            geometry
                .limits
                .iter()
                .all(|(edge, _)| actual.contains(edge))
        );
    }
    assert_eq!(clipped, 2);
    let audit = r.flow_audit().unwrap();
    assert_eq!(audit.overhang_walls, changes.len());
    assert!(audit.issues.is_empty());
}
