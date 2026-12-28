use mesh::{Mesh, Plate, SliceSettings};
use slicer::{
    Action, Density, Fill, LIFT_UM, LayerId, MoveKind, Planning, Report, Routing, Seam, Sequence,
    Slicer, Speed, Strength, Travel,
};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::AtomicBool;

fn fixture() -> Plate {
    let mut plate = Plate::default();
    let a = plate.add("first", Mesh::cuboid([0.; 3], [12., 12., 2.])).unwrap();
    let b = plate.duplicate(a).unwrap();
    plate.get_mut(a).unwrap().offset = [1.25, 2.5, 0.];
    plate.get_mut(b).unwrap().offset = [30., 0., 0.];
    plate
}

fn preview(s: &Slicer, plate: &Plate, options: Planning) -> Report {
    let plan = s.plan_with(
        plate,
        SliceSettings::default(),
        Strength::default(),
        &HashMap::new(),
        options,
    );
    s.slice(plan, &AtomicBool::new(false)).unwrap()
}

fn ran(r: &Report) -> BTreeSet<&'static str> {
    r.run
        .events
        .values()
        .filter(|e| e.action == Action::Computed)
        .map(|e| e.node.name)
        .collect()
}

#[test]
fn seams_rotate_closed_walls_and_fill_snakes_in_local_space() {
    let p = fixture();
    let s = Slicer::default();
    let mut options = Planning::default();
    let r = preview(&s, &p, options);
    let print = &r.machine.print;
    assert_eq!(print.start, Some([1925, 13825, 200]));
    assert_eq!(print.moves[0].kind, MoveKind::Wall { depth: 1 });
    assert_eq!(Some(print.moves[3].to), print.start);
    assert_eq!(print.moves[4].kind, MoveKind::Travel);
    assert_eq!(print.moves[5].kind, MoveKind::Wall { depth: 0 });
    let rows: Vec<_> = print
        .moves
        .iter()
        .enumerate()
        .filter(|(_, m)| m.kind == MoveKind::Line(Fill::Bottom))
        .take(2)
        .map(|(i, m)| m.to[0] - print.start_of(i).unwrap()[0])
        .collect();
    assert!(rows[0] > 0 && rows[1] < 0);
    for kind in [Fill::Bottom, Fill::Top, Fill::Sparse] {
        assert!(print.moves.iter().any(|m| m.kind == MoveKind::Line(kind)));
    }
    let count: usize = r
        .layers
        .iter()
        .map(|l| l.walls * 4 + l.top_skin + l.bottom_skin)
        .sum::<usize>()
        + r.plate
            .objects
            .iter()
            .flat_map(|o| o.connected_infill.iter())
            .map(|paths| paths.segments().count())
            .sum::<usize>();
    assert_eq!(print.moves.len() - print.travels, count);
    options.seam = Seam::Front;
    let front = preview(&s, &p, options);
    assert_eq!(front.machine.print.start, Some([1925, 3175, 200]));
    assert_eq!(
        ran(&front),
        BTreeSet::from([
            "Commands",
            "Cooling",
            "Deposits",
            "Estimate",
            "Extrusion",
            "G-code",
            "Kinematics",
            "Layer times",
            "Lifecycle",
            "Motion limits",
            "Order paths",
            "Plate",
            "Print job",
            "Retraction",
            "Route candidates",
            "Select routes",
            "Timing",
            "Transfers",
            "Travel",
            "Validation",
            "Wall starts"
        ])
    );
    // Identical instances share the alternatives, even if their neighbours
    // make different routes win.
    for i in 0..front.layers.len() {
        let routes = |slot: usize| {
            front
                .run
                .layer_output(
                    front.plan.branches[slot].route_candidates.as_ref().unwrap(),
                    LayerId(i),
                )
                .unwrap()
                .fingerprint()
        };
        assert_eq!(routes(0), routes(1));
    }
    assert_eq!(
        front.plate.objects[0].walls.fingerprint(),
        r.plate.objects[0].walls.fingerprint()
    );
}

