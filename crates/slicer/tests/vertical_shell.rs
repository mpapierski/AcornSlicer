use mesh::{Mesh, Plate};
use slicer::{BeadShape, Density, LayerId, Overrides, Planning, Regions, Report, Slicer, Strength};
use std::sync::atomic::AtomicBool;

fn stepped(tower: bool) -> Plate {
    let mut mesh = Mesh::new();
    for upper in [false, true] {
        let [x, y] = if upper == tower { [10., 8.] } else { [0., 0.] };
        let z = if upper { 3. } else { 0. };
        let part = Mesh::cuboid([x, y, z], [34. - x, 26. - y, z + 3.]);
        mesh.positions.extend(part.positions);
        mesh.normals.extend(part.normals);
    }
    let mut plate = Plate::default();
    plate.add("step", mesh).unwrap();
    plate
}

fn settings() -> Planning {
    let mut p = Planning {
        vertical_shell: slicer::VerticalShell::Enabled,
        bead_shape: BeadShape::Rounded,
        infill_overlap_percent: 15,
        support_check: Some(Default::default()),
        ..Default::default()
    };
    p.widths.outer_um = 420;
    p.widths.solid_um = 420;
    p.widths.inner_um = 450;
    p.bridges.enabled = true;
    p
}

fn strength() -> Strength {
    Strength {
        top_layers: 5,
        ..Default::default()
    }
}

fn preview(s: &Slicer, p: &Plate, v: Planning, strength: Strength) -> Report {
    let plan = s
        .plan_with(p, Default::default(), strength, &Default::default(), v)
        .with_replay();
    let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
    assert_eq!(r.checks().unwrap().errors(), 0);
    assert!(r.flow_audit().unwrap().issues.is_empty());
    r
}

fn area(r: &Regions) -> i64 {
    r.iter()
        .flat_map(|ring| ring.iter().zip(ring.iter().cycle().skip(1)))
        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
        .sum::<i64>()
        / 2
}

fn affected(r: &Report) -> Vec<usize> {
    let b = &r.plan.branches[0];
    let shell = b.vertical_shell.as_ref().unwrap();
    let mut affected = Vec::new();
    for i in 0..r.plate.objects[0].walls.len() {
        let id = LayerId(i);
        let mask = r.run.layer_output(&shell.mask, id).unwrap();
        let base = r.run.layer_output(&b.fill_areas, id).unwrap();
        let result = r.run.layer_output(&shell.areas, id).unwrap();
        assert_eq!(base.bottom.fingerprint(), result.bottom.fingerprint());
        if mask.is_empty() {
            assert_eq!(base.fingerprint(), result.fingerprint());
        } else {
            assert!(area(mask) > 0);
            assert_eq!(area(&result.top) - area(&base.top), area(mask));
            assert_eq!(area(&base.sparse) - area(&result.sparse), area(mask));
            affected.push(i);
        }
    }
    affected
}

#[test]
fn shell_depth_protects_the_correct_side_of_a_step_and_partitions_once() {
    let s = Slicer::default();
    let up = stepped(true);
    let mut p = settings();
    let r = preview(&s, &up, p, strength());
    // The deepest projected face already has skin. Its small overlap
    // survives regularisation. The next four layers also need wall support.
    assert_eq!(affected(&r), [10, 11, 12, 13, 14]);
    let b = &r.plan.branches[0];
    let new_walls = r
        .run
        .layer_output(&b.support.as_ref().unwrap().islands, LayerId(15))
        .unwrap();
    assert!(new_walls.overhangs.is_empty());
    let shell = b.vertical_shell.as_ref().unwrap();
    let extra = r.run.layer_output(&shell.mask, LayerId(14)).unwrap();
    assert!(
        extra
            .iter()
            .any(|r| r.iter().any(|&[x, _]| x > 10000 && x < 11500))
    );
    // The bridge partition must run *after* reinforcement. A step
    // above sparse fill must still have a supported first solid layer.
    assert!(!r.plate.objects[0].internal_bridges[10].segments.is_empty());
    p.bridges.enabled = false;
    let down = preview(&s, &stepped(false), p, strength());
    assert_eq!(affected(&down), [15, 16, 17]);
    let without_walls = Strength {
        walls: 0,
        ..strength()
    };
    assert!(affected(&preview(&s, &up, p, without_walls)).is_empty());
    let single = Strength {
        top_layers: 1,
        bottom_layers: 1,
        ..strength()
    };
    // A one-layer skin has no projected neighbour, only the ledge anchor.
    assert_eq!(affected(&preview(&s, &up, p, single)), [14]);
    assert_eq!(affected(&preview(&s, &stepped(false), p, single)), [15]);
}

