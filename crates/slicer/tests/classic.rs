//! Studio Classic residual geometry, projected through the real layer graph.
use mesh::{Mesh, Plate};
use slicer::{
    BeadShape, ClassicSettings, Density, Fill, LayerId, LineWidths, LocalPath, MoveKind, OptionKey,
    Planning, Report, Slicer, Speed, Strength,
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

fn centered_settings() -> Planning {
    let mut options = settings();
    options.slice_closing_radius_um = 49;
    options.wall_resolution.max_deviation_um = 12;
    options.section_xy = slicer::SectionXY::Centered;
    options.seam = slicer::Seam::Aligned;
    options
}

fn shifted_box(shift: f32, half_width: f32) -> Plate {
    let mut plate = Plate::new([256., 256.]);
    let mut mesh = Mesh::cuboid([-half_width, -5.00025, 0.], [half_width, 5.00025, 2.]);
    mesh.translate([shift, -shift, 0.]);
    plate.add("shifted box", mesh).unwrap();
    plate
}

#[test]
fn centered_xy_preserves_translated_source_and_reuses_local_geometry_on_placement() {
    let slicer = Slicer::default();
    let options = centered_settings();
    let make = |shift| shifted_box(shift, 1.00025);
    let world = |r: &Report| {
        let o = &r.plate.objects[0];
        let [dx, dy] = o.offset_um();
        let branch = &r.plan.branches[0];
        let cut = r.run.layer_output(&branch.regions, LayerId(3)).unwrap();
        let project = |p: &[[i64; 2]]| p.iter().map(|&[x, y]| [x + dx, y + dy]).collect::<Vec<_>>();
        (project(&cut[0]), project(&o.walls[3].loops[0].points))
    };
    let expected = world(&slice(&slicer, &make(0.), options, 15));
    assert_eq!(
        expected.0,
        vec![
            [127000, 123000],
            [129000, 123000],
            [129000, 133000],
            [127000, 133000]
        ]
    );
    for shift in [-0.0015, -0.0005, 0.0005, 0.0015] {
        let mut plate = make(shift);
        let first = slice(&slicer, &plate, options, 15);
        assert_eq!(world(&first), expected);
        let id = plate.objects()[0].id;
        plate.get_mut(id).unwrap().offset[0] += 3.125;
        let moved = slice(&slicer, &plate, options, 15);
        let b = &moved.plan.branches[0];
        for node in [
            b.slice_closing.as_ref().unwrap(),
            &b.regions.node,
            &b.perimeters.node,
            &b.seams.as_ref().unwrap().scores.node,
        ] {
            let stats = moved.run.stats(node);
            assert_eq!(stats.computed, 0, "{}", node.name);
            assert!(stats.reused > 0, "{} {stats:?}", node.name);
        }
        let mut translated = expected.clone();
        for p in translated.0.iter_mut().chain(&mut translated.1) {
            p[0] += 3125;
        }
        assert_eq!(world(&moved), translated);
        let before = first.run.output(&first.plan.deposits).unwrap();
        let after = moved.run.output(&moved.plan.deposits).unwrap();
        assert_eq!(before.deposits.len(), after.deposits.len());
        assert!(!before.deposits.is_empty());
        for (mut original, actual) in before.deposits.iter().copied().zip(&after.deposits) {
            original.to[0] += 3125;
            assert_eq!(original, *actual);
        }
    }
}

#[test]
fn centered_xy_keeps_the_size_on_the_native_grid() {
    // Both sides are exact half-cell ties of the micrometre projection. Studio
    // truncates the centre of the object to a tick of its own grid.
    let s = Slicer::default();
    for shift in [0., 2., -2., 1.3, -1.3] {
        let plate = shifted_box(shift, 1.0005);
        let r = slice(&s, &plate, centered_settings(), 15);
        let placed = &r.plate.objects[0];
        let source = &r.run.output(&r.plan.placements).unwrap()[0];
        let [x, y, _] = plate.objects()[0].offset;
        assert_eq!(source.source_offset(), [x, y]);
        assert_eq!(source.offset_um().unwrap(), [128000; 2]);
        assert_eq!(placed.offset_um(), [128000; 2]);
        let b = &r.plan.branches[0];
        let islands = r.run.layer_output(b.islands.as_ref().unwrap(), LayerId(3)).unwrap();
        let bounds = islands.0[0].contour.bounding_box();
        let (size, centre) = (bounds.size(), bounds.center());
        assert_eq!((size.x, size.y), (200_100, 1_000_050));
        assert!(centre.x.abs() <= 1 && centre.y.abs() <= 1);
    }
}

#[test]
fn centered_xy_combines_source_and_frame_before_rounding_placement() {
    let s = Slicer::default();
    let mut plate = shifted_box(2.00025, 1.00025);
    let id = plate.objects()[0].id;
    let [x, y, _] = plate.objects()[0].offset;
    // Neither raw offset crosses a micrometre rounding boundary. Once
    // the fractional centre is added, the second edit crosses it on both axes.
    for (delta, um) in [(0.0004, 0), (0.0006, 1)] {
        let object = plate.get_mut(id).unwrap();
        object.offset[0] = x + delta;
        object.offset[1] = y - delta;
        let r = slice(&s, &plate, centered_settings(), 15);
        let source = &r.run.output(&r.plan.placements).unwrap()[0];
        assert_eq!(source.source_offset(), [x + delta, y - delta]);
        let expected = [128000 + um, 128000 - um];
        assert_eq!(source.offset_um().unwrap(), expected);
        assert_eq!(r.plate.objects[0].offset_um(), expected);
    }
}

#[test]
fn centered_xy_edits_reuse_raw_sections_and_restore_cached_paths() {
    let s = Slicer::default();
    let plate = shifted_box(2.00025, 1.00025);
    let mut options = centered_settings();
    options.section_z = slicer::SectionZ::Centered;
    let mut direct = options;
    direct.section_xy = slicer::SectionXY::Direct;
    let initial = slice(&s, &plate, direct, 15);
    let centered = slice(&s, &plate, options, 15);
    let restored = slice(&s, &plate, direct, 15);
    for r in [&centered, &restored] {
        let b = &r.plan.branches[0];
        let visibility = &b.seams.as_ref().unwrap().visibility;
        for node in [&b.cut.node, &visibility.node] {
            let stats = r.run.stats(node);
            assert_eq!(stats.computed, 0, "{}", node.name);
            assert!(stats.reused > 0, "{} {stats:?}", node.name);
        }
        assert_eq!(r.layers.len(), initial.layers.len());
    }
    let b = &centered.plan.branches[0];
    let closing = b.slice_closing.as_ref().unwrap();
    assert!(centered.run.stats(closing).computed > 0);
    assert_eq!(initial.plate.objects[0].offset_um(), [126000, 130000]);
    assert_eq!(centered.plate.objects[0].offset_um(), [128000; 2]);
    assert_ne!(initial.plate.fingerprint(), centered.plate.fingerprint());
    assert_eq!(initial.plate.fingerprint(), restored.plate.fingerprint());
    let b = &restored.plan.branches[0];
    for node in [
        b.slice_closing.as_ref().unwrap(),
        &b.perimeters.node,
        &b.seams.as_ref().unwrap().scores.node,
        &restored.plan.deposits.node,
    ] {
        let stats = restored.run.stats(node);
        assert_eq!(stats.computed, 0, "{}", node.name);
        assert!(stats.reused > 0, "{} {stats:?}", node.name);
    }
}

#[test]
fn precise_wall_keys_include_compensation_without_invalidating_coarse_masks() {
    // At 0.2 mm layer height the nominal centre of the second wall is
    // 210.00 + 392.07 µm. A 0.45 µm displacement leaves the public outline
    // (and the first wall) unchanged but moves the second centre across a
    // rounding boundary. They must not share a Classic result.
    let engine = Slicer::default();
    let mut options = settings();
    options.slice_closing_radius_um = 49;
    options.wall_resolution.max_deviation_um = 12;
    options.elephant_foot_um = 100;
    options.vertical_shell = slicer::VerticalShell::Enabled;
    let plate = |left| {
        let mut p = Plate::default();
        p.add("box", Mesh::cuboid([left, 0., 0.], [20., 20., 2.]))
            .unwrap();
        p
    };
    let aligned = plate(0.);
    let shifted = plate(0.00045);
    let initial = slice(&engine, &aligned, options, 15);
    let other = slice(&engine, &shifted, options, 15);
    let min_x = |r: &Report, layer, depth| {
        r.run
            .layer_output(&r.plan.branches[0].raw_walls, LayerId(layer))
            .unwrap()
            .loops
            .iter()
            .find(|w| w.depth == depth)
            .unwrap()
            .points
            .iter()
            .map(|p| p[0])
            .min()
            .unwrap()
    };
    let a = &initial.plan.branches[0];
    let b = &other.plan.branches[0];
    let id = LayerId(3);
    assert_eq!(
        initial
            .run
            .layer_output(&a.regions, id)
            .unwrap()
            .fingerprint(),
        other
            .run
            .layer_output(&b.regions, id)
            .unwrap()
            .fingerprint()
    );
    assert_eq!((min_x(&initial, 3, 0), min_x(&other, 3, 0)), (210, 210));
    assert_eq!((min_x(&initial, 3, 1), min_x(&other, 3, 1)), (602, 603));
    // Applying a 100 µm inset must preserve the same 0.45 µm shift. The
    // projection is shared, but the compensated centre crosses the tie.
    let bed = LayerId(0);
    assert_eq!(
        initial
            .run
            .layer_output(&a.footprint, bed)
            .unwrap()
            .fingerprint(),
        other
            .run
            .layer_output(&b.footprint, bed)
            .unwrap()
            .fingerprint()
    );
    assert_ne!(
        initial
            .run
            .event(&a.footprint_stage, Some(bed))
            .unwrap()
            .output,
        other
            .run
            .event(&b.footprint_stage, Some(bed))
            .unwrap()
            .output
    );
    assert_eq!((min_x(&initial, 0, 1), min_x(&other, 0, 1)), (702, 703));
    assert_eq!(other.run.stats(&b.top_mask.node).computed, 0);
    assert!(other.run.stats(&b.perimeters.node).computed > 0);

    let mut edited = options;
    edited.infill_overlap_percent = 10;
    let revised = slice(&engine, &shifted, edited, 15);
    let branch = &revised.plan.branches[0];
    let boundary = branch.gap_fill.as_ref().unwrap().boundary_node();
    let settings = revised.plan.setting_inputs(boundary, id);
    assert!(settings.numeric.contains(&OptionKey::WallResolution));
    assert!(!settings.numeric.contains(&OptionKey::InfillOverlap));
    assert_eq!(revised.run.stats(boundary).computed, 0);
    assert!(revised.run.stats(boundary).reused > 0);
    assert!(revised.run.layer_output(&branch.raw_interior, id).is_some());
    assert!(revised.run.stats(&branch.interior.node).computed > 0);
    let restored = slice(&engine, &aligned, options, 15);
    assert_eq!(
        restored
            .run
            .stats(&restored.plan.branches[0].footprint_stage)
            .reused,
        1
    );
    assert_eq!(
        restored
            .run
            .stats(&restored.plan.branches[0].perimeters.node)
            .computed,
        0
    );
    assert_eq!(restored.gcode.fingerprint(), initial.gcode.fingerprint());
}

#[test]
fn classic_fill_has_independent_projection_and_shell_cache_keys() {
    let slicer = Slicer::default();
    let mut plate = Plate::default();
    let object = plate
        .add("prism", Mesh::cuboid([0.; 3], [18., 16., 3.]))
        .unwrap();
    let mut options = settings();
    options.slice_closing_radius_um = 49;
    options.vertical_shell = slicer::VerticalShell::Enabled;
    options.surfaces = Some(Default::default());
    let first = slice(&slicer, &plate, options, 15);
    let id = LayerId(6);
    let initial = &first.plan.branches[0];
    let detail = initial.classic_fill.as_ref().unwrap();
    let partition = &initial.vertical_shell.as_ref().unwrap().partition;
    assert!(first.run.layer_output(partition, id).unwrap().fine_walls);
    assert!(
        !first
            .run
            .layer_output(partition, LayerId(0))
            .unwrap()
            .fine_walls
    );
    let inputs = first.plan.setting_inputs(&detail.node, id);
    assert!(inputs.numeric.contains(&OptionKey::InfillOverlap));
    assert_eq!(initial.interior.node.inputs[0].id, detail.node.id);
    let hash = first.run.layer_output(detail, id).unwrap().fingerprint();
    let verify_reuse = |report: &Report| {
        let branch = &report.plan.branches[0];
        let fill = branch.classic_fill.as_ref().unwrap();
        assert_eq!(
            report.run.layer_output(fill, id).unwrap().fingerprint(),
            hash
        );
        for node in [
            &fill.node,
            &branch.interior.node,
            &branch.vertical_shell.as_ref().unwrap().partition.node,
        ] {
            let stats = report.run.stats(node);
            assert_eq!(stats.computed, 0, "{}", node.name);
            assert!(stats.reused > 0, "{}", node.name);
        }
    };
    plate.get_mut(object).unwrap().offset[0] += 5.;
    verify_reuse(&slice(&slicer, &plate, options, 19));
    options.infill_overlap_percent = 10;
    let changed = slice(&slicer, &plate, options, 19);
    let b = &changed.plan.branches[0];
    let fill = b.classic_fill.as_ref().unwrap();
    assert_ne!(
        changed.run.layer_output(fill, id).unwrap().fingerprint(),
        hash
    );
    assert!(
        changed
            .run
            .stats(&b.vertical_shell.as_ref().unwrap().partition.node)
            .computed
            > 0
    );
    assert_eq!(changed.run.stats(&b.perimeters.node).computed, 0);
    options.infill_overlap_percent = 15;
    verify_reuse(&slice(&slicer, &plate, options, 19));
}

#[test]
fn sparse_spacing_changes_shell_priority_without_reprojecting_the_neighbours() {
    // Smooth taper. Neighbouring top projections add material at the
    // sloping wall while the middle of the object stays sparse.
    let mut mesh = Mesh::new();
    let cube = Mesh::cuboid([0.; 3], [24., 16., 6.]);
    for tri in cube.positions.as_chunks::<3>().0 {
        let [a, b, c] = tri.map(|[x, y, z]| [if x == 0. { z * 0.8 } else { x }, y, z]);
        mesh.push_triangle(a, b, c);
    }
    let engine = Slicer::default();
    let mut plate = Plate::default();
    plate.add("taper", mesh).unwrap();
    let make = |width, resolution, links| {
        let mut options = settings();
        options.widths.sparse_um = width;
        options.surfaces = Some(Default::default());
        options.vertical_shell = slicer::VerticalShell::Enabled;
        options.wall_resolution.max_deviation_um = resolution;
        let strength = Strength {
            infill_connections: links,
            ..Default::default()
        };
        let plan = engine.plan_with(
            &plate,
            Default::default(),
            strength,
            &Default::default(),
            options,
        );
        let report = engine
            .slice(plan.with_replay(), &AtomicBool::new(false))
            .unwrap();
        assert_eq!(report.checks().unwrap().errors(), 0);
        report
    };
    let layer = LayerId(12);
    let inspect = |report: &Report| {
        let b = &report.plan.branches[0];
        let contours = report
            .run
            .layer_output(b.sparse_contours.as_ref().unwrap(), layer)
            .unwrap();
        let walk = report
            .run
            .layer_output(b.sparse_walks.as_ref().unwrap(), layer)
            .unwrap();
        assert!(walk.on_lattice);
        (contours.solid_first, walk.fingerprint())
    };
    use slicer::InfillConnections::{Limited, Studio};
    let normal = make(450, 12, Studio);
    let (priority, original) = inspect(&normal);
    let inputs = normal.plan.setting_inputs(
        &normal.plan.branches[0]
            .sparse_contours
            .as_ref()
            .unwrap()
            .node,
        layer,
    );
    assert!(inputs.numeric.contains(&OptionKey::SolidWidth));
    assert!(inputs.numeric.contains(&OptionKey::SparseWidth));
    assert_eq!(priority, Some(true));
    let original_contours = normal
        .run
        .layer_output(
            normal.plan.branches[0].sparse_contours.as_ref().unwrap(),
            layer,
        )
        .unwrap()
        .fingerprint();
    for (resolution, links) in [(0, Studio), (12, Limited(2_000))] {
        let run = make(450, resolution, links);
        let port = run.plan.branches[0].sparse_contours.as_ref().unwrap();
        assert_eq!(
            run.run.layer_output(port, layer).unwrap().fingerprint(),
            original_contours
        );
        assert_eq!(run.run.stats(&port.node).computed, 0);
    }
    let equal = make(420, 12, Studio);
    let (priority, edited) = inspect(&equal);
    assert_eq!(priority, Some(false));
    assert_ne!(original, edited);
    let b = &equal.plan.branches[0];
    assert_eq!(
        equal
            .run
            .stats(&b.vertical_shell.as_ref().unwrap().partition.node)
            .computed,
        0
    );
    let undo = make(450, 12, Studio);
    assert_eq!(inspect(&undo).1, original);
    assert!(undo.run.stage_stats().all(|s| s.computed == 0));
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
        // With no projected shells the raw mask still belongs to the
        // evaluated boundary and must remain inspectable.
        assert!(r.raw_interior(b, id).is_some());
        let raw = &r.run.layer_output(&g.paths, id).unwrap().geometry;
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
fn loop_direction_changes_deposits_but_reuses_contours_and_gap_coverage() {
    use slicer::{LoopDirection, Routing};

    let s = Slicer::default();
    let plate = chimney(1.4);
    let mut options = settings();
    let original = slice(&s, &plate, options, 15);
    let id = LayerId(4);
    for (direction, sign) in [
        (LoopDirection::CounterClockwise, 1),
        (LoopDirection::Clockwise, -1),
    ] {
        options.loop_direction = direction;
        for routing in [Routing::Shorter, Routing::Studio] {
            options.routing = routing;
            let report = slice(&s, &plate, options, 15);
            let branch = &report.plan.branches[0];
            for node in [
                &branch.walls.node,
                &branch.gap_fill.as_ref().unwrap().paths.node,
                &branch.interior.node,
            ] {
                assert_eq!(report.run.stats(node).computed, 0, "{}", node.name);
            }
            if routing == Routing::Studio {
                assert_eq!(report.run.stats(&branch.wall_starts.node).computed, 0);
                assert_eq!(report.run.stats(&branch.gap_paths.node).computed, 0);
            }
            let part = &report.plate.objects[0];
            let mut visits = 0;
            for path in part.order[id.0].iter() {
                let mut area = 0_i64;
                part.for_each_segment(id, std::slice::from_ref(path), |a, b, _, _| {
                    area += a[0] * b[1] - a[1] * b[0];
                });
                assert_eq!(area.signum(), sign);
                visits += 1;
            }
            assert_eq!(visits, 3);
        }
    }
    let restored = slice(&s, &plate, settings(), 15);
    assert_eq!(original.gcode.fingerprint(), restored.gcode.fingerprint());
    assert_eq!(
        restored
            .run
            .stats(&restored.plan.branches[0].wall_starts.node)
            .computed,
        0
    );
}

#[test]
fn small_loops_and_optional_single_tracks_are_distinct_from_gap_fill() {
    let s = Slicer::default();
    let mut options = settings();
    options.machine.speed.gap_mm_s = Speed::new(0);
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
        ..Default::default()
    });
    let on = slice(&s, &thin, options, 15);
    let p = &on.plate.objects[0];
    assert!(p.walls[1].loops.is_empty());
    let paths = &p.gap_paths[1].paths;
    assert_eq!(paths.len(), 1);
    assert!(paths[0].fill == Fill::ThinWall);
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
            assert_eq!(path.fill == Fill::ThinWall, thin);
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
fn classic_contour_projections_reuse_placement_and_undo_resolution_edits() {
    let slicer = Slicer::default();
    let mut plate = chimney(2.);
    let id = plate.objects()[0].id;
    let run = |bed: &Plate, tolerance| {
        let mut options = settings();
        options.seam = slicer::Seam::Aligned;
        options.wall_resolution.max_deviation_um = tolerance;
        slice(&slicer, bed, options, 15)
    };
    let original = run(&plate, 12);
    let branch = &original.plan.branches[0];
    let contours = branch.wall_contours.as_ref().unwrap();
    let layer = LayerId(1);
    assert!(
        original
            .plan
            .setting_inputs(&contours.node, layer)
            .numeric
            .contains(&OptionKey::WallResolution)
    );
    let pair = original.run.layer_output(contours, layer).unwrap();
    assert!(!pair.curves.is_empty());
    assert_ne!(pair.paths.fingerprint(), pair.retained.fingerprint());
    assert_eq!(
        pair.paths.fingerprint(),
        original
            .run
            .layer_output(&branch.walls, layer)
            .unwrap()
            .fingerprint()
    );
    plate.get_mut(id).unwrap().offset[0] += 1.25;
    let moved = run(&plate, 12);
    let edited = run(&plate, 8);
    let changed = edited.plan.branches[0].wall_contours.as_ref().unwrap();
    assert!(edited.run.stats(&changed.node).computed > 0);
    let undo = run(&plate, 12);
    for report in [&moved, &undo] {
        let b = &report.plan.branches[0];
        let c = b.wall_contours.as_ref().unwrap();
        let result = report.run.layer_output(c, layer).unwrap();
        assert_eq!(pair.paths.fingerprint(), result.paths.fingerprint());
        assert_eq!(pair.curves.fingerprint(), result.curves.fingerprint());
        assert_eq!(pair.retained.fingerprint(), result.retained.fingerprint());
        assert_eq!(pair.seams.fingerprint(), result.seams.fingerprint());
        let seams = b.seams.as_ref().unwrap();
        for node in [
            &c.node,
            &seams.candidates.node,
            &seams.targets.node,
            &b.wall_starts.node,
        ] {
            assert_eq!(report.run.stats(node).computed, 0, "{}", node.name);
        }
    }
    assert_eq!(moved.gcode.fingerprint(), undo.gcode.fingerprint());
    assert!(run(&plate, 0).plan.branches[0].wall_contours.is_none());
}

#[test]
fn open_gap_fitting_reads_resolution_and_recovers_cached_geometry_on_undo() {
    let slicer = Slicer::default();
    let plate = block(2., 20.);
    let run = |tolerance| {
        let mut options = settings();
        options.wall_resolution.max_deviation_um = tolerance;
        slice(&slicer, &plate, options, 15)
    };
    let original = run(0);
    let fitted = run(12);
    let branch = &fitted.plan.branches[0];
    let gaps = branch.gap_fill.as_ref().unwrap();
    let layer = LayerId(1);
    let starts = &branch.gap_paths.node;
    assert!(
        fitted
            .plan
            .setting_inputs(starts, layer)
            .numeric
            .contains(&OptionKey::WallResolution)
    );
    assert!(fitted.run.stats(starts).computed > 0);
    // Straight ribbons retain the same axes, widths and deposited coverage.
    for node in [&gaps.axes.node, &gaps.paths.node, &gaps.coverage.node] {
        assert_eq!(fitted.run.stats(node).computed, 0, "{}", node.name);
    }
    assert_eq!(
        original.plate.objects[0].gap_paths[1].fingerprint(),
        fitted.plate.objects[0].gap_paths[1].fingerprint()
    );
    let undo = run(0);
    assert_eq!(original.gcode.fingerprint(), undo.gcode.fingerprint());
    assert_eq!(
        undo.run
            .stats(&undo.plan.branches[0].gap_paths.node)
            .computed,
        0
    );
}

#[test]
fn variable_gap_beads_read_only_the_applicable_layer_height() {
    use slicer::OptionKey::{FirstLayerHeight, LayerHeight};
    let s = Slicer::default();
    let plate = block(2., 20.);
    let run = |shape, first_layer_height| {
        let plan = s.plan_with(
            &plate,
            mesh::SliceSettings {
                first_layer_height,
                layer_height: 0.2,
            },
            Strength::default(),
            &Default::default(),
            Planning {
                bead_shape: shape,
                ..settings()
            },
        );
        s.slice(plan.with_replay(), &AtomicBool::new(false))
            .unwrap()
    };
    for shape in [BeadShape::Rounded, BeadShape::Rectangular] {
        let original = run(shape, 0.2);
        // Both rounded heights give a nominal width minus pitch of 43 µm.
        let edit = run(shape, 0.201);
        let gaps = edit.plan.branches[0].gap_fill.as_ref().unwrap();
        let node = &gaps.axes.node;
        let rounded = shape == BeadShape::Rounded;
        for (i, own, other) in [
            (0, FirstLayerHeight, LayerHeight),
            (1, LayerHeight, FirstLayerHeight),
        ] {
            let inputs = edit.plan.setting_inputs(node, LayerId(i));
            assert!(inputs.bead);
            assert_eq!(inputs.numeric.contains(&own), rounded);
            assert!(!inputs.numeric.contains(&other));
        }
        assert_eq!(edit.run.stats(node).computed, usize::from(rounded));
        let undo = run(shape, 0.2);
        let restored = &undo.plan.branches[0].gap_fill.as_ref().unwrap().axes.node;
        assert_eq!(undo.run.stats(restored).computed, 0);
        assert_eq!(undo.gcode.fingerprint(), original.gcode.fingerprint());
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
    let axis = &first.run.layer_output(&g.axes, id).unwrap().geometry;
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
    p.machine.speed.gap_mm_s = Speed::new(31);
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
    p.machine.speed.gap_mm_s = Speed::new(47);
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
    assert_eq!(r.machine.speed[i].requested_mm_s, 47.);
    assert_eq!(r.layers[1].gap_paths, 1);
    p.machine.speed.gap_mm_s = Speed::new(0);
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

#[test]
fn slice_closing_operates_inside_one_object_and_reuses_all_mesh_cuts() {
    // At 49 µm only the 80 µm slot disappears. The 120 µm slot is a
    // real void, and the translated copy must keep both slots on edit.
    let mut mesh = Mesh::new();
    for x in [0., 5.08, 10.20] {
        let bar = Mesh::cuboid([x, 0., 0.], [x + 5., 8., 1.]);
        mesh.positions.extend(bar.positions);
        mesh.normals.extend(bar.normals);
    }
    let mut plate = Plate::default();
    let a = plate.add("slots", mesh).unwrap();
    let b = plate.duplicate(a).unwrap();
    plate.get_mut(b).unwrap().offset[0] += 25.;
    let slicer = Slicer::default();
    let run = |edits| {
        let plan = slicer.plan_with(
            &plate,
            Default::default(),
            Strength::default(),
            &edits,
            settings(),
        );
        slicer.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let before = run(Default::default());
    let edit = run([(
        a,
        slicer::Overrides {
            slice_closing_radius_um: Some(49),
            ..Default::default()
        },
    )]
    .into());
    for branch in &edit.plan.branches {
        assert_eq!(edit.run.stats(&branch.cut.node).computed, 0);
        let id = LayerId(2);
        let regions = edit.run.layer_output(&branch.regions, id).unwrap();
        assert_eq!(regions.len(), if branch.id == a { 2 } else { 3 });
        if branch.id == b {
            assert_eq!(edit.run.stats(&branch.perimeters.node).computed, 0);
            assert_eq!(edit.run.stats(&branch.order.node).computed, 0);
        }
    }
    let restored = run(Default::default());
    assert_eq!(before.gcode.fingerprint(), restored.gcode.fingerprint());
    for branch in &restored.plan.branches {
        assert_eq!(restored.run.stats(&branch.regions.node).computed, 0);
    }
}

#[test]
fn studio_routes_tapered_runs_once_without_changing_beads_or_loop_winding() {
    let mut model = Mesh::cuboid([0.; 3], [24., 1.15, 2.]);
    for p in &mut model.positions {
        if p[0] > 0. && p[1] > 0. {
            p[1] += 0.34;
        }
    }
    for (y, width) in [(6., 0.3), (14., 8.)] {
        let bar = Mesh::cuboid([0., y, 0.], [20., y + width, 2.]);
        model.positions.extend(bar.positions);
        model.normals.extend(bar.normals);
    }
    let mut plate = Plate::default();
    plate.add("taper, thin wall and block", model).unwrap();
    let mut options = settings();
    options.classic.as_mut().unwrap().detect_thin_wall = true;
    let s = Slicer::default();
    let native = slice(&s, &plate, options, 15);
    options.routing = slicer::Routing::Studio;
    let studio = slice(&s, &plate, options, 15);
    let branch = &studio.plan.branches[0];
    let traced = branch.gap_fill.as_ref().unwrap();
    for port in [
        &traced.axes.node,
        &traced.paths.node,
        &traced.coverage.node,
        &branch.gap_paths.node,
        &branch.walls.node,
        &branch.wall_starts.node,
    ] {
        assert_eq!(studio.run.stats(port).computed, 0);
    }
    let part = &studio.plate.objects[0];
    let layer = LayerId(4);
    let order = &part.order[layer.0];
    let mut split = false;
    let mut thin = false;
    for (index, path) in part.gap_paths[layer.0].paths.iter().enumerate() {
        let mut edges = vec![0; path.widths_um.len()];
        let mut runs = 0;
        for &piece in order.iter() {
            match piece {
                LocalPath::GapRun { index: i, from, to } if i == index => {
                    assert!(!path.from_loop && path.fill != Fill::ThinWall);
                    assert_ne!(from, to);
                    let range = from.min(to)..from.max(to);
                    assert!(
                        path.widths_um[range.clone()]
                            .iter()
                            .all(|w| *w == path.widths_um[range.start])
                    );
                    for n in &mut edges[range] {
                        *n += 1;
                    }
                    runs += 1;
                }
                LocalPath::Line {
                    fill: Fill::ThinWall,
                    index: i,
                    ..
                } if i == index => {
                    assert!(path.fill == Fill::ThinWall);
                    thin = true;
                    for n in &mut edges {
                        *n += 1;
                    }
                }
                _ => {}
            }
        }
        assert!(edges.iter().all(|&n| n == 1));
        split |= runs > 1;
    }
    assert!(split && thin);
    let anchors = studio.run.layer_output(&traced.paths, layer).unwrap();
    let runs = order
        .iter()
        .filter(|p| matches!(p, LocalPath::GapRun { .. }))
        .count();
    assert_eq!(runs, anchors.open_run_count());
    let pieces = |r: &Report, layer: LayerId| {
        let p = &r.plate.objects[0];
        let mut pieces = std::collections::HashMap::new();
        p.for_each_segment(layer, &p.order[layer.0], |mut a, mut b, kind, width| {
            if matches!(kind, MoveKind::Line(_)) && a > b {
                std::mem::swap(&mut a, &mut b);
            }
            *pieces.entry((a, b, kind, width)).or_insert(0) += 1;
        });
        pieces
    };
    for i in 0..part.order.len() {
        assert_eq!(pieces(&native, LayerId(i)), pieces(&studio, LayerId(i)));
    }
}

#[test]
fn opening_a_closed_annular_gap_is_cached_across_all_routes() {
    use slicer::Routing;

    let s = Slicer::default();
    let plate = chimney(1.4);
    let mut options = settings();
    let initial = slice(&s, &plate, options, 15);
    let original = &initial.plate.objects[0].gap_paths[4];
    assert!(original.paths.iter().any(|p| p.from_loop && p.fill != Fill::ThinWall));
    for routing in [Routing::Studio, Routing::Scanlines, Routing::Shorter] {
        options.routing = routing;
        let r = slice(&s, &plate, options, 15);
        let b = &r.plan.branches[0];
        assert_eq!(r.run.stats(&b.gap_paths.node).computed, 0);
        assert_eq!(
            r.plate.objects[0].gap_paths[4].fingerprint(),
            original.fingerprint()
        );
    }
}
