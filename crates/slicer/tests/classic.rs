//! Studio Classic residual geometry, projected through the real layer graph.
use mesh::{Mesh, Plate};
use slicer::{
    BeadShape, ClassicSettings, Density, Fill, LayerId, LineWidths, LocalPath, MoveKind, OptionKey,
    Planning, Report, Slicer, Strength,
};
use std::sync::atomic::AtomicBool;

fn settings() -> Planning {
    Planning {
        classic: Some(ClassicSettings::default()),
        bead_shape: BeadShape::Rounded,
        widths: LineWidths {
            outer_um: 420,
            inner_um: 450,
            solid_um: 420,
            ..Default::default()
        },
        infill_overlap_percent: 15,
        seam_gap_um: 60,
        ..Default::default()
    }
}

fn slice(s: &Slicer, plate: &Plate, options: Planning, density: u8) -> Report {
    let strength = Strength {
        density: Density::new(density).unwrap(),
        ..Default::default()
    };
    let plan = s.plan_with(
        plate,
        Default::default(),
        strength,
        &Default::default(),
        options,
    );
    let r = s
        .slice(plan.with_replay(), &AtomicBool::new(false))
        .unwrap();
    assert_eq!(r.checks().unwrap().errors(), 0);
    r
}

fn block(width: f32, length: f32) -> Plate {
    let mut plate = Plate::default();
    plate
        .add("bar", Mesh::cuboid([0.; 3], [length, width, 2.]))
        .unwrap();
    plate
}

fn chimney(width: f32) -> Plate {
    let mut m = Mesh::new();
    let point = |i: usize, r: f32, z| {
        let a = std::f32::consts::TAU * (i % 64) as f32 / 64.;
        [r * a.cos(), r * a.sin(), z]
    };
    for i in 0..64 {
        for ((r, z), (s, t)) in [
            ((5., 0.), (5., 2.)),
            ((5., 2.), (5. - width, 2.)),
            ((5. - width, 2.), (5. - width, 0.)),
            ((5. - width, 0.), (5., 0.)),
        ] {
            let (a, b, c, d) = (
                point(i, r, z),
                point(i + 1, r, z),
                point(i + 1, s, t),
                point(i, s, t),
            );
            m.push_triangle(a, b, c);
            m.push_triangle(a, c, d);
        }
    }
    let mut p = Plate::default();
    p.add("tube", m).unwrap();
    p
}

#[test]
fn opposing_wall_pairs_collapse_and_the_trial_only_finds_residual_space() {
    for (width, loops, gaps) in [(1.4, 2, 1), (1.6, 4, 0), (2., 4, 1)] {
        let r = slice(&Slicer::default(), &chimney(width), settings(), 15);
        let b = &r.plan.branches[0];
        let g = b.gap_fill.as_ref().unwrap();
        let id = LayerId(4);
        let part = &r.plate.objects[0];
        assert_eq!(part.walls[4].loops.len(), loops, "{width}");
        let raw = r.run.layer_output(&g.paths, id).unwrap();
        assert_eq!(raw.paths.len(), gaps, "{width}");
        assert_eq!(part.gap_paths[4].paths.len(), gaps);
        assert!(r.run.layer_output(&b.interior, id).unwrap().is_empty());
        if let Some(p) = raw.paths.first() {
            assert_eq!(p.points[0], *p.points.last().unwrap());
            let cut = &part.gap_paths[4].paths[0];
            assert!((p.length_um() - cut.length_um() - 60.).abs() < 2.);
            for ([a, b], w) in cut.segments() {
                assert_ne!(a, b);
                let radius = (a[0] as f64).hypot(a[1] as f64);
                let inner = 5000. - f64::from(width) * 1000.;
                assert!(radius - w as f64 / 2. > inner + 350. && radius + w as f64 / 2. < 4650.);
            }
            assert!(part.connected_infill[4].chains.is_empty());
            assert!(part.solid_paths[4].paths.is_empty());
            let deposited: Vec<_> = r
                .machine
                .print
                .moves
                .iter()
                .enumerate()
                .filter(|(_, m)| m.layer == id && m.kind == MoveKind::Line(Fill::Gap))
                .collect();
            assert_eq!(deposited.len(), cut.widths_um.len());
            for (step, (i, m)) in deposited.iter().enumerate() {
                assert_eq!(*i, deposited[0].0 + step, "unexpected transfer inside ring");
                let line = r.gcode.line(r.gcode.line_for_move(*i).unwrap()).unwrap();
                assert!(
                    line.starts_with("G1 ")
                        && line.split_whitespace().any(|w| w
                            .strip_prefix('E')
                            .and_then(|e| e.parse::<f64>().ok())
                            .is_some_and(|e| e > 0.))
                );
                assert!(m.width_um >= 200);
            }
        }
    }
}

