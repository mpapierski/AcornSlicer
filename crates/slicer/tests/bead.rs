use mesh::{Mesh, Plate, SliceSettings};
use slicer::{Action, BeadShape, LayerId, LineWidths, MoveKind, Planning, Report, Slicer, Strength};
use std::sync::atomic::AtomicBool;

fn rounded() -> Planning {
    Planning {
        bead_shape: BeadShape::Rounded,
        widths: LineWidths {
            base_um: 420,
            first_um: Some(500),
            first_fill_um: Some(500),
            outer_um: 420,
            inner_um: 450,
            solid_um: 420,
            top_um: 420,
            sparse_um: 450,
            ..Default::default()
        },
        infill_overlap_percent: 15,
        ..Default::default()
    }
}

fn run(s: &Slicer, o: Planning, strength: Strength, settings: SliceSettings) -> Result<Report, String> {
    let mut p = Plate::default();
    p.add("block", Mesh::cuboid([0.; 3], [20., 20., 5.])).unwrap();
    let plan = s
        .plan_with(&p, settings, strength, &Default::default(), o)
        .with_replay();
    s.slice(plan, &AtomicBool::new(false))
}

fn block(s: &Slicer, o: Planning) -> Report {
    run(s, o, Strength::default(), SliceSettings::default()).unwrap()
}

#[test]
fn compensation_is_local_to_the_build_plate_and_skips_neighbour_windows() {
    let s = Slicer::default();
    let mut o = rounded();
    let base = block(&s, o);
    let b = &base.plan.branches[0];
    assert_eq!(b.regions.node.id, b.footprint.node.id);
    o.elephant_foot_um = 150;
    let r = block(&s, o);
    let b = &r.plan.branches[0];
    let part = &r.plate.objects[0];
    assert_eq!(r.run.stats(&b.footprint.node).logical, 1);
    assert_eq!(r.run.stats(&b.perimeters.node).computed, 1);
    for node in [
        &b.cut.node,
        &b.regions.node,
        &b.top_mask.node,
        &b.bottom_mask.node,
    ] {
        assert_eq!(r.run.stats(node).computed, 0, "{}", node.name);
    }
    assert_eq!(part.walls[0].loops[0].points[0], [400; 2]);
    assert_eq!(part.walls[0].loops[1].points[0], [857; 2]);
    for i in 1..part.walls.len() {
        let layer = LayerId(i);
        assert!(r.run.event(&b.footprint.node, Some(layer)).is_none());
        assert_eq!(
            part.walls[i].fingerprint(),
            base.plate.objects[0].walls[i].fingerprint()
        );
        assert_eq!(
            part.bottom_skin[i].fingerprint(),
            base.plate.objects[0].bottom_skin[i].fingerprint()
        );
        assert_eq!(
            part.top_skin[i].fingerprint(),
            base.plate.objects[0].top_skin[i].fingerprint()
        );
        assert_eq!(
            part.infill[i].fingerprint(),
            base.plate.objects[0].infill[i].fingerprint()
        );
    }
    assert_eq!(r.checks().unwrap().errors(), 0);
    let undo = block(&s, rounded());
    assert_eq!(undo.gcode.fingerprint(), base.gcode.fingerprint());
    assert!(undo.run.stage_stats().all(|stat| stat.computed == 0));
}

