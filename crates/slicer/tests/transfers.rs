//! Exercise the real typed graph, including lazy evaluation and undo.
use mesh::{Mesh, Plate};
use slicer::{
    Action, Crossing, HopSettings, HopStrategy, LayerId, LiftKind, MoveKind, OptionKey, Planning,
    Report, RetractionDecision, Slicer, Speed, Travel, WipeSettings,
};
use std::sync::atomic::AtomicBool;

fn settings() -> Planning {
    let mut p = Planning {
        hop: HopSettings {
            height_um: 400,
            strategy: HopStrategy::Auto,
            above_um: 0,
            below_um: Some(249000),
        },
        wipe: WipeSettings {
            enabled: true,
            distance_um: 2000,
            before_percent: 0,
        },
        reduce_infill_retraction: true,
        ..Default::default()
    };
    p.machine.retraction.min_travel_um = 1000;
    p.machine.retraction.on_layer_change = true;
    p
}
fn block() -> Plate {
    let mut p = Plate::default();
    p.add("block", Mesh::cuboid([0.; 3], [12., 12., 2.])).unwrap();
    p
}
fn ledge() -> Mesh {
    let mut ledge = Mesh::cuboid([0.; 3], [6., 12., 1.]);
    let cap = Mesh::cuboid([0., 0., 1.], [16., 12., 2.]);
    for t in cap.positions.as_chunks::<3>().0 {
        ledge.push_triangle(t[0], t[1], t[2]);
    }
    ledge
}
fn preview(s: &Slicer, plate: &Plate, p: Planning) -> Report {
    with_strength(s, plate, p, Default::default())
}

fn with_strength(s: &Slicer, plate: &Plate, p: Planning, strength: slicer::Strength) -> Report {
    let plan = s.plan_with(plate, Default::default(), strength, &Default::default(), p);
    let r = s.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
    let check = r.checks().unwrap();
    assert!(
        !check.blocked && check.errors() == 0,
        "{:?}",
        check.issues.iter().map(|i| &i.message).collect::<Vec<_>>()
    );
    r
}
#[test]
fn original_gaps_own_decisions_even_after_wiping_and_lifting() {
    let s = Slicer::default();
    let plate = block();
    let mut p = settings();
    // Keep sparse gaps on this rectangle to exercise the retraction exception.
    let strength = slicer::Strength {
        infill_connections: slicer::InfillConnections::Separate,
        ..Default::default()
    };
    let r = with_strength(&s, &plate, p, strength);
    let t = r.plan.transfer_policy.as_ref().unwrap();
    let routes = r.run.output(&t.routes).unwrap();
    let decisions = r.run.output(&t.decisions).unwrap();
    let audit = r.transfer_audit().unwrap();
    assert!(audit.wipes > 0 && audit.slopes > 0 && audit.spirals > 0);
    assert!(audit.loop_wipes > 0 && audit.loop_wipes < audit.wipes);
    assert_eq!(audit.gaps, routes.len());
    assert_eq!(audit.pairs, r.machine.retraction.pairs());
    assert_eq!(audit.pairs, audit.wipes);
    assert!(decisions.contains(&RetractionDecision::Infill));
    assert!(decisions.contains(&RetractionDecision::Direct));
    for (route, &choice) in routes.iter().zip(decisions.iter()) {
        let g = route.gap;
        let points = route.waypoints().collect::<Vec<_>>();
        assert_eq!(points.last(), Some(&g.to));
        if choice != RetractionDecision::Retract {
            assert_eq!(points, [g.to]);
            assert_eq!(route.kind, LiftKind::Direct);
            continue;
        }
        let changed = g.to[2] != g.from[2];
        assert_eq!(
            route.kind,
            if changed {
                LiftKind::Spiral
            } else {
                LiftKind::Slope
            }
        );
        assert_eq!(points.iter().map(|p| p[2]).max(), Some(g.from[2] + 400));
        assert!(route.wipe().iter().all(|p| p[2] == g.from[2]));
        let moving: i64 = route
            .moves
            .clone()
            .filter_map(|i| r.machine.retraction.wipe_at(i))
            .map(|w| (w.distance_nm / 1000) as i64)
            .sum();
        let stationary: i64 = r
            .machine
            .retraction
            .iter()
            .filter(|e| route.moves.contains(&e.before_move))
            .map(|e| e.delta_nm / 1000)
            .sum();
        assert_eq!(moving - stationary, 800);
        assert!(moving > 0 && moving <= 760);
    }
    for w in r.machine.retraction.wipes.iter() {
        let i = w.index;
        assert_eq!(r.machine.print.moves[i].kind, MoveKind::Travel);
        assert_eq!(r.machine.extrusion.deposits[i].volume_mm3, 0.);
        assert!(r.machine.filament_mm(i) < 0.);
        let line = r.gcode.line_for_move(i).unwrap();
        assert!(r.gcode.line(line).unwrap().contains(" E-"));
        assert_eq!(r.gcode.move_for_line(line), Some(i));
    }
    p.hop.height_um = 0;
    p.wipe.enabled = false;
    let direct = with_strength(&s, &plate, p, strength);
    assert!(direct.plan.transfer_policy.is_none());
    assert_eq!(
        r.run.output(&r.plan.deposits).unwrap().fingerprint(),
        direct.run.output(&direct.plan.deposits).unwrap().fingerprint()
    );
    assert_eq!(direct.run.value.volume_mm3, r.run.value.volume_mm3);
    assert_eq!(direct.machine.retraction.pairs(), audit.pairs);
}

