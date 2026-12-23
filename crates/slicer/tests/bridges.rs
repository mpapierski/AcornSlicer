use mesh::{Mesh, Plate};
use slicer::{
    BeadShape, BridgeDirection, BridgeSettings, Density, Fill, LayerId, MoveKind, Planning, Report,
    Slicer, Speed, Strength,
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
    p.machine.speed.bridge_mm_s = Speed::new(50);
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
    p.machine.extrusion.multiplier_bp = 9750;
    let r = slice(&s, block(), p, 15);
    let b = &r.plan.branches[0];
    let bridge = b.bridges.as_ref().unwrap();
    let part = &r.plate.objects[0];
    for i in 0..25 {
        let spans = r.run.layer_output(&bridge.internal, LayerId(i)).unwrap();
        assert_eq!(spans.lines.paths.is_empty(), i != 20);
        assert!(part.external_bridges[i].paths.is_empty());
        assert_eq!(part.top_skin[i].segments.is_empty(), i <= 20);
        assert_eq!(part.bottom_skin[i].segments.is_empty(), i >= 3);
        if i == 20 {
            assert_eq!(spans.directions, [BridgeDirection(0)]);
            assert!(
                spans
                    .lines
                    .paths
                    .iter()
                    .all(|p| (360..=442).contains(&p.width_um))
            );
            assert!(spans.lines.segments().count() > 45);
            assert!(spans.lines.paths.len() < 5);
        }
    }
    // The single horizontal bridge fits the complete rectangular mask.
    // Compute its 10 nm pitch independently of the raster stage and
    // preserve Studio's 50 µm gap when recovering the round diameter.
    let mask = r
        .run
        .layer_output(&bridge.internal_area, LayerId(20))
        .unwrap();
    let ys = mask.iter().flatten().map(|p| p[1]);
    let extent = (ys.clone().max().unwrap() - ys.min().unwrap()) * 100 - 1;
    let diameter_nm = extent / (extent / 41_000) * 10 - 50_000;
    assert_ne!(diameter_nm % 1000, 0);
    let landed = r.run.layer_output(&bridge.internal, LayerId(20)).unwrap();
    assert!(landed.fits.iter().all(|fit| fit.width_nm == diameter_nm));
    let mut n = 0;
    for (i, m) in r.machine.print.moves.iter().enumerate() {
        if m.kind == MoveKind::Line(Fill::InternalBridge) {
            assert_eq!(m.layer, LayerId(20));
            assert_eq!(m.height_um, 200);
            assert_eq!(m.width_um, part.internal_bridges[20].paths[0].width_um);
            let d = r.machine.extrusion.deposits[i];
            assert_eq!(m.width_um, (diameter_nm + 500) / 1000);
            let area = std::f64::consts::PI * (diameter_nm as f64 / 2e6).powi(2) * 0.975;
            let volume = d.length_mm * area;
            assert!((r.machine.extrusion.demand[i].area_mm2 - area).abs() < 1e-10);
            assert!((d.volume_mm3 - volume).abs() < 1e-10);
            assert_eq!(r.machine.speed[i].requested_mm_s, 50.);
            n += 1;
        }
    }
    assert_eq!(n, part.internal_bridges[20].segments().count());
    let solid = slice(&s, block(), p, 100);
    assert!(
        solid.plate.objects[0]
            .internal_bridges
            .iter()
            .all(|l| l.paths.is_empty())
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
        assert_eq!(paths.directions, [BridgeDirection(0)]);
        assert_eq!(paths.without_two_landings, 0);
        let mut spans = 0;
        for ([a, b], _) in paths.lines.segments() {
            if a[0].abs_diff(b[0]) > 5000 {
                spans += 1;
                assert_eq!(a[1], b[1]);
                assert!(a[0].min(b[0]) < 5000 && a[0].max(b[0]) > 15000);
            } else {
                assert!(a[0].max(b[0]) < 5000 || a[0].min(b[0]) > 15000);
            }
        }
        assert!(spans > 12);
        assert!(paths.lines.paths.len() < spans);
        assert!(
            r.run
                .output(&r.plan.landings)
                .unwrap()
                .unsupported_moves
                .is_empty()
        );
        let mut n = 0;
        for (i, m) in r.machine.print.moves.iter().enumerate() {
            if m.kind == MoveKind::Line(Fill::Bridge) {
                n += 1;
                assert_eq!(m.layer, LayerId(10));
                let d = r.machine.extrusion.deposits[i];
                let pi = std::f64::consts::PI;
                let area = if thick {
                    let diameter_nm = paths.fits[0].width_nm;
                    assert_eq!(m.width_um, (diameter_nm + 500) / 1000);
                    pi * (diameter_nm as f64 / 2e6).powi(2)
                } else {
                    // A thin bridge uses the supported fitted bead first.
                    // Apply the configured material ratio to that area.
                    let pitch = paths.fits[0].spacing_nm();
                    assert!(paths.fits.iter().all(|f| f.spacing_nm() == pitch));
                    assert_eq!(m.width_um, (pitch + 500) / 1000 + 43);
                    let h = 0.2_f32;
                    let nominal = 0.42_f32;
                    let spacing = nominal - h * (1. - pi / 4.) as f32;
                    let w = f64::from(nominal + ((pitch as f64 / 1e6) as f32 - spacing));
                    let h = f64::from(h);
                    f64::from(((w - h) * h + pi * (h / 2.).powi(2)) as f32) * 0.81
                };
                assert!((d.volume_mm3 / d.length_mm - area).abs() < 1e-10);
            }
        }
        assert_eq!(n, paths.lines.segments().count());
    }
}

