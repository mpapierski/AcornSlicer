//! Exercise the real typed graph, including lazy evaluation and undo.
use mesh::{Mesh, Plate};
use slicer::{
    Action, Density, Fill, HopSettings, HopStrategy, LayerId, LiftKind, MoveKind, OptionKey, Overrides, Planning,
    Report, RetractionDecision, Slicer, SparsePattern, Speed, Strength, Transfer, TransferPlan, WipeSettings,
};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

#[path = "studio/prints.rs"]
#[allow(dead_code)]
mod prints;
use prints::{planning, ran, strength, x1_carbon};

fn settings() -> Planning {
    let mut p = planning();
    p.hop = HopSettings {
        height_um: 400,
        strategy: HopStrategy::Auto,
        above_um: 0,
        below_um: Some(249000),
    };
    p.wipe = WipeSettings { enabled: true, distance_um: 2000, before_percent: 0 };
    p.reduce_infill_retraction = true;
    p.machine.retraction.min_travel_um = 1000;
    p.machine.retraction.on_layer_change = true;
    p
}

/// Without lifts and wipes, so that a way is one move.
fn plain() -> Planning {
    let mut p = settings();
    p.hop.height_um = 0;
    p.wipe.enabled = false;
    p
}

fn alone(mesh: Mesh) -> Plate {
    let mut plate = Plate::default();
    plate.add("part", mesh).unwrap();
    plate
}

fn block() -> Plate {
    alone(Mesh::cuboid([0.; 3], [12., 12., 2.]))
}

/// From a height of 1 mm on it is 10 mm longer, over air.
fn ledge() -> Mesh {
    let mut ledge = Mesh::cuboid([0.; 3], [6., 12., 1.]);
    let cap = Mesh::cuboid([0., 0., 1.], [16., 12., 2.]);
    for t in cap.positions.as_chunks::<3>().0 {
        ledge.push_triangle(t[0], t[1], t[2]);
    }
    ledge
}

fn preview(s: &Slicer, plate: &Plate, p: Planning) -> Report {
    with_strength(s, plate, p, strength(15))
}

fn with_strength(s: &Slicer, plate: &Plate, p: Planning, strength: Strength) -> Report {
    finish(s, s.plan_with(plate, Default::default(), strength, &Default::default(), p))
}

fn finish(s: &Slicer, plan: slicer::Plan) -> Report {
    let r = s.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
    let check = r.checks().unwrap();
    assert!(
        !check.blocked && check.errors() == 0,
        "{:?}",
        check.issues.iter().map(|i| &i.message).collect::<Vec<_>>()
    );
    r
}

fn transfers(r: &Report) -> &TransferPlan {
    r.run.output(&r.plan.transfers).unwrap()
}

fn decisions(r: &Report) -> &[RetractionDecision] {
    r.run.output(&r.plan.transfer_policy.decisions).unwrap()
}

