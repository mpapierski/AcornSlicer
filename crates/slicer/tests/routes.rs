// SPDX-License-Identifier: AGPL-3.0-only
use mesh::{Mesh, Plate};
use slicer::{
    Action, Density, Fill, LayerId, LocalPath, MoveKind, Overrides, Planning, Report,
    RouteCandidates, RouteKind, RouteSelection, Seam, Sequence, Slicer, Speed, Strength, Travel,
};
use std::sync::atomic::AtomicBool;

fn routes(r: &Report, slot: usize, layer: LayerId) -> &RouteCandidates {
    r.run
        .layer_output(
            r.plan.branches[slot].route_candidates.as_ref().unwrap(),
            layer,
        )
        .unwrap()
}

fn selection(r: &Report) -> &RouteSelection {
    r.run
        .output(r.plan.route_selection.as_ref().unwrap())
        .unwrap()
}

fn check_all(r: &Report) {
    let visits = r.run.output(&r.plan.schedule).unwrap();
    let selection = selection(r);
    assert_eq!(selection.decisions.len(), visits.len());
    assert!(selection.total_nm() <= selection.baseline_nm);
    let mut previous = None;
    let mut total = 0;
    for (visit, d) in visits.iter().zip(&selection.decisions) {
        let layer = visit.layer;
        let part = &r.plate.objects[visit.slot];
        let candidates = routes(r, visit.slot, layer);
        assert_eq!(candidates.orders.len(), candidates.costs.len());
        assert_eq!(candidates.kinds.len(), candidates.costs.len());
        assert_eq!(candidates.kinds[0], RouteKind::Baseline);
        assert!((1..=8).contains(&candidates.orders.len()));
        let baseline = r
            .run
            .layer_output(&r.plan.branches[visit.slot].order, layer)
            .unwrap();
        assert_eq!(baseline.fingerprint(), candidates.orders[0].fingerprint());
        assert_eq!(
            part.order[layer.0].fingerprint(),
            candidates.orders[d.candidate].fingerprint()
        );
        // Independently expand every alternative, retaining directed walls
        // and comparing complete deposited edge multisets including roles.
        let mut original = None;
        for (order, price) in candidates.orders.iter().zip(candidates.costs.iter()) {
            let mut pieces = std::collections::HashMap::new();
            let mut internal = 0.;
            let mut last = price.entry;
            part.for_each_segment(layer, order, |mut a, mut b, kind, width| {
                internal += ((last[0] - a[0]) as f64).hypot((last[1] - a[1]) as f64);
                last = b;
                if matches!(kind, MoveKind::Line(_)) && a > b {
                    std::mem::swap(&mut a, &mut b);
                }
                *pieces.entry((a, b, kind, width)).or_insert(0) += 1;
            });
            assert_eq!(last, price.exit);
            assert_eq!((internal * 1000.).round() as u64, price.internal_nm);
            assert_eq!(&pieces, original.get_or_insert_with(|| pieces.clone()));
        }
        let chosen = candidates.costs[d.candidate];
        let [dx, dy] = part.offset().map(|x| (x as f64 * 1000.).round() as i64);
        let world = |[x, y]: [i64; 2]| [x + dx, y + dy];
        let [x, y] = world(chosen.entry);
        let incoming = previous.map_or(0, |[u, v]: [i64; 2]| {
            (((x - u) as f64).hypot((y - v) as f64) * 1000.).round() as u64
        });
        assert_eq!(d.incoming_nm, incoming);
        total += u128::from(incoming) + u128::from(chosen.internal_nm);
        assert_eq!(total, d.cumulative_nm);
        previous = Some(world(chosen.exit));
    }
    let gaps = &r.run.output(&r.plan.deposits).unwrap().gaps;
    let xy = gaps
        .iter()
        .map(|g| ((g.to[0] - g.from[0]) as f64).hypot((g.to[1] - g.from[1]) as f64))
        .sum::<f64>();
    assert!((total as f64 - xy * 1000.).abs() <= visits.len() as f64);
}