#[test]
fn x1c_widths_keep_outer_extent_and_match_measured_wall_pitch() {
    let r = block(&Slicer::default(), rounded());
    let part = &r.plate.objects[0];
    let b = &r.plan.branches[0];
    for (layer, outer, inner, raw, overlap) in [(0, 250, 707, 936, 867), (1, 210, 602, 806, 747)] {
        let w = &part.walls[layer].loops;
        assert_eq!(w[0].points[0], [outer; 2]);
        assert_eq!(w[1].points[0], [inner; 2]);
        assert_eq!(
            r.run.layer_output(&b.raw_interior, LayerId(layer)).unwrap()[0][0],
            [raw; 2]
        );
        let area = r.run.layer_output(&b.interior, LayerId(layer)).unwrap();
        assert_eq!(area[0].iter().map(|p| p[0]).min(), Some(overlap));
        let axis = 1 - layer;
        let lines = &part.bottom_skin[layer].segments;
        let pitch = if layer == 0 { 457 } else { 377 };
        for pair in lines.windows(2) {
            let gap = pair[1][0][axis] - pair[0][0][axis];
            assert!(gap <= pitch && gap > pitch - 15, "{gap} vs {pitch}");
        }
    }
    let sparse = &part.infill[4].segments;
    assert!(sparse.len() > 2);
    for pair in sparse.windows(2) {
        assert!((2713..=2714).contains(&(pair[1][0][1] - pair[0][0][1])));
    }
    assert_eq!(r.checks().unwrap().errors(), 0);
    let audit = r.flow_audit().unwrap();
    assert_eq!(
        audit.deposits,
        r.machine.print.moves.len() - r.machine.print.travels
    );
    assert!(audit.max_error_pm <= 500);
}

#[test]
fn changing_overlap_and_flow_obeys_graph_boundaries() {
    let s = Slicer::default();
    let mut options = rounded();
    let a = block(&s, options);
    options.infill_overlap_percent = 10;
    let b = block(&s, options);
    let branch = &b.plan.branches[0];
    assert!(b.run.stats(&branch.interior.node).computed > 0);
    for node in [
        &branch.cut.node,
        &branch.perimeters.node,
        &branch.top_mask.node,
        &branch.bottom_mask.node,
    ] {
        assert_eq!(b.run.stats(node).computed, 0, "{}", node.name);
    }
    assert_eq!(
        a.plate.objects[0].walls.fingerprint(),
        b.plate.objects[0].walls.fingerprint()
    );
    assert_ne!(
        a.plate.objects[0].infill.fingerprint(),
        b.plate.objects[0].infill.fingerprint()
    );
    options.machine.extrusion.multiplier_bp = 9800;
    let c = block(&s, options);
    assert_eq!(c.machine.print.fingerprint(), b.machine.print.fingerprint());
    assert_eq!(c.event(&c.plan.print).unwrap().action, Action::Reused);
    assert_ne!(
        c.machine.extrusion.fingerprint(),
        b.machine.extrusion.fingerprint()
    );
    assert!(c.flow_audit().unwrap().issues.is_empty());
    assert_eq!(
        c.event(&c.plan.replay.as_ref().unwrap().flow).unwrap().action,
        Action::Computed
    );
    options.machine.extrusion.filament_diameter_nm = 2_850_000;
    let wider = block(&s, options);
    assert_eq!(wider.commands.fingerprint(), c.commands.fingerprint());
    assert_ne!(wider.gcode.fingerprint(), c.gcode.fingerprint());
    assert_eq!(wider.checks().unwrap().errors(), 0);
    let undo = block(&s, rounded());
    assert_eq!(undo.gcode.fingerprint(), a.gcode.fingerprint());
    assert!(undo.run.stage_stats().all(|stat| stat.computed == 0));
}

#[test]
fn layer_height_and_material_each_contribute_once() {
    let mut o = rounded();
    o.machine.extrusion.multiplier_bp = 9800;
    let r = run(
        &Slicer::default(),
        o,
        Strength::default(),
        SliceSettings {
            first_layer_height: 0.28,
            layer_height: 0.16,
        },
    )
    .unwrap();
    let mut seen = [false; 2];
    for (i, (_, m)) in r.machine.print.segments().enumerate() {
        if m.kind != (MoveKind::Wall { depth: 0 }) {
            continue;
        }
        let k = usize::from(m.layer.0 > 0);
        let (w, h) = [(0.5, 0.28), (0.42, 0.16)][k];
        let bead_area = (w - h) * h + std::f64::consts::PI * h * h / 4.;
        let dep = r.machine.extrusion.deposits[i];
        assert!((dep.volume_mm3 - dep.length_mm * bead_area * 0.98).abs() < 1e-10);
        seen[k] = true;
    }
    assert_eq!(seen, [true; 2]);
    assert!(r.flow_audit().unwrap().issues.is_empty());
    assert_eq!(r.checks().unwrap().errors(), 0);
}

