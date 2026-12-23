//! Trace clipped strokes through the actual layer DAG, ordering and G-code.
use mesh::{Mesh, Plate};
use slicer::{
    BeadShape, Fill, LayerId, LineWidths, LocalPath, MoveKind, OptionKey, Planning, Report, Routing,
    Slicer, Speed,
};
use std::sync::atomic::AtomicBool;

fn settings() -> Planning {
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

fn block(hole: bool) -> Plate {
    block_of_size(20., hole)
}

fn block_of_size(size: f32, hole: bool) -> Plate {
    let mut m = Mesh::cuboid([0.; 3], [size, size, 5.]);
    if hole {
        let mid = size / 2.;
        let cut = Mesh::cuboid([mid - 3., mid - 3., 0.], [mid + 3., mid + 3., 5.]);
        for &[a, b, c] in cut.positions.as_chunks::<3>().0 {
            m.push_triangle(c, b, a);
        }
    }
    let mut p = Plate::default();
    p.add("block", m).unwrap();
    p
}

fn preview(s: &Slicer, plate: &Plate, p: Planning) -> Report {
    with_strength(s, plate, p, Default::default())
}

fn with_strength(s: &Slicer, plate: &Plate, p: Planning, strength: slicer::Strength) -> Report {
    let plan = s.plan_with(plate, Default::default(), strength, &Default::default(), p);
    let r = s
        .slice(plan.with_replay(), &AtomicBool::new(false))
        .unwrap();
    assert_eq!(r.checks().unwrap().errors(), 0);
    r
}

// Independent paths extracted from Studio 02.09.02.62 G-code, X1C 0.4,
// 15% Rectilinear, 0°, 15% overlap, two classic walls. Subtract the
// plate translation (118,116) mm. Compare modulo path order and reversal.
fn canonical(mut paths: Vec<Vec<slicer::Point>>) -> Vec<Vec<slicer::Point>> {
    for path in &mut paths {
        if path.first() > path.last() {
            path.reverse();
        }
    }
    paths.sort_unstable();
    paths
}

#[test]
fn studio_sparse_extrusion_vertices_match_on_both_axes_including_the_hole_return() {
    let plain = vec![vec![
        [1858, 767],
        [1858, 19050],
        [4572, 19050],
        [4572, 950],
        [7286, 950],
        [7286, 19050],
        [10000, 19050],
        [10000, 950],
        [12714, 950],
        [12714, 19050],
        [15428, 19050],
        [15428, 950],
        [18142, 950],
        [18142, 19233],
    ]];
    let hole = vec![
        vec![[1858, 19233], [1858, 950], [4572, 950], [4572, 19233]],
        vec![
            [12714, 767],
            [12714, 6050],
            [10000, 6050],
            [10000, 950],
            [7286, 950],
            [7286, 6050],
            [6050, 6050],
            [6050, 13950],
            [7286, 13950],
            [7286, 19050],
            [10000, 19050],
            [10000, 13950],
            [12714, 13950],
            [12714, 19050],
            [15428, 19050],
            [15428, 950],
            [18142, 950],
            [18142, 19233],
        ],
    ];
    for (has_hole, strokes, expected) in [(false, 7, plain), (true, 10, hole)] {
        let r = preview(&Slicer::default(), &block(has_hole), settings());
        let part = &r.plate.objects[0];
        for i in [9, 8] {
            let paths = &part.connected_infill[i];
            assert_eq!(part.infill[i].segments.len(), strokes);
            assert_eq!(paths.turns, strokes - expected.len());
            let mut reference = expected.clone();
            if i == 8 {
                for p in reference.iter_mut().flatten() {
                    *p = [p[1], 20000 - p[0]];
                }
            }
            assert_eq!(canonical(paths.chains.clone()), canonical(reference));
        }
    }
}

#[test]
fn classic_contours_reuse_only_the_unchanged_boundary() {
    let s = Slicer::default();
    let mut p = settings();
    p.classic = Some(Default::default());
    for hole in [false, true] {
        let plate = block(hole);
        let coarse = preview(&s, &plate, settings());
        let precise = preview(&s, &plate, p);
        let branch = &precise.plan.branches[0];
        let outlines = branch.sparse_contours.as_ref().unwrap();
        let contours = |i| precise.run.layer_output(outlines, LayerId(i)).unwrap();
        assert!(contours(9).classic_boundary);
        assert!(!contours(0).classic_boundary);
        assert_eq!(contours(0).free_end_edges().count(), 0);
        assert_eq!(
            contours(9).free_end_edges().flatten().map(|p| p[0]).min(),
            Some(767)
        );
        assert_eq!(
            contours(9).turn_edges().flatten().map(|p| p[0]).min(),
            Some(950)
        );
        for i in [8, 9] {
            assert_eq!(
                canonical(precise.plate.objects[0].connected_infill[i].chains.clone()),
                canonical(coarse.plate.objects[0].connected_infill[i].chains.clone())
            );
        }
    }
}

#[test]
fn studio_dense_and_sparse_reference_chains_keep_their_endpoints() {
    // Layer 10 of the same model at two more densities. At 85% Studio
    // splits the long same-row return at the two inner intersections.
    for (density, reference) in [
        (
            30,
            vec![
                (8, [1858, 19233], [5929, 19233]),
                (30, [12714, 767], [18142, 19233]),
            ],
        ),
        (
            85,
            vec![
                (22, [1380, 767], [6169, 19233]),
                (52, [6648, 6233], [18620, 19233]),
                (30, [6648, 13767], [13352, 19233]),
            ],
        ),
    ] {
        let strength = slicer::Strength {
            density: slicer::Density::new(density).unwrap(),
            top_layers: 5,
            ..Default::default()
        };
        let report = with_strength(&Slicer::default(), &block(true), settings(), strength);
        let layers = &report.plate.objects[0].connected_infill;
        let paths = canonical(layers[9].chains.clone());
        let endpoints: Vec<_> = paths
            .iter()
            .map(|p| (p.len(), p[0], *p.last().unwrap()))
            .collect();
        assert_eq!(endpoints, reference);
        for layer in 3..19 {
            let mut actual = layers[layer].chains.clone();
            if layer % 2 == 0 {
                for p in actual.iter_mut().flatten() {
                    *p = [20000 - p[1], p[0]];
                }
            }
            assert_eq!(canonical(actual), paths);
        }
    }
}

#[test]
fn cap_applies_to_the_arc_and_changes_only_the_connection_stage_and_its_consumers() {
    let engine = Slicer::default();
    let plate = block(true);
    let slice = |max| {
        let strength = slicer::Strength {
            infill_connections: slicer::InfillConnections::Limited(max),
            ..Default::default()
        };
        with_strength(&engine, &plate, settings(), strength)
    };
    // Two 1.236 mm legs and the 7.9 mm side of the inflated hole.
    let short = slice(10371);
    let exact = slice(10372);
    assert_eq!(short.plate.objects[0].connected_infill[9].chains.len(), 3);
    assert_eq!(exact.plate.objects[0].connected_infill[9].chains.len(), 2);
    assert_eq!(
        exact
            .run
            .stats(&exact.plan.branches[0].infill.node)
            .computed,
        0
    );
    assert_eq!(
        preview(&engine, &plate, settings()).gcode.fingerprint(),
        exact.gcode.fingerprint()
    );
}

#[test]
fn connection_edits_reuse_clips_and_only_change_order_and_deposits_as_needed() {
    let s = Slicer::default();
    let mut plate = block(false);
    let mut p = settings();
    let first = preview(&s, &plate, p);
    let b = &first.plan.branches[0];
    use OptionKey::*;
    assert_eq!(
        first
            .plan
            .setting_inputs(&b.connected_infill.node, LayerId(9))
            .numeric,
        [
            InfillConnectionLength,
            Infill,
            SparseWidth,
            InfillOverlap,
            InnerWidth,
            SolidWidth,
            WallResolution,
            LayerHeight
        ]
    );
    assert_eq!(
        first
            .plan
            .setting_inputs(&b.connected_infill.node, LayerId(0))
            .numeric,
        [
            InfillConnectionLength,
            Infill,
            FirstWidth,
            InfillOverlap,
            WallResolution,
            FirstLayerHeight
        ]
    );
    let mut strength = slicer::Strength {
        infill_connections: slicer::InfillConnections::Limited(2700),
        ..Default::default()
    };
    let short = with_strength(&s, &plate, p, strength);
    let b = &short.plan.branches[0];
    for node in [
        &b.cut.node,
        &b.infill.node,
        &b.sparse_contours.as_ref().unwrap().node,
        &b.top_skin.node,
        &b.bottom_skin.node,
        &b.perimeters.node,
    ] {
        assert_eq!(short.run.stats(node).computed, 0, "{}", node.name);
    }
    // Identical sections share the two axis keys and the empty skin sections.
    assert!(short.run.stats(&b.connected_infill.node).computed > 0);
    assert_ne!(
        short
            .layer_event(&b.connected_infill, LayerId(9))
            .unwrap()
            .key,
        first
            .layer_event(&first.plan.branches[0].connected_infill, LayerId(9))
            .unwrap()
            .key
    );
    assert_ne!(
        first.machine.print.fingerprint(),
        short.machine.print.fingerprint()
    );
    assert_eq!(short.plate.objects[0].connected_infill[9].chains.len(), 7);
    strength.infill_connections = slicer::InfillConnections::Separate;
    let off = with_strength(&s, &plate, p, strength);
    // A small cap retains Studio's inset free ends. Off returns exact clips.
    assert_ne!(off.gcode.fingerprint(), short.gcode.fingerprint());
    let part = &off.plate.objects[0];
    assert_eq!(part.connected_infill[9].chains, part.infill[9].segments);
    assert_eq!(off.run.stats(&off.plan.branches[0].infill.node).computed, 0);
    let undo = preview(&s, &plate, p);
    assert_eq!(undo.gcode.fingerprint(), first.gcode.fingerprint());
    assert!(undo.run.stage_stats().all(|stat| stat.computed == 0));
    let id = plate.objects()[0].id;
    plate.get_mut(id).unwrap().offset[0] += 15.;
    p.routing = Routing::Scanlines;
    let moved = preview(&s, &plate, p);
    let b = &moved.plan.branches[0];
    assert_eq!(moved.run.stats(&b.connected_infill.node).computed, 0);
    assert_eq!(
        moved.plate.objects[0].connected_infill.fingerprint(),
        first.plate.objects[0].connected_infill.fingerprint()
    );
}

#[test]
fn every_turn_is_a_positive_extrusion_and_order_reverses_whole_chains() {
    let mut p = settings();
    p.routing = Routing::Scanlines;
    let plate = block(true);
    let r = preview(&Slicer::default(), &plate, p);
    let cold = preview(&Slicer::default(), &plate, p);
    assert_eq!(cold.gcode.fingerprint(), r.gcode.fingerprint());
    let part = &r.plate.objects[0];
    let layer = LayerId(9);
    let mut reversed = false;
    let mut expected = Vec::new();
    for &path in part.order[layer.0].iter() {
        if let LocalPath::Line {
            fill: Fill::Sparse,
            index,
            reverse,
        } = path
        {
            let mut points = part.connected_infill[layer.0].chains[index].clone();
            if reverse {
                reversed = true;
                points.reverse();
            }
            expected.push(points);
        }
    }
    assert!(reversed);
    assert_eq!(printed_runs(&r, layer, Fill::Sparse), expected);
}

fn printed_runs(r: &Report, layer: LayerId, fill: Fill) -> Vec<Vec<slicer::Point>> {
    let part = &r.plate.objects[0];
    let [dx, dy] = part.offset().map(|mm| (mm * 1000.).round() as i64);
    let print = &r.machine.print;
    let mut actual = Vec::new();
    let mut last = None;
    for (i, m) in print.moves.iter().enumerate() {
        if m.layer != layer || m.kind != MoveKind::Line(fill) {
            continue;
        }
        let line = r.gcode.line(r.gcode.line_for_move(i).unwrap()).unwrap();
        assert!(line.starts_with("G1 "));
        assert!(
            line.split_whitespace().any(|w| w
                .strip_prefix('E')
                .and_then(|v| v.parse::<f64>().ok())
                .is_some_and(|e| e > 0.)),
            "{line}"
        );
        let [x, y, _] = print.start_of(i).unwrap();
        if last != Some(i - 1) {
            actual.push(vec![[x - dx, y - dy]]);
        }
        let chain = actual.last_mut().unwrap();
        assert_eq!(chain.last(), Some(&[x - dx, y - dy]));
        chain.push([m.to[0] - dx, m.to[1] - dy]);
        last = Some(i);
    }
    actual
}

#[test]
fn one_instance_can_disable_connections_and_inherit_the_cached_version_again() {
    let s = Slicer::default();
    let mut plate = block(false);
    let first = plate.objects()[0].id;
    let copy = plate.duplicate(first).unwrap();
    let slice = |overrides| {
        let plan = s.plan_with(
            &plate,
            Default::default(),
            Default::default(),
            &overrides,
            settings(),
        );
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let original = slice(Default::default());
    let split = slice(
        [(
            copy,
            slicer::Overrides {
                infill_connections: Some(slicer::InfillConnections::Separate),
                ..Default::default()
            },
        )]
        .into(),
    );
    for b in &split.plan.branches {
        assert_eq!(split.run.stats(&b.infill.node).computed, 0);
        assert_eq!(
            split.run.stats(&b.connected_infill.node).computed > 0,
            b.id == copy
        );
        assert_eq!(split.run.stats(&b.order.node).computed > 0, b.id == copy);
    }
    let parts = &split.plate.objects;
    assert_eq!(parts[0].infill.fingerprint(), parts[1].infill.fingerprint());
    assert_eq!(parts[0].connected_infill[9].chains.len(), 1);
    assert_eq!(parts[1].connected_infill[9].chains.len(), 7);
    let restored = slice(Default::default());
    assert_eq!(original.gcode.fingerprint(), restored.gcode.fingerprint());
    assert!(restored.run.stage_stats().all(|stat| stat.computed == 0));
}

fn shell_options() -> Planning {
    let mut p = settings();
    p.vertical_shell = slicer::VerticalShell::Enabled;
    p.detect_narrow_internal_solid_infill = true;
    p.detect_floating_vertical_shell = true;
    p.bridges.enabled = true;
    p.machine.speed.vertical_shell = slicer::SpeedOrPercent::percent(80);
    p
}

#[test]
fn covered_solids_turn_inside_walls_and_print_as_whole_reversible_chains() {
    let mut p = shell_options();
    p.bridges.enabled = false;
    // Leave room for a 3 mm inset on both sides of the through hole so
    // this exercises the covered raster, independently of narrow detection.
    let plate = block_of_size(30., true);
    let mut off = p;
    off.detect_narrow_internal_solid_infill = false;
    let s = Slicer::default();
    let original = preview(&s, &plate, off);
    let r = preview(&s, &plate, p);
    let part = &r.plate.objects[0];
    let b = &r.plan.branches[0];
    let draft = b.solids.draft.as_ref().unwrap();
    assert_eq!(
        part.top_skin[24].fingerprint(),
        original.plate.objects[0].top_skin[24].fingerprint()
    );
    assert_eq!(
        part.bottom_skin.fingerprint(),
        original.plate.objects[0].bottom_skin.fingerprint()
    );
    assert_eq!(
        part.connected_infill.fingerprint(),
        original.plate.objects[0].connected_infill.fingerprint()
    );
    assert!(part.solid_paths[24].paths.is_empty());
    let mut reversed = false;
    for i in [22, 23] {
        let id = LayerId(i);
        let raw = &r.run.layer_output(draft, id).unwrap().raw.paths;
        let chains = &part.solid_paths[i].paths;
        assert!(part.top_skin[i].segments.is_empty());
        assert_eq!(
            raw.len(),
            original.plate.objects[0].top_skin[i].segments.len()
        );
        assert!(!chains.is_empty() && chains.len() < raw.len() / 2);
        let mut expected = Vec::new();
        for &path in part.order[i].iter() {
            if let LocalPath::Line {
                fill: Fill::Solid,
                index,
                reverse,
            } = path
            {
                let chain = &chains[index];
                assert_eq!(chain.floating.len() + 1, chain.points.len());
                assert_eq!(chain.width_um, 420);
                assert!(!chain.from_loop && !chain.vertical);
                let mut points = chain.points.clone();
                if reverse {
                    reversed |= points.len() > 2;
                    points.reverse();
                }
                expected.push(points);
            }
        }
        assert_eq!(expected.len(), chains.len());
        assert_eq!(printed_runs(&r, id, Fill::Solid), expected);
    }
    assert!(reversed);
    assert_eq!(
        preview(&Slicer::default(), &plate, p).gcode.fingerprint(),
        r.gcode.fingerprint()
    );
    assert_eq!(
        preview(&s, &plate, off).gcode.fingerprint(),
        original.gcode.fingerprint()
    );
}

#[test]
fn a_partly_exposed_grid_keeps_its_original_surface_phase() {
    let mut m = Mesh::cuboid([0.; 3], [20., 20., 5.]);
    let taller = Mesh::cuboid([25., 0., 0.], [45., 20., 5.2]);
    m.positions.extend(taller.positions);
    m.normals.extend(taller.normals);
    let mut plate = Plate::default();
    plate.add("steps", m).unwrap();
    let mut p = shell_options();
    p.bridges.enabled = false;
    p.vertical_shell = slicer::VerticalShell::Disabled;
    let s = Slicer::default();
    let r = preview(&s, &plate, p);
    let part = &r.plate.objects[0];
    // Both islands are covered one layer down. Only the taller one is
    // covered on the mixed layer. Keep its rows on the same grid.
    assert!(part.top_skin[23].segments.is_empty());
    assert!(
        part.solid_paths[23]
            .paths
            .iter()
            .any(|p| p.points.len() > 2)
    );
    assert!(part.solid_paths[24].paths.is_empty());
    assert!(!part.top_skin[24].segments.is_empty());
    p.detect_narrow_internal_solid_infill = false;
    let original = preview(&s, &plate, p);
    assert_eq!(
        part.top_skin[24].fingerprint(),
        original.plate.objects[0].top_skin[24].fingerprint()
    );
}

#[test]
fn solid_continuity_is_local_to_geometry_and_independent_of_routing_and_speeds() {
    let s = Slicer::default();
    let mut plate = block(false);
    let id = plate.objects()[0].id;
    let mut p = shell_options();
    p.bridges.enabled = false;
    let first = preview(&s, &plate, p);
    let layer = LayerId(23);
    let b = &first.plan.branches[0];
    let output = first.run.layer_output(&b.solids.paths, layer).unwrap();
    assert!(output.paths.iter().any(|p| p.points.len() > 4));
    let inputs = first.plan.setting_inputs(&b.solids.paths.node, layer);
    assert_eq!(
        inputs.numeric,
        [OptionKey::SolidWidth, OptionKey::LayerHeight]
    );
    assert!(inputs.bead);
    p.routing = Routing::Scanlines;
    p.machine.speed.skin_mm_s = Speed::new(38);
    p.detect_floating_vertical_shell = false;
    plate.get_mut(id).unwrap().offset[0] += 1.;
    let warm = preview(&s, &plate, p);
    let b = &warm.plan.branches[0];
    for node in [
        &b.solids.draft.as_ref().unwrap().node,
        &b.solids.paths.node,
        &b.solids.seamed.node,
    ] {
        assert_eq!(warm.run.stats(node).computed, 0, "{}", node.name);
    }
    assert_eq!(
        output.fingerprint(),
        warm.run
            .layer_output(&b.solids.paths, layer)
            .unwrap()
            .fingerprint()
    );
    p.widths.solid_um += 20;
    let wider = preview(&s, &plate, p);
    let b = &wider.plan.branches[0];
    assert!(wider.run.stats(&b.solids.paths.node).computed > 0);
    assert_ne!(
        output.fingerprint(),
        wider
            .run
            .layer_output(&b.solids.paths, layer)
            .unwrap()
            .fingerprint()
    );
}

#[test]
fn routing_a_split_rim_reuses_geometry_and_preserves_every_deposit() {
    let s = Slicer::default();
    let plate = block(true);
    let run = |s: &Slicer, routing| {
        let mut p = shell_options();
        p.detect_narrow_internal_solid_infill = false;
        p.routing = routing;
        preview(s, &plate, p)
    };
    let scan = run(&s, Routing::Scanlines);
    let short = run(&s, Routing::Shorter);
    let b = &short.plan.branches[0];
    assert!(short.run.stats(&b.order.node).computed > 0);
    for node in [
        &b.solids.paths.node,
        &b.connected_infill.node,
        &b.perimeters.node,
    ] {
        assert_eq!(short.run.stats(node).computed, 0, "{}", node.name);
    }

    let rim = |r: &Report| {
        let mut previous: Option<[i64; 3]> = None;
        let mut travel = 0.;
        let mut edges = Vec::new();
        for (a, m) in r.machine.print.segments() {
            if m.kind != MoveKind::Line(Fill::Solid) {
                continue;
            }
            if let Some([x, y, z]) = previous
                && a[2] == z
            {
                travel += ((x - a[0]) as f64).hypot((y - a[1]) as f64);
            }
            previous = Some(m.to);
            edges.push((a.min(m.to), a.max(m.to), m.width_um, m.height_um));
        }
        edges.sort_unstable();
        (edges, travel)
    };
    let (old, before) = rim(&scan);
    let (new, after) = rim(&short);
    assert_eq!(old, new);
    assert!(after < before / 2., "{before} → {after}");
    let cold = run(&Slicer::default(), Routing::Shorter);
    assert_eq!(cold.gcode.fingerprint(), short.gcode.fingerprint());
    let undo = run(&s, Routing::Scanlines);
    assert!(undo.run.stage_stats().all(|stat| stat.computed == 0));
    assert_eq!(undo.gcode.fingerprint(), scan.gcode.fingerprint());
}

#[test]
fn studio_bridge_rims_leave_room_for_the_hole_and_the_outer_walls() {
    let s = Slicer::default();
    let plate = block(true);
    for density in [15, 30, 85] {
        let st = slicer::Strength {
            top_layers: 5,
            density: slicer::Density::new(density).unwrap(),
            ..Default::default()
        };
        let r = with_strength(&s, &plate, shell_options(), st);
        let b = &r.plan.branches[0];
        let part = &r.plate.objects[0];
        let layer = LayerId(19);
        let paths = &part.solid_paths[layer.0].paths;
        assert_eq!(paths.len(), 2);
        // Studio 02.09.02.62, same block and transforms as layer 10.
        // Compare geometry independently of seam vertex and orientation.
        let mut bounds = vec![];
        for p in paths {
            assert!(p.vertical && p.from_loop);
            assert_eq!(p.width_um, 383);
            assert_eq!(p.floating, [false; 4]);
            let (a, b) = (p.points[0], p.points[4]);
            assert_eq!((a[0] - b[0]).abs() + (a[1] - b[1]).abs(), 60);
            let mut xs: Vec<_> = p.points[..4].iter().map(|p| p[0]).collect();
            let mut ys: Vec<_> = p.points[..4].iter().map(|p| p[1]).collect();
            xs.sort_unstable();
            ys.sort_unstable();
            assert_eq!(xs, ys);
            bounds.push(xs);
        }
        bounds.sort_unstable();
        assert_eq!(
            bounds,
            [vec![965, 965, 19035, 19035], vec![6035, 6035, 13965, 13965]]
        );
        assert!(
            r.run
                .layer_output(&b.solids.rim, LayerId(18))
                .unwrap()
                .is_empty()
        );
        assert!(!r.run.layer_output(&b.solids.rim, layer).unwrap().is_empty());
        assert!(part.solid_paths[24].paths.is_empty());
        assert!(part.solid_paths[0].paths.is_empty());
        let mut moves = 0;
        for (i, m) in r.machine.print.moves.iter().enumerate() {
            if m.layer == layer && m.kind == MoveKind::Line(Fill::VerticalShell) {
                moves += 1;
                assert_eq!(r.machine.speed[i].requested_mm_s, 28.);
            }
        }
        assert_eq!(moves, 8);
        assert!(r.flow_audit().unwrap().issues.is_empty());
        if density == 15 {
            let expected = vec![
                vec![[1858, 18856], [1858, 1328], [4572, 1328], [4572, 18856]],
                vec![
                    [12714, 1144],
                    [12714, 5673],
                    [10000, 5673],
                    [10000, 1328],
                    [7286, 1328],
                    [7286, 5673],
                    [5673, 5673],
                    [5673, 14328],
                    [7286, 14328],
                    [7286, 18673],
                    [10000, 18673],
                    [10000, 14328],
                    [12714, 14328],
                    [12714, 18673],
                    [15428, 18673],
                    [15428, 1328],
                    [18142, 1328],
                    [18142, 18856],
                ],
            ];
            let actual = canonical(part.connected_infill[19].chains.clone());
            assert_eq!(actual.len(), expected.len());
            for (p, q) in actual.iter().zip(canonical(expected)) {
                assert_eq!(p.len(), q.len());
                for (u, v) in p.iter().flatten().zip(q.iter().flatten()) {
                    assert!((u - v).abs() <= 1);
                }
            }
        }
    }
}

#[test]
fn shell_edits_only_invalidate_the_consumers_of_each_stage() {
    let s = Slicer::default();
    let plate = block(true);
    let st = slicer::Strength {
        top_layers: 5,
        ..Default::default()
    };
    let mut p = shell_options();
    let on = with_strength(&s, &plate, p, st);
    p.detect_floating_vertical_shell = false;
    let off = with_strength(&s, &plate, p, st);
    let b = &off.plan.branches[0];
    for node in [
        &b.solids.paths.node,
        &b.solids.seamed.node,
        &b.order.node,
        &b.connected_infill.node,
    ] {
        assert_eq!(off.run.stats(node).computed, 0, "{}", node.name);
    }
    assert_eq!(on.gcode.fingerprint(), off.gcode.fingerprint());
    p.detect_narrow_internal_solid_infill = false;
    let raster = with_strength(&s, &plate, p, st);
    let b = &raster.plan.branches[0];
    assert!(b.solids.areas.is_none());
    assert!(
        raster.plate.objects[0].solid_paths[19]
            .paths
            .iter()
            .all(|p| !p.vertical)
    );
    for node in [
        &b.solids.rims.as_ref().unwrap().node,
        &b.connected_infill.node,
        &b.perimeters.node,
    ] {
        assert_eq!(raster.run.stats(node).computed, 0, "{}", node.name);
    }
    let mut faster = shell_options();
    faster.machine.speed.vertical_shell = slicer::SpeedOrPercent::Absolute(Speed::new(44));
    let changed = with_strength(&s, &plate, faster, st);
    let b = &changed.plan.branches[0];
    assert_eq!(changed.run.stats(&b.solids.marked.node).computed, 0);
    assert_eq!(
        changed.machine.print.fingerprint(),
        on.machine.print.fingerprint()
    );
    assert_ne!(changed.gcode.fingerprint(), on.gcode.fingerprint());
    assert_eq!(
        with_strength(&s, &plate, shell_options(), st)
            .gcode
            .fingerprint(),
        on.gcode.fingerprint()
    );
}

#[test]
fn slope_returns_slow_over_sparse_fill_without_reordering_the_object() {
    // Six sheared blocks from the offline Studio slope fixture.
    let mut model = Mesh::new();
    for (i, shear) in [1.2, 2.6, 3.8, 5.2, 7.2, 9.6].into_iter().enumerate() {
        let x = i as f32 * 25.;
        let block = Mesh::cuboid([x, 0., 0.], [x + 10., 15., 4.]);
        for tri in block.positions.as_chunks::<3>().0 {
            let [a, b, c] = tri.map(|[x, y, z]| [x + z * shear / 4., y, z]);
            model.push_triangle(a, b, c);
        }
    }
    let mut plate = Plate::default();
    plate.add("slopes", model).unwrap();
    let engine = Slicer::default();
    let mut p = shell_options();
    p.wall_resolution.max_deviation_um = 12;
    p.plane_side = mesh::PlaneSide::Solid;
    p.support_check = Some(Default::default());
    p.machine.speed.bridge_mm_s = Speed::new(50);
    p.machine.speed.skin_mm_s = Speed::new(250);
    let st = slicer::Strength {
        top_layers: 5,
        ..Default::default()
    };
    let on = with_strength(&engine, &plate, p, st);
    p.detect_floating_vertical_shell = false;
    let off = with_strength(&engine, &plate, p, st);
    let b = &off.plan.branches[0];
    assert_eq!(off.run.stats(&b.order.node).computed, 0);
    assert_eq!(off.run.stats(&b.solids.seamed.node).computed, 0);
    assert_eq!(
        on.plate.objects[0].order.fingerprint(),
        off.plate.objects[0].order.fingerprint()
    );
    let mut spans = 0;
    for (i, m) in on.machine.print.moves.iter().enumerate() {
        if m.kind == MoveKind::Line(Fill::FloatingShell) {
            spans += 1;
            assert_eq!(m.layer, LayerId(14));
            assert_eq!(on.machine.speed[i].requested_mm_s, 50.);
        }
    }
    assert_eq!(spans, 4);
    let support = &on.plan.branches[0].support.as_ref().unwrap().islands;
    let layer = LayerId(14);
    let deposits = on
        .machine
        .print
        .moves
        .iter()
        .filter(|m| m.layer == layer && m.kind != MoveKind::Travel)
        .count();
    assert_eq!(
        on.run.layer_output(support, layer).unwrap().deposits,
        deposits
    );
    assert!(
        off.machine
            .print
            .moves
            .iter()
            .all(|m| m.kind != MoveKind::Line(Fill::FloatingShell))
    );
    for (i, m) in off.machine.print.moves.iter().enumerate() {
        if m.kind == MoveKind::Line(Fill::VerticalShell) {
            assert_eq!(off.machine.speed[i].requested_mm_s, 200.);
        }
    }
    assert_ne!(on.gcode.fingerprint(), off.gcode.fingerprint());
    for (a, b) in on.plate.objects[0]
        .solid_paths
        .iter()
        .zip(off.plate.objects[0].solid_paths.iter())
    {
        assert_eq!(a.paths.len(), b.paths.len());
        for (split, original) in a.paths.iter().zip(&b.paths) {
            assert_eq!(split.points.first(), original.points.first());
            assert_eq!(split.points.last(), original.points.last());
            assert_eq!(split.width_um, original.width_um);
        }
    }
}