#[test]
fn original_gaps_own_decisions_even_after_wiping_and_lifting() {
    let s = Slicer::default();
    let plate = block();
    let r = preview(&s, &plate, settings());
    let audit = r.transfer_audit().unwrap();
    assert!(audit.wipes > 0 && audit.slopes > 0 && audit.spirals > 0);
    assert_eq!(audit.gaps, transfers(&r).len());
    assert_eq!(audit.pairs, r.machine.retraction.pairs());
    assert_eq!(audit.pairs, audit.wipes);
    assert!(decisions(&r).contains(&RetractionDecision::Direct));
    for (route, &choice) in transfers(&r).iter().zip(decisions(&r)) {
        let g = route.gap;
        let points = route.waypoints().collect::<Vec<_>>();
        assert_eq!(points.last(), Some(&g.to));
        if choice != RetractionDecision::Retract {
            assert_eq!(points, [g.to]);
            assert_eq!(route.kind, LiftKind::Direct);
            continue;
        }
        // Nothing hangs over, so the lift within a layer does not have to go around in place.
        let changed = g.to[2] != g.from[2];
        assert_eq!(route.kind, if changed { LiftKind::Spiral } else { LiftKind::Slope });
        assert_eq!(points.iter().map(|p| p[2]).max(), Some(g.from[2] + 400));
        assert!(points[..route.wipe_count].iter().all(|p| p[2] == g.from[2]));
        let ret = &r.machine.retraction;
        let moving: i64 =
            route.moves.clone().filter_map(|i| ret.wipe_at(i)).map(|w| (w.distance_nm / 1000) as i64).sum();
        let events = ret.iter().filter(|e| route.moves.contains(&e.before_move));
        let stationary: i64 = events.map(|e| e.delta_nm / 1000).sum();
        assert_eq!(moving - stationary, 800);
        // Studio leaves a twentieth for after the wipe.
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
    let direct = preview(&s, &plate, plain());
    assert_eq!(
        r.run.output(&r.plan.deposits).unwrap().fingerprint(),
        direct.run.output(&direct.plan.deposits).unwrap().fingerprint()
    );
    assert_eq!(direct.run.value.volume_mm3, r.run.value.volume_mm3);
    assert_eq!(decisions(&direct), decisions(&r));
}

/// Without exceptions, a way retracts if it is long or leads to another layer.
#[test]
fn long_ways_and_layer_changes_retract() {
    let s = Slicer::default();
    let plate = block();
    for (min_travel_um, on_layer_change) in [(0, false), (1000, true), (9000, true), (9000, false)] {
        let mut p = plain();
        p.reduce_infill_retraction = false;
        p.machine.retraction.min_travel_um = min_travel_um;
        p.machine.retraction.on_layer_change = on_layer_change;
        let r = preview(&s, &plate, p);
        let mut seen = BTreeSet::new();
        for (t, choice) in transfers(&r).iter().zip(decisions(&r)) {
            let [x, y, z] = [0, 1, 2].map(|i| (t.gap.to[i] - t.gap.from[i]) as f64);
            let retracts = x.hypot(y) >= min_travel_um.into() || (on_layer_change && z > 0.);
            let expected = if retracts { RetractionDecision::Retract } else { RetractionDecision::Direct };
            assert_eq!(*choice, expected, "{:?}", t.gap);
            seen.insert(retracts);
        }
        assert_eq!(seen.len(), if min_travel_um == 0 { 1 } else { 2 });
        let retracting = decisions(&r).iter().filter(|&&d| d == RetractionDecision::Retract).count();
        assert_eq!(r.machine.retraction.pairs(), retracting);
    }
}

#[test]
fn direct_top_links_use_the_surface_feed_and_keep_zero_flow_across_policy_edits() {
    let engine = Slicer::default();
    let plate = block();
    let mut p = settings();
    // Lines that Studio joins without material between them.
    p.surfaces = x1_carbon().surfaces;
    p.machine.speed.skin_mm_s = Speed::new(55);
    p.machine.retraction.min_travel_um = 200;
    p.reduce_infill_retraction = false;
    let base = preview(&engine, &plate, p);
    let direct = |t: &Transfer| t.gap.top_link && t.kind == LiftKind::Direct && t.moves.len() == 1;
    let links: Vec<_> =
        transfers(&base).iter().zip(decisions(&base)).filter(|(t, _)| direct(t)).collect();
    assert!(!links.is_empty());
    for &(t, &choice) in &links {
        let i = t.moves.start;
        assert_eq!(choice, RetractionDecision::TopLink);
        assert_eq!(t.wipe_count, 0);
        assert_eq!(t.waypoints().collect::<Vec<_>>(), [t.gap.to]);
        assert_eq!(base.machine.print.moves[i].kind, MoveKind::Travel);
        assert_eq!(base.machine.speed[i].actual_mm_s, 55.);
        assert_eq!(base.machine.speed[i].flow_mm3_s, 0.);
        assert_eq!(base.machine.extrusion.deposits[i].volume_mm3, 0.);
        assert!(!base.machine.retraction.skipped.contains(&i));
    }

    p.machine.speed.skin_mm_s = Speed::new(40);
    let edited = preview(&engine, &plate, p);
    let kept = ["Print order", "Travel moves", "Moves of the plan", "Extrusion"];
    assert!(kept.iter().all(|stage| !ran(&edited).contains(stage)), "{:?}", ran(&edited));
    assert!(links.iter().all(|(t, _)| edited.machine.speed[t.moves.start].actual_mm_s == 40.));

    // Without lifts and wipes the same links stay, and the same ways retract.
    p.hop.height_um = 0;
    p.wipe.enabled = false;
    assert_eq!(decisions(&preview(&engine, &plate, p)), decisions(&base));
}

#[test]
fn changing_amount_or_speed_reuses_geometry_and_undo_reuses_the_whole_graph() {
    let s = Slicer::default();
    let plate = block();
    let mut p = settings();
    let base = preview(&s, &plate, p);
    for (amount, speed, before) in [(800, 13, 0), (500, 13, 0), (500, 13, 40)] {
        p.machine.retraction.distance_um = amount;
        p.machine.retraction.speed_mm_s = speed;
        p.wipe.before_percent = before;
        let r = preview(&s, &plate, p);
        let kept = ["Print order", "Travel", "Extrusion", "Path speeds", "Speed"];
        assert!(kept.iter().all(|stage| !ran(&r).contains(stage)), "{:?}", ran(&r));
        assert_eq!(r.machine.print.fingerprint(), base.machine.print.fingerprint());
        assert_ne!(r.gcode.fingerprint(), base.gcode.fingerprint());
        // What is pulled before the wipe, what is left after it, and all of it back.
        let events = if before > 0 { 3 } else { 2 };
        assert_eq!(r.machine.retraction.len(), r.machine.retraction.pairs() * events);
    }
    p.hop.strategy = HopStrategy::Normal;
    let normal = preview(&s, &plate, p);
    assert!(ran(&normal).contains("Travel moves") && !ran(&normal).contains("Print order"));
    // Only automatic lifts look at what hangs over, which depends on this.
    p.widths.base_um = 420;
    assert!(!ran(&preview(&s, &plate, p)).contains("Travel moves"));
    let restored = preview(&s, &plate, settings());
    assert_eq!(restored.gcode.fingerprint(), base.gcode.fingerprint());
    assert!(ran(&restored).is_empty());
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
        let lifts = transfers(&r).iter().filter(|t| t.kind != LiftKind::Direct);
        let (mut heights, mut kinds) = (BTreeSet::new(), BTreeSet::new());
        for t in lifts {
            heights.insert(t.gap.from[2]);
            if t.gap.from[2] == t.gap.to[2] {
                kinds.insert(format!("{:?}", t.kind));
            }
        }
        // The layers at both bounds lift as well.
        assert_eq!(heights, BTreeSet::from([400, 600, 800]));
        assert_eq!(kinds, BTreeSet::from([format!("{kind:?}")]));
    }
    p.wipe.enabled = true;
    p.hop.height_um = 0;
    let wipe = preview(&s, &plate, p);
    let a = wipe.transfer_audit().unwrap();
    assert!(a.wipes > 0);
    assert_eq!((a.slopes, a.spirals, a.normal), (0, 0, 0));
    p.hop.strategy = HopStrategy::Auto;
    p.hop.above_um = 500;
    assert!(ran(&preview(&s, &plate, p)).is_empty());
    p = settings();
    p.machine.retraction.distance_um = 0;
    let off = preview(&s, &plate, p);
    // Studio wipes all the same.
    let wipes = &off.machine.retraction.wipes;
    assert!(off.machine.retraction.is_empty() && !wipes.is_empty());
    assert!(wipes.iter().all(|wipe| wipe.distance_nm == 0));
    assert!(transfers(&off).iter().all(|t| t.kind == LiftKind::Direct));
}