#[test]
fn direct_top_links_use_the_surface_feed_and_keep_zero_flow_across_policy_edits() {
    let engine = Slicer::default();
    let plate = block();
    let mut p = settings();
    p.bead_shape = slicer::BeadShape::Rounded;
    p.machine.speed.gap_mm_s = Speed::new(120);
    p.machine.speed.skin_mm_s = Speed::new(55);
    p.machine.speed.travel_mm_s = Speed::new(150);
    p.machine.retraction.min_travel_um = 200;
    p.reduce_infill_retraction = false;
    p.surfaces = Some(slicer::SurfaceSettings {
        top_pattern: slicer::TopPattern::MonotonicLines,
        ..Default::default()
    });
    let base = preview(&engine, &plate, p);
    let policy = base.plan.transfer_policy.as_ref().unwrap();
    let choices = base.run.output(&policy.decisions).unwrap();
    let routes = base.run.output(&base.plan.transfers).unwrap();
    let links: Vec<_> = routes
        .iter()
        .zip(choices.iter())
        .filter(|(t, _)| t.is_top_link())
        .collect();
    assert!(!links.is_empty());
    for &(t, &choice) in &links {
        let i = t.moves.start;
        assert_eq!(choice, RetractionDecision::TopLink);
        assert!(t.wipe().is_empty());
        assert_eq!(t.waypoints().collect::<Vec<_>>(), [t.gap.to]);
        assert_eq!(base.machine.print.moves[i].kind, MoveKind::Travel);
        assert_eq!(base.machine.speed[i].requested_mm_s, 55.);
        assert_eq!(base.machine.speed[i].flow_mm3_s, 0.);
        assert_eq!(base.machine.extrusion.deposits[i].volume_mm3, 0.);
        assert!(!base.machine.retraction.skipped.contains(&i));
    }

    p.machine.speed.skin_mm_s = Speed::new(40);
    let edited = preview(&engine, &plate, p);
    for port in [
        &edited.plan.deposits.node,
        &edited.plan.transfers.node,
        &edited.plan.extrusion.node,
    ] {
        assert_eq!(edited.run.stats(port).computed, 0, "{}", port.name);
    }
    assert!(
        links
            .iter()
            .all(|(t, _)| edited.machine.speed[t.moves.start].requested_mm_s == 40.)
    );

    // The simple retraction path, with no coordinated lift or wipe,
    // honors the same links. A diagnostic lift forces real transfers.
    p.hop.height_um = 0;
    p.wipe.enabled = false;
    let simple = preview(&engine, &plate, p);
    assert!(simple.plan.transfer_policy.is_none());
    assert_eq!(
        simple.machine.retraction.pairs(),
        base.machine.retraction.pairs()
    );
    p.travel = Travel::Lift;
    let lifted = preview(&engine, &plate, p);
    let routes = lifted.run.output(&lifted.plan.transfers).unwrap();
    assert!(!routes.iter().any(|t| t.is_top_link()));
    assert_eq!(
        lifted.machine.retraction.pairs(),
        base.machine.retraction.pairs() + links.len()
    );
}

