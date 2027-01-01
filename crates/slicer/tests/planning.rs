use mesh::{Mesh, Plate, SliceSettings};
use slicer::{
    Action, LayerId, MoveKind, Planning, Report, Seam, Sequence, Slicer, Strength, Visit,
};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

#[path = "studio/prints.rs"]
#[allow(dead_code)]
mod prints;
use prints::{planning, ran, strength};

/// Two copies.
fn fixture() -> Plate {
    let mut plate = Plate::default();
    let a = plate.add("first", Mesh::cuboid([0.; 3], [12., 12., 2.])).unwrap();
    let b = plate.duplicate(a).unwrap();
    plate.get_mut(a).unwrap().offset = [1.25, 2.5, 0.];
    plate.get_mut(b).unwrap().offset = [30., 0., 0.];
    plate
}

/// Of ten layers and of six.
fn unequal() -> Plate {
    let mut plate = Plate::default();
    for (x, height) in [(0., 2.), (150., 1.2)] {
        let id = plate.add("block", Mesh::cuboid([0.; 3], [12., 12., height])).unwrap();
        plate.get_mut(id).unwrap().offset = [x, 0., 0.];
    }
    plate
}

/// Open in the middle, from 6 to 14 mm.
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

fn preview(s: &Slicer, plate: &Plate, options: Planning) -> Report {
    prints::slice(s, plate, strength(15), options)
}

fn schedule(r: &Report) -> &[Visit] {
    r.run.output(&r.plan.schedule).unwrap()
}

/// Every path of the objects is printed once, at its place on the plate and at the height of its
/// layer, and nothing else is.
#[test]
fn deposits_are_the_paths_of_the_objects_in_their_order() {
    let s = Slicer::default();
    for (plate, sequence, [first_um, other_um]) in [
        (fixture(), Sequence::ByLayer, [200, 200]),
        (unequal(), Sequence::ByObject, [200, 200]),
        (frame(), Sequence::ByLayer, [300, 160]),
    ] {
        let heights = SliceSettings {
            first_layer_height: first_um as f32 / 1000.,
            layer_height: other_um as f32 / 1000.,
        };
        let options = Planning { sequence, ..planning() };
        let plan = s.plan_with(&plate, heights, strength(15), &Default::default(), options);
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let print = &r.machine.print;
        let mut deposits = print.segments().filter(|(_, m)| m.kind != MoveKind::Travel);
        let mut kinds = BTreeSet::new();
        for &Visit { slot, layer } in schedule(&r) {
            let part = &r.plate.objects[slot];
            let offset = part.offset_um();
            let z = first_um + other_um * layer.0 as i64;
            let height = if layer.0 == 0 { first_um } else { other_um };
            let at = |[x, y]: [i64; 2]| [x + offset[0], y + offset[1], z];
            part.for_each_segment(layer, &part.order[layer.0], |a, b, kind, width_um| {
                if a == b {
                    return;
                }
                let (from, m) = deposits.next().unwrap();
                assert_eq!((from, m.to, m.kind, m.width_um), (at(a), at(b), kind, width_um));
                assert_eq!((m.object, m.layer, i64::from(m.height_um)), (part.id, layer, height));
                kinds.insert(format!("{kind:?}"));
            });
        }
        assert!(deposits.next().is_none());
        // Two walls, bottom, solid, sparse, the bridges over it, and top.
        assert_eq!(kinds.len(), 7, "{kinds:?}");
    }
}

/// The nozzle crosses the hole of a frame, but prints nothing there.
#[test]
fn deposits_stay_out_of_holes() {
    let r = preview(&Slicer::default(), &frame(), planning());
    let inside = |v: i64| (6000..=14_000).contains(&v);
    let mut crosses = false;
    for (from, m) in r.machine.print.segments() {
        let at = |step| [0, 1].map(|i| from[i] + (m.to[i] - from[i]) * step / 100);
        let enters = (0..=100).any(|step| at(step).into_iter().all(inside));
        if m.kind == MoveKind::Travel {
            crosses |= enters;
        } else {
            assert!(!enters, "{from:?} {m:?}");
        }
    }
    assert!(crosses);
}

