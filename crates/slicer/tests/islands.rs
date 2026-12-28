use mesh::{Mesh, Plate};
use slicer::{
    LayerId, Overrides, OwnSpeed, Planning, Report, Slicer, Speed, SupportSettings, WarningKind,
};
use std::sync::atomic::AtomicBool;

fn combined(parts: impl IntoIterator<Item = Mesh>) -> Mesh {
    let mut m = Mesh::new();
    for p in parts {
        m.positions.extend(p.positions);
        m.normals.extend(p.normals);
    }
    m
}

fn plate(model: Mesh) -> Plate {
    let mut p = Plate::default();
    p.add("model", model).unwrap();
    p
}

fn settings() -> Planning {
    Planning {
        support_check: Some(Default::default()),
        bead_shape: slicer::BeadShape::Rounded,
        infill_overlap_percent: 15,
        ..Default::default()
    }
}

fn run(p: &Plate) -> Report {
    let s = Slicer::default();
    let plan = s.plan_with(
        p,
        Default::default(),
        Default::default(),
        &Default::default(),
        settings(),
    );
    s.slice(plan, &AtomicBool::new(false)).unwrap()
}

fn column() -> Mesh {
    Mesh::cuboid([0.; 3], [12., 12., 5.])
}

#[test]
fn same_stl_cannot_hide_a_lost_shell_or_a_detached_group() {
    for (width, bottom, top, expected, first) in [
        (7., 2., 4., WarningKind::DetachedIsland, Some(10)),
        (0.61, 2., 4., WarningKind::DetachedIsland, Some(10)),
        (0.31, 0., 4., WarningKind::MissingIsland, Some(0)),
        (0.28, 0., 7., WarningKind::MissingIsland, Some(0)),
        (7., 0., 0.06, WarningKind::UnslicedShell, None),
    ] {
        let other = Mesh::cuboid([20., 2., bottom], [20. + width, 9., top]);
        let r = run(&plate(combined([column(), other])));
        let audit = &r.run.output(&r.plan.branches[0].cut).unwrap().mesh;
        assert_eq!((audit.shells, audit.unbalanced_edges), (2, 0));
        let warnings = &r.machine.validation.warnings;
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            (warnings[0].kind, warnings[0].first_layer),
            (expected, first.map(LayerId))
        );
        if expected == WarningKind::DetachedIsland {
            assert_eq!(warnings[0].occurrences, 1);
        }
    }
}

#[test]
fn missing_horizontal_cap_and_empty_predecessor_cannot_pass_as_bed_contact() {
    let mut mesh = column();
    mesh.positions.drain(6..12);
    mesh.normals.drain(2..4);
    let r = run(&plate(mesh));
    assert_eq!(r.open_contours, 0);
    let w = &r.machine.validation.warnings[0];
    assert_eq!((w.kind, w.occurrences), (WarningKind::UnbalancedShell, 4));

    let mut p = plate(column());
    let id = p.objects()[0].id;
    p.get_mut(id).unwrap().offset[2] += 0.4;
    let r = run(&p);
    let w = &r.machine.validation.warnings[0];
    assert_eq!(
        (w.kind, w.first_layer),
        (WarningKind::DetachedIsland, Some(LayerId(2)))
    );
}

#[test]
fn proximity_to_a_different_shell_does_not_excuse_losing_a_whole_part() {
    // At layer 11 the new tip lies on a fully printed platform, with the
    // adjacent tower continuing for another 5 layers.
    let p = plate(combined([
        Mesh::cuboid([0.; 3], [16., 8., 2.]),
        Mesh::cuboid([0., 0., 2.], [8., 8., 3.]),
        Mesh::cuboid([12., 3., 2.], [12.25, 3.8, 2.2]),
    ]));
    let r = run(&p);
    let b = r.plan.branches[0].support.as_ref().unwrap();
    let a = r.run.layer_output(&b.islands, LayerId(10)).unwrap();
    assert_eq!(a.details.len(), 1);
    let warning = &r.machine.validation.warnings[0];
    assert_eq!(
        (warning.kind, warning.first_layer),
        (WarningKind::MissingIsland, Some(LayerId(10)))
    );
}