#[test]
fn monotonic_pass_ownership_survives_wipe_edits_and_reuses_clipping() {
    let engine = Slicer::default();
    let plate = block();
    let mut p = settings();
    p.bead_shape = slicer::BeadShape::Rounded;
    p.machine.speed.gap_mm_s = Speed::new(120);
    p.surfaces = Some(slicer::SurfaceSettings {
        top_pattern: slicer::TopPattern::MonotonicLines,
        ..Default::default()
    });
    let base = preview(&engine, &plate, p);
    let plan = base.run.output(&base.plan.deposits).unwrap();
    assert!(plan.top_passes.iter().any(|r| r.len() > 1));
    for range in &plan.top_passes {
        let rows = &plan.deposits[range.clone()];
        assert!(
            rows.iter()
                .all(|m| m.kind == MoveKind::Line(slicer::Fill::Top)
                    && m.layer == rows[0].layer
                    && m.object == rows[0].object)
        );
    }
    p.wipe.distance_um = 500;
    let revised = preview(&engine, &plate, p);
    let b = &revised.plan.branches[0];
    let t = revised.plan.transfer_policy.as_ref().unwrap();
    for port in [
        &b.top_raster.as_ref().unwrap().rows.node,
        &b.order.node,
        &revised.plan.deposits.node,
        &t.decisions.node,
    ] {
        assert_eq!(revised.run.stats(port).computed, 0, "{}", port.name);
    }
    assert_eq!(
        revised.run.stats(&t.wipes.as_ref().unwrap().node).computed,
        1
    );
    assert_eq!(
        revised
            .run
            .output(&revised.plan.deposits)
            .unwrap()
            .fingerprint(),
        plan.fingerprint()
    );
}

#[test]
fn changing_amount_or_speed_reuses_geometry_and_undo_reuses_the_whole_graph() {
    let s = Slicer::default();
    let plate = block();
    let mut p = settings();
    let plan = s.plan_with(
        &plate,
        Default::default(),
        Default::default(),
        &Default::default(),
        p,
    );
    let run = s
        .engine
        .evaluate(&plan.transfers, &AtomicBool::new(false))
        .unwrap();
    assert!(run.output(&plan.print).is_none());
    assert!(run.output(&plan.extrusion).is_none());
    assert!(run.output(&plan.retraction).is_none());
    let base = preview(&s, &plate, p);
    for (amount, speed, before) in [(800, 13, 0), (500, 13, 0), (500, 13, 40)] {
        p.machine.retraction.distance_um = amount;
        p.machine.retraction.speed_mm_s = speed;
        p.wipe.before_percent = before;
        let r = preview(&s, &plate, p);
        let t = r.plan.transfer_policy.as_ref().unwrap();
        for n in [
            &t.decisions.node,
            &t.crossings.as_ref().unwrap().node,
            &t.wipes.as_ref().unwrap().node,
            &t.routes.node,
            &r.plan.print.node,
            &r.plan.extrusion.node,
            &r.plan.feature_speed.node,
        ] {
            assert_eq!(r.run.stats(n).computed, 0, "{}", n.name);
        }
        assert_eq!(r.machine.print.fingerprint(), base.machine.print.fingerprint());
        assert_ne!(r.gcode.fingerprint(), base.gcode.fingerprint());
        assert_eq!(r.run.stats(&t.retraction.node).computed, 1);
        assert_eq!(
            r.machine.retraction.len(),
            r.machine.retraction.pairs() * if before > 0 { 3 } else { 2 }
        );
    }
    p.hop.strategy = HopStrategy::Normal;
    let normal = preview(&s, &plate, p);
    let t = normal.plan.transfer_policy.as_ref().unwrap();
    assert_eq!(normal.run.stats(&t.wipes.as_ref().unwrap().node).computed, 0);
    assert_eq!(normal.run.stats(&t.routes.node).computed, 1);
    assert!(normal.plan.branches[0].hop_areas.is_none());
    assert!(t.crossings.is_none());
    p.widths.base_um = 420;
    let fixed = preview(&s, &plate, p);
    assert!(!fixed.run.events.values().any(|e| e.action == Action::Computed));
    let restored = preview(&s, &plate, settings());
    assert_eq!(restored.gcode.fingerprint(), base.gcode.fingerprint());
    assert!(!restored.run.events.values().any(|e| e.action == Action::Computed));
}