#[test]
fn overlap_never_creates_material_without_walls_and_rejects_bad_dimensions() {
    let s = Slicer::default();
    let mut o = rounded();
    let strength = Strength {
        walls: 0,
        ..Default::default()
    };
    let a = run(&s, o, strength, SliceSettings::default()).unwrap();
    o.infill_overlap_percent = 0;
    let b = run(&s, o, strength, SliceSettings::default()).unwrap();
    assert_eq!(a.gcode.fingerprint(), b.gcode.fingerprint());
    assert_eq!(
        a.plan.branches[0].interior.node.id,
        a.plan.branches[0].raw_interior.node.id
    );
    o.infill_overlap_percent = 80;
    assert!(
        run(&s, o, Strength::default(), SliceSettings::default())
            .err()
            .unwrap()
            .contains("overlap")
    );
    o.infill_overlap_percent = 0;
    o.widths.outer_um = 100;
    assert!(
        run(&s, o, Strength::default(), SliceSettings::default())
            .err()
            .unwrap()
            .contains("layer height")
    );
    assert!(BeadShape::Rounded.area_mm2(100, 200).is_err());
}

#[test]
fn classic_contact_width_reads_the_bed_bead_and_reuses_upper_contours() {
    check_classic_contact(false);
    check_classic_contact(true);
}

fn check_classic_contact(precise: bool) {
    use slicer::OptionKey::{ElephantFoot, FirstLayerHeight, FirstWidth};
    let s = Slicer::default();
    let mut o = rounded();
    o.classic = Some(Default::default());
    if precise {
        o.slice_closing_radius_um = 49;
        o.wall_resolution.max_deviation_um = 12;
    }
    o.elephant_foot_um = 150;
    let original = block(&s, o);
    let b = &original.plan.branches[0];
    let footprint = &b.footprint_stage;
    assert_eq!(b.slice_closing.is_some(), precise);
    assert_eq!(original.run.stats(footprint).logical, 1);
    assert!(original.run.event(footprint, Some(LayerId(1))).is_none());
    for (layer, edge) in [(0, 150), (1, 0)] {
        let outline = original
            .run
            .layer_output(&b.footprint, LayerId(layer))
            .unwrap();
        assert!(outline[0].contains(&[edge, edge]));
    }
    let keys = original.plan.setting_inputs(footprint, LayerId(0));
    assert_eq!(keys.bead, precise);
    let numeric: &[_] = &[ElephantFoot, FirstWidth, FirstLayerHeight];
    assert_eq!(keys.numeric, &numeric[..if precise { 3 } else { 2 }]);
    assert_eq!(
        original.plan.setting_inputs(footprint, LayerId(1)),
        Default::default()
    );
    let outer = &original.plate.objects[0].walls[0].loops[0].points;
    assert!(outer.contains(&[400, 400]));
    assert!(outer.contains(&[19600, 19600]));
    o.elephant_foot_um = 100;
    let changed = block(&s, o);
    let b = &changed.plan.branches[0];
    assert_eq!(changed.run.stats(&b.footprint_stage).computed, 1);
    assert_eq!(changed.run.stats(&b.perimeters.node).computed, 1);
    assert_eq!(changed.run.stats(&b.regions.node).computed, 0);
    let outer = &changed.plate.objects[0].walls[0].loops[0].points;
    assert!(outer.contains(&[350, 350]));
    assert!(outer.contains(&[19650, 19650]));
    assert_eq!(
        original.plate.objects[0].walls[1].fingerprint(),
        changed.plate.objects[0].walls[1].fingerprint()
    );
    o.elephant_foot_um = 150;
    let restored = block(&s, o);
    assert_eq!(original.gcode.fingerprint(), restored.gcode.fingerprint());
    assert!(restored.run.stage_stats().all(|stat| stat.computed == 0));
}