fn extension(pillar: bool) -> Mesh {
    let mut boxes = vec![
        Mesh::cuboid([0.; 3], [8., 8., 2.]),
        Mesh::cuboid([0., 0., 2.], [21., 8., 3.]),
    ];
    if pillar {
        boxes.push(Mesh::cuboid([13., 0., 0.], [21., 8., 2.]));
    }
    combined(boxes)
}

#[test]
fn one_sided_extension_and_two_pillar_span_have_different_support() {
    for pillar in [true, false] {
        let r = run(&plate(extension(pillar)));
        let b = r.plan.branches[0].support.as_ref().unwrap();
        let a = r.run.layer_output(&b.islands, LayerId(10)).unwrap();
        assert_eq!(a.groups, 1);
        assert!(a.detached.is_empty());
        if pillar {
            assert!(a.max_reach_um < 10);
            assert!(r.machine.validation.warnings.is_empty());
        } else {
            assert_eq!(a.max_reach_um, 13000);
            assert_eq!(r.machine.validation.warnings[0].kind, WarningKind::Cantilever);
        }
    }
}

#[test]
fn support_reuses_local_geometry_and_rechecks_only_affected_parts() {
    let s = Slicer::default();
    let mut p = plate(extension(false));
    let a = p.objects()[0].id;
    p.duplicate(a).unwrap();
    let preview = |p: &Plate, options, overrides| {
        let plan = s.plan_with(p, Default::default(), Default::default(), &overrides, options);
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let computed = |r: &Report, i: usize| {
        r.run
            .stats(&r.plan.branches[i].support.as_ref().unwrap().islands.node)
            .computed
    };
    let r = preview(&p, settings(), Default::default());
    assert_eq!(r.machine.validation.warnings.len(), 2);
    assert!(computed(&r, 0) + computed(&r, 1) > 0);
    let mut options = settings();
    options.support_check = Some(SupportSettings {
        max_cantilever_um: 13000,
        ..Default::default()
    });
    let r = preview(&p, options, Default::default());
    assert!(r.machine.validation.warnings.is_empty());
    assert_eq!(computed(&r, 0) + computed(&r, 1), 0);
    assert_eq!(r.run.stats(&r.plan.validation.node).computed, 1);
    p.get_mut(a).unwrap().offset[0] += 1.;
    options.machine.speed.wall_mm_s = Speed::new(50);
    let r = preview(&p, options, Default::default());
    assert_eq!(computed(&r, 0) + computed(&r, 1), 0);
    let r = preview(
        &p,
        options,
        [(
            a,
            Overrides {
                walls: Some(3),
                ..Default::default()
            },
        )]
        .into(),
    );
    assert!(computed(&r, 0) > 0);
    assert_eq!(computed(&r, 1), 0);
    let r = preview(&p, options, Default::default());
    assert_eq!(computed(&r, 0) + computed(&r, 1), 0);
}

#[test]
fn overhang_speed_uses_direct_contact_and_reuses_geometry_across_feed_changes() {
    // All the deposits in this ring are connected to one another. Only
    // the outermost edge of the advancing wall has no overlap below.
    let mut ramp = Mesh::cuboid([0.; 3], [7., 8., 4.]);
    for v in &mut ramp.positions {
        v[0] += 3. * v[2];
    }
    let mut p = plate(ramp);
    let id = p.objects()[0].id;
    let s = Slicer::default();
    let preview = |plate: &Plate, limit, seam| {
        let mut o = settings();
        o.seam = seam;
        o.machine.speed.overhang_wall_mm_s = limit;
        let plan = s
            .plan_with(
                plate,
                Default::default(),
                Default::default(),
                &Default::default(),
                o,
            )
            .with_replay();
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let normal = preview(&p, None, slicer::Seam::Rear);
    let limited = preview(&p, Some(Speed::new(10)), slicer::Seam::Rear);
    let moves = limited.run.output(&limited.plan.overhangs).unwrap();
    assert_eq!(moves.len(), 19);
    assert_eq!(limited.flow_audit().unwrap().overhang_walls, 19);
    assert!(limited.flow_audit().unwrap().issues.is_empty());
    assert_eq!(
        limited.machine.print.fingerprint(),
        normal.machine.print.fingerprint()
    );
    assert_eq!(
        limited.machine.filament.fingerprint(),
        normal.machine.filament.fingerprint()
    );
    for (i, rate) in limited.machine.speed.iter().enumerate() {
        let prior = normal.machine.speed[i].requested_mm_s;
        if moves.iter().any(|w| w.index == i) {
            assert!(limited.machine.print.moves[i].layer.0 > 0);
            assert_eq!(rate.requested_mm_s, 10.);
            assert!(limited.machine.kinematics.moves[i].feed_mm_s <= 10.);
            assert!(prior > 10.);
        } else {
            assert_eq!(rate.requested_mm_s, prior);
        }
    }
    let slower = preview(&p, Some(Speed::new(8)), slicer::Seam::Rear);
    let branch = &slower.plan.branches[0];
    for node in [
        &branch.cut.node,
        &branch.support.as_ref().unwrap().islands.node,
        &slower.plan.overhangs.node,
        &slower.plan.print.node,
        &slower.plan.extrusion.node,
    ] {
        assert_eq!(slower.run.stats(node).computed, 0, "{}", node.name);
    }
    assert_eq!(slower.run.stats(&slower.plan.speed.node).computed, 1);
    assert!(
        moves
            .iter()
            .all(|w| slower.machine.speed[w.index].requested_mm_s == 8.)
    );
    let faster = preview(&p, Some(Speed::new(100)), slicer::Seam::Rear);
    assert_eq!(
        normal.machine.speed.fingerprint(),
        faster.machine.speed.fingerprint()
    );
    p.get_mut(id).unwrap().offset[0] += 1.235;
    p.duplicate(id).unwrap();
    let other = preview(&p, Some(Speed::new(10)), slicer::Seam::Front);
    assert_eq!(other.flow_audit().unwrap().overhang_walls, 38);
    assert!(other.flow_audit().unwrap().issues.is_empty());
    for b in &other.plan.branches {
        assert_eq!(
            other
                .run
                .stats(&b.support.as_ref().unwrap().islands.node)
                .computed,
            0
        );
    }
}

#[test]
fn straight_wall_gaps_keep_their_landings_and_reuse_local_classification() {
    use slicer::WallBand;
    let mut p = plate(combined([
        Mesh::cuboid([0.; 3], [12., 15., 3.]),
        Mesh::cuboid([22., 0., 0.], [34., 15., 3.]),
        Mesh::cuboid([0., 0., 3.], [34., 15., 5.]),
    ]));
    let slicer = Slicer::default();
    let preview = |plate: &Plate, bands: [u32; 4], bridge: u32| {
        let mut o = settings();
        let speeds = &mut o.machine.speed;
        speeds.wall_mm_s = Speed::new(200);
        speeds.inner_wall_mm_s = OwnSpeed::At(Speed::new(300));
        speeds.overhang_wall_mm_s = Some(Speed::new(10));
        speeds.bridge_mm_s = Speed::new(bridge);
        speeds.overhang_bands_mm_s = bands.map(Speed::new);
        let plan = slicer
            .plan_with(
                plate,
                Default::default(),
                Default::default(),
                &Default::default(),
                o,
            )
            .with_replay();
        slicer.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let bands = [0, 50, 30, 10];
    let direct = preview(&p, [0; 4], 50);
    let r = preview(&p, bands, 50);
    let b = &r.plan.branches[0];
    let stage = b.wall_bands.as_ref().unwrap();
    assert_eq!(r.run.layer_output(stage, LayerId(0)).unwrap().splits, 0);
    assert!(r.run.layer_output(stage, LayerId(15)).unwrap().splits >= 8);
    assert_eq!(r.run.layer_output(stage, LayerId(16)).unwrap().splits, 0);
    assert!(r.flow_audit().unwrap().issues.is_empty());
    assert!((r.run.value.filament_mm - direct.run.value.filament_mm).abs() < 1e-6);
    let changes = r.run.output(&r.plan.overhangs).unwrap();
    let spans: Vec<_> = changes.iter().filter(|w| w.band == WallBand::Span).collect();
    assert_eq!(spans.len(), 4);
    for w in &spans {
        assert_eq!(r.machine.print.moves[w.index].layer, LayerId(15));
        assert_eq!(r.machine.speed[w.index].requested_mm_s, 50.);
        assert!((9.4..9.8).contains(&r.machine.extrusion.deposits[w.index].length_mm));
    }
    let slower = preview(&p, [0, 20, 15, 10], 35);
    let b = &slower.plan.branches[0];
    for node in [
        &b.wall_bands.as_ref().unwrap().node,
        &b.order.node,
        &slower.plan.print.node,
        &slower.plan.overhangs.node,
        &slower.plan.extrusion.node,
    ] {
        assert_eq!(slower.run.stats(node).computed, 0, "{}", node.name);
    }
    assert_eq!(slower.run.stats(&slower.plan.speed.node).computed, 1);
    assert!(
        spans
            .iter()
            .all(|w| slower.machine.speed[w.index].requested_mm_s == 35.)
    );
    assert!(changes.iter().any(|w| matches!(w.band, WallBand::Partial(_))
        && slower.machine.speed[w.index].requested_mm_s < r.machine.speed[w.index].requested_mm_s));
    let id = p.objects()[0].id;
    p.get_mut(id).unwrap().offset[0] += 1.234;
    p.duplicate(id).unwrap();
    let again = preview(&p, bands, 50);
    for b in &again.plan.branches {
        assert_eq!(again.run.stats(&b.wall_bands.as_ref().unwrap().node).computed, 0);
    }
    assert_eq!(
        again.run.output(&again.plan.overhangs).unwrap().len(),
        changes.len() * 2
    );
    assert!(again.flow_audit().unwrap().issues.is_empty());
}

#[test]
fn partial_wall_interpolation_inherits_zero_and_only_reduces_the_request() {
    let bands = [0, 50, 30, 10].map(Speed::new);
    let rate = |d, normal| {
        slicer::WallBand::Partial(d).request(normal, bands, Speed::new(10), Speed::new(50))
    };
    assert_eq!(rate(1000, 200.), 200.);
    assert_eq!(rate(1500, 200.), 125.);
    assert_eq!(rate(2500, 200.), 40.);
    assert_eq!(rate(3500, 200.), 20.);
    assert_eq!(rate(4000, 200.), 10.);
    assert_eq!(rate(2000, 20.), 20.);
    assert_eq!(rate(4000, 5.), 5.);
}

#[test]
fn slope_changes_only_the_advancing_long_wall_rate() {
    // All six prisms have the same cross-section. Each layer shifts by a
    // different amount in X. Recover the long sides directly in print order.
    let mut previous = 201.;
    for step in [0.06, 0.13, 0.19, 0.26, 0.36, 0.48] {
        let mut ramp = Mesh::cuboid([0.; 3], [10., 15., 4.]);
        for v in &mut ramp.positions {
            v[0] += v[2] * step / 0.2;
        }
        let p = plate(ramp);
        let s = Slicer::default();
        let mut o = settings();
        o.widths.outer_um = 420;
        o.widths.inner_um = 450;
        o.bridges.nozzle_um = 400;
        o.machine.speed.wall_mm_s = Speed::new(200);
        o.machine.speed.overhang_wall_mm_s = Some(Speed::new(10));
        o.machine.speed.overhang_bands_mm_s = [0, 50, 30, 10].map(Speed::new);
        let plan = s.plan_with(&p, Default::default(), Default::default(), &Default::default(), o);
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let mut sides: Vec<_> = r
            .machine
            .print
            .segments()
            .enumerate()
            .filter(|(_, (from, m))| {
                m.kind == slicer::MoveKind::Wall { depth: 0 }
                    && m.layer == LayerId(10)
                    && from[0] == m.to[0]
                    && from[1].abs_diff(m.to[1]) > 8000
            })
            .map(|(i, (_, m))| (m.to[0], r.machine.speed[i].requested_mm_s))
            .collect();
        sides.sort_unstable_by_key(|&(x, _)| x);
        assert_eq!(sides.len(), 2);
        let [retreat, advance] = [sides[0].1, sides[1].1];
        assert_eq!(retreat, 200.);
        assert!(advance <= previous);
        match step {
            x if x < 0.1 => assert!(advance > 150.),
            x if x < 0.15 => assert!((51. ..100.).contains(&advance)),
            x if x < 0.2 => assert!((31. ..50.).contains(&advance)),
            x if x < 0.3 => assert!((11. ..30.).contains(&advance)),
            _ => assert_eq!(advance, 10.),
        }
        previous = advance;
    }
}

#[test]
fn classic_overhangs_use_nozzle_reach_before_speed_and_actual_beads_after_seams() {
    use slicer::{BeadShape, MoveKind, OptionKey};

    let s = Slicer::default();
    // At 415 µm of shift the 420 µm outer tracks still touch by 5 µm,
    // but their centre is 205 µm outside the previous slice.
    let mut p = plate(combined([
        Mesh::cuboid([0.; 3], [12., 15., 2.]),
        Mesh::cuboid([0.415, 0., 2.], [12.415, 15., 4.]),
    ]));
    let preview = |p: &Plate, o| {
        let plan = s
            .plan_with(
                p,
                Default::default(),
                Default::default(),
                &Default::default(),
                o,
            )
            .with_replay();
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        assert!(r.flow_audit().unwrap().issues.is_empty());
        r
    };
    let mut o = settings();
    o.classic = Some(Default::default());
    o.bridges.enabled = true;
    o.widths.outer_um = 420;
    o.widths.inner_um = 450;
    o.seam_gap_um = 60;
    let base = preview(&p, o);
    let b = &base.plan.branches[0];
    let layer = LayerId(10);
    let node = &b.wall_beads.as_ref().unwrap().node;
    let keys = base.plan.setting_inputs(node, layer);
    assert!(keys.bead);
    assert_eq!(
        keys.numeric,
        [
            OptionKey::InnerWidth,
            OptionKey::LayerHeight,
            OptionKey::BridgeFlow,
            OptionKey::OverhangWalls
        ]
    );
    let paths = &base.plate.objects[0].wall_beads;
    assert!(!paths[layer.0].segments.is_empty());
    assert_eq!(paths[layer.0].width_um, 450);
    assert!(
        paths
            .iter()
            .enumerate()
            .all(|(i, w)| i == 10 || w.segments.is_empty())
    );
    let verify = |r: &Report, width, area: f64| {
        let mut length = 0.;
        let mut count = 0;
        for (m, d) in r
            .machine
            .print
            .moves
            .iter()
            .zip(&r.machine.extrusion.deposits)
        {
            if let MoveKind::OverhangWall { depth, .. } = m.kind {
                assert_eq!((m.layer, depth, m.width_um), (layer, 0, width));
                assert!((d.volume_mm3 - area * d.length_mm).abs() < 1e-10);
                count += 1;
                length += d.length_mm;
            }
        }
        assert_eq!(count, r.plate.objects[0].wall_beads[layer.0].segments.len());
        assert!((14.5..14.8).contains(&length), "{length}");
    };
    let area = BeadShape::Rounded.area_mm2(450, 200).unwrap();
    verify(&base, 450, area);
    // Feed controls and placement have no effect on local bead identity.
    o.machine.speed.overhang_wall_mm_s = Some(Speed::new(10));
    o.machine.speed.overhang_bands_mm_s = [0, 50, 30, 10].map(Speed::new);
    let id = p.objects()[0].id;
    p.get_mut(id).unwrap().offset[0] += 2.;
    let slowed = preview(&p, o);
    let b = &slowed.plan.branches[0];
    for node in [
        &b.wall_bands.as_ref().unwrap().node,
        &b.wall_starts.node,
        &b.wall_beads.as_ref().unwrap().node,
        &b.order.node,
        &b.support.as_ref().unwrap().islands.node,
    ] {
        assert_eq!(slowed.run.stats(node).computed, 0, "{}", node.name);
    }
    verify(&slowed, 450, area);
    o.bridges.flow_permille = 900;
    let thin = preview(&p, o);
    verify(&thin, 409, area * 0.9);
    let b = &thin.plan.branches[0];
    assert_eq!(thin.run.stats(&b.wall_starts.node).computed, 0);
    assert!(
        thin.run
            .stats(&b.wall_beads.as_ref().unwrap().node)
            .computed
            > 0
    );
    o.bridges.thick_external = true;
    o.bridges.flow_permille = 810;
    verify(
        &preview(&p, o),
        360,
        std::f64::consts::FRAC_PI_4 * 0.36 * 0.36,
    );
    o.classic.as_mut().unwrap().detect_overhang_wall = false;
    let plain = preview(&p, o);
    assert!(plain.plan.branches[0].wall_beads.is_none());
    assert!(
        plain.plate.objects[0]
            .wall_beads
            .iter()
            .all(|w| w.segments.is_empty())
    );
}
