use mesh::{Mesh, Plate};
use slicer::{
    Density, GcodeStyle, LayerId, Overrides, Planning, Report, Routing, Seam, Slicer, Speed,
    Strength, WallResolution,
};
use std::sync::atomic::AtomicBool;

fn preview(s: &Slicer, plate: &Plate, strength: Strength, options: Planning) -> Report {
    let plan = s.plan_with(
        plate,
        Default::default(),
        strength,
        &Default::default(),
        options,
    );
    s.slice(plan.with_replay(), &AtomicBool::new(false))
        .unwrap()
}

fn aligned() -> Planning {
    Planning {
        seam: Seam::Aligned,
        wall_resolution: WallResolution {
            max_deviation_um: 12,
        },
        ..Planning::default()
    }
}

fn assert_seams_reused(report: &Report) {
    for branch in &report.plan.branches {
        let stages = branch.seams.as_ref().unwrap();
        for node in [
            &stages.visibility.node,
            &stages.candidates.node,
            &stages.scores.node,
            &stages.alignment.node,
            &stages.targets.node,
        ] {
            let stats = report.run.stats(node);
            assert!(stats.logical > 0, "{}", node.name);
            assert_eq!(stats.computed, 0, "{}", node.name);
        }
    }
}

#[test]
fn alignment_precedes_band_splits_and_survives_downstream_edits_and_reversion() {
    let mut bridge = Mesh::cuboid([0.; 3], [12., 15., 0.6]);
    for part in [
        Mesh::cuboid([22., 0., 0.], [34., 15., 0.6]),
        Mesh::cuboid([0., 0., 0.6], [34., 15., 2.4]),
    ] {
        bridge.positions.extend(part.positions);
        bridge.normals.extend(part.normals);
    }
    let mut plate = Plate::default();
    let id = plate.add("bridge", bridge).unwrap();
    let original = plate.clone();
    let slicer = Slicer::default();
    let base = preview(&slicer, &plate, Strength::default(), aligned());
    let b = &base.plan.branches[0];
    assert!(b.wall_bands.is_none());
    let seams = b.seams.as_ref().unwrap();
    let a = base.run.output(&seams.alignment).unwrap();
    assert!(!a.chains.is_empty());
    assert_eq!(base.run.stats(&seams.alignment.node).computed, 1);
    let layer = LayerId(3);
    let old_targets = base.run.layer_output(&seams.targets, layer).unwrap();

    let mut edited = aligned();
    edited.routing = Routing::Scanlines;
    edited.seam_gap_um = 61;
    edited.gcode = GcodeStyle::Annotated;
    edited.machine.speed.wall_mm_s = Speed::new(200);
    edited.machine.speed.overhang_wall_mm_s = Some(Speed::new(10));
    edited.machine.speed.overhang_bands_mm_s = [0, 50, 30, 10].map(Speed::new);
    plate.get_mut(id).unwrap().offset[0] += 1.25;
    let strength = Strength {
        density: Density::new(35).unwrap(),
        ..Strength::default()
    };
    let changed = preview(&slicer, &plate, strength, edited);
    assert_seams_reused(&changed);
    let b = &changed.plan.branches[0];
    let bands = changed
        .run
        .layer_output(b.wall_bands.as_ref().unwrap(), layer)
        .unwrap();
    assert!(bands.splits > 0);
    let stages = b.seams.as_ref().unwrap();
    assert_eq!(
        changed.run.output(&stages.alignment).unwrap().fingerprint(),
        a.fingerprint()
    );
    let targets = changed.run.layer_output(&stages.targets, layer).unwrap();
    assert_eq!(targets.fingerprint(), old_targets.fingerprint());
    let starts = changed.run.layer_output(&b.wall_starts, layer).unwrap();
    assert!(changed.run.stats(&b.wall_starts.node).computed > 0);
    assert_eq!(starts.loops.len(), targets.len());
    for (start, wall) in starts.loops.iter().zip(&bands.walls.loops) {
        assert_ne!(start.entry, start.exit);
        assert!(start.pieces(wall).all(|[a, b]| a != b));
    }
    assert!(changed.flow_audit().unwrap().issues.is_empty());

    let back = preview(&slicer, &original, Strength::default(), aligned());
    assert_seams_reused(&back);
    assert_eq!(
        back.run
            .stats(&back.plan.branches[0].wall_starts.node)
            .computed,
        0
    );
    assert_eq!(back.gcode.fingerprint(), base.gcode.fingerprint());
    let cold = preview(
        &Slicer::default(),
        &original,
        Strength::default(),
        aligned(),
    );
    assert_eq!(cold.gcode.fingerprint(), base.gcode.fingerprint());
    let cold_stages = cold.plan.branches[0].seams.as_ref().unwrap();
    assert_eq!(
        cold.run
            .output(&cold_stages.alignment)
            .unwrap()
            .fingerprint(),
        a.fingerprint()
    );
}