#[test]
fn schedules_have_real_visits_and_continuous_travel_across_objects() {
    let mut p = fixture();
    let b = p.objects()[1].id;
    p.get_mut(b).unwrap().offset[2] = 0.4;
    let s = Slicer::default();
    let mut options = Planning::default();
    let by_layer = preview(&s, &p, options);
    let schedule = by_layer.run.output(&by_layer.plan.schedule).unwrap();
    assert_eq!(schedule.len(), 20);
    assert!(schedule.windows(2).all(|v| v[0].layer <= v[1].layer));
    assert_eq!(schedule[3].layer, LayerId(2));
    assert_eq!(schedule[3].slot, 1);
    options.sequence = Sequence::ByObject;
    let sequential = preview(&s, &p, options);
    assert_eq!(
        ran(&sequential),
        BTreeSet::from([
            "Commands",
            "Cooling",
            "Deposits",
            "Estimate",
            "Extrusion",
            "G-code",
            "Kinematics",
            "Layer times",
            "Motion limits",
            "Outline for the print head",
            "Plate",
            "Print job",
            "Retraction",
            "Schedule",
            "Select routes",
            "Speed",
            "Thermal",
            "Timing",
            "Transfers",
            "Travel",
            "Validation"
        ])
    );
    let visits = sequential.run.output(&sequential.plan.schedule).unwrap();
    assert_eq!(visits[9].layer, LayerId(9));
    assert_eq!(visits[10].layer, LayerId(2));
    let print = &sequential.machine.print;
    let i = print.moves.iter().position(|m| m.object == b).unwrap();
    assert_eq!(print.moves[i].to, [30675, 11325, 2000]);
    assert_eq!(print.moves[i + 1].to, [30675, 11325, 600]);
    assert!(print.moves[i..=i + 1].iter().all(|m| m.kind == MoveKind::Travel));
    assert!(print.moves[i..].iter().all(|m| m.object == b));
    options.travel = Travel::Lift;
    let lifted = preview(&s, &p, options);
    assert_eq!(
        ran(&lifted),
        BTreeSet::from([
            "Commands",
            "Cooling",
            "Estimate",
            "Extrusion",
            "G-code",
            "Kinematics",
            "Layer times",
            "Motion limits",
            "Print job",
            "Retraction",
            "Speed",
            "Timing",
            "Transfers",
            "Travel",
            "Validation"
        ])
    );
    assert!(lifted.machine.print.travels > print.travels);
    assert_eq!(lifted.machine.print.moves[4].to[2], 200 + LIFT_UM);
    for r in [&by_layer, &sequential, &lifted] {
        let visits = r.run.output(&r.plan.schedule).unwrap();
        let sequence = r.plan.planning.sequence;
        for (i, &v) in visits.iter().enumerate() {
            assert_eq!(sequence.index_of(visits, v), Some(i));
        }
        assert_eq!(
            sequence.index_of(
                visits,
                slicer::Visit {
                    slot: 1,
                    layer: LayerId(0)
                }
            ),
            None
        );
        for (i, m) in r.machine.print.moves.iter().enumerate() {
            let from = r.machine.print.start_of(i).unwrap();
            assert_ne!(from, m.to);
            if m.kind == MoveKind::Travel {
                assert_eq!(m.width_um, 0);
                assert_eq!(m.height_um, 0);
                assert!(from[2] == m.to[2] || from[..2] == m.to[..2]);
            } else {
                assert_eq!(m.width_um, 450);
                assert_eq!(m.height_um, 200);
                assert_eq!(from[2], m.to[2]);
                assert_eq!(m.to[2], (m.layer.0 as i64 + 1) * 200);
            }
        }
    }
}