#[test]
fn material_edits_reuse_fitted_bridge_geometry() {
    let slicer = Slicer::default();
    let mut p = settings();
    let initial = slice(&slicer, block(), p, 15);
    p.machine.extrusion.multiplier_bp = 9700;
    let changed = slice(&slicer, block(), p, 15);
    let bridge = changed.plan.branches[0].bridges.as_ref().unwrap();
    for node in [
        &bridge.proposed.node,
        &bridge.internal.node,
        &changed.plan.print.node,
    ] {
        assert_eq!(changed.run.stats(node).computed, 0, "{}", node.name);
    }
    assert_eq!(
        initial.machine.print.fingerprint(),
        changed.machine.print.fingerprint()
    );
    assert_ne!(
        initial.machine.extrusion.fingerprint(),
        changed.machine.extrusion.fingerprint()
    );
    p.machine.extrusion.filament_diameter_nm = 2_850_000;
    let wider = slice(&slicer, block(), p, 15);
    assert_eq!(wider.run.stats(&wider.plan.extrusion.node).computed, 0);
    assert_eq!(
        wider.machine.extrusion.fingerprint(),
        changed.machine.extrusion.fingerprint()
    );
    assert_ne!(wider.gcode.fingerprint(), changed.gcode.fingerprint());
}

#[test]
fn round_widths_follow_the_print_sequence_without_replanning_bridge_paths() {
    use slicer::Sequence;
    let mut plate = Plate::default();
    let solid = plate.add("block", block()).unwrap();
    let air = plate.add("beam", beam()).unwrap();
    let slicer = Slicer::default();
    for (sequence, first) in [(Sequence::ByLayer, air), (Sequence::ByObject, solid)] {
        let mut p = settings();
        p.sequence = sequence;
        p.bridges.thick_external = true;
        let strength = Strength {
            top_layers: 5,
            density: Density::new(15).unwrap(),
            ..Default::default()
        };
        let plan = slicer
            .plan_with(&plate, Default::default(), strength, &Default::default(), p)
            .with_replay();
        let r = slicer.slice(plan, &AtomicBool::new(false)).unwrap();
        let bridge_move = r
            .machine
            .print
            .moves
            .iter()
            .find(|m| matches!(m.kind, MoveKind::Line(Fill::Bridge | Fill::InternalBridge)))
            .unwrap();
        assert_eq!(bridge_move.object, first);
        assert!(r.flow_audit().unwrap().issues.is_empty());
        if sequence == Sequence::ByObject {
            for branch in &r.plan.branches {
                let b = branch.bridges.as_ref().unwrap();
                assert_eq!(r.run.stats(&b.internal.node).computed, 0);
                assert_eq!(r.run.stats(&b.external.node).computed, 0);
            }
        }
    }
}

