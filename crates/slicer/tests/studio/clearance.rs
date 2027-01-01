// SPDX-License-Identifier: AGPL-3.0-only
//! Objects that are printed one after another: what Studio's rule for the head and the rods refuses, and
//! the note of a path through a finished object.
use super::*;
use mesh::ObjectId;
use slicer::{Axis, ToolheadClearance};

/// How large, and where its lower left corner is.
type Block = ([f32; 3], [f64; 2]);

fn plate_of(parts: impl IntoIterator<Item = (Mesh, [f64; 2])>) -> (Plate, Vec<ObjectId>) {
    let mut plate = Plate::new([256.; 2]);
    let places: Vec<_> =
        parts.into_iter().map(|(mesh, place)| (plate.add("part", mesh).unwrap(), place)).collect();
    // Another object moves those that are there.
    for (id, place) in &places {
        plate.get_mut(*id).unwrap().offset[..2].copy_from_slice(place);
    }
    (plate, places.into_iter().map(|(id, _)| id).collect())
}

fn blocks(blocks: &[Block]) -> (Plate, Vec<ObjectId>) {
    plate_of(blocks.iter().map(|&(size, place)| (Mesh::cuboid([0.; 3], size), place)))
}

/// With the clearance of the X1 Carbon.
fn one_by_one() -> Planning {
    let mut planning = x1_carbon();
    planning.sequence = Sequence::ByObject;
    planning.profile.clearance = ToolheadClearance {
        radius_um: 68_000,
        gantry_height_um: 34_000,
        rod_distance_um: 33_000,
        lid_height_um: 90_000,
        nozzle_height_um: 4200,
    };
    planning
}