#[test]
fn shell_toggle_reuses_exposure_and_geometry_and_stays_local_to_each_object() {
    let s = Slicer::default();
    let mut p = stepped(true);
    let id = p.objects()[0].id;
    let mut opts = settings();
    opts.vertical_shell = slicer::VerticalShell::Disabled;
    let base = preview(&s, &p, opts, strength());
    assert!(base.plan.branches[0].vertical_shell.is_none());
    opts.vertical_shell = slicer::VerticalShell::Enabled;
    let on = preview(&s, &p, opts, strength());
    let branch = &on.plan.branches[0];
    for node in [
        &branch.cut.node,
        &branch.perimeters.node,
        &branch.top_mask.node,
        &branch.bottom_mask.node,
        &branch.fill_areas.node,
    ] {
        assert_eq!(on.run.stats(node).computed, 0, "{}", node.name);
    }
    assert!(
        on.run
            .stats(&branch.vertical_shell.as_ref().unwrap().mask.node)
            .computed
            > 0
    );
    let reuse = |r: &Report, i: usize| {
        let shell = r.plan.branches[i].vertical_shell.as_ref().unwrap();
        assert_eq!(r.run.stats(&shell.mask.node).computed, 0);
        assert_eq!(r.run.stats(&shell.areas.node).computed, 0);
    };
    opts.machine.speed.skin_mm_s += 5;
    opts.seam = slicer::Seam::Front;
    let mut st = strength();
    st.density = Density::new(23).unwrap();
    p.get_mut(id).unwrap().offset[0] += 2.;
    p.duplicate(id).unwrap();
    let both = preview(&s, &p, opts, st);
    reuse(&both, 0);
    reuse(&both, 1);
    let overrides = [(
        id,
        Overrides {
            walls: Some(3),
            ..Default::default()
        },
    )]
    .into();
    let plan = s.plan_with(&p, Default::default(), st, &overrides, opts);
    let changed = s.slice(plan, &AtomicBool::new(false)).unwrap();
    reuse(&changed, 1);
    let v = changed.plan.branches[0].vertical_shell.as_ref().unwrap();
    assert!(changed.run.stats(&v.mask.node).computed > 0);
    reuse(&preview(&s, &p, opts, st), 0);
}

#[test]
fn constant_insets_need_no_vertical_reinforcement_even_with_overlap() {
    let mut p = Plate::default();
    p.add("box", Mesh::cuboid([0.; 3], [24., 24., 6.])).unwrap();
    let s = Slicer::default();
    let mut opts = settings();
    let r = preview(&s, &p, opts, strength());
    assert!(affected(&r).is_empty());
    opts.vertical_shell = slicer::VerticalShell::Disabled;
    let b = preview(&s, &p, opts, strength());
    assert_eq!(r.machine.print.fingerprint(), b.machine.print.fingerprint());
    assert_eq!(r.gcode.fingerprint(), b.gcode.fingerprint());
}

#[test]
fn partial_projects_faces_and_minimum_thickness_without_neighbouring_wall_bands() {
    let s = Slicer::default();
    let plate = stepped(true);
    let mut p = settings();
    p.vertical_shell = slicer::VerticalShell::Partial;
    let partial = preview(&s, &plate, p, strength());
    assert_eq!(affected(&partial), [10, 11, 12, 13]);
    let mask = |r: &Report, i| {
        area(
            r.run
                .layer_output(
                    &r.plan.branches[0].vertical_shell.as_ref().unwrap().mask,
                    LayerId(i),
                )
                .unwrap(),
        )
    };
    p.vertical_shell = slicer::VerticalShell::Enabled;
    let full = preview(&s, &plate, p, strength());
    assert!(mask(&full, 13) > mask(&partial, 13));
    p.vertical_shell = slicer::VerticalShell::Partial;
    p.top_shell_thickness_um = 1250;
    let deeper = preview(&s, &plate, p, strength());
    // Both the step and the very top gain two layers at 1.25 mm.
    assert_eq!(affected(&deeper), [8, 9, 10, 11, 12, 13, 23, 24]);
    assert!(mask(&deeper, 8) > mask(&deeper, 10));
    let b = &deeper.plan.branches[0];
    assert_eq!(deeper.run.stats(&b.top_mask.node).computed, 0);
    assert_eq!(deeper.run.stats(&b.fill_areas.node).computed, 0);
    let open = preview(
        &s,
        &plate,
        p,
        Strength {
            top_layers: 0,
            ..strength()
        },
    );
    assert!(affected(&open).is_empty());
}

#[test]
fn single_object_switches_restore_cached_geometry_independently() {
    let s = Slicer::default();
    let mut plate = stepped(true);
    let id = plate.objects()[0].id;
    let copy = plate.duplicate(id).unwrap();
    let mut p = settings();
    p.detect_narrow_internal_solid_infill = true;
    p.detect_floating_vertical_shell = true;
    let run = |overrides| {
        let plan = s.plan_with(&plate, Default::default(), strength(), &overrides, p);
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let initial = run(Default::default());
    let edited = run([(
        copy,
        Overrides {
            vertical_shell: Some(slicer::VerticalShell::Partial),
            detect_narrow_internal_solid_infill: Some(false),
            detect_floating_vertical_shell: Some(false),
            ..Default::default()
        },
    )]
    .into());
    for b in &edited.plan.branches {
        let shell = b.vertical_shell.as_ref().unwrap();
        if b.id == id {
            assert_eq!(shell.mode, slicer::VerticalShell::Enabled);
            assert!(b.solids.detect_floating);
            for node in [
                &shell.mask.node,
                &b.solids.draft.as_ref().unwrap().node,
                &b.solids.paths.node,
                &b.solids.marked.node,
                &b.order.node,
            ] {
                assert_eq!(edited.run.stats(node).computed, 0);
            }
        } else {
            assert_eq!(shell.mode, slicer::VerticalShell::Partial);
            assert!(b.solids.areas.is_none());
            assert!(b.solids.draft.is_none());
            assert!(!b.solids.detect_floating);
        }
    }
    let restored = run(Default::default());
    assert_eq!(initial.gcode.fingerprint(), restored.gcode.fingerprint());
    assert!(restored.run.stage_stats().all(|s| s.computed == 0));
}