#[test]
fn local_alternatives_keep_directed_holes_seams_and_complete_chains() {
    let mut frame = Mesh::cuboid([0.; 3], [24., 20., 2.]);
    let hole = Mesh::cuboid([4., 6., 0.], [12., 14., 2.]);
    for &[a, b, c] in hole.positions.as_chunks::<3>().0 {
        frame.push_triangle(c, b, a);
    }
    let mut p = Plate::default();
    p.add("frame", frame).unwrap();
    let s = Slicer::default();
    for seam in [Seam::Aligned, Seam::Front, Seam::Rear] {
        let plan = s.plan_with(
            &p,
            Default::default(),
            Strength::default(),
            &Default::default(),
            Planning {
                seam,
                seam_gap_um: 60,
                ..Default::default()
            },
        );
        let port = plan.branches[0].route_candidates.as_ref().unwrap();
        let layer = LayerId(4);
        let local = s
            .engine
            .evaluate(&port.get_optional(layer), &AtomicBool::new(false))
            .unwrap();
        assert!(local.output(&plan.schedule).is_none());
        assert!(local.output(&plan.placements).is_none());
        assert!(
            local
                .output(plan.route_selection.as_ref().unwrap())
                .is_none()
        );
        assert!(local.output(&plan.print).is_none());
        let r = s
            .slice(plan.with_replay(), &AtomicBool::new(false))
            .unwrap();
        check_all(&r);
        assert_eq!(r.checks().unwrap().errors(), 0);
        let part = &r.plate.objects[0];
        let routes = routes(&r, 0, layer);
        assert!(
            part.connected_infill[layer.0]
                .chains
                .iter()
                .any(|c| c.len() > 2)
        );
        let mut alternate_entry = false;
        for order in &routes.orders {
            assert!(order[4..].iter().all(|p| matches!(
                p,
                LocalPath::Line {
                    fill: Fill::Sparse,
                    ..
                }
            )));
            if order.first() == routes.orders[0].first() {
                continue;
            }
            alternate_entry = true;
            let order: Vec<_> = order[..4]
                .iter()
                .map(|path| {
                    let LocalPath::Wall { index, seam } = *path else {
                        panic!("fill before walls")
                    };
                    let start = part.wall_starts[layer.0][index];
                    assert_eq!(seam, start.edge);
                    assert_ne!(start.entry, start.exit);
                    let wall = &part.walls[layer.0].loops[index];
                    let hole = wall.points.iter().all(|p| p[0] > 2000 && p[0] < 14000);
                    (hole, wall.depth)
                })
                .collect();
            assert_eq!(order, [(true, 1), (true, 0), (false, 1), (false, 0)]);
        }
        assert!(alternate_entry);
    }
}

#[test]
fn whole_island_routes_preserve_deposits_and_are_reused_after_placement() {
    let mut model = Mesh::new();
    for x in [0., 32., 64.] {
        let tower = Mesh::cuboid([x, 0., 0.], [x + 12., 12., 2.]);
        model.positions.extend(tower.positions);
        model.normals.extend(tower.normals);
    }
    let mut plate = Plate::default();
    let id = plate.add("three islands", model).unwrap();
    let run = |s: &Slicer, plate: &Plate| {
        let plan = s.plan_with(
            plate,
            Default::default(),
            Strength::default(),
            &Default::default(),
            Planning {
                classic: Some(Default::default()),
                seam_gap_um: 60,
                ..Default::default()
            },
        );
        s.slice(plan.with_replay(), &AtomicBool::new(false))
            .unwrap()
    };
    let s = Slicer::default();
    let first = run(&s, &plate);
    check_all(&first);
    let selected = selection(&first);
    assert!(selected.total_nm() < selected.baseline_nm);
    assert!(
        selected.decisions.iter().enumerate().any(|(i, d)| {
            routes(&first, 0, LayerId(i)).kinds[d.candidate] == RouteKind::Islands
        })
    );
    let part = &first.plate.objects[0];
    for i in 0..part.order.len() {
        let layer = LayerId(i);
        let r = routes(&first, 0, layer);
        // The narrowest distance between towers is 20 mm. Each island
        // candidate must cross between towers exactly twice, in any order.
        for (kind, order) in r.kinds.iter().zip(&r.orders) {
            if *kind != RouteKind::Islands {
                continue;
            }
            let mut last = None;
            let mut crossings = 0;
            part.for_each_segment(layer, order, |a, b, _, _| {
                if last.is_some_and(|x: i64| x.abs_diff(a[0]) >= 20000) {
                    crossings += 1;
                }
                last = Some(b[0]);
            });
            assert_eq!(crossings, 2);
        }
    }
    assert_eq!(first.checks().unwrap().errors(), 0);
    assert_eq!(
        first.gcode.fingerprint(),
        run(&Slicer::default(), &plate).gcode.fingerprint()
    );
    plate.get_mut(id).unwrap().offset[0] += 5.;
    let moved = run(&s, &plate);
    let b = &moved.plan.branches[0];
    for node in [&b.order.node, &b.route_candidates.as_ref().unwrap().node] {
        assert_eq!(moved.run.stats(node).computed, 0);
    }
    assert_eq!(
        moved
            .event(moved.plan.route_selection.as_ref().unwrap())
            .unwrap()
            .action,
        Action::Reused
    );
}