#[test]
fn transfer_routes_and_retraction_can_be_requested_independently() {
    let p = fixture();
    let s = Slicer::default();
    let cancel = AtomicBool::new(false);
    let mut options = Planning {
        sequence: Sequence::ByObject,
        travel: Travel::Lift,
        ..Default::default()
    };
    let plan = s.plan_with(
        &p,
        Default::default(),
        Strength::default(),
        &Default::default(),
        options,
    );
    let decisions = s.engine.evaluate(&plan.retraction, &cancel).unwrap();
    assert!(decisions.output(&plan.transfers).is_some());
    assert!(decisions.output(&plan.print).is_none());
    let xyz = s.engine.evaluate(&plan.print, &cancel).unwrap();
    assert!(xyz.output(&plan.retraction).is_none());
    let transfers = xyz.output(&plan.transfers).unwrap();
    let print = &xyz.value;
    assert_eq!(
        transfers.iter().map(|t| t.moves.len()).sum::<usize>(),
        print.travels
    );
    assert!(transfers.iter().any(|t| t.gap.from[2] > t.gap.to[2]));
    for t in transfers.iter() {
        assert_eq!(print.start_of(t.moves.start), Some(t.gap.from));
        assert_eq!(print.start_of(t.moves.end), Some(t.gap.to));
        let next = print.moves[t.moves.end];
        assert_ne!(next.kind, MoveKind::Travel);
        let moves = &print.moves[t.moves.clone()];
        assert!(moves.iter().map(|m| m.to).eq(t.waypoints()));
        assert!(
            moves
                .iter()
                .all(|m| m.kind == MoveKind::Travel && m.object == next.object && m.layer == next.layer)
        );
    }
    options.machine.retraction.min_travel_um += 500;
    let edited = s.plan_with(
        &p,
        Default::default(),
        Strength::default(),
        &Default::default(),
        options,
    );
    let replay = s
        .engine
        .evaluate(&edited.print.zip(&edited.retraction), &cancel)
        .unwrap();
    assert_eq!(replay.value.0.fingerprint(), print.fingerprint());
    assert_eq!(
        replay
            .events
            .values()
            .filter(|e| e.action == Action::Computed)
            .map(|e| e.node.name)
            .collect::<Vec<_>>(),
        ["Retraction"]
    );
}

#[test]
fn translation_and_undo_reuse_local_order_and_visits() {
    let mut p = fixture();
    let s = Slicer::default();
    let a = p.objects()[0].id;
    let original = preview(&s, &p, Planning::default());
    p.get_mut(a).unwrap().offset[0] -= 2.;
    let moved = preview(&s, &p, Planning::default());
    assert_eq!(
        ran(&moved),
        BTreeSet::from([
            "Commands",
            "Cooling",
            "Deposits",
            "Estimate",
            "Extrusion",
            "G-code",
            "Kinematics",
            "Layer times",
            "Lifecycle",
            "Motion limits",
            "Plate",
            "Print job",
            "Retraction",
            "Select routes",
            "Timing",
            "Transfers",
            "Travel",
            "Validation"
        ])
    );
    assert_eq!(moved.machine.print.start.unwrap()[0], -75);
    let cold = preview(&Slicer::default(), &p, Planning::default());
    assert_eq!(
        cold.machine.print.fingerprint(),
        moved.machine.print.fingerprint()
    );
    p.get_mut(a).unwrap().offset[0] += 2.;
    let undo = preview(&s, &p, Planning::default());
    assert_eq!(
        undo.machine.print.fingerprint(),
        original.machine.print.fingerprint()
    );
    assert!(ran(&undo).is_empty());
}

#[test]
fn empty_layers_add_no_visits_or_synthetic_origin_moves() {
    let p = fixture();
    let s = Slicer::default();
    let no_paths = Strength {
        walls: 0,
        top_layers: 0,
        bottom_layers: 0,
        density: Density::new(0).unwrap(),
        ..Default::default()
    };
    let plan = s.plan(&p, SliceSettings::default(), no_paths, &HashMap::new());
    let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
    assert!(r.run.output(&r.plan.schedule).unwrap().is_empty());
    let selected = r
        .run
        .output(r.plan.route_selection.as_ref().unwrap())
        .unwrap();
    assert!(selected.decisions.is_empty());
    assert_eq!(selected.total_nm(), 0);
    assert_eq!(r.machine.print.start, None);
    assert!(r.machine.print.moves.is_empty());
    assert_eq!(r.machine.print.start_of(0), None);
}

