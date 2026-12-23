use mesh::{Mesh, Plate};
use slicer::{
    BeadShape, Density, LayerId, Overrides, Planning, Regions, Report, Slicer, Speed, Strength,
};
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
    assert!(!r.plate.objects[0].internal_bridges[10].paths.is_empty());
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
            .stats(&branch.vertical_shell.as_ref().unwrap().partition.node)
            .computed
            > 0
    );
    let reuse = |r: &Report, i: usize| {
        let shell = r.plan.branches[i].vertical_shell.as_ref().unwrap();
        assert_eq!(r.run.stats(&shell.partition.node).computed, 0);
        assert_eq!(r.run.stats(&shell.areas.node).computed, 0);
    };
    opts.machine.speed.skin_mm_s = Speed::new(40);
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
    assert!(changed.run.stats(&v.partition.node).computed > 0);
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
                &shell.partition.node,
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

fn surface_options() -> Planning {
    let mut p = settings();
    p.classic = Some(slicer::ClassicSettings {
        top_one_wall: slicer::TopOneWall::All,
        ..Default::default()
    });
    p.surfaces = Some(slicer::SurfaceSettings {
        minimum_sparse_area_milli_mm2: 15_000,
        top_pattern: slicer::TopPattern::MonotonicLines,
        monotonic_bottom: true,
        monotonic_sub_top: true,
    });
    p.machine.speed.gap_mm_s = Speed::new(250);
    p.detect_narrow_internal_solid_infill = true;
    p
}

#[test]
fn top_wall_modes_keep_the_outer_loop_and_only_limit_exposed_regions() {
    let plate = stepped(true);
    let s = Slicer::default();
    let mut p = surface_options();
    let all = preview(&s, &plate, p, strength());
    let part = &all.plate.objects[0];
    let b = &all.plan.branches[0];
    let tops = b.top_walls.as_ref().unwrap();
    let id = LayerId(14);
    let ledge = all.run.layer_output(&tops.zones, id).unwrap();
    assert!(area(&ledge.fill) > 0 && area(&ledge.inner) > 0);
    assert!(!ledge.single);
    assert_eq!(part.walls[13].loops.len(), 2);
    assert_eq!(part.walls[14].loops.len(), 2);
    let span = |i: usize| {
        let points = &part.walls[i]
            .loops
            .iter()
            .find(|w| w.depth == 1)
            .unwrap()
            .points;
        points.iter().map(|p| p[0]).max().unwrap() - points.iter().map(|p| p[0]).min().unwrap()
    };
    assert!(span(14) < span(13) / 2);
    assert_eq!(part.walls[29].loops.len(), 1);
    assert!(
        all.plan
            .setting_inputs(&tops.zones.node, id)
            .numeric
            .contains(&slicer::OptionKey::TopAreaThreshold)
    );
    p.classic.as_mut().unwrap().top_one_wall = slicer::TopOneWall::Topmost;
    let last = preview(&s, &plate, p, strength());
    let topmost = &last.plate.objects[0];
    assert_eq!(topmost.walls[29].loops.len(), 1);
    assert_eq!(
        topmost.walls[14].fingerprint(),
        topmost.walls[13].fingerprint()
    );
    let branch = &last.plan.branches[0];
    assert_eq!(
        last.run
            .stats(&branch.top_walls.as_ref().unwrap().outer.node)
            .computed,
        0
    );
    p.classic.as_mut().unwrap().top_one_wall = slicer::TopOneWall::Off;
    p.classic.as_mut().unwrap().only_one_wall_first_layer = true;
    let first = preview(&s, &plate, p, strength());
    assert_eq!(first.plate.objects[0].walls[0].loops.len(), 1);
    assert_eq!(first.plate.objects[0].walls[29].loops.len(), 2);
    let restored = preview(&s, &plate, surface_options(), strength());
    assert_eq!(restored.gcode.fingerprint(), all.gcode.fingerprint());
    assert_eq!(
        restored
            .run
            .stats(&restored.plan.branches[0].perimeters.node)
            .computed,
        0
    );
}