#[test]
fn bounds_disable_and_explicit_modes_match_the_replayed_bytes() {
    let plate = block();
    let s = Slicer::default();
    let mut p = settings();
    p.wipe.enabled = false;
    for (strategy, kind) in [
        (HopStrategy::Slope, LiftKind::Slope),
        (HopStrategy::Normal, LiftKind::Normal),
        (HopStrategy::Spiral, LiftKind::Spiral),
    ] {
        p.hop.strategy = strategy;
        p.hop.above_um = 400;
        p.hop.below_um = Some(800);
        let r = preview(&s, &plate, p);
        assert!(r.machine.retraction.wipes.is_empty());
        let routes = r.run.output(&r.plan.transfers).unwrap();
        assert!(routes.iter().any(|t| t.kind == kind));
        for t in routes.iter().filter(|t| t.kind != LiftKind::Direct) {
            assert_eq!(t.kind, kind);
            assert!((400..=800).contains(&t.gap.from[2]));
        }
    }
    p.wipe.enabled = true;
    p.hop.height_um = 0;
    let wipe = preview(&s, &plate, p);
    let a = wipe.transfer_audit().unwrap();
    assert!(a.wipes > 0);
    assert_eq!((a.slopes, a.spirals, a.normal), (0, 0, 0));
    p.hop.strategy = HopStrategy::Auto;
    p.hop.above_um = 500;
    let inactive = preview(&s, &plate, p);
    assert!(!inactive.run.events.values().any(|e| e.action == Action::Computed));
    p.wipe.before_percent = 100;
    assert!(preview(&s, &plate, p).plan.transfer_policy.is_none());
    p = settings();
    p.machine.retraction.distance_um = 0;
    let off = preview(&s, &plate, p);
    assert!(off.plan.transfer_policy.is_none() && off.machine.retraction.is_empty());
    assert!(off.plan.branches[0].hop_areas.is_none());
    assert!(off.plan.branches[0].infill_links.is_none());
    p.travel = Travel::Lift;
    assert!(preview(&s, &plate, p).machine.print.travels > off.machine.print.travels);
}

#[test]
fn auto_uses_local_overhangs_and_translation_reuses_both_objects() {
    let s = Slicer::default();
    let mut plate = block();
    let id = plate.add("ledge", ledge()).unwrap();
    let p = settings();
    let first = preview(&s, &plate, p);
    let spiral = |r: &Report| {
        r.run
            .output(&r.plan.transfers)
            .unwrap()
            .iter()
            .filter(|t| t.kind == LiftKind::Spiral && t.gap.from[2] == t.gap.to[2])
            .count()
    };
    assert!(spiral(&first) > 0);
    plate.get_mut(id).unwrap().offset[0] += 3.;
    let moved = preview(&s, &plate, p);
    assert_eq!(spiral(&first), spiral(&moved));
    for b in &moved.plan.branches {
        for node in [
            &b.order.node,
            &b.hop_areas.as_ref().unwrap().node,
            &b.internal_regions.as_ref().unwrap().node,
            &b.infill_crossings.as_ref().unwrap().node,
            &b.infill_links.as_ref().unwrap().node,
        ] {
            assert_eq!(moved.run.stats(node).computed, 0, "{}", node.name);
        }
    }
    assert!(moved.run.stats(&moved.plan.transfers.node).computed > 0);
}