#[test]
fn small_loops_and_optional_single_tracks_are_distinct_from_gap_fill() {
    let s = Slicer::default();
    let mut options = settings();
    options.machine.speed.gap_mm_s = 0;
    let narrow = slice(&s, &block(0.55, 5.), options, 15);
    let wide = slice(&s, &block(0.55, 20.), options, 15);
    for (r, w) in [(&narrow, 379), (&wide, 420)] {
        let p = &r.plate.objects[0];
        assert_eq!(p.walls[1].loops.len(), 1);
        assert_eq!(p.walls[1].loops[0].width_um, w);
        assert!(p.gap_paths[1].paths.is_empty());
    }
    let thin = block(0.3, 8.);
    let off = slice(&s, &thin, options, 15);
    assert!(off.plate.objects[0].gap_paths[1].paths.is_empty());
    options.classic = Some(ClassicSettings {
        detect_thin_wall: true,
        filter_out_gap_fill_um: 9000,
    });
    let on = slice(&s, &thin, options, 15);
    let p = &on.plate.objects[0];
    assert!(p.walls[1].loops.is_empty());
    let paths = &p.gap_paths[1].paths;
    assert_eq!(paths.len(), 1);
    assert!(paths[0].thin_wall);
    assert_eq!(paths[0].widths_um, [343]);
    assert_eq!(paths[0].length_um(), 8000.);
    assert!(
        on.machine
            .print
            .moves
            .iter()
            .any(|m| m.kind == MoveKind::Line(Fill::ThinWall))
    );
    assert!(
        slice(&s, &block(0.1, 8.), options, 15).plate.objects[0].gap_paths[1]
            .paths
            .is_empty()
    );
}

#[test]
fn studio_ribs_keep_narrow_loops_thin_lines_and_perimeter_gaps_distinct() {
    // Bambu Studio 02.09.02.62, X1C 0.4 mm Standard, layer 12.
    // Compare each island independently of visit order and line direction.
    let mut mesh = Mesh::cuboid([-12., -14., 0.], [12., 14., 1.2]);
    let ribs = [
        (8., 0.3),
        (5., 0.55),
        (20., 0.55),
        (20., 1.4),
        (20., 1.6),
        (20., 2.),
    ];
    for (i, (length, width)) in ribs.into_iter().enumerate() {
        let y = (i as f32 - 2.5) * 4.5;
        let rib = Mesh::cuboid(
            [-length / 2., y - width / 2., 1.2],
            [length / 2., y + width / 2., 4.2],
        );
        mesh.positions.extend(rib.positions);
        mesh.normals.extend(rib.normals);
    }
    let mut plate = Plate::default();
    plate.add("ribs", mesh).unwrap();
    let slicer = Slicer::default();
    for detect in [false, true] {
        let mut options = settings();
        options.classic.as_mut().unwrap().detect_thin_wall = detect;
        let r = slice(&slicer, &plate, options, 15);
        let object = &r.plate.objects[0];
        let loops = &object.walls[11].loops;
        assert_eq!(loops.len(), if detect { 5 } else { 7 });
        if !detect {
            assert_eq!(loops.iter().filter(|w| w.width_um == 379).count(), 1);
        }
        let mut paths: Vec<_> = object.gap_paths[11].paths.iter().collect();
        paths.sort_by_key(|p| p.points[0][1]);
        let expected = [
            (true, -11250, 4000, 343),
            (true, -6750, 2500, 593),
            (true, -2250, 10000, 593),
            (false, 2250, 9594, 631),
            (false, 11250, 9194, 432),
        ];
        let expected = if detect {
            &expected[..]
        } else {
            &expected[3..]
        };
        assert_eq!(paths.len(), expected.len());
        for (path, &(thin, y, half, width)) in paths.iter().zip(expected) {
            assert_eq!(path.thin_wall, thin);
            assert_eq!(path.widths_um, [width]);
            let [a, b] = path.points[..] else {
                panic!("expected one straight track")
            };
            assert_eq!(a[0], -b[0]);
            assert!(a[0].abs().abs_diff(half) <= 1);
            assert!(a[1].abs_diff(y) <= 1 && b[1].abs_diff(y) <= 1);
        }
    }
}