/// Another seam moves the starts of the walls. Nothing that makes the walls or fills runs again,
/// and copies of an object share all their work.
#[test]
fn seams_move_only_the_starts_of_walls_and_copies_share_their_work() {
    let (s, plate) = (Slicer::default(), fixture());
    let first = preview(&s, &plate, planning());
    for (a, b) in first.plan.branches[0].studio_stages.iter().zip(&first.plan.branches[1].studio_stages) {
        let [one, two] = [a, b].map(|stage| first.run.stats(stage));
        assert!(one.computed + two.computed <= one.logical, "{}: {one:?} {two:?}", a.name);
        for layer in (0..first.layers.len()).map(|i| Some(LayerId(i))) {
            let [one, two] = [a, b].map(|stage| first.run.event(stage, layer).map(|event| event.output));
            assert_eq!(one, two, "{}", a.name);
        }
    }
    let starts = |r: &Report| -> Vec<_> {
        let walls = r.machine.print.segments().enumerate();
        let walls = walls.filter(|(_, (_, m))| m.kind == MoveKind::Wall { depth: 0 });
        walls.map(|(_, (from, _))| from).step_by(4).collect()
    };
    let random = preview(&s, &plate, Planning { seam: Seam::Random, ..planning() });
    assert_ne!(starts(&first), starts(&random));
    for stage in random.plan.branches.iter().flat_map(|b| &b.studio_stages) {
        let seams = stage.name.to_lowercase().contains("seam");
        assert!(seams || random.run.stats(stage).computed == 0, "{}", stage.name);
    }
    assert!(ran(&random).contains("Random seams") && ran(&random).contains("Print order"));
    assert!(ran(&preview(&s, &plate, planning())).is_empty());
}

#[test]
fn schedules_have_real_visits_and_continuous_travel_across_objects() {
    let p = unequal();
    let b = p.objects()[1].id;
    let s = Slicer::default();
    let mut options = planning();
    let by_layer = preview(&s, &p, options);
    assert_eq!(schedule(&by_layer).len(), 10 + 6);
    assert!(schedule(&by_layer).windows(2).all(|v| v[0].layer <= v[1].layer));
    options.sequence = Sequence::ByObject;
    let sequential = preview(&s, &p, options);
    for stage in sequential.plan.branches.iter().flat_map(|b| &b.studio_stages) {
        assert_eq!(sequential.run.stats(stage).computed, 0, "{}", stage.name);
    }
    let visits = schedule(&sequential);
    let expected = [(0, 10), (1, 6)];
    let expected = expected.into_iter().flat_map(|(slot, n)| (0..n).map(move |i| (slot, i)));
    assert!(visits.iter().map(|v| (v.slot, v.layer.0)).eq(expected));
    let print = &sequential.machine.print;
    let i = print.moves.iter().position(|m| m.object == b).unwrap();
    assert_eq!(print.start_of(i).unwrap()[2], 2000);
    assert!(print.moves[i..].iter().all(|m| m.object == b));
    for r in [&by_layer, &sequential] {
        let (visits, sequence) = (schedule(r), r.plan.planning.sequence);
        for (i, &v) in visits.iter().enumerate() {
            assert_eq!(sequence.index_of(visits, v), Some(i));
        }
        assert_eq!(sequence.index_of(visits, Visit { slot: 1, layer: LayerId(6) }), None);
        for (i, m) in r.machine.print.moves.iter().enumerate() {
            let from = r.machine.print.start_of(i).unwrap();
            assert_ne!(from, m.to);
            if m.kind == MoveKind::Travel {
                assert_eq!((m.width_um, m.height_um), (0, 0));
            } else {
                assert!(m.width_um > 0 && m.height_um > 0);
                assert_eq!([from[2], m.to[2]], [(m.layer.0 as i64 + 1) * 200; 2]);
            }
        }
    }
}