#[test]
fn covered_skin_depth_is_internal_even_with_narrow_detection_off() {
    let s = Slicer::default();
    let mut plate = Plate::default();
    plate
        .add("block", Mesh::cuboid([0.; 3], [18., 12., 4.]))
        .unwrap();
    let mut p = surface_options();
    p.bridges.enabled = false;
    for narrow in [false, true] {
        p.detect_narrow_internal_solid_infill = narrow;
        let r = preview(&s, &plate, p, strength());
        let b = &r.plan.branches[0];
        let part = &r.plate.objects[0];
        for i in 0..20 {
            let id = LayerId(i);
            let faces = r
                .run
                .layer_output(b.surfaces.as_ref().unwrap(), id)
                .unwrap();
            let inner = faces.internal.as_ref().unwrap();
            let buried = (1..3).contains(&i) || (15..19).contains(&i);
            assert_eq!(!inner.is_empty(), buried, "layer {i}");
            let sub_top = b.solids.sub_top.as_ref().unwrap();
            let mask = r.run.layer_output(sub_top, id).unwrap();
            assert_eq!(!mask.is_empty(), i == 18, "layer {i}");
            if i == 18 {
                assert!(
                    r.plan
                        .setting_inputs(&sub_top.node, id)
                        .numeric
                        .contains(&slicer::OptionKey::MonotonicSubTop)
                );
            }
            assert_eq!(!part.solid_paths[i].paths.is_empty(), buried, "layer {i}");
            for path in &part.solid_paths[i].paths {
                assert_eq!(path.monotonic, i == 18);
            }
            assert_eq!(!part.bottom_skin[i].segments.is_empty(), i == 0);
            assert_eq!(!part.top_skin[i].segments.is_empty(), i == 19);
            assert_eq!(!faces.sparse.is_empty(), (3..15).contains(&i));
            let total = area(&faces.bottom) + area(&faces.top) + area(inner) + area(&faces.sparse);
            // Clipper rounds the corners of closed offsets to whole micrometres.
            assert!(total.abs_diff(area(r.run.layer_output(&b.interior, id).unwrap())) < 1000);
        }
    }
}