#[test]
fn placement_sequence_and_machine_edits_reuse_the_local_search() {
    let mut plate = Plate::default();
    let a = plate
        .add("first", Mesh::cuboid([0.; 3], [20., 20., 2.]))
        .unwrap();
    let b = plate.duplicate(a).unwrap();
    plate.get_mut(a).unwrap().offset = [60., 60., 0.];
    plate.get_mut(b).unwrap().offset = [105., 80., 0.];
    let engine = Slicer::default();
    let run = |engine: &Slicer, plate: &Plate, options: Planning, overrides: &_| {
        let plan = engine.plan_with(
            plate,
            Default::default(),
            Strength::default(),
            overrides,
            options,
        );
        engine.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let mut options = Planning::default();
    let overrides = Default::default();
    let first = run(&engine, &plate, options, &overrides);
    check_all(&first);
    let unchanged = |r: &Report, slot: usize| {
        let b = &r.plan.branches[slot];
        for node in [
            &b.order.node,
            &b.route_candidates.as_ref().unwrap().node,
            &b.connected_infill.node,
            &b.wall_starts.node,
            &b.walls.node,
        ] {
            assert_eq!(r.run.stats(node).computed, 0, "{}", node.name);
        }
    };
    let action = |r: &Report| {
        r.event(r.plan.route_selection.as_ref().unwrap())
            .unwrap()
            .action
    };
    plate.get_mut(b).unwrap().offset = [5., 10., 0.];
    let moved = run(&engine, &plate, options, &overrides);
    check_all(&moved);
    assert_eq!(action(&moved), Action::Computed);
    assert_eq!(
        moved.event(&moved.plan.schedule).unwrap().action,
        Action::Reused
    );
    assert!(
        first
            .plate
            .objects
            .iter()
            .zip(&moved.plate.objects)
            .any(|(a, b)| a.order.fingerprint() != b.order.fingerprint())
    );
    for id in [a, b] {
        plate.get_mut(id).unwrap().offset[0] += 12.;
    }
    let translated = run(&engine, &plate, options, &overrides);
    assert_eq!(action(&translated), Action::Reused);
    options.sequence = Sequence::ByObject;
    let sequential = run(&engine, &plate, options, &overrides);
    check_all(&sequential);
    assert_eq!(action(&sequential), Action::Computed);
    let cold = run(&Slicer::default(), &plate, options, &overrides);
    assert_eq!(selection(&sequential).decisions, selection(&cold).decisions);
    assert_eq!(sequential.gcode.fingerprint(), cold.gcode.fingerprint());
    options.machine.retraction.min_travel_um += 800;
    options.machine.speed.wall_mm_s = Speed::new(50);
    options.travel = Travel::Lift;
    let machine = run(&engine, &plate, options, &overrides);
    assert_eq!(action(&machine), Action::Reused);
    for r in [&moved, &translated, &sequential, &machine] {
        unchanged(r, 0);
        unchanged(r, 1);
    }
    let overrides = [(
        b,
        Overrides {
            density: Density::new(28),
            ..Default::default()
        },
    )]
    .into();
    let edited = run(&engine, &plate, options, &overrides);
    unchanged(&edited, 0);
    assert!(
        edited
            .run
            .stats(
                &edited.plan.branches[1]
                    .route_candidates
                    .as_ref()
                    .unwrap()
                    .node
            )
            .computed
            > 0
    );
    assert_eq!(action(&edited), Action::Computed);
    check_all(&edited);
}

#[test]
fn studio_prices_sibling_holes_from_the_mesh_center_in_any_stl_frame() {
    let slicer = Slicer::default();
    let run = |shift: f32, placed: f32| {
        let mut frame = Mesh::cuboid([shift, 0., 0.], [shift + 40., 24., 2.]);
        for x in [6., 20.] {
            let opening = Mesh::cuboid([shift + x - 3., 9., 0.], [shift + x + 3., 15., 2.]);
            for &[a, b, c] in opening.positions.as_chunks::<3>().0 {
                frame.push_triangle(c, b, a);
            }
        }
        let mut plate = Plate::default();
        let id = plate.add("two openings", frame).unwrap();
        plate.get_mut(id).unwrap().offset = [f64::from(placed - shift), 60., 0.];
        let plan = slicer.plan_with(
            &plate,
            Default::default(),
            Strength::default(),
            &Default::default(),
            Planning {
                classic: Some(Default::default()),
                routing: slicer::Routing::Studio,
                ..Default::default()
            },
        );
        let report = slicer
            .slice(plan.with_replay(), &AtomicBool::new(false))
            .unwrap();
        assert_eq!(report.checks().unwrap().errors(), 0);
        let part = &report.plate.objects[0];
        let wall_centers: Vec<_> = part.order[4]
            .iter()
            .filter_map(|path| {
                let LocalPath::Wall { index, .. } = *path else {
                    return None;
                };
                let wall = &part.walls[4].loops[index];
                let min = wall.points.iter().map(|p| p[0]).min().unwrap();
                let max = wall.points.iter().map(|p| p[0]).max().unwrap();
                Some(((min + max) / 2 - (shift * 1000.) as i64, max - min < 12_000))
            })
            .collect();
        let computed = report
            .run
            .stats(&report.plan.branches[0].order.node)
            .computed;
        (wall_centers, computed)
    };
    // Both holes precede the enclosing loops. Their sibling list starts
    // at the hole near the object centre, even far from the STL origin.
    let (visits, _) = run(0., 50.);
    assert_eq!(
        visits,
        [
            (20_000, true),
            (20_000, true),
            (6_000, true),
            (6_000, true),
            (20_000, false),
            (20_000, false)
        ]
    );
    assert_eq!(run(-100., 50.).0, visits);
    assert_eq!(run(30., 50.).0, visits);
    assert_eq!(run(0., 120.), (visits, 0));
}

#[test]
fn studio_keeps_whole_islands_and_reuses_their_order_across_edits() {
    use slicer::Routing;
    let mut model = Mesh::cuboid([0.; 3], [22., 22., 2.]);
    let hole = Mesh::cuboid([4., 4., 0.], [18., 18., 2.]);
    for &[a, b, c] in hole.positions.as_chunks::<3>().0 {
        model.push_triangle(c, b, a);
    }
    // A disconnected pillar inside the hole and two separate towers.
    for (x, y) in [(7., 7.), (40., 0.), (40., 20.)] {
        let tower = Mesh::cuboid([x, y, 0.], [x + 8., y + 8., 2.]);
        model.positions.extend(tower.positions);
        model.normals.extend(tower.normals);
    }
    let mut plate = Plate::default();
    let a = plate.add("frame and towers", model).unwrap();
    let b = plate.duplicate(a).unwrap();
    plate.get_mut(a).unwrap().offset = [55., 50., 0.];
    plate.get_mut(b).unwrap().offset = [155., 70., 0.];
    let engine = Slicer::default();
    let run = |s: &Slicer, plate: &Plate, planning: Planning, overrides: &_| {
        let plan = s.plan_with(
            plate,
            Default::default(),
            Strength::default(),
            overrides,
            planning,
        );
        let r = s
            .slice(plan.with_replay(), &AtomicBool::new(false))
            .unwrap();
        assert_eq!(r.checks().unwrap().errors(), 0);
        r
    };
    let options = Planning {
        classic: Some(Default::default()),
        seam_gap_um: 60,
        routing: Routing::Studio,
        ..Default::default()
    };
    let no_edits = Default::default();
    let first = run(&engine, &plate, options, &no_edits);
    let branch = &first.plan.branches[0];
    assert!(branch.route_candidates.is_none() && first.plan.route_selection.is_none());
    let islands = branch.island_order.as_ref().unwrap();
    let layer = LayerId(4);
    let visits = first.run.layer_output(islands, layer).unwrap();
    assert_eq!(visits.contours.len(), 4);
    // Compare the wall ownership with the island containing each
    // opening. Each connected component gets one uninterrupted visit.
    let part = &first.plate.objects[0];
    let mut visited = vec![];
    let mut filling = false;
    part.for_each_segment(layer, &part.order[layer.0], |p, _, kind, _| {
        let owner = visits
            .contours
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let lo = r
                    .iter()
                    .fold([i64::MAX; 2], |q, p| [q[0].min(p[0]), q[1].min(p[1])]);
                let hi = r
                    .iter()
                    .fold([i64::MIN; 2], |q, p| [q[0].max(p[0]), q[1].max(p[1])]);
                (p[0] >= lo[0] && p[0] <= hi[0] && p[1] >= lo[1] && p[1] <= hi[1])
                    .then_some((hi[0] - lo[0], i))
            })
            .min()
            .unwrap()
            .1;
        if visited.last() != Some(&owner) {
            assert!(matches!(kind, MoveKind::Wall { .. }));
            visited.push(owner);
            filling = false;
        }
        if matches!(kind, MoveKind::Wall { .. }) {
            assert!(!filling);
        } else {
            filling = true;
        }
    });
    assert_eq!(visited, [0, 1, 2, 3]);
    assert_eq!(
        first.gcode.fingerprint(),
        run(&Slicer::default(), &plate, options, &no_edits)
            .gcode
            .fingerprint()
    );
    let native = run(
        &engine,
        &plate,
        Planning {
            routing: Routing::Shorter,
            ..options
        },
        &no_edits,
    );
    for b in &native.plan.branches {
        assert!(b.island_order.is_none());
        for port in [
            &b.walls.node,
            &b.wall_starts.node,
            &b.connected_infill.node,
            &b.gap_paths.node,
        ] {
            assert_eq!(native.run.stats(port).computed, 0, "{}", port.name);
        }
    }
    let undo = run(&engine, &plate, options, &no_edits);
    assert_eq!(first.gcode.fingerprint(), undo.gcode.fingerprint());
    plate.get_mut(b).unwrap().offset[0] += 9.;
    let moved = run(
        &engine,
        &plate,
        Planning {
            sequence: Sequence::ByObject,
            travel: Travel::Lift,
            ..options
        },
        &no_edits,
    );
    let edits = [(
        b,
        Overrides {
            density: Density::new(31),
            ..Default::default()
        },
    )]
    .into();
    let edited = run(&engine, &plate, options, &edits);
    for r in [&undo, &moved, &edited] {
        for branch in &r.plan.branches {
            assert_eq!(
                r.run
                    .stats(&branch.island_order.as_ref().unwrap().node)
                    .computed,
                0
            );
            assert_eq!(
                r.run
                    .stats(&branch.wall_nesting.as_ref().unwrap().node)
                    .computed,
                0
            );
        }
        assert_eq!(r.run.stats(&r.plan.branches[0].order.node).computed, 0);
    }
    assert_eq!(
        moved.run.stats(&moved.plan.branches[1].order.node).computed,
        0
    );
    assert!(
        edited
            .run
            .stats(&edited.plan.branches[1].order.node)
            .computed
            > 0
    );
}