#[test]
fn transfer_routes_and_retraction_can_be_requested_independently() {
    let p = unequal();
    let s = Slicer::default();
    let cancel = AtomicBool::new(false);
    let mut options = Planning { sequence: Sequence::ByObject, ..planning() };
    options.hop.height_um = 400;
    let plan = |options| s.plan_with(&p, Default::default(), strength(15), &Default::default(), options);
    let first = plan(options);
    let pulls = s.engine.evaluate(&first.retraction, &cancel).unwrap();
    assert!(pulls.output(&first.print).is_none() && pulls.output(&first.extrusion).is_none());
    let xyz = s.engine.evaluate(&first.print, &cancel).unwrap();
    assert!(xyz.output(&first.extrusion).is_none() && xyz.output(&first.commands).is_none());
    let transfers = xyz.output(&first.transfers).unwrap();
    let print = &xyz.value;
    assert_eq!(transfers.iter().map(|t| t.moves.len()).sum::<usize>(), print.travels);
    // From the top of the first object to the bed.
    assert!(transfers.iter().any(|t| t.gap.from[2] > t.gap.to[2]));
    for t in transfers.iter() {
        assert_eq!(print.start_of(t.moves.start), Some(t.gap.from));
        assert_eq!(print.start_of(t.moves.end), Some(t.gap.to));
        let next = print.moves[t.moves.end];
        assert_ne!(next.kind, MoveKind::Travel);
        let moves = &print.moves[t.moves.clone()];
        assert!(moves.iter().map(|m| m.to).eq(t.waypoints()));
        let belongs = |m: &slicer::Move| {
            m.kind == MoveKind::Travel && m.object == next.object && m.layer == next.layer
        };
        assert!(moves.iter().all(belongs));
    }
    options.machine.retraction.speed_mm_s += 5;
    let edited = plan(options);
    let replay = s.engine.evaluate(&edited.print.zip(&edited.retraction), &cancel).unwrap();
    assert_eq!(replay.value.0.fingerprint(), print.fingerprint());
    assert_ne!(replay.value.1.fingerprint(), pulls.value.fingerprint());
    let runs = replay.events.values().filter(|e| e.action == Action::Computed);
    let runs = BTreeSet::from_iter(runs.map(|e| e.node.name));
    assert_eq!(runs, BTreeSet::from(["Moves of the plan", "Travel moves"]));
}

/// Also to where coordinates are negative.
#[test]
fn translation_and_undo_reuse_local_order_and_visits() {
    let mut p = fixture();
    let s = Slicer::default();
    let a = p.objects()[0].id;
    let original = preview(&s, &p, planning());
    p.get_mut(a).unwrap().offset[0] -= 2.;
    let moved = preview(&s, &p, planning());
    for stage in moved.plan.branches.iter().flat_map(|b| &b.studio_stages) {
        assert_eq!(moved.run.stats(stage).computed, 0, "{}", stage.name);
    }
    assert!(!ran(&moved).contains("Schedule"));
    let least = |r: &Report| r.machine.print.moves.iter().map(|m| m.to[0]).min().unwrap();
    // The middle of a line of 0.45 mm at the edge.
    assert_eq!([&original, &moved].map(least), [1250 + 225, -750 + 225]);
    let cold = preview(&Slicer::default(), &p, planning());
    assert_eq!(cold.machine.print.fingerprint(), moved.machine.print.fingerprint());
    p.get_mut(a).unwrap().offset[0] += 2.;
    let undo = preview(&s, &p, planning());
    assert_eq!(undo.machine.print.fingerprint(), original.machine.print.fingerprint());
    assert!(ran(&undo).is_empty());
}

#[test]
fn empty_layers_add_no_visits_or_synthetic_origin_moves() {
    let s = Slicer::default();
    let nothing = Strength { walls: 0, top_layers: 0, bottom_layers: 0, ..strength(0) };
    let mut hidden = fixture();
    for id in hidden.objects().iter().map(|object| object.id).collect::<Vec<_>>() {
        hidden.set_visible(id, false);
    }
    for (plate, strength) in [(fixture(), nothing), (hidden, strength(15))] {
        let r = prints::slice(&s, &plate, strength, planning());
        assert!(schedule(&r).is_empty());
        assert_eq!(r.machine.print.start, None);
        assert!(r.machine.print.moves.is_empty());
        assert_eq!(r.machine.print.start_of(0), None);
    }
}

#[test]
fn rejects_unrepresentable_placements_before_motion() {
    let mut p = fixture();
    let a = p.objects()[0].id;
    p.get_mut(a).unwrap().offset[0] = f64::MAX;
    let s = Slicer::default();
    let plan = s.plan_with(&p, Default::default(), strength(15), &Default::default(), planning());
    assert!(s.slice(plan, &AtomicBool::new(false)).err().unwrap().contains("placement"));
}