#[test]
fn only_aligned_objects_with_walls_build_seams_and_identical_instances_share_work() {
    let s = Slicer::default();
    let mut plate = Plate::default();
    let id = plate
        .add("box", Mesh::cuboid([0.; 3], [10., 8., 2.]))
        .unwrap();
    assert_eq!(Planning::default().seam, Seam::Rear);
    assert!(!Planning::default().seam_placement_away_from_overhangs);
    for seam in [Seam::Front, Seam::Rear] {
        let plan = s.plan_with(
            &plate,
            Default::default(),
            Strength::default(),
            &Default::default(),
            Planning {
                seam,
                seam_placement_away_from_overhangs: true,
                ..aligned()
            },
        );
        assert!(plan.branches[0].seams.is_none());
    }
    let base = preview(&s, &plate, Strength::default(), aligned());
    let copy = plate.duplicate(id).unwrap();
    let both = preview(&s, &plate, Strength::default(), aligned());
    assert_seams_reused(&both);
    for (i, b) in both.plan.branches.iter().enumerate() {
        assert_eq!(both.run.stats(&b.wall_starts.node).computed, 0);
        assert_eq!(
            both.plate.objects[i].wall_starts.fingerprint(),
            base.plate.objects[0].wall_starts.fingerprint()
        );
    }
    let overrides = [(
        copy,
        Overrides {
            walls: Some(0),
            ..Default::default()
        },
    )]
    .into();
    let plan = s.plan_with(
        &plate,
        Default::default(),
        Strength::default(),
        &overrides,
        aligned(),
    );
    assert!(plan.branches[0].seams.is_some());
    assert!(plan.branches[1].seams.is_none());
    let one = s.slice(plan, &AtomicBool::new(false)).unwrap();
    assert!(
        one.plate.objects[1]
            .wall_starts
            .iter()
            .all(|l| l.is_empty())
    );
    assert_eq!(
        one.plate.objects[0].wall_starts.fingerprint(),
        base.plate.objects[0].wall_starts.fingerprint()
    );

    let extended = preview(
        &s,
        &plate,
        Strength::default(),
        Planning {
            seam_placement_away_from_overhangs: true,
            ..aligned()
        },
    );
    // Either instance can win the race to compute each shared key.
    let mut scores = 0;
    let mut alignments = 0;
    for b in &extended.plan.branches {
        let stages = b.seams.as_ref().unwrap();
        assert_eq!(extended.run.stats(&stages.visibility.node).computed, 0);
        assert_eq!(extended.run.stats(&stages.candidates.node).computed, 0);
        scores += extended.run.stats(&stages.scores.node).computed;
        alignments += extended.run.stats(&stages.alignment.node).computed;
        assert_eq!(extended.run.stats(&stages.targets.node).computed, 0);
        assert_eq!(extended.run.stats(&b.wall_starts.node).computed, 0);
    }
    assert_eq!(scores, base.plate.objects[0].walls.len() - 1);
    assert_eq!(alignments, 1);
    assert_eq!(extended.gcode.fingerprint(), both.gcode.fingerprint());
}

#[test]
fn first_layer_width_realigns_the_object_but_replaces_only_the_changed_start() {
    let slicer = Slicer::default();
    let mut plate = Plate::default();
    plate
        .add("box", Mesh::cuboid([0.; 3], [10., 8., 2.]))
        .unwrap();
    let base = preview(&slicer, &plate, Strength::default(), aligned());
    let mut options = aligned();
    options.widths.first_um = Some(550);
    let wider = preview(&slicer, &plate, Strength::default(), options);
    let b = &wider.plan.branches[0];
    let stages = b.seams.as_ref().unwrap();
    assert_eq!(wider.run.stats(&stages.visibility.node).computed, 0);
    for node in [
        &stages.candidates.node,
        &stages.scores.node,
        &stages.alignment.node,
        &stages.targets.node,
        &b.wall_starts.node,
    ] {
        assert_eq!(wider.run.stats(node).computed, 1, "{}", node.name);
    }
    for (i, start) in wider.plate.objects[0].wall_starts.iter().enumerate() {
        let previous = &base.plate.objects[0].wall_starts[i];
        assert_eq!(start.fingerprint() == previous.fingerprint(), i != 0);
    }
}

#[test]
fn classic_seam_contours_reuse_geometry_across_speed_infill_and_placement_edits() {
    let mut plate = Plate::default();
    let id = plate
        .add("block", Mesh::cuboid([0.; 3], [12., 14., 2.]))
        .unwrap();
    let s = Slicer::default();
    let mut o = aligned();
    o.classic = Some(Default::default());
    o.bridges.enabled = true;
    let base = preview(&s, &plate, Strength::default(), o);
    let port = base.plan.branches[0].seam_contours.as_ref().unwrap();
    assert!(base.run.stats(&port.node).computed > 0);
    let transitions = base.plan.branches[0].wall_transitions.as_ref().unwrap();
    assert!(base.run.stats(&transitions.node).computed > 0);
    assert_eq!(
        base.plan.setting_inputs(&port.node, LayerId(1)).numeric,
        [slicer::OptionKey::WallResolution, slicer::OptionKey::OverhangWalls]
    );
    plate.get_mut(id).unwrap().offset[0] += 2.;
    o.machine.speed.overhang_wall_mm_s = Some(Speed::new(12));
    o.machine.speed.overhang_bands_mm_s = [0, 50, 30, 10].map(Speed::new);
    let density = Strength {
        density: Density::new(35).unwrap(),
        ..Default::default()
    };
    let edit = preview(&s, &plate, density, o);
    let branch = &edit.plan.branches[0];
    assert_eq!(
        edit.run
            .stats(&branch.seam_contours.as_ref().unwrap().node)
            .computed,
        0
    );
    for node in [
        &branch.wall_transitions.as_ref().unwrap().node,
        &branch.wall_contours.as_ref().unwrap().node,
    ] {
        assert_eq!(edit.run.stats(node).computed, 0, "{}", node.name);
    }
    assert_seams_reused(&edit);
    o.classic.as_mut().unwrap().detect_overhang_wall = false;
    let off = preview(&s, &plate, density, o);
    let branch = &off.plan.branches[0];
    assert!(branch.seam_contours.is_none());
    assert!(branch.wall_transitions.is_none());
    assert_eq!(
        off.run
            .stats(&branch.wall_contours.as_ref().unwrap().node)
            .computed,
        0
    );
}
