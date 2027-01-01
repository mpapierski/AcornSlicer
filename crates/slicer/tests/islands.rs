use mesh::{Mesh, Plate};
use slicer::{
    Action, Fill, IslandAudit, LayerId, MoveKind, Overrides, OwnSpeed, Planning, Report, Seam, Slicer, Speed,
    Strength, SupportSettings, WarningKind,
};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

#[path = "studio/prints.rs"]
#[allow(dead_code)]
mod prints;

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
        infill_overlap_percent: 15,
        ..prints::planning()
    }
}

/// With the speeds of walls of a fast printer, by how far they are over air.
fn fast() -> Planning {
    let mut o = settings();
    o.widths.outer_um = 420;
    o.widths.inner_um = 450;
    let speeds = &mut o.machine.speed;
    speeds.max_flow_milli = 40_000;
    speeds.wall_mm_s = Speed::new(200);
    speeds.inner_wall_mm_s = OwnSpeed::At(Speed::new(300));
    speeds.bridge_mm_s = Speed::new(50);
    speeds.overhang_wall_mm_s = Some(Speed::new(10));
    speeds.overhang_bands_mm_s = [0, 50, 30, 10].map(Speed::new);
    o
}

fn run_with(s: &Slicer, p: &Plate, o: Planning) -> Report {
    let plan = s.plan_with(p, Default::default(), Default::default(), &Default::default(), o);
    let r = s.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
    assert!(r.plan.branches.iter().all(|b| b.is_native()));
    assert!(r.flow_audit().unwrap().issues.is_empty());
    r
}

fn run(p: &Plate) -> Report {
    run_with(&Slicer::default(), p, settings())
}

fn audit(r: &Report, layer: usize) -> &IslandAudit {
    let support = r.plan.branches[0].support.as_ref().unwrap();
    r.run.layer_output(&support.islands, LayerId(layer)).unwrap()
}

fn kinds(r: &Report) -> Vec<WarningKind> {
    r.machine.validation.warnings.iter().map(|w| w.kind).collect()
}

/// Names of the stages that ran.
fn ran(r: &Report) -> BTreeSet<&'static str> {
    r.run.events.values().filter(|e| e.action != Action::Reused).map(|e| e.node.name).collect()
}

fn column() -> Mesh {
    Mesh::cuboid([0.; 3], [12., 12., 5.])
}

#[test]
fn same_stl_cannot_hide_a_lost_shell_or_a_detached_group() {
    assert_eq!(kinds(&run(&plate(column()))), []);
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
        assert!(!expected.permits_export());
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

    let mut mesh = column();
    mesh.push_triangle([f32::NAN; 3], [1., 2., 3.], [4., 5., 6.]);
    let r = run(&plate(mesh));
    let w = &r.machine.validation.warnings[0];
    assert_eq!((w.kind, w.occurrences), (WarningKind::InvalidSurface, 1));

    // The lower part has no section, so that the print begins at 2 mm.
    let flat = Mesh::cuboid([0.; 3], [12., 12., 0.06]);
    let r = run(&plate(combined([flat, Mesh::cuboid([0., 0., 2.], [12., 12., 4.])])));
    let warnings: Vec<_> = r.machine.validation.warnings.iter().map(|w| (w.kind, w.first_layer)).collect();
    let detached = (WarningKind::DetachedIsland, Some(LayerId(10)));
    assert_eq!(warnings, [(WarningKind::UnslicedShell, None), detached]);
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
    assert_eq!(audit(&r, 10).details.len(), 1);
    let warning = &r.machine.validation.warnings[0];
    assert_eq!(
        (warning.kind, warning.first_layer),
        (WarningKind::MissingIsland, Some(LayerId(10)))
    );
}

/// A block, and a plate on it that reaches out.
fn extension(reach: f32, pillar: bool) -> Mesh {
    let mut boxes = vec![
        Mesh::cuboid([0.; 3], [8., 8., 2.]),
        Mesh::cuboid([0., 0., 2.], [8. + reach, 8., 3.]),
    ];
    if pillar {
        boxes.push(Mesh::cuboid([reach, 0., 0.], [8. + reach, 8., 2.]));
    }
    combined(boxes)
}

