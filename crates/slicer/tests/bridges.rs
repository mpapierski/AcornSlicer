use mesh::{Mesh, Plate};
use slicer::{
    BeadShape, BridgeSettings, Density, Fill, LayerId, MoveKind, Planning, Report, Slicer, Strength,
};
use std::sync::atomic::AtomicBool;

fn settings() -> Planning {
    let mut p = Planning {
        bead_shape: BeadShape::Rounded,
        bridges: BridgeSettings {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    p.widths.solid_um = 420;
    p.machine.speed.bridge_mm_s = 50;
    p
}

fn block() -> Mesh {
    Mesh::cuboid([0.; 3], [20., 20., 5.])
}

fn beam() -> Mesh {
    let mut beam = Mesh::cuboid([0.; 3], [5., 10., 2.]);
    for part in [
        Mesh::cuboid([15., 0., 0.], [20., 10., 2.]),
        Mesh::cuboid([0., 0., 2.], [20., 10., 4.]),
    ] {
        beam.positions.extend(part.positions);
        beam.normals.extend(part.normals);
    }
    beam
}

fn slice(s: &Slicer, model: Mesh, p: Planning, density: u8) -> Report {
    let mut plate = Plate::default();
    plate.add("test", model).unwrap();
    let strength = Strength {
        top_layers: 5,
        density: Density::new(density).unwrap(),
        ..Default::default()
    };
    let plan = s
        .plan_with(&plate, Default::default(), strength, &Default::default(), p)
        .with_replay();
    let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
    assert_eq!(r.checks().unwrap().errors(), 0);
    assert!(r.flow_audit().unwrap().issues.is_empty());
    r
}

#[test]
fn only_the_first_solid_layer_over_sparse_uses_round_strands() {
    let s = Slicer::default();
    let mut p = settings();
    p.bridges.flow_permille = 810;
    p.machine.extrusion.multiplier_permille = 975;
    let r = slice(&s, block(), p, 15);
    let b = &r.plan.branches[0];
    let bridge = b.bridges.as_ref().unwrap();
    let part = &r.plate.objects[0];
    for i in 0..25 {
        let spans = r.run.layer_output(&bridge.internal, LayerId(i)).unwrap();
        assert_eq!(spans.lines.segments.is_empty(), i != 20);
        assert!(part.external_bridges[i].segments.is_empty());
        assert_eq!(part.top_skin[i].segments.is_empty(), i <= 20);
        assert_eq!(part.bottom_skin[i].segments.is_empty(), i >= 3);
        if i == 20 {
            assert_eq!(spans.lines.width_um, 360);
            assert!(matches!(spans.angle_degrees, 45 | 135));
            assert!(spans.lines.segments.len() > 45);
        }
    }
    let mut n = 0;
    for (i, m) in r.machine.print.moves.iter().enumerate() {
        if m.kind == MoveKind::Line(Fill::InternalBridge) {
            assert_eq!(m.layer, LayerId(20));
            assert_eq!((m.width_um, m.height_um), (360, 200));
            let d = r.machine.extrusion.deposits[i];
            let volume = d.length_mm * std::f64::consts::PI * 0.18_f64.powi(2) * 0.975;
            assert!((d.volume_mm3 - volume).abs() < 1e-10);
            assert_eq!(r.machine.speed[i].requested_mm_s, 50);
            n += 1;
        }
    }
    assert_eq!(n, part.internal_bridges[20].segments.len());
    let solid = slice(&s, block(), p, 100);
    assert!(
        solid.plate.objects[0]
            .internal_bridges
            .iter()
            .all(|l| l.segments.is_empty())
    );
}

#[test]
fn air_span_lands_on_both_piers_and_respects_thin_and_thick_flow() {
    let s = Slicer::default();
    for thick in [false, true] {
        let mut p = settings();
        p.bridges.thick_external = thick;
        p.bridges.flow_permille = 810;
        let r = slice(&s, beam(), p, 15);
        let b = r.plan.branches[0].bridges.as_ref().unwrap();
        let paths = r.run.layer_output(&b.external, LayerId(10)).unwrap();
        assert_eq!(paths.angle_degrees, 0);
        assert_eq!(paths.without_two_landings, 0);
        assert!(paths.lines.segments.len() > 12);
        for &[a, b] in &paths.lines.segments {
            assert_eq!(a[1], b[1]);
            assert!(a[0] < 5000 && b[0] > 15000);
        }
        let mut n = 0;
        for (i, m) in r.machine.print.moves.iter().enumerate() {
            if m.kind == MoveKind::Line(Fill::Bridge) {
                n += 1;
                assert_eq!(m.layer, LayerId(10));
                let d = r.machine.extrusion.deposits[i];
                let pi = std::f64::consts::PI;
                let area = if thick {
                    pi * 0.18 * 0.18
                } else {
                    ((0.42 - 0.2) * 0.2 + pi * 0.1 * 0.1) * 0.81
                };
                assert!((d.volume_mm3 / d.length_mm - area).abs() < 1e-10);
            }
        }
        assert_eq!(n, paths.lines.segments.len());
    }
}

#[test]
fn speed_angle_density_and_undo_stop_at_their_dependencies() {
    let s = Slicer::default();
    let mut p = settings();
    let original = slice(&s, block(), p, 15);
    p.machine.speed.bridge_mm_s = 18;
    let slower = slice(&s, block(), p, 15);
    assert_eq!(
        original.machine.print.fingerprint(),
        slower.machine.print.fingerprint()
    );
    assert_eq!(slower.run.stats(&slower.plan.extrusion.node).computed, 0);
    assert_ne!(original.gcode.fingerprint(), slower.gcode.fingerprint());
    p.bridges.angle_degrees = 180;
    let horizontal = slice(&s, block(), p, 15);
    let branch = &horizontal.plan.branches[0];
    let b = branch.bridges.as_ref().unwrap();
    for node in [
        &branch.cut.node,
        &branch.perimeters.node,
        &branch.fill_areas.node,
        &b.areas.node,
        &branch.infill.node,
        &branch.top_skin.node,
    ] {
        assert_eq!(horizontal.run.stats(node).computed, 0, "{}", node.name);
    }
    assert!(horizontal.run.stats(&b.internal.node).computed > 0);
    assert_ne!(
        horizontal.machine.print.fingerprint(),
        original.machine.print.fingerprint()
    );
    let denser = slice(&s, block(), p, 30);
    let b = &denser.plan.branches[0];
    assert_eq!(denser.run.stats(&b.fill_areas.node).computed, 0);
    assert_eq!(denser.run.stats(&b.perimeters.node).computed, 0);
    assert_eq!(
        denser
            .run
            .stats(&b.bridges.as_ref().unwrap().internal.node)
            .computed,
        0
    );
    let undo = slice(&s, block(), settings(), 15);
    assert!(undo.run.stage_stats().all(|s| s.computed == 0));
    assert_eq!(original.gcode.fingerprint(), undo.gcode.fingerprint());
}

#[test]
fn successive_steps_do_not_stack_thick_strands_or_lose_the_skin_partition() {
    // The top tapers in steps, so the dense region moves across the sparse
    // interior every layer. A raw-mask lookback produces overlapping bridges.
    let mut model = Mesh::cuboid([0.; 3], [42., 20., 2.]);
    for i in 0..10 {
        let z = 2. + 0.2 * i as f32;
        let slab = Mesh::cuboid([0., 0., z], [40. - i as f32 * 2., 20., z + 0.2]);
        model.positions.extend(slab.positions);
        model.normals.extend(slab.normals);
    }
    let r = slice(&Slicer::default(), model, settings(), 15);
    let branch = &r.plan.branches[0];
    let bridge = branch.bridges.as_ref().unwrap();
    let mut count = 0;
    for i in 0..r.plate.objects[0].walls.len() {
        let layer = LayerId(i);
        let areas = r.run.layer_output(&bridge.areas, layer).unwrap();
        let raw = r.run.layer_output(&branch.interior, layer).unwrap();
        let area = |regions: &slicer::Regions| -> i128 {
            regions
                .iter()
                .flat_map(|r| r.iter().zip(r.iter().cycle().skip(1)))
                .map(|(p, q)| i128::from(p[0]) * i128::from(q[1]) - i128::from(q[0]) * i128::from(p[1]))
                .sum()
        };
        let sum = [
            &areas.top,
            &areas.bottom,
            &areas.sparse,
            &areas.internal,
            &areas.external,
        ]
        .iter()
        .map(|a| area(a))
        .sum::<i128>();
        assert_eq!(area(raw), sum);
        if !areas.internal.is_empty() {
            count += 1;
            let prev = r.run.layer_output(&bridge.areas, LayerId(i - 1)).unwrap();
            let bounds = |rings: &slicer::Regions| {
                let xs = rings.iter().flatten().map(|p| p[0]);
                (xs.clone().min().unwrap(), xs.max().unwrap())
            };
            let (lo, hi) = bounds(&areas.internal);
            let (left, right) = bounds(&prev.sparse);
            assert!(lo >= left && hi <= right);
        }
    }
    assert!(count >= 2);
}

#[test]
fn validation_links_unanchored_rows_to_the_correct_object_in_either_sequence() {
    use slicer::{Overrides, Sequence, WarningKind};
    let mut plate = Plate::default();
    let solid = plate.add("supported", block()).unwrap();
    let hollow = plate.duplicate(solid).unwrap();
    // Coincident XY cannot supply support from another object.
    plate.get_mut(hollow).unwrap().offset = plate.get(solid).unwrap().offset;
    let overrides = [(
        hollow,
        Overrides {
            walls: Some(0),
            density: Some(Density::new(0).unwrap()),
            ..Default::default()
        },
    )]
    .into_iter()
    .collect();
    let s = Slicer::default();
    for sequence in [Sequence::ByLayer, Sequence::ByObject] {
        let p = Planning {
            sequence,
            ..settings()
        };
        let plan = s.plan_with(&plate, Default::default(), Strength::default(), &overrides, p);
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let audit = r.run.output(&r.plan.landings).unwrap();
        assert!(!audit.unsupported_moves.is_empty());
        assert_eq!(audit.unsupported_starts, audit.unsupported_moves.len());
        assert_eq!(audit.unsupported_ends, audit.unsupported_moves.len());
        let issues: Vec<_> = r
            .machine
            .validation
            .warnings
            .iter()
            .filter(|w| w.kind == WarningKind::UnsupportedBridge)
            .collect();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].object, hollow);
        assert_eq!(issues[0].occurrences, audit.unsupported_moves.len());
        assert_eq!(issues[0].first_move, Some(audit.unsupported_moves[0]));
        for &idx in &audit.unsupported_moves {
            let m = r.machine.print.moves[idx];
            assert_eq!(m.object, hollow);
            assert_eq!(m.kind, MoveKind::Line(Fill::InternalBridge));
        }
    }
}