/// Lifts within a layer that go around in place.
fn spirals(r: &Report) -> usize {
    let within = transfers(r).iter().filter(|t| t.gap.from[2] == t.gap.to[2]);
    within.filter(|t| t.kind == LiftKind::Spiral).count()
}

#[test]
fn auto_uses_local_overhangs_and_translation_reuses_both_objects() {
    let s = Slicer::default();
    let mut plate = block();
    let id = plate.add("ledge", ledge()).unwrap();
    let p = settings();
    let first = preview(&s, &plate, p);
    assert!(spirals(&first) > 0);
    plate.get_mut(id).unwrap().offset[0] += 3.;
    let moved = preview(&s, &plate, p);
    assert_eq!(spirals(&first), spirals(&moved));
    for stage in moved.plan.branches.iter().flat_map(|b| &b.studio_stages) {
        assert_eq!(moved.run.stats(stage).computed, 0, "{}", stage.name);
    }
    assert!(ran(&moved).contains("Travel moves"));
}

/// What hangs over there begins at the width of the line from the layer below.
#[test]
fn base_width_only_drives_the_lifts_above_what_hangs_over() {
    let s = Slicer::default();
    let plate = alone(ledge());
    let mut p = settings();
    let first = preview(&s, &plate, p);
    p.widths.base_um = 420;
    let edited = preview(&s, &plate, p);
    assert_eq!(ran(&edited), BTreeSet::from(["Overhangs under travels", "Travel moves"]));
    fn areas(r: &Report) -> &slicer::Node {
        let mut stages = r.plan.branches[0].studio_stages.iter();
        stages.find(|stage| stage.name == "Overhangs under travels").unwrap()
    }
    // Without the other two nothing asks for them.
    let read = [OptionKey::LineWidth, OptionKey::HopHeight, OptionKey::RetractDistance];
    assert_eq!(edited.plan.setting_inputs(areas(&edited), LayerId(5)).numeric, read);
    let output = |r: &Report, layer| r.run.event(areas(r), Some(LayerId(layer))).unwrap().output;
    let differs = (0..first.layers.len()).filter(|&i| output(&first, i) != output(&edited, i));
    assert_eq!(Vec::from_iter(differs), [5]);
    let runs = edited.run.events.iter().filter(|(_, event)| event.action != Action::Reused);
    let travels = runs.filter(|(_, event)| event.node.name == "Travel moves");
    // Studio looks at all layers within 0.4 mm below the nozzle.
    let layers = travels.map(|(at, _)| at.layer);
    assert_eq!(BTreeSet::from_iter(layers), BTreeSet::from([5, 6].map(|i| Some(LayerId(i)))));

    // Nor does the wipe decide on them, or on the paths.
    p.wipe.distance_um = 500;
    let shorter = preview(&s, &plate, p);
    assert!(!ran(&shorter).contains("Overhangs under travels"));
    assert_eq!(
        shorter.run.output(&shorter.plan.deposits).unwrap().fingerprint(),
        edited.run.output(&edited.plan.deposits).unwrap().fingerprint()
    );
}