#[test]
fn small_sparse_pockets_are_solid_only_on_the_edited_object() {
    let s = Slicer::default();
    let mut plate = Plate::default();
    let original = plate
        .add("block", Mesh::cuboid([0.; 3], [5., 5., 4.]))
        .unwrap();
    let copy = plate.duplicate(original).unwrap();
    plate.get_mut(copy).unwrap().offset[0] += 15.;
    let mut p = surface_options();
    p.bridges.enabled = false;
    let run = |overrides| {
        let plan = s.plan_with(&plate, Default::default(), strength(), &overrides, p);
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let initial = run(Default::default());
    let edited = run([(
        copy,
        Overrides {
            minimum_sparse_area_milli_mm2: Some(0),
            ..Default::default()
        },
    )]
    .into());
    for b in &edited.plan.branches {
        let id = LayerId(8);
        let faces = edited
            .run
            .layer_output(b.surfaces.as_ref().unwrap(), id)
            .unwrap();
        let shell = b.vertical_shell.as_ref().unwrap();
        let split = edited.run.layer_output(&shell.partition, id).unwrap();
        let mask = edited.run.layer_output(&shell.mask, id).unwrap();
        let reinforced = edited.run.layer_output(&shell.areas, id).unwrap();
        assert_eq!(split.added.fingerprint(), mask.fingerprint());
        assert_eq!(split.sparse.fingerprint(), reinforced.sparse.fingerprint());
        assert_eq!(
            edited.run.stats(&shell.partition.node).computed > 0,
            b.id == copy
        );
        assert_eq!(faces.sparse.is_empty(), b.id == original);
        assert_eq!(faces.internal.as_ref().unwrap().is_empty(), b.id == copy);
        assert_eq!(edited.run.stats(&b.perimeters.node).computed, 0);
        assert_eq!(
            edited.run.stats(&b.fill_areas.node).computed > 0,
            b.id == copy
        );
        assert_eq!(edited.run.stats(&b.top_skin.node).computed, 0);
        assert_eq!(
            edited
                .run
                .stats(&b.top_raster.as_ref().unwrap().gaps.node)
                .computed,
            0
        );
    }
    let restored = run(Default::default());
    assert_eq!(initial.gcode.fingerprint(), restored.gcode.fingerprint());
    for b in &restored.plan.branches {
        assert_eq!(restored.run.stats(&b.fill_areas.node).computed, 0);
        let shell = b.vertical_shell.as_ref().unwrap();
        assert_eq!(restored.run.stats(&shell.partition.node).computed, 0);
        assert_eq!(restored.run.stats(&shell.areas.node).computed, 0);
        assert_eq!(
            restored
                .run
                .stats(&b.surfaces.as_ref().unwrap().node)
                .computed,
            0
        );
    }
}

#[test]
fn top_pattern_edit_reuses_faces_and_only_reorders_the_exposed_layers() {
    let slicer = Slicer::default();
    let mut plate = Plate::default();
    let original = plate
        .add("block", Mesh::cuboid([0.; 3], [16., 12., 4.]))
        .unwrap();
    let copy = plate.duplicate(original).unwrap();
    plate.get_mut(copy).unwrap().offset[0] += 30.;
    let mut p = surface_options();
    p.bridges.enabled = false;
    let run = |overrides| {
        let plan = slicer.plan_with(&plate, Default::default(), strength(), &overrides, p);
        slicer.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let before = run(Default::default());
    let edit = run([(
        copy,
        Overrides {
            top_pattern: Some(slicer::TopPattern::Rectilinear),
            ..Default::default()
        },
    )]
    .into());
    for branch in &edit.plan.branches {
        assert_eq!(branch.top_raster.is_some(), branch.id == original);
        for node in [
            &branch.perimeters.node,
            &branch.surfaces.as_ref().unwrap().node,
            &branch.solids.paths.node,
            &branch.connected_infill.node,
        ] {
            assert_eq!(edit.run.stats(node).computed, 0, "{}", node.name);
        }
        assert_eq!(
            edit.run.stats(&branch.order.node).computed,
            usize::from(branch.id == copy)
        );
    }
    let bottom = run([(
        copy,
        Overrides {
            monotonic_bottom: Some(false),
            ..Default::default()
        },
    )]
    .into());
    for branch in &bottom.plan.branches {
        assert_eq!(branch.bottom_draft.is_some(), branch.id == original);
        for node in [
            &branch.perimeters.node,
            &branch.surfaces.as_ref().unwrap().node,
            &branch.solids.paths.node,
            &branch.top_skin.node,
        ] {
            assert_eq!(bottom.run.stats(node).computed, 0, "{}", node.name);
        }
        assert_eq!(
            bottom.run.stats(&branch.order.node).computed,
            usize::from(branch.id == copy)
        );
    }
    let support = run([(
        copy,
        Overrides {
            monotonic_sub_top: Some(false),
            ..Default::default()
        },
    )]
    .into());
    for branch in &support.plan.branches {
        assert_eq!(branch.solids.sub_top.is_some(), branch.id == original);
        for node in [
            &branch.perimeters.node,
            &branch.surfaces.as_ref().unwrap().node,
            &branch.solids.draft.as_ref().unwrap().node,
            &branch.top_skin.node,
            &branch.connected_infill.node,
        ] {
            assert_eq!(support.run.stats(node).computed, 0, "{}", node.name);
        }
        // Only the edited supporting island can require fresh turns.
        // On this block an equal ordinary layer can already be cached.
        assert!(
            support.run.stats(&branch.solids.paths.node).computed <= usize::from(branch.id == copy)
        );
    }
    let restored = run(Default::default());
    assert_eq!(restored.gcode.fingerprint(), before.gcode.fingerprint());
    for b in &restored.plan.branches {
        assert_eq!(
            restored
                .run
                .stats(&b.solids.sub_top.as_ref().unwrap().node)
                .computed,
            0
        );
        assert_eq!(restored.run.stats(&b.solids.paths.node).computed, 0);
        let raster = b.top_raster.as_ref().unwrap();
        for node in [
            &b.order.node,
            &b.top_skin.node,
            &raster.gaps.node,
            &raster.sweep.node,
            &raster.residual.node,
        ] {
            assert_eq!(restored.run.stats(node).computed, 0);
        }
    }
}

#[test]
fn narrow_strokes_reuse_geometry_across_routing_and_previous_sparse_edits() {
    let slicer = Slicer::default();
    let mut plate = Plate::default();
    let original = plate
        .add("strip", Mesh::cuboid([0.; 3], [7., 5.2, 4.]))
        .unwrap();
    let copy = plate.duplicate(original).unwrap();
    plate.get_mut(copy).unwrap().offset[1] += 10.;
    let mut options = surface_options();
    options
        .surfaces
        .as_mut()
        .unwrap()
        .minimum_sparse_area_milli_mm2 = 0;
    options.detect_floating_vertical_shell = true;
    options.bridges.enabled = false;
    let run = |p, overrides| {
        let plan = slicer
            .plan_with(&plate, Default::default(), strength(), &overrides, p)
            .with_replay();
        let r = slicer.slice(plan, &AtomicBool::new(false)).unwrap();
        assert_eq!(r.checks().unwrap().errors(), 0);
        assert!(r.flow_audit().unwrap().issues.is_empty());
        r
    };
    let before = run(options, Default::default());
    let id = LayerId(15);
    let branch = &before.plan.branches[0];
    let port = branch.solids.bands.as_ref().unwrap();
    let bands = before.run.layer_output(port, id).unwrap();
    assert_eq!(bands.variable_islands, 1);
    assert!(!bands.raw.paths.is_empty());
    assert!(
        bands
            .raw
            .paths
            .iter()
            .all(|p| !p.vertical && !p.widths_um.is_empty())
    );
    let final_paths = &before.plate.objects[0].solid_paths[15].paths;
    assert!(!final_paths.is_empty());
    assert!(
        final_paths
            .iter()
            .all(|p| p.vertical && p.points.len() == 1 + p.widths_um.len())
    );
    let inputs = before.plan.setting_inputs(&port.node, id);
    assert!(inputs.numeric.contains(&slicer::OptionKey::SolidWidth));
    assert!(!inputs.numeric.contains(&slicer::OptionKey::Infill));

    let edited = run(
        options,
        [(
            copy,
            Overrides {
                density: Some(Density::new(25).unwrap()),
                detect_floating_vertical_shell: Some(false),
                ..Default::default()
            },
        )]
        .into(),
    );
    for b in &edited.plan.branches {
        let port = b.solids.bands.as_ref().unwrap();
        assert_eq!(edited.run.stats(&port.node).computed, 0);
        assert_eq!(
            edited.run.layer_output(port, id).unwrap().fingerprint(),
            bands.fingerprint()
        );
        assert_eq!(
            edited
                .run
                .stats(&b.solids.draft.as_ref().unwrap().node)
                .computed,
            0
        );
        assert_eq!(
            edited.run.stats(&b.connected_infill.node).computed > 0,
            b.id == copy
        );
        assert_eq!(b.solids.detect_floating, b.id == original);
    }
    let mut changed = options;
    changed.widths.solid_um = 460;
    let wider = run(changed, Default::default());
    let b = &wider.plan.branches[0];
    let wider_paths = wider
        .run
        .layer_output(b.solids.bands.as_ref().unwrap(), id)
        .unwrap();
    assert_ne!(wider_paths.fingerprint(), bands.fingerprint());
    assert_eq!(wider.run.stats(&b.perimeters.node).computed, 0);
    let restored = run(options, Default::default());
    assert_eq!(before.gcode.fingerprint(), restored.gcode.fingerprint());
    assert!(restored.run.stage_stats().all(|s| s.computed == 0));
}

#[test]
fn the_router_cannot_reverse_or_reorder_a_monotonic_sub_top_pass() {
    use slicer::{Fill, LocalPath, Routing};
    let mut frame = Mesh::cuboid([0.; 3], [26., 22., 4.]);
    let hole = Mesh::cuboid([9., 7., 0.], [17., 15., 4.]);
    for t in hole.positions.as_chunks::<3>().0 {
        frame.push_triangle(t[2], t[1], t[0]);
    }
    let s = Slicer::default();
    let mut plate = Plate::default();
    plate.add("frame", frame).unwrap();
    let mut p = surface_options();
    p.bridges.enabled = false;
    for routing in [Routing::Studio, Routing::Shorter] {
        p.routing = routing;
        let r = preview(&s, &plate, p, strength());
        let part = &r.plate.objects[0];
        let chains = &part.solid_paths[18].paths;
        assert!(chains.len() > 1);
        assert!(
            chains
                .iter()
                .all(|c| c.monotonic && c.pass == chains[0].pass)
        );
        let order: Vec<_> = part.order[18]
            .iter()
            .filter_map(|path| match *path {
                LocalPath::Line {
                    fill: Fill::Solid,
                    index,
                    reverse,
                } => {
                    assert!(!reverse);
                    Some(index)
                }
                _ => None,
            })
            .collect();
        assert_eq!(order, (0..chains.len()).collect::<Vec<_>>());
    }
}