#[test]
fn wall_deviation_rechecks_turns_without_reselecting_guides() {
    use slicer::OptionKey::{InfillOverlap, WallResolution};

    let s = Slicer::default();
    let mut p = settings();
    p.classic = Some(Default::default());
    p.infill_overlap_percent = 15;
    p.wall_resolution.max_deviation_um = 6;
    let original = slice(&s, block(), p, 15);
    p.wall_resolution.max_deviation_um = 12;
    let edited = slice(&s, block(), p, 15);
    let b = &edited.plan.branches[0];
    let bridge = b.bridges.as_ref().unwrap();
    let layer = LayerId(19);
    for walk in [
        bridge.guide_walks.as_ref().unwrap(),
        b.sparse_walks.as_ref().unwrap(),
    ] {
        let options = edited.plan.setting_inputs(&walk.node, layer).numeric;
        assert!(!options.contains(&WallResolution));
        assert!(!options.contains(&InfillOverlap));
        assert!(edited.run.layer_output(walk, layer).unwrap().paths.turns > 0);
        assert_eq!(edited.run.stats(&walk.node).computed, 0);
    }
    let fit = &b.connected_infill.node;
    assert!(
        edited
            .plan
            .setting_inputs(fit, layer)
            .numeric
            .contains(&WallResolution)
    );
    assert!(edited.run.stats(fit).computed > 0);
    assert_eq!(edited.run.stats(&bridge.areas.node).computed, 0);
    p.wall_resolution.max_deviation_um = 6;
    let undo = slice(&s, block(), p, 15);
    assert_eq!(undo.gcode.fingerprint(), original.gcode.fingerprint());
    assert_eq!(
        undo.run
            .stats(&undo.plan.branches[0].connected_infill.node)
            .computed,
        0
    );
}

#[test]
fn air_spacing_is_only_a_direct_input_when_classified_bridges_can_compete() {
    let s = Slicer::default();
    for (classified, thick, density, expected) in [
        (false, false, 15, false),
        (true, false, 15, true),
        (true, false, 100, false),
        (true, true, 15, false),
    ] {
        let mut p = settings();
        p.surfaces = classified.then(Default::default);
        p.bridges.thick_external = thick;
        let result = slice(&s, block(), p, density);
        let bridges = result.plan.branches[0].bridges.as_ref().unwrap();
        let inputs = result.plan.setting_inputs(&bridges.areas.node, LayerId(20));
        assert_eq!(
            inputs.numeric.contains(&slicer::OptionKey::SolidWidth),
            expected
        );
        assert_eq!(inputs.bead, expected);
    }
}

#[test]
fn external_bridge_vote_does_not_depend_on_sparse_connections() {
    use slicer::InfillConnections;
    let s = Slicer::default();
    let mut plate = Plate::default();
    plate.add("beam", beam()).unwrap();
    let mut p = settings();
    p.classic = Some(Default::default());
    p.surfaces = Some(Default::default());
    p.infill_overlap_percent = 15;
    p.wall_resolution.max_deviation_um = 6;
    let vote = |infill_connections| {
        let strength = Strength {
            infill_connections,
            ..Default::default()
        };
        let plan = s.plan_with(&plate, Default::default(), strength, &Default::default(), p);
        let b = plan.branches[0].bridges.as_ref().unwrap();
        let run = s
            .engine
            .evaluate(&b.candidates.at(LayerId(10)), &AtomicBool::new(false))
            .unwrap();
        assert_eq!(run.value.external.len(), 1);
        (
            run.value.external.fingerprint(),
            run.stats(&b.candidates.node).computed,
        )
    };
    let original = vote(InfillConnections::Studio);
    assert_eq!(original.1, 1);
    assert_eq!(vote(InfillConnections::Separate), (original.0, 0));
    assert_eq!(vote(InfillConnections::Studio), (original.0, 0));
}