/// `reduce_infill_retraction` is all that asks where a travel leads through.
#[test]
fn travels_depend_on_the_areas_below_only_if_they_may_cross_them() {
    for reduces in [false, true] {
        let s = Slicer::default();
        let mut p = settings();
        p.reduce_infill_retraction = reduces;
        with_strength(&s, &block(), p, strength(15));
        // The bottom is solid in any case, but without sparse infill all travels retract.
        let solid = with_strength(&s, &block(), p, strength(0));
        let runs = solid.run.events.iter().filter(|(_, event)| event.action == Action::Computed);
        let mut layers = runs.filter(|(_, event)| event.node.name == "Travel moves").map(|(at, _)| at.layer);
        assert_eq!(layers.any(|layer| layer == Some(LayerId(0))), reduces);
    }
}

/// Loops change their speed gradually only between parts of them, as where some of a wall hangs
/// over. The cuts for that are all that the order of the paths has to do with speeds.
#[test]
fn speeds_order_only_layers_with_loops_of_several_parts_again() {
    let s = Slicer::default();
    let plate = alone(ledge());
    let mut p = settings();
    p.machine.speed.smooth_coefficient_milli = 150_000;
    p.machine.speed.overhang_wall_mm_s = Some(Speed::new(10));
    preview(&s, &plate, p);
    p.machine.speed.wall_mm_s = Speed::new(60);
    let edited = preview(&s, &plate, p);
    assert!(ran(&edited).contains("Path speeds"));
    let runs = edited.run.events.iter().filter(|(_, event)| event.action == Action::Computed);
    let layers = runs.filter(|(_, event)| event.node.name == "Print order").map(|(at, _)| at.layer);
    assert_eq!(Vec::from_iter(layers), [Some(LayerId(5))]);
}