#[test]
fn base_width_only_drives_non_bed_masks_and_wipe_edits_reuse_crossings() {
    let s = Slicer::default();
    let mut plate = Plate::default();
    plate.add("ledge", ledge()).unwrap();
    let mut p = settings();
    let first = preview(&s, &plate, p);
    p.widths.base_um = 420;
    let edited = preview(&s, &plate, p);
    let b = &edited.plan.branches[0];
    let areas = b.hop_areas.as_ref().unwrap();
    let t = edited.plan.transfer_policy.as_ref().unwrap();
    let crossings = t.crossings.as_ref().unwrap();
    assert!(
        edited
            .plan
            .setting_inputs(&areas.node, LayerId(0))
            .numeric
            .is_empty()
    );
    assert_eq!(
        edited.plan.setting_inputs(&areas.node, LayerId(5)).numeric,
        [OptionKey::LineWidth]
    );
    assert_eq!(
        edited.plan.setting_inputs(&crossings.node, LayerId(5)).numeric,
        [OptionKey::HopHeight]
    );
    assert_eq!(
        edited.run.event(&areas.node, Some(LayerId(0))).unwrap().action,
        Action::Reused
    );
    let before = first.plan.branches[0].hop_areas.as_ref().unwrap();
    let at_step = LayerId(5);
    assert_ne!(
        first.run.layer_output(before, at_step).unwrap().fingerprint(),
        edited.run.layer_output(areas, at_step).unwrap().fingerprint()
    );
    assert_eq!(edited.run.stats(&crossings.node).computed, 1);
    let checked = edited.run.output(crossings).unwrap();
    assert!(checked.contains(&Crossing::Overhang) && checked.contains(&Crossing::Clear));
    for node in [
        &b.cut.node,
        &b.regions.node,
        &b.perimeters.node,
        &b.order.node,
        &edited.plan.deposits.node,
        &t.decisions.node,
        &t.wipes.as_ref().unwrap().node,
    ] {
        assert_eq!(edited.run.stats(node).computed, 0, "{}", node.name);
    }

    p.wipe.distance_um = 500;
    let shorter = preview(&s, &plate, p);
    let t = shorter.plan.transfer_policy.as_ref().unwrap();
    assert_eq!(shorter.run.stats(&t.crossings.as_ref().unwrap().node).computed, 0);
    assert_eq!(shorter.run.stats(&t.routes.node).computed, 1);
    assert_eq!(
        shorter.run.stats(&t.wipes.as_ref().unwrap().node).computed,
        1
    );
    assert_eq!(shorter.run.stats(&t.decisions.node).computed, 0);
    assert_eq!(shorter.run.stats(&shorter.plan.deposits.node).computed, 0);
    assert_eq!(
        shorter
            .run
            .output(&shorter.plan.deposits)
            .unwrap()
            .fingerprint(),
        edited
            .run
            .output(&edited.plan.deposits)
            .unwrap()
            .fingerprint()
    );

    p.widths.outer_um = 430;
    p.widths.first_um = Some(500);
    p.hop.height_um = 300;
    let changed = preview(&s, &plate, p);
    let b = &changed.plan.branches[0];
    assert_eq!(changed.run.stats(&b.hop_areas.as_ref().unwrap().node).computed, 0);
    assert!(changed.run.stats(&b.perimeters.node).computed > 0);
}