#[test]
fn automatic_and_fixed_bridge_angles_share_native_sparse_guides() {
    use slicer::OptionKey::{BridgeAngle, Infill, LayerHeight, SparseWidth, WallResolution};

    let s = Slicer::default();
    let mut p = settings();
    p.classic = Some(Default::default());
    p.surfaces = Some(Default::default());
    p.infill_overlap_percent = 15;
    p.widths.sparse_um = 450;
    p.wall_resolution.max_deviation_um = 6;
    let original = slice(&s, block(), p, 15);
    let at = LayerId(19);
    let bridge = original.plan.branches[0].bridges.as_ref().unwrap();
    let automatic = original
        .run
        .layer_output(&bridge.areas, LayerId(20))
        .unwrap();
    assert!(automatic.fine_direction_samples > 0);
    assert_eq!(
        automatic.fine_direction_samples,
        automatic.direction_samples
    );
    let guides = bridge.direction_guides.as_ref().unwrap();
    let keys = original.plan.setting_inputs(&guides.node, at).numeric;
    assert!(
        [Infill, SparseWidth, LayerHeight]
            .iter()
            .all(|k| keys.contains(k))
    );
    assert!(!keys.contains(&WallResolution));
    assert!(!keys.contains(&BridgeAngle));
    let rows = original.run.layer_output(guides, at).unwrap();
    assert!(rows.on_lattice && rows.segments() > 0);
    assert_eq!(rows.pitch_nm, 2_713_860);
    assert_eq!(
        original
            .run
            .layer_output(guides, LayerId(0))
            .unwrap()
            .segments(),
        0
    );

    p.wall_resolution.max_deviation_um = 12;
    let edited = slice(&s, block(), p, 15);
    let edited_bridge = edited.plan.branches[0].bridges.as_ref().unwrap();
    assert_eq!(
        edited
            .run
            .stats(&edited_bridge.direction_guides.as_ref().unwrap().node)
            .computed,
        0
    );

    p.bridges.angle_degrees = 90;
    let forced = slice(&s, block(), p, 15);
    let forced_bridge = forced.plan.branches[0].bridges.as_ref().unwrap();
    let same = forced_bridge.direction_guides.as_ref().unwrap();
    assert_eq!(forced.run.stats(&same.node).computed, 0);
    assert_eq!(
        forced.run.layer_output(same, at).unwrap().fingerprint(),
        rows.fingerprint()
    );
    let forced_area = forced
        .run
        .layer_output(&forced_bridge.areas, LayerId(20))
        .unwrap();
    assert!(forced_area.guide_segments > 0);
    assert_eq!(forced_area.direction_samples, 0);
    assert_eq!(forced_area.fine_direction_samples, 0);
    assert_eq!(forced.run.stats(forced_bridge.guide_node()).computed, 0);
    p.bridges.angle_degrees = 0;
    for density in [0, 100] {
        let r = slice(&s, block(), p, density);
        assert!(
            r.plan.branches[0]
                .bridges
                .as_ref()
                .unwrap()
                .direction_guides
                .is_none()
        );
    }
    let undo = slice(&s, block(), p, 15);
    let restored = undo.plan.branches[0]
        .bridges
        .as_ref()
        .unwrap()
        .direction_guides
        .as_ref()
        .unwrap();
    assert_eq!(undo.run.stats(&restored.node).computed, 0);
    let areas = &undo.plan.branches[0].bridges.as_ref().unwrap().areas;
    assert_eq!(undo.run.stats(&areas.node).computed, 0);
    assert_eq!(undo.gcode.fingerprint(), edited.gcode.fingerprint());
}