/// Only Studio's own choice between two lifts looks for what hangs over.
#[test]
fn nothing_looks_for_overhangs_if_the_lift_is_given() {
    let s = Slicer::default();
    let plate = alone(ledge());
    type Edit = fn(&mut Planning);
    let edits: [Edit; 5] = [
        |p| p.hop.strategy = HopStrategy::Normal,
        |p| p.hop.strategy = HopStrategy::Slope,
        |p| p.hop.strategy = HopStrategy::Spiral,
        |p| p.hop.height_um = 0,
        |p| p.machine.retraction.distance_um = 0,
    ];
    for edit in edits {
        let mut p = settings();
        edit(&mut p);
        let first = preview(&s, &plate, p);
        assert!(!ran(&first).contains("Overhangs under travels"), "{:?}", p.hop);
        p.widths.base_um = 420;
        assert_eq!(ran(&preview(&s, &plate, p)), BTreeSet::new(), "{:?}", p.hop);
    }
}

/// `reduce_infill_retraction`: above the inside of the part the nozzle goes from fill to fill with
/// the filament under pressure.
#[test]
fn infill_exceptions_only_remove_eligible_pairs_and_reuse_local_geometry() {
    let s = Slicer::default();
    // Waves that do not all meet.
    let strength = Strength { sparse_pattern: SparsePattern::Gyroid, ..strength(25) };
    let preview = |plate: &Plate, p| with_strength(&s, plate, p, strength);
    let mut plate = block();
    let id = plate.objects()[0].id;
    let mut options = plain();
    options.reduce_infill_retraction = false;
    let before = preview(&plate, options);
    assert!(before.machine.retraction.skipped.is_empty());
    options.reduce_infill_retraction = true;
    let after = preview(&plate, options);
    assert!(!ran(&after).contains("Print order") && !ran(&after).contains("Extrusion"));
    let ret = &after.machine.retraction;
    assert!(!ret.skipped.is_empty());
    assert_eq!(before.machine.print.fingerprint(), after.machine.print.fingerprint());
    let pairs = before.machine.retraction.as_chunks::<2>().0.iter();
    let expected: Vec<_> =
        pairs.filter(|pair| !ret.skipped.contains(&pair[0].before_move)).flatten().copied().collect();
    assert_eq!(&expected[..], &ret[..]);
    assert_eq!(before.machine.retraction.len(), ret.len() + 2 * ret.skipped.len());
    let last = after.layers.len() - 1;
    for &i in &ret.skipped {
        let m = &after.machine.print.moves;
        assert_eq!(m[i].kind, MoveKind::Travel);
        assert!(matches!(m[i + 1].kind, MoveKind::Line(_)) && m[i + 1].kind != MoveKind::Line(Fill::Top));
        assert_ne!(m[i - 1].kind, MoveKind::Wall { depth: 0 });
        assert!((1..last).contains(&m[i].layer.0));
        assert_eq!((m[i - 1].layer, m[i - 1].object), (m[i].layer, m[i].object));
    }

    plate.get_mut(id).unwrap().offset[0] += 5.;
    let moved = preview(&plate, options);
    assert_eq!(moved.machine.retraction.skipped, ret.skipped);
    // Longer than any way here, so that only the layer changes are left.
    options.machine.retraction.min_travel_um = 50_000;
    let high = preview(&plate, options);
    assert!(high.machine.retraction.skipped.is_empty());
    assert_eq!(high.machine.retraction.pairs(), last);
    options.machine.retraction.min_travel_um = 1000;

    // A hollow copy always retracts, and the other one does not notice.
    let copy = plate.duplicate(id).unwrap();
    let of = |r: &Report, id| {
        let moves = &r.machine.print.moves;
        r.machine.retraction.skipped.iter().filter(|&&i| moves[i].object == id).count()
    };
    let two = preview(&plate, options);
    assert_eq!([id, copy].map(|id| of(&two, id)), [ret.skipped.len(); 2]);
    let hollow = [(copy, Overrides { density: Density::new(0), ..Default::default() })].into();
    let changed = finish(&s, s.plan_with(&plate, Default::default(), strength, &hollow, options));
    assert_eq!([id, copy].map(|id| of(&changed, id)), [ret.skipped.len(), 0]);

    options.machine.retraction.distance_um = 0;
    let disabled = preview(&plate, options);
    assert!(disabled.machine.retraction.is_empty() && disabled.machine.retraction.skipped.is_empty());
}