#[test]
fn density_and_threshold_edits_preserve_independent_transfer_geometry() {
    let s = Slicer::default();
    let mut plate = block();
    let id = plate
        .add("second", Mesh::cuboid([0.; 3], [18., 10., 2.]))
        .unwrap();
    let mut p = settings();
    preview(&s, &plate, p);
    let overrides = [(
        id,
        slicer::Overrides {
            density: slicer::Density::new(37),
            ..Default::default()
        },
    )]
    .into();
    let with_density = |p| {
        s.slice(
            s.plan_with(&plate, Default::default(), Default::default(), &overrides, p)
                .with_replay(),
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    let edited = with_density(p);
    for b in &edited.plan.branches {
        assert_eq!(edited.run.stats(&b.hop_areas.as_ref().unwrap().node).computed, 0);
        assert_eq!(edited.run.stats(&b.infill.node).computed > 0, b.id == id);
        assert_eq!(
            edited
                .run
                .stats(&b.internal_regions.as_ref().unwrap().node)
                .computed,
            0
        );
        assert_eq!(
            edited.run.stats(&b.connected_infill.node).computed > 0,
            b.id == id
        );
    }
    p.machine.retraction.min_travel_um = 9000;
    let threshold = with_density(p);
    assert!(threshold.machine.retraction.pairs() < edited.machine.retraction.pairs());
    assert_eq!(threshold.run.stats(&threshold.plan.deposits.node).computed, 0);
    for b in &threshold.plan.branches {
        assert_eq!(
            threshold.run.stats(&b.hop_areas.as_ref().unwrap().node).computed,
            0
        );
        for node in [
            &b.internal_regions.as_ref().unwrap().node,
            &b.infill_crossings.as_ref().unwrap().node,
        ] {
            assert_eq!(threshold.run.stats(node).computed, 0, "{}", node.name);
        }
        assert!(
            threshold
                .run
                .stats(&b.infill_links.as_ref().unwrap().node)
                .computed
                > 0
        );
    }
}

#[test]
fn buried_skin_can_skip_on_a_single_wall_block_but_exposed_faces_cannot() {
    let s = Slicer::default();
    let plate = block();
    let mut p = settings();
    p.machine.retraction.min_travel_um = p.widths.solid_um;
    let strength = slicer::Strength {
        walls: 1,
        ..Default::default()
    };
    let r = with_strength(&s, &plate, p, strength);
    let b = &r.plan.branches[0];
    let internal = b.internal_regions.as_ref().unwrap();
    let checks = b.infill_crossings.as_ref().unwrap();
    let links = b.infill_links.as_ref().unwrap();
    for (node, keys) in [
        (
            &internal.node,
            vec![
                OptionKey::TopLayers,
                OptionKey::BottomLayers,
                OptionKey::OuterWidth,
            ],
        ),
        (&checks.node, vec![OptionKey::Infill]),
        (
            &links.node,
            vec![OptionKey::InnerWidth, OptionKey::MinTravel],
        ),
    ] {
        assert_eq!(r.plan.setting_inputs(node, LayerId(1)).numeric, keys);
    }
    let last = r.plate.objects[0].order.len() - 1;
    for i in 0..=last {
        let mask = r.run.layer_output(internal, LayerId(i)).unwrap();
        assert_eq!(mask.is_empty(), i == 0 || i == last);
    }
    let mut buried = false;
    for &i in &r.machine.retraction.skipped {
        let m = &r.machine.print.moves;
        assert!((1..last).contains(&m[i].layer.0));
        assert_eq!(m[i].kind, MoveKind::Travel);
        for side in [i - 1, i + 1] {
            let MoveKind::Line(fill) = m[side].kind else {
                panic!("Skipped across wall")
            };
            buried |= fill != slicer::Fill::Sparse;
        }
    }
    assert!(buried);
    let no_density = slicer::Strength {
        density: slicer::Density::new(0).unwrap(),
        ..strength
    };
    let hollow = with_strength(&s, &plate, p, no_density);
    assert!(hollow.machine.retraction.skipped.is_empty());
    let mut off = p;
    off.reduce_infill_retraction = false;
    let control = with_strength(&s, &plate, off, strength);
    assert!(control.plan.branches[0].internal_regions.is_none());
    assert_eq!(control.run.stats(&control.plan.deposits.node).computed, 0);
    assert_eq!(
        control.machine.retraction.pairs(),
        r.machine.retraction.pairs() + r.machine.retraction.skipped.len()
    );
    let restored = with_strength(&s, &plate, p, strength);
    assert_eq!(
        restored.machine.retraction.skipped,
        r.machine.retraction.skipped
    );
    assert_eq!(
        restored
            .run
            .stats(
                &restored.plan.branches[0]
                    .infill_links
                    .as_ref()
                    .unwrap()
                    .node
            )
            .computed,
        0
    );
}

#[test]
fn immediate_bottom_face_excludes_only_the_overhanging_side_of_a_ledge() {
    let s = Slicer::default();
    let mut plate = Plate::default();
    plate.add("ledge", ledge()).unwrap();
    let r = preview(&s, &plate, settings());
    let b = &r.plan.branches[0];
    let mask = |i| {
        r.run
            .layer_output(b.internal_regions.as_ref().unwrap(), LayerId(i))
            .unwrap()
    };
    // The supported half of the first overhanging slice is internal.
    assert_eq!(
        mask(5).fingerprint(),
        r.run
            .layer_output(&b.regions, LayerId(4))
            .unwrap()
            .fingerprint()
    );
    // The remaining bottom skin depth does not affect the next slice.
    assert_eq!(
        mask(6).fingerprint(),
        r.run
            .layer_output(&b.regions, LayerId(6))
            .unwrap()
            .fingerprint()
    );
}

#[test]
fn studio_schedules_reused_top_clips_without_changing_the_default_route() {
    let s = Slicer::default();
    let plate = block();
    let mut options = settings();
    options.bead_shape = slicer::BeadShape::Rounded;
    options.machine.speed.gap_mm_s = Speed::new(120);
    options.surfaces = Some(slicer::SurfaceSettings {
        top_pattern: slicer::TopPattern::MonotonicLines,
        ..Default::default()
    });
    let base = preview(&s, &plate, options);
    for routing in [
        slicer::Routing::Studio,
        slicer::Routing::Scanlines,
        slicer::Routing::Shorter,
    ] {
        let report = preview(&s, &plate, Planning { routing, ..options });
        let b = &report.plan.branches[0];
        let top = b.top_raster.as_ref().unwrap();
        for port in [
            &top.rows.node,
            &top.sweep.node,
            &top.residual.node,
            &top.gaps.node,
            &b.walls.node,
        ] {
            assert_eq!(report.run.stats(port).computed, 0, "{}", port.name);
        }
    }
    let restored = preview(&s, &plate, options);
    assert_eq!(restored.gcode.fingerprint(), base.gcode.fingerprint());
    assert_eq!(
        restored
            .run
            .stats(&restored.plan.branches[0].order.node)
            .computed,
        0
    );
}