#[test]
fn one_sided_extension_and_two_pillar_span_have_different_support() {
    for pillar in [true, false] {
        let r = run(&plate(extension(13., pillar)));
        let a = audit(&r, 10);
        assert_eq!(a.groups, 1);
        assert!(a.detached.is_empty());
        if pillar {
            assert!(a.max_reach_um < 10);
            // Walls and lines cross the 5 mm between the pillars, and reach the edge of each with
            // half their width.
            assert_eq!(a.free_wall_um, 5000 - 450);
            assert!((4500..=5000).contains(&a.free_line_um), "{}", a.free_line_um);
            assert!(r.machine.validation.warnings.is_empty());
        } else {
            assert_eq!(a.max_reach_um, 13000);
            // The outer wall leads out from the edge, along the end and back.
            assert_eq!(a.free_wall_um, 2 * (13_000 - 450) + 8000 - 450);
            assert!((11_000..13_000).contains(&a.free_line_um), "{}", a.free_line_um);
            assert_eq!(r.machine.validation.warnings[0].kind, WarningKind::Cantilever);
        }
    }
}

/// Lines of a bridge that end in the air are a warning. Studio prints them too, for example between
/// the sparse lines under a roof, so that the export goes on.
#[test]
fn bridges_need_something_below_both_ends() {
    let s = Slicer::default();
    let shelf = prints::plate_with("shelf", include_bytes!("studio/shelf.stl"));
    let of_profile = |p: &Plate| {
        let planning = Planning { support_check: Some(Default::default()), ..prints::x1_carbon() };
        let strength = Strength { infill_degrees: 45, ..prints::standard() };
        let plan = prints::plan_for_x1_carbon(&s, p, strength, 0.2, planning);
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    for (r, expected) in [
        (run(&plate(extension(13., true))), &[][..]),
        (run(&plate(prints::table())), &[]),
        (of_profile(&plate(prints::table())), &[]),
        (of_profile(&shelf), &[WarningKind::UnsupportedBridge]),
    ] {
        assert_eq!(kinds(&r), expected);
        assert!(expected.iter().all(|kind| kind.permits_export()));
        let landings = r.run.output(&r.plan.landings).unwrap();
        let lines = r.machine.print.moves.iter().enumerate();
        let bridge = |kind| matches!(kind, MoveKind::Line(Fill::Bridge | Fill::InternalBridge));
        let lines: BTreeSet<_> = lines.filter(|(_, m)| bridge(m.kind)).map(|(i, _)| i).collect();
        assert!(!lines.is_empty());
        assert_eq!(landings.checked, lines.len());
        assert!(landings.unsupported_moves.iter().all(|i| lines.contains(i)));
        assert_eq!(landings.unsupported_moves.is_empty(), expected.is_empty());
    }
}

#[test]
fn support_reuses_local_geometry_and_rechecks_only_affected_parts() {
    let s = Slicer::default();
    let mut p = plate(extension(13., false));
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
    let cantilevers = |r: &Report| kinds(r).iter().filter(|&&kind| kind == WarningKind::Cantilever).count();
    let r = preview(&p, settings(), Default::default());
    assert_eq!(cantilevers(&r), 2);
    assert!(computed(&r, 0) + computed(&r, 1) > 0);
    let mut options = settings();
    options.support_check = Some(SupportSettings {
        max_cantilever_um: 13000,
        ..Default::default()
    });
    let r = preview(&p, options, Default::default());
    assert_eq!(cantilevers(&r), 0);
    assert_eq!(computed(&r, 0) + computed(&r, 1), 0);
    assert_eq!(r.run.stats(&r.plan.validation.node).computed, 1);
    p.get_mut(a).unwrap().offset[0] += 1.;
    options.machine.speed.wall_mm_s = Speed::new(50);
    let r = preview(&p, options, Default::default());
    assert_eq!(computed(&r, 0) + computed(&r, 1), 0);
    let walls = Overrides { walls: Some(3), ..Default::default() };
    let r = preview(&p, options, [(a, walls)].into());
    assert!(computed(&r, 0) > 0);
    assert_eq!(computed(&r, 1), 0);
    let r = preview(&p, options, Default::default());
    assert_eq!(computed(&r, 0) + computed(&r, 1), 0);
}

/// The length and the speeds of each wall on a layer that hangs free.
fn free(r: &Report, layer: usize) -> Vec<(f64, f64)> {
    let moves = r.machine.print.moves.iter().enumerate();
    let hangs = |m: &slicer::Move| matches!(m.kind, MoveKind::OverhangWall { .. });
    let of = moves.filter(|(_, m)| m.layer == LayerId(layer) && hangs(m));
    of.map(|(i, _)| (r.machine.extrusion.deposits[i].length_mm, r.machine.speed[i].actual_mm_s)).collect()
}

#[test]
fn overhang_speed_uses_direct_contact_and_reuses_geometry_across_feed_changes() {
    // All the deposits in this ring are connected to one another. Only the outer wall of the side
    // that leans out by 0.6 mm on each layer has nothing below.
    let mut ramp = Mesh::cuboid([0.; 3], [7., 8., 4.]);
    for v in &mut ramp.positions {
        v[0] += 3. * v[2];
    }
    let mut p = plate(ramp);
    let id = p.objects()[0].id;
    let s = Slicer::default();
    let preview = |plate: &Plate, limit, seam| {
        let mut o = Planning { seam, ..settings() };
        o.machine.speed.overhang_wall_mm_s = Some(Speed::new(limit));
        run_with(&s, plate, o)
    };
    // The wall is 0.225 mm inside, and free from half a nozzle beyond the layer below.
    let length = 8. - 2. * 0.225 + 2. * (0.6 - 0.225 - 0.2);
    let free_mm = |r: &Report, layer| free(r, layer).iter().map(|wall| wall.0).sum::<f64>();
    let r = preview(&p, 10, Seam::Rear);
    assert_eq!(free(&r, 0), []);
    for layer in 1..20 {
        assert!((free_mm(&r, layer) - length).abs() < 0.01);
        // Studio takes a straight piece for a bridge. Here that is the end of the free wall, beyond
        // the corner where its outline begins.
        assert!(free(&r, layer).iter().all(|&wall| wall.1 == 10. || (wall.0 < 0.2 && wall.1 == 25.)));
    }
    // The check also looks at walls that are partly over the layer below.
    assert!(r.flow_audit().unwrap().overhang_walls > (1..20).map(|layer| free(&r, layer).len()).sum());

    let slower = preview(&p, 8, Seam::Rear);
    for geometry in ["Contours", "Classic walls", "Check islands", "Print order", "Extrusion"] {
        assert!(!ran(&slower).contains(geometry), "{geometry}");
    }
    assert_eq!(slower.machine.print.fingerprint(), r.machine.print.fingerprint());
    for (i, m) in r.machine.print.moves.iter().enumerate() {
        let [now, before] = [&slower, &r].map(|r| r.machine.speed[i].actual_mm_s);
        let hangs = matches!(m.kind, MoveKind::OverhangWall { .. }) && before == 10.;
        assert_eq!(now, if hangs { 8. } else { before });
    }

    p.get_mut(id).unwrap().offset[0] += 1.235;
    p.duplicate(id).unwrap();
    let other = preview(&p, 10, Seam::Aligned);
    assert!((1..20).all(|layer| (free_mm(&other, layer) - 2. * length).abs() < 0.02));
}

#[test]
fn straight_wall_gaps_keep_their_landings() {
    let p = plate(combined([
        Mesh::cuboid([0.; 3], [12., 15., 3.]),
        Mesh::cuboid([22., 0., 0.], [34., 15., 3.]),
        Mesh::cuboid([0., 0., 3.], [34., 15., 5.]),
    ]));
    let s = Slicer::default();
    let r = run_with(&s, &p, fast());
    for layer in 0..25 {
        // Two walls on both sides, free from half a nozzle beyond the blocks.
        let spans = free(&r, layer);
        assert_eq!(spans.len(), if layer == 15 { 4 } else { 0 });
        assert!(spans.iter().all(|&(length, speed)| (length - 9.6).abs() < 0.01 && speed == 50.));
    }
    let mut o = fast();
    o.machine.speed.bridge_mm_s = Speed::new(35);
    o.machine.speed.overhang_bands_mm_s = [0, 20, 15, 10].map(Speed::new);
    let slower = run_with(&s, &p, o);
    assert!(!ran(&slower).contains("Classic walls") && !ran(&slower).contains("Print order"));
    assert_eq!(free(&slower, 15).iter().map(|span| span.1).collect::<Vec<_>>(), [35.; 4]);
    // Next to both ends of a span is a piece that is partly over the block, with the speed of its
    // band. Elsewhere the walls do not change.
    let mut partly = 0;
    for (i, m) in r.machine.print.moves.iter().enumerate().filter(|(_, m)| m.kind.is_wall()) {
        let [now, before] = [&slower, &r].map(|r| r.machine.speed[i].actual_mm_s);
        let normal = if m.kind == (MoveKind::Wall { depth: 0 }) { 200. } else { 300. };
        if m.layer.0 == 15 && matches!(m.kind, MoveKind::Wall { .. }) && before < normal {
            assert!(before <= 50. && now <= 20.);
            partly += 1;
        } else if matches!(m.kind, MoveKind::Wall { .. }) {
            assert_eq!([now, before], [normal; 2]);
        }
    }
    assert_eq!(partly, 8);
}

/// Studio grades a wall by how much of it hangs over, from a tenth of the line to half a nozzle
/// beyond its middle.
#[test]
fn slope_changes_only_the_advancing_long_wall_rate() {
    // The middle of a wall that is 420 µm wide is 210 µm inside of its edge, and the grades begin
    // a tenth of the way from there to 200 µm outside: at a shift of 41 µm, and end at 410 µm.
    // The degrees 0 to 5 are at 0, 10, 25, 50, 75 and 100 % of that, rounded down to tenths.
    // Degree 1 has the speed of the wall, as its band is zero, 2 to 4 have 50, 30 and 10 mm/s, and
    // speeds are linear between them.
    for (step, expected) in [
        (0.06, 200.),              // 5 %, degree 0.5
        (0.13, 200. - 0.9 * 150.), // 24 %, degree 1.9
        (0.19, 50. - 0.6 * 20.),   // 40 %, degree 2.6
        (0.26, 30. - 0.3 * 20.),   // 59 %, degree 3.3
        (0.36, 10.),               // 86 %, degree 4.4
        (0.48, 10.),               // free
    ] {
        // All six prisms have the same cross-section. Each layer shifts by a
        // different amount in X. Recover the long sides directly in print order.
        let mut ramp = Mesh::cuboid([0.; 3], [10., 15., 4.]);
        for v in &mut ramp.positions {
            v[0] += v[2] * step / 0.2;
        }
        let r = run_with(&Slicer::default(), &plate(ramp), fast());
        let outer =
            |kind| matches!(kind, MoveKind::Wall { depth: 0 } | MoveKind::OverhangWall { depth: 0, .. });
        let mut sides: Vec<_> = r
            .machine
            .print
            .segments()
            .enumerate()
            .filter(|(_, (from, m))| {
                outer(m.kind)
                    && m.layer == LayerId(10)
                    && from[0].abs_diff(m.to[0]) <= 1
                    && from[1].abs_diff(m.to[1]) > 8000
            })
            .map(|(i, (_, m))| (m.to[0], r.machine.speed[i].actual_mm_s))
            .collect();
        sides.sort_unstable_by_key(|&(x, _)| x);
        assert_eq!(sides.len(), 2);
        let [retreat, advance] = [sides[0].1, sides[1].1];
        assert_eq!(retreat, 200.);
        assert!((advance - expected).abs() < 1e-3, "{advance} for {step}");
    }
}

#[test]
fn classic_overhangs_use_nozzle_reach_before_speed_and_their_own_flow() {
    // At 415 µm of shift the 420 µm outer tracks still touch by 5 µm,
    // but their centre is 205 µm outside the previous slice.
    let p = plate(combined([
        Mesh::cuboid([0.; 3], [12., 15., 2.]),
        Mesh::cuboid([0.415, 0., 2.], [12.415, 15., 4.]),
    ]));
    let s = Slicer::default();
    // A line has round sides, and its corners are missing from the rectangle.
    let corners = 0.2 * (1. - std::f64::consts::FRAC_PI_4);
    let area = 0.2 * (0.45 - corners);
    for (thick, flow_permille, width, area) in [
        // As wide as inner walls.
        (false, 1000, 0.45, area),
        (false, 900, area * 0.9 / 0.2 + corners, area * 0.9),
        // A thread of the nozzle's 0.4 mm, times the root of the flow.
        (true, 810, 0.36, std::f64::consts::FRAC_PI_4 * 0.36 * 0.36),
    ] {
        let mut o = Planning { seam_gap_um: 60, ..fast() };
        o.bridges.thick_external = thick;
        o.bridges.flow_permille = flow_permille;
        let r = run_with(&s, &p, o);
        let mut length = 0.;
        for (m, d) in r.machine.print.moves.iter().zip(&r.machine.extrusion.deposits) {
            if let MoveKind::OverhangWall { depth, .. } = m.kind {
                assert_eq!((m.layer, depth), (LayerId(10), 0));
                assert_eq!(m.width_um, (width * 1000.).round() as i64);
                // Studio's points are 10 nm from each other, and the lengths here are rounded.
                assert!((d.volume_mm3 / area - d.length_mm).abs() < 5e-5);
                length += d.length_mm;
            }
        }
        // The long side, with 5 µm at both ends and maybe a seam in it.
        assert!((14.5..14.6).contains(&length), "{length}");
    }
}