#[test]
fn density_filters_and_rates_read_only_the_required_artifacts() {
    let s = Slicer::default();
    let mut plate = block(2., 20.);
    let mut p = settings();
    let first = slice(&s, &plate, p, 15);
    let b = &first.plan.branches[0];
    let g = b.gap_fill.as_ref().unwrap();
    let id = LayerId(1);
    let axis = first.run.layer_output(&g.axes, id).unwrap();
    assert_eq!(axis.paths.len(), 1);
    assert_eq!(axis.paths[0].widths_um, [432]);
    assert!(!first.run.layer_output(&g.coverage, id).unwrap().is_empty());
    assert!(
        first
            .plan
            .setting_inputs(&g.areas.node, id)
            .numeric
            .contains(&OptionKey::Infill)
    );
    assert!(
        !first
            .plan
            .setting_inputs(&g.axes.node, id)
            .numeric
            .contains(&OptionKey::GapSpeed)
    );
    let reused = |r: &Report| {
        let b = &r.plan.branches[0];
        let g = b.gap_fill.as_ref().unwrap();
        for n in [
            &b.perimeters.node,
            &g.areas.node,
            &g.axes.node,
            &g.paths.node,
            &g.coverage.node,
            &b.gap_paths.node,
            &b.order.node,
        ] {
            assert_eq!(r.run.stats(n).computed, 0, "{}", n.name);
        }
    };
    p.machine.speed.gap_mm_s = 31;
    let slower = slice(&s, &plate, p, 15);
    reused(&slower);
    assert_ne!(first.gcode.fingerprint(), slower.gcode.fingerprint());
    let key = plate.objects()[0].id;
    plate.get_mut(key).unwrap().offset[0] += 10.;
    reused(&slice(&s, &plate, p, 40));
    let hollow = slice(&s, &plate, p, 0);
    let b = &hollow.plan.branches[0];
    assert_eq!(hollow.run.stats(&b.perimeters.node).computed, 0);
    assert!(hollow.plate.objects[0].gap_paths[1].paths.is_empty());
    assert_eq!(
        slice(&s, &block(1.4, 20.), p, 0).plate.objects[0].gap_paths[1]
            .paths
            .len(),
        1
    );
    p.classic.as_mut().unwrap().filter_out_gap_fill_um = 25000;
    let filtered = slice(&s, &plate, p, 15);
    let b = &filtered.plan.branches[0];
    let g = b.gap_fill.as_ref().unwrap();
    assert_eq!(filtered.run.stats(&g.axes.node).computed, 0);
    assert!(
        filtered
            .run
            .layer_output(&g.coverage, id)
            .unwrap()
            .is_empty()
    );
    assert!(
        !filtered
            .run
            .layer_output(&b.interior, id)
            .unwrap()
            .is_empty()
    );
    assert!(
        !filtered.plate.objects[0].order[1]
            .iter()
            .any(|path| matches!(
                path,
                LocalPath::Line {
                    fill: Fill::Gap,
                    ..
                }
            ))
    );
    p.classic.as_mut().unwrap().filter_out_gap_fill_um = 0;
    reused(&slice(&s, &plate, p, 15));
    let cold = slice(&Slicer::default(), &plate, p, 15);
    assert_eq!(
        cold.plate.objects[0].gap_paths.fingerprint(),
        first.plate.objects[0].gap_paths.fingerprint()
    );
}

#[test]
fn tapered_gap_keeps_width_changes_in_order_even_when_routed_backwards() {
    let mut m = Mesh::cuboid([0.; 3], [12., 1.15, 2.]);
    for p in &mut m.positions {
        if p[0] > 0. && p[1] > 0. {
            p[1] = 1.43;
        }
    }
    let mut plate = Plate::default();
    plate.add("taper", m).unwrap();
    let r = slice(&Slicer::default(), &plate, settings(), 15);
    let p = &r.plate.objects[0];
    let path = &p.gap_paths[1].paths[0];
    let (&lo, &hi) = (
        path.widths_um.iter().min().unwrap(),
        path.widths_um.iter().max().unwrap(),
    );
    assert!(lo > 300 && hi - lo > 160 && hi < 700);
    let mut pieces = vec![];
    p.for_each_segment(
        LayerId(1),
        &[LocalPath::Line {
            fill: Fill::Gap,
            index: 0,
            reverse: true,
        }],
        |a, b, kind, width| {
            assert_eq!(kind, MoveKind::Line(Fill::Gap));
            pieces.push(([b, a], width));
        },
    );
    assert!(pieces.into_iter().eq(path.segments().rev()));
}