fn print(engine: &Slicer, plate: &Plate, planning: Planning) -> Report {
    let plan = plan_for_x1_carbon(engine, plate, standard(), 0.2, planning);
    assert!(plan.studio.is_some());
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

/// What Validation finds, with the places of the objects in the order of the print.
fn found(r: &Report, ids: &[ObjectId]) -> Vec<(usize, &'static str, Option<usize>)> {
    let place = |id| ids.iter().position(|other| *other == id).unwrap();
    let warnings = r.machine.validation.warnings.iter().map(|w| {
        let (what, obstacle) = match w.kind {
            WarningKind::Toolhead { obstacle } => ("head", Some(place(obstacle))),
            WarningKind::Gantry { obstacle } => ("rods", Some(place(obstacle))),
            WarningKind::Nozzle { obstacle } => ("nozzle", Some(place(obstacle))),
            WarningKind::ExcludedArea => ("area", None),
            other => panic!("{other:?}"),
        };
        assert_eq!(w.kind.permits_export(), what == "nozzle");
        // Only a path has a move to show. For the rest it counts where the objects are.
        assert_eq!(w.first_move.is_some(), what == "nozzle");
        (place(w.object), what, obstacle)
    });
    warnings.collect()
}

/// `crates/studio/src/clearance.rs` has more plates, each with what Studio said of it.
#[test]
fn objects_need_the_room_that_studio_asks_for() {
    let engine = Slicer::default();
    let check = |blocks_: &[Block], edit: &dyn Fn(&mut ToolheadClearance)| {
        let (plate, ids) = blocks(blocks_);
        let mut planning = one_by_one();
        edit(&mut planning.profile.clearance);
        found(&print(&engine, &plate, planning), &ids)
    };
    let usual = |blocks: &[Block]| check(blocks, &|_| {});
    let head = [(1, "head", Some(0))];
    let rods = [(1, "rods", Some(0))];
    let cube = [14., 14., 6.];
    // 67.8 mm, along an axis and around a corner.
    assert_eq!(usual(&[(cube, [30., 40.]), (cube, [111.79, 40.])]), head);
    assert_eq!(usual(&[(cube, [30., 40.]), (cube, [111.81, 40.])]), []);
    assert_eq!(usual(&[(cube, [30., 40.]), (cube, [90., 100.])]), head);
    assert_eq!(usual(&[(cube, [30., 40.]), (cube, [105., 115.])]), []);
    // 3.8 mm if all are lower than the nozzle is long.
    let flat = [10., 10., 2.];
    assert_eq!(usual(&[(flat, [30., 40.]), (flat, [43.79, 40.])]), head);
    assert_eq!(usual(&[(flat, [30., 40.]), (flat, [43.81, 40.])]), []);
    assert_eq!(usual(&[(flat, [30., 40.]), (cube, [43.81, 40.])]), head);
    // As high as the nozzle is long still counts as lower.
    for (height, um) in [(6., 6000), (4.2, 4200), (4., 4000)] {
        let near = [([14., 14., height], [30., 40.]), ([14., 14., height], [50., 40.])];
        assert_eq!(check(&near, &|c| c.nozzle_height_um = um - 10), head);
        assert_eq!(check(&near, &|c| c.nozzle_height_um = um), []);
    }

    // The model ends above the last layer. The rods only meet what has a later object beside it.
    let first = ([10., 10., 2.07], [30., 40.]);
    let (beside, behind) = ((flat, [120., 40.]), (flat, [120., 90.]));
    let gantry = |um| move |c: &mut ToolheadClearance| c.gantry_height_um = um;
    let lid = |um| move |c: &mut ToolheadClearance| c.lid_height_um = um;
    assert_eq!(check(&[first, beside], &gantry(2060)), rods);
    assert_eq!(check(&[first, beside], &gantry(2070)), []);
    assert_eq!(check(&[first, behind], &gantry(2060)), []);
    assert_eq!(check(&[beside, first], &gantry(2060)), []);
    assert_eq!(check(&[first, behind], &lid(2060)), rods);
    assert_eq!(check(&[first, behind], &lid(2070)), []);
    assert_eq!(check(&[first, beside], &lid(2060)), []);
    assert_eq!(check(&[behind, first], &lid(2060)), []);
    // Nothing is beside, before or behind an object alone.
    assert_eq!(check(&[first], &lid(1)), []);
}

/// Studio takes the convex hull, and keeps no distance.
#[test]
fn no_object_may_stand_around_an_excluded_corner() {
    // Two sides of a corner at 18 and 28 mm, which the paths stay out of.
    let around = |x: f32, y: f32| {
        let mut mesh = Mesh::cuboid([x, 5., 0.], [x + 5., 60., 2.]);
        for &[a, b, c] in Mesh::cuboid([2., y, 0.], [x, y + 5., 2.]).positions.as_chunks().0 {
            mesh.push_triangle(a, b, c);
        }
        mesh
    };
    let walls = Strength { walls: 2, top_layers: 0, bottom_layers: 0, ..strength(0) };
    let found = |x, y| {
        let (plate, ids) =
            plate_of([(around(x, y), [0.; 2]), (Mesh::cuboid([0.; 3], [10., 10., 2.]), [120., 120.])]);
        let engine = Slicer::default();
        let plan = plan_for_x1_carbon(&engine, &plate, walls, 0.2, one_by_one());
        found(&engine.slice(plan, &AtomicBool::new(false)).unwrap(), &ids)
    };
    assert_eq!(found(20., 30.), [(0, "area", None)]);
    assert_eq!(found(40., 50.), []);
}

/// It is the models that count, also if there is no path for them.
#[test]
fn objects_without_paths_are_still_in_the_way() {
    let block = [10., 10., 2.];
    let (plate, ids) = blocks(&[(block, [30., 40.]), (block, [43., 40.]), (block, [120., -1.])]);
    let nothing = Strength { walls: 0, top_layers: 0, bottom_layers: 0, ..strength(0) };
    let engine = Slicer::default();
    let plan = plan_for_x1_carbon(&engine, &plate, nothing, 0.2, one_by_one());
    let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
    assert!(r.machine.print.moves.is_empty());
    let warnings = r.machine.validation.warnings.iter().filter(|w| w.kind != WarningKind::MissingIsland);
    assert_eq!(
        warnings.map(|w| (w.object, w.kind, w.first_move)).collect::<Vec<_>>(),
        [
            (ids[2], WarningKind::ObjectOutside(Axis::Y), None),
            (ids[1], WarningKind::Toolhead { obstacle: ids[0] }, None),
        ]
    );
}

/// Without a lift the way to the next object sinks to the height of the one that it leaves, also where
/// another one is higher. Studio prints that.
#[test]
fn a_way_through_a_finished_object_gets_a_note() {
    let around = [([10., 10., 3.], [128., 120.]), ([10., 10., 1.], [40., 120.]), ([10., 10., 1.], [216., 120.])];
    let (plate, ids) = blocks(&around);
    let engine = Slicer::default();
    let run = |hop: u32| {
        let mut planning = one_by_one();
        planning.hop.height_um = hop;
        print(&engine, &plate, planning)
    };
    assert_eq!(found(&run(400), &ids), []);
    let r = run(0);
    assert_eq!(found(&r, &ids), [(2, "nozzle", Some(0))]);
    let warning = &r.machine.validation.warnings[0];
    let way = warning.first_move.unwrap();
    let plan = &r.machine.print;
    assert_eq!((plan.moves[way].object, plan.moves[way].kind), (ids[2], MoveKind::Travel));
    let (from, to) = (plan.start_of(way).unwrap(), plan.moves[way].to);
    assert!(from[0] < 128_000 && to[0] > 138_000 && to[2] < 3000, "{from:?} {to:?}");
}

/// The clearance decides nothing but whether the plate can be printed.
#[test]
fn only_validation_reads_the_clearance() {
    let engine = Slicer::default();
    let ran = |r: &Report| -> Vec<_> {
        let events = r.run.events.values().filter(|e| e.action == Action::Computed);
        events.map(|e| e.node.name).collect()
    };
    let block = [10., 10., 2.];
    let (mut plate, ids) = blocks(&[(block, [30., 40.]), (block, [120., 40.])]);
    let mut planning = one_by_one();
    assert!(ran(&print(&engine, &plate, planning)).contains(&"Outline for the print head"));
    let edits: [fn(&mut ToolheadClearance); 5] = [
        |c| c.radius_um += 1000,
        |c| c.gantry_height_um += 1000,
        |c| c.rod_distance_um += 1000,
        |c| c.lid_height_um += 1000,
        |c| c.nozzle_height_um += 1000,
    ];
    for edit in edits {
        edit(&mut planning.profile.clearance);
        assert_eq!(ran(&print(&engine, &plate, planning)), ["Validation"]);
    }
    // The outlines do not depend on the places.
    plate.get_mut(ids[1]).unwrap().offset[0] += 20.;
    let moved = ran(&print(&engine, &plate, planning));
    assert!(moved.contains(&"Validation") && !moved.contains(&"Outline for the print head"));
    // By layer, or with a single object, nobody asks.
    planning.sequence = Sequence::ByLayer;
    print(&engine, &plate, planning);
    planning.profile.clearance.radius_um += 1000;
    assert_eq!(ran(&print(&engine, &plate, planning)), [""; 0]);
    planning.sequence = Sequence::ByObject;
    plate.set_visible(ids[0], false);
    print(&engine, &plate, planning);
    planning.profile.clearance.radius_um += 1000;
    assert_eq!(ran(&print(&engine, &plate, planning)), [""; 0]);
}