#[test]
fn unchanged_sequence_reuses_motion_and_unequal_layer_heights_survive() {
    let mut p = fixture();
    let b = p.objects()[1].id;
    p.set_visible(b, false);
    let s = Slicer::default();
    let run = |sequence| {
        let options = Planning {
            sequence,
            ..Planning::default()
        };
        let settings = SliceSettings {
            first_layer_height: 0.3,
            layer_height: 0.16,
        };
        let plan = s.plan_with(&p, settings, Strength::default(), &HashMap::new(), options);
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let by_layer = run(Sequence::ByLayer);
    let by_object = run(Sequence::ByObject);
    assert_eq!(ran(&by_object), BTreeSet::from(["Schedule"]));
    assert_eq!(
        by_layer.machine.print.fingerprint(),
        by_object.machine.print.fingerprint()
    );
    let print = &by_object.machine.print;
    assert_eq!(print.segments().count(), print.moves.len());
    for (i, (from, m)) in print.segments().enumerate() {
        assert_eq!(Some(from), print.start_of(i));
        if m.kind != MoveKind::Travel {
            assert_eq!(m.height_um, if m.layer.0 == 0 { 300 } else { 160 });
            assert_eq!(m.to[2], 300 + 160 * m.layer.0 as i64);
        }
    }
}

fn frame() -> Plate {
    let mut shape = Mesh::cuboid([0.; 3], [20., 20., 2.]);
    let hole = Mesh::cuboid([6., 6., 0.], [14., 14., 2.]);
    for t in hole.positions.as_chunks::<3>().0 {
        shape.push_triangle(t[2], t[1], t[0]);
    }
    let mut p = Plate::default();
    let a = p.add("frame", shape).unwrap();
    p.get_mut(a).unwrap().offset = [0.; 3];
    p
}

#[test]
fn split_scanlines_traverse_holes_without_extruding_across_them() {
    let r = preview(
        &Slicer::default(),
        &frame(),
        Planning {
            routing: Routing::Scanlines,
            ..Default::default()
        },
    );
    let mut seen = [false; 2];
    let mut last: Option<slicer::Position> = None;
    for (from, m) in r.machine.print.segments() {
        if m.layer != LayerId(0)
            || m.kind != MoveKind::Line(Fill::Bottom)
            || !(6000..14000).contains(&from[1])
        {
            continue;
        }
        let positive = from[0] < m.to[0];
        assert!(from[0].max(m.to[0]) <= 6000 || from[0].min(m.to[0]) >= 14000);
        if let Some([x, y, _]) = last
            && y == from[1]
        {
            assert_eq!(positive, x < from[0]);
            seen[positive as usize] = true;
        }
        last = Some(m.to);
    }
    assert_eq!(seen, [true, true]);
}

#[test]
fn rejects_unrepresentable_placements_before_motion() {
    let mut p = fixture();
    let a = p.objects()[0].id;
    p.get_mut(a).unwrap().offset[0] = f64::MAX;
    let s = Slicer::default();
    let plan = s.plan(&p, Default::default(), Default::default(), &Default::default());
    assert!(
        s.slice(plan, &AtomicBool::new(false))
            .err()
            .unwrap()
            .contains("placement")
    );
}

#[test]
fn shorter_routes_only_permute_existing_deposits_within_roles() {
    let s = Slicer::default();
    let p = frame();
    let run = |routing| {
        preview(
            &s,
            &p,
            Planning {
                routing,
                ..Default::default()
            },
        )
    };
    let baseline = run(Routing::Scanlines);
    let routed = run(Routing::Shorter);
    assert!(ran(&routed).contains("Order paths"));
    for stage in [
        "Walls",
        "Split fill",
        "Infill",
        "Bottom skin",
        "Top skin",
        "Schedule",
    ] {
        assert!(!ran(&routed).contains(stage), "{stage}");
    }
    let travel = |r: &Report| {
        let mut lengths = vec![0.; r.layers.len()];
        for (start, m) in r
            .machine
            .print
            .segments()
            .filter(|(_, m)| m.kind == MoveKind::Travel)
        {
            lengths[m.layer.0] += ((m.to[0] - start[0]) as f64).hypot((m.to[1] - start[1]) as f64);
        }
        lengths
    };
    let old = travel(&baseline);
    let new = travel(&routed);
    let selected = routed
        .run
        .output(routed.plan.route_selection.as_ref().unwrap())
        .unwrap();
    assert!(selected.total_nm() <= selected.baseline_nm);
    assert!(
        (new.iter().sum::<f64>() * 1000. - selected.total_nm() as f64).abs() <= new.len() as f64
    );
    assert!(new.iter().sum::<f64>() < old.iter().sum::<f64>());
    let deposits = |r: &Report| {
        let mut features = Vec::new();
        let mut segments = HashMap::new();
        for (mut a, m) in r
            .machine
            .print
            .segments()
            .filter(|(_, m)| m.kind != MoveKind::Travel)
        {
            let mut b = m.to;
            if matches!(m.kind, MoveKind::Line(_)) && a > b {
                std::mem::swap(&mut a, &mut b);
            }
            if let MoveKind::Line(fill) = m.kind {
                features.push((m.layer, fill));
            }
            *segments
                .entry((m.layer, m.kind, m.width_um, m.height_um, a, b))
                .or_insert(0usize) += 1;
        }
        (features, segments)
    };
    assert_eq!(deposits(&baseline), deposits(&routed));
    assert!(baseline.plan.route_selection.is_none());
    assert!(baseline.plan.branches[0].route_candidates.is_none());
    for (i, scan) in baseline.plate.objects[0].order.iter().enumerate() {
        let routes = routed
            .run
            .layer_output(
                routed.plan.branches[0].route_candidates.as_ref().unwrap(),
                LayerId(i),
            )
            .unwrap();
        let fallback = &routes.orders[0];
        assert_eq!(
            (scan.first(), scan.last()),
            (fallback.first(), fallback.last())
        );
    }
    for routing in [Routing::Scanlines, Routing::Shorter] {
        assert!(ran(&run(routing)).is_empty());
    }
}

#[test]
fn disjoint_islands_keep_local_inner_outer_and_sparse_chains_together() {
    use slicer::LocalPath;
    let mut model = Mesh::new();
    for x in [0., 40., 80.] {
        let tower = Mesh::cuboid([x, 0., 0.], [x + 12., 12., 4.]);
        for &[a, b, c] in tower.positions.as_chunks::<3>().0 {
            model.push_triangle(a, b, c);
        }
    }
    let mut plate = Plate::default();
    let id = plate.add("three islands", model).unwrap();
    let s = Slicer::default();
    let scan = preview(
        &s,
        &plate,
        Planning {
            routing: Routing::Scanlines,
            ..Default::default()
        },
    );
    assert!(scan.plan.branches[0].wall_nesting.is_none());
    let routed = preview(&s, &plate, Planning::default());
    let b = &routed.plan.branches[0];
    let tree = b.wall_nesting.as_ref().unwrap();
    let layer = LayerId(9);
    assert_eq!(routed.run.layer_output(tree, layer).unwrap().roots.len(), 3);
    assert_eq!(routed.run.stats(&b.walls.node).computed, 0);
    assert_eq!(routed.run.stats(&b.connected_infill.node).computed, 0);

    let original = &scan.plate.objects[0].order[layer.0];
    let part = &routed.plate.objects[0];
    let order = &part.order[layer.0];
    // Order paths preserves the scanline endpoints. The plate can now
    // finish on a different island to shorten the next layer change.
    let routes = routed
        .run
        .layer_output(b.route_candidates.as_ref().unwrap(), layer)
        .unwrap();
    let fixed = &routes.orders[0];
    assert_eq!(
        (original.first(), original.last()),
        (fixed.first(), fixed.last())
    );
    let selection = routed
        .run
        .output(routed.plan.route_selection.as_ref().unwrap())
        .unwrap();
    let chosen = selection.decisions[layer.0].candidate;
    assert_eq!(routes.kinds[chosen], slicer::RouteKind::Islands);
    assert_eq!(order.fingerprint(), routes.orders[chosen].fingerprint());
    assert_ne!(original.last(), order.last());
    let walls = &part.walls[layer.0].loops;
    let chains = &part.connected_infill[layer.0].chains;
    assert_eq!(chains.len(), 3);
    assert!(chains.iter().all(|chain| chain.len() > 2));
    let mut sequence = [vec![], vec![], vec![]];
    for &path in order.iter() {
        let (x, role) = match path {
            LocalPath::Wall { index, seam } => {
                assert!(original.contains(&path));
                let wall = &walls[index];
                (wall.points[seam][0], wall.depth)
            }
            LocalPath::Line {
                fill: Fill::Sparse,
                index,
                ..
            } => (chains[index][0][0], 2),
            other => panic!("unexpected path {other:?}"),
        };
        sequence[(x / 40000) as usize].push(role);
    }
    for island in sequence {
        assert_eq!(island, [1, 0, 2]);
    }
    let travel = |r: &Report| {
        r.machine
            .print
            .segments()
            .filter(|(a, m)| m.layer == layer && a[2] == m.to[2] && m.kind == MoveKind::Travel)
            .map(|(a, m)| ((a[0] - m.to[0]) as f64).hypot((a[1] - m.to[1]) as f64))
            .sum::<f64>()
    };
    assert!(travel(&routed) < travel(&scan) * 0.6);
    let deposits = |r: &Report| {
        let mut edges = HashMap::new();
        for (mut a, m) in r
            .machine
            .print
            .segments()
            .filter(|(_, m)| m.kind != MoveKind::Travel)
        {
            let mut end = m.to;
            if matches!(m.kind, MoveKind::Line(_)) && a > end {
                std::mem::swap(&mut a, &mut end);
            }
            *edges
                .entry((m.kind, a, end, m.width_um, m.height_um))
                .or_insert(0usize) += 1;
        }
        edges
    };
    assert_eq!(deposits(&routed), deposits(&scan));
    assert_eq!(
        preview(&Slicer::default(), &plate, Planning::default())
            .gcode
            .fingerprint(),
        routed.gcode.fingerprint()
    );

    let strength = Strength {
        density: Density::new(32).unwrap(),
        ..Default::default()
    };
    let changed = s
        .slice(
            s.plan(&plate, Default::default(), strength, &HashMap::new()),
            &AtomicBool::new(false),
        )
        .unwrap();
    assert!(!ran(&changed).contains("Wall nesting"));
    assert!(ran(&changed).contains("Order paths"));
    let undo = preview(&s, &plate, Planning::default());
    assert!(ran(&undo).is_empty());
    plate.get_mut(id).unwrap().offset[0] += 5.;
    let moved = preview(&s, &plate, Planning::default());
    assert!(!ran(&moved).contains("Wall nesting"));
    assert!(!ran(&moved).contains("Order paths"));
    assert_eq!(
        moved.plate.objects[0].order.fingerprint(),
        part.order.fingerprint()
    );
}

#[test]
fn aligned_gapped_islands_preserve_wall_bands_and_reuse_order_after_motion_edits() {
    // Each tower shifts a little every layer to create partial overhangs.
    let mut model = Mesh::new();
    for (x, y) in [(0., 0.), (20., 28.), (44., 0.), (68., 28.)] {
        let tower = Mesh::cuboid([x, y, 0.], [x + 12., y + 12., 3.]);
        for &[a, b, c] in tower.positions.as_chunks::<3>().0 {
            model.push_triangle(a, b, c);
        }
    }
    for p in &mut model.positions {
        p[0] += 1.2 * p[2];
    }
    let mut plate = Plate::default();
    let id = plate.add("leaning towers", model).unwrap();
    let s = Slicer::default();
    let mut options = Planning {
        seam: Seam::Aligned,
        seam_gap_um: 60,
        support_check: Some(Default::default()),
        ..Default::default()
    };
    options.machine.speed.overhang_wall_mm_s = Some(Speed::new(10));
    options.machine.speed.overhang_bands_mm_s = [0, 50, 30, 10].map(Speed::new);
    let scan = preview(
        &s,
        &plate,
        Planning {
            routing: Routing::Scanlines,
            ..options
        },
    );
    let routed = preview(&s, &plate, options);
    let part = &routed.plate.objects[0];
    let original = &scan.plate.objects[0];
    assert_eq!(
        original.wall_starts.fingerprint(),
        part.wall_starts.fingerprint()
    );
    assert_eq!(
        original.connected_infill.fingerprint(),
        part.connected_infill.fingerprint()
    );
    for (layer, order) in part.order.iter().enumerate() {
        let baseline = &original.order[layer];
        let routes = routed
            .run
            .layer_output(
                routed.plan.branches[0].route_candidates.as_ref().unwrap(),
                LayerId(layer),
            )
            .unwrap();
        let fixed = &routes.orders[0];
        assert_eq!(
            (fixed.first(), fixed.last()),
            (baseline.first(), baseline.last())
        );
        assert!(
            routes
                .orders
                .iter()
                .any(|o| o.fingerprint() == order.fingerprint())
        );
        assert!(part.wall_starts[layer].iter().all(|w| w.entry != w.exit));
        assert_eq!(order.len(), baseline.len());
    }
    let wall_edges = |r: &Report| {
        let bands: HashMap<_, _> = r
            .run
            .output(&r.plan.overhangs)
            .unwrap()
            .iter()
            .map(|w| (w.index, w.band))
            .collect();
        assert!(
            bands
                .values()
                .any(|b| matches!(b, slicer::WallBand::Partial(_)))
        );
        let mut edges = Vec::new();
        for (i, (from, m)) in r.machine.print.segments().enumerate() {
            if let MoveKind::Wall { depth } = m.kind {
                edges.push((
                    from,
                    m.to,
                    depth,
                    m.width_um,
                    m.height_um,
                    bands.get(&i).copied(),
                ));
            }
        }
        edges.sort_unstable();
        edges
    };
    assert_eq!(wall_edges(&scan), wall_edges(&routed));
    let wall_gaps = |object: &slicer::PlacedPaths| {
        let mut length = 0.;
        for (layer, order) in object.order.iter().enumerate() {
            let starts = &object.wall_starts[layer];
            for pair in order.array_windows() {
                use slicer::LocalPath::Wall;
                if let [Wall { index: a, .. }, Wall { index: b, .. }] = *pair {
                    let [x, y] = starts[a].exit;
                    let [u, v] = starts[b].entry;
                    length += ((u - x) as f64).hypot((v - y) as f64);
                }
            }
        }
        length
    };
    assert!(wall_gaps(part) < wall_gaps(original));
    let cold = preview(&Slicer::default(), &plate, options);
    assert_eq!(
        part.order.fingerprint(),
        cold.plate.objects[0].order.fingerprint()
    );
    plate.get_mut(id).unwrap().offset[0] += 1.25;
    options.machine.retraction.min_travel_um += 500;
    options.machine.speed.wall_mm_s = Speed::new(50);
    options.travel = Travel::Lift;
    let moved = preview(&s, &plate, options);
    assert!(!ran(&moved).contains("Order paths"));
    assert_eq!(
        part.order.fingerprint(),
        moved.plate.objects[0].order.fingerprint()
    );
}