#[test]
fn length_filter_is_local_to_one_instance_and_undo_reuses_the_original() {
    let s = Slicer::default();
    let mut plate = block(2., 20.);
    let original = plate.objects()[0].id;
    let copy = plate.duplicate(original).unwrap();
    let preview = |o| {
        s.slice(
            s.plan_with(
                &plate,
                Default::default(),
                Default::default(),
                &o,
                settings(),
            ),
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    let base = preview(Default::default());
    let filtered = preview(
        [(
            copy,
            slicer::Overrides {
                filter_out_gap_fill_um: Some(25000),
                ..Default::default()
            },
        )]
        .into(),
    );
    for b in &filtered.plan.branches {
        let g = b.gap_fill.as_ref().unwrap();
        assert_eq!(filtered.run.stats(&b.perimeters.node).computed, 0);
        assert_eq!(filtered.run.stats(&g.axes.node).computed, 0);
        assert_eq!(filtered.run.stats(&g.paths.node).computed > 0, b.id == copy);
        assert_eq!(filtered.run.stats(&b.order.node).computed > 0, b.id == copy);
        assert_eq!(
            filtered
                .run
                .layer_output(&b.gap_paths, LayerId(1))
                .unwrap()
                .paths
                .is_empty(),
            b.id == copy
        );
    }
    let undo = preview(Default::default());
    assert_eq!(undo.gcode.fingerprint(), base.gcode.fingerprint());
    assert!(undo.run.stage_stats().all(|stat| stat.computed == 0));
}

#[test]
fn seam_edit_leaves_coverage_and_fill_unchanged() {
    let s = Slicer::default();
    let mut p = settings();
    let plate = chimney(2.);
    let before = slice(&s, &plate, p, 15);
    p.seam_gap_um = 0;
    let r = slice(&s, &plate, p, 15);
    let b = &r.plan.branches[0];
    let g = b.gap_fill.as_ref().unwrap();
    for n in [
        &g.areas.node,
        &g.axes.node,
        &g.coverage.node,
        &b.interior.node,
    ] {
        assert_eq!(r.run.stats(n).computed, 0);
    }
    let after = &r.plate.objects[0].gap_paths[1].paths[0];
    assert_eq!(after.points.first(), after.points.last());
    assert!(after.length_um() > before.plate.objects[0].gap_paths[1].paths[0].length_um());
}

#[test]
fn narrow_gaps_use_positive_spacing_and_leave_fixed_width_validation_intact() {
    let mut p = settings();
    let s = Slicer::default();
    let plate = block(0.92, 12.);
    p.machine.speed.gap_mm_s = 47;
    let r = slice(&s, &plate, p, 15);
    let (i, m) = r
        .machine
        .print
        .moves
        .iter()
        .enumerate()
        .find(|(_, m)| m.layer.0 == 1 && m.kind == MoveKind::Line(Fill::Gap))
        .unwrap();
    assert!(m.width_um < i64::from(m.height_um));
    assert!(
        BeadShape::Rounded
            .area_mm2(m.width_um, m.height_um)
            .is_err()
    );
    let pitch = m.width_um as f64 - f64::from(m.height_um) * (1. - std::f64::consts::FRAC_PI_4);
    let d = &r.machine.extrusion.deposits[i];
    assert!(pitch > 0.);
    assert!((d.volume_mm3 - pitch * f64::from(m.height_um) * d.length_mm / 1e6).abs() < 1e-10);
    assert_eq!(r.machine.speed[i].requested_mm_s, 47);
    assert_eq!(r.layers[1].gap_paths, 1);
    p.machine.speed.gap_mm_s = 0;
    let off = slice(&s, &plate, p, 15);
    let b = &off.plan.branches[0];
    assert_eq!(off.run.stats(&b.perimeters.node).computed, 0);
    assert!(
        off.machine
            .print
            .moves
            .iter()
            .all(|m| m.kind != MoveKind::Line(Fill::Gap))
    );
    assert_eq!(off.layers[1].gap_paths, 0);
}

#[test]
fn first_layer_and_final_wall_count_affect_only_their_own_offsets() {
    let s = Slicer::default();
    let mut p = settings();
    let plate = block(1.2, 12.);
    let preview = |p, walls| {
        let plan = s.plan_with(
            &plate,
            Default::default(),
            Strength {
                walls,
                ..Default::default()
            },
            &Default::default(),
            p,
        );
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    assert!(preview(p, 0).plan.branches[0].gap_fill.is_none());
    let one = preview(p, 1);
    assert_eq!(one.layers[1].gap_paths, 1);
    p.widths.first_um = Some(500);
    let bed = preview(p, 1);
    let b = &bed.plan.branches[0];
    let g = b.gap_fill.as_ref().unwrap();
    assert_eq!(bed.run.stats(&g.axes.node).computed, 1);
    assert_eq!(
        bed.plate.objects[0].gap_paths[1].fingerprint(),
        one.plate.objects[0].gap_paths[1].fingerprint()
    );
    assert_ne!(
        bed.plate.objects[0].gap_paths[0].fingerprint(),
        one.plate.objects[0].gap_paths[0].fingerprint()
    );
    p.widths.inner_um = 480;
    let edited = preview(p, 1);
    let b = &edited.plan.branches[0];
    assert_eq!(edited.run.stats(&b.perimeters.node).computed, 0);
    assert_eq!(
        edited
            .run
            .stats(&b.gap_fill.as_ref().unwrap().areas.node)
            .computed,
        1
    );
}