#[test]
fn speed_angle_density_and_undo_stop_at_their_dependencies() {
    let s = Slicer::default();
    let mut p = settings();
    let original = slice(&s, block(), p, 15);
    p.machine.speed.bridge_mm_s = Speed::new(18);
    let slower = slice(&s, block(), p, 15);
    assert_eq!(
        original.machine.print.fingerprint(),
        slower.machine.print.fingerprint()
    );
    assert_eq!(slower.run.stats(&slower.plan.extrusion.node).computed, 0);
    assert_ne!(original.gcode.fingerprint(), slower.gcode.fingerprint());
    let bridge = slower.plan.branches[0].bridges.as_ref().unwrap();
    for node in [
        &bridge.candidates.node,
        &bridge.guide_lines.node,
        bridge.guide_node(),
        &bridge.areas.node,
        &bridge.proposed.node,
        &bridge.internal.node,
        &bridge.air_draft.node,
        &bridge.external.node,
    ] {
        assert_eq!(slower.run.stats(node).computed, 0, "{}", node.name);
    }
    p.bridges.angle_degrees = 90;
    let vertical = slice(&s, block(), p, 15);
    let branch = &vertical.plan.branches[0];
    let b = branch.bridges.as_ref().unwrap();
    for node in [
        &branch.cut.node,
        &branch.perimeters.node,
        &branch.fill_areas.node,
        &branch.infill.node,
        &branch.top_skin.node,
    ] {
        assert_eq!(vertical.run.stats(node).computed, 0, "{}", node.name);
    }
    assert_eq!(vertical.run.stats(&b.candidates.node).computed, 0);
    assert_eq!(vertical.run.stats(b.guide_node()).computed, 0);
    assert_eq!(vertical.run.stats(&b.areas.node).computed, 1);
    let automatic = slower.run.layer_output(&bridge.areas, LayerId(20)).unwrap();
    let forced = vertical.run.layer_output(&b.areas, LayerId(20)).unwrap();
    assert!(automatic.guide_segments > 0);
    assert!(automatic.direction_samples > 0);
    // Without a Classic bank, keep both operands on the original
    // sampling path even when an expanded component can be lifted.
    assert_eq!(automatic.fine_direction_samples, 0);
    assert_eq!(forced.guide_segments, automatic.guide_segments);
    assert_eq!(forced.direction_samples, 0);
    let lower = slower.run.layer_output(&bridge.areas, LayerId(19)).unwrap();
    assert_eq!((lower.guide_segments, lower.direction_samples), (0, 0));
    assert!(vertical.run.stats(&b.internal.node).computed > 0);
    assert_eq!(
        vertical
            .run
            .layer_output(&b.internal, LayerId(20))
            .unwrap()
            .directions,
        [BridgeDirection(90_000)]
    );
    assert_ne!(
        vertical.machine.print.fingerprint(),
        original.machine.print.fingerprint()
    );
    let denser = slice(&s, block(), p, 30);
    let b = &denser.plan.branches[0];
    assert_eq!(denser.run.stats(&b.fill_areas.node).computed, 0);
    assert_eq!(denser.run.stats(&b.perimeters.node).computed, 0);
    let bridges = b.bridges.as_ref().unwrap();
    // The override fixes the direction on this rectangular roof, but its
    // support lines changed. Only the roof needs to check the turns again.
    assert_eq!(denser.run.stats(&bridges.candidates.node).computed, 0);
    // ConnectInfill has one shared empty-grid key in addition to the
    // preceding sparse layer, even when empty layers repeat.
    assert!(denser.run.stats(bridges.guide_node()).computed <= 2);
    for layer in 0..24 {
        let guides = denser
            .run
            .layer_output(&bridges.guides, LayerId(layer))
            .unwrap();
        assert_eq!(!guides.chains.is_empty(), layer == 19);
    }
    assert_eq!(denser.run.stats(&bridges.proposed.node).computed, 0);
    assert_eq!(denser.run.stats(&bridges.internal.node).computed, 1);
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

#[test]
fn wall_resolution_rechecks_only_active_air_turns_and_reuses_the_draft() {
    let s = Slicer::default();
    let mut p = settings();
    p.wall_resolution.max_deviation_um = 6;
    let initial = slice(&s, beam(), p, 15);
    p.wall_resolution.max_deviation_um = 12;
    let edited = slice(&s, beam(), p, 15);
    let b = edited.plan.branches[0].bridges.as_ref().unwrap();
    let draft = edited.run.layer_output(&b.air_draft, LayerId(10)).unwrap();
    assert_eq!(draft.islands(), 1);
    assert_eq!(edited.run.stats(&b.air_draft.node).computed, 0);
    assert_eq!(edited.run.stats(&b.external.node).computed, 1);
    p.wall_resolution.max_deviation_um = 6;
    let undo = slice(&s, beam(), p, 15);
    assert!(undo.run.stage_stats().all(|stats| stats.computed == 0));
    assert_eq!(undo.gcode.fingerprint(), initial.gcode.fingerprint());
}

#[test]
fn separate_air_spans_keep_their_own_direction_width_and_turns() {
    // The second lintel crosses the Y axis and has a different raster span.
    let mut model = beam();
    for part in [
        Mesh::cuboid([30., 0., 0.], [39.2, 5., 2.]),
        Mesh::cuboid([30., 15., 0.], [39.2, 20., 2.]),
        Mesh::cuboid([30., 0., 2.], [39.2, 20., 4.]),
    ] {
        model.positions.extend(part.positions);
        model.normals.extend(part.normals);
    }
    let s = Slicer::default();
    let mut p = settings();
    let r = slice(&s, model.clone(), p, 15);
    let b = r.plan.branches[0].bridges.as_ref().unwrap();
    let id = LayerId(10);
    let air = r.run.layer_output(&b.external, id).unwrap();
    let mut axes = air.directions.clone();
    axes.sort();
    assert_eq!(axes, [BridgeDirection(0), BridgeDirection(90_000)]);
    assert_eq!(r.run.layer_output(&b.air_draft, id).unwrap().islands(), 2);
    let mut widths = [None; 2];
    for chain in &air.lines.paths {
        let vertical = chain.points[0][0] > 25_000;
        assert!(chain.points.iter().all(|p| (p[0] > 25_000) == vertical));
        let axis = usize::from(vertical);
        let width = widths[axis].get_or_insert(chain.width_um);
        assert_eq!(*width, chain.width_um);
        assert!(
            chain
                .points
                .array_windows()
                .any(|[a, b]| a[axis].abs_diff(b[axis]) > 10_000)
        );
    }
    assert!(widths.iter().all(Option::is_some));
    assert_ne!(widths[0], widths[1]);
    assert!(
        r.run
            .output(&r.plan.landings)
            .unwrap()
            .unsupported_moves
            .is_empty()
    );
    p.bridges.angle_degrees = 180;
    let forced = slice(&s, model, p, 15);
    let b = forced.plan.branches[0].bridges.as_ref().unwrap();
    assert_eq!(forced.run.stats(&b.candidates.node).computed, 0);
    assert_eq!(
        forced.run.layer_output(&b.external, id).unwrap().directions,
        [BridgeDirection(0)]
    );
}
