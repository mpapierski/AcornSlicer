use mesh::{Mesh, ObjectId, PlaneSide, Plate, SliceSettings};
use slicer::{
    Action, Density, Event, InfillPaths, LayerId, Overrides, Planning, Report, SectionZ, Segment, Slicer, Strength,
};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::AtomicBool;

#[path = "studio/prints.rs"]
#[allow(dead_code)]
mod prints;
use prints::planning;

/// From the edge to the middle of the outer wall: half a line of 450 µm.
const OUTER: i64 = 225;
/// From there to the middle of the next wall: a line less the part of its round sides that the
/// next one fills, 450 - 200 · (1 - π/4).
const SPACING: i64 = 407;

fn run_with(s: &Slicer, plate: &Plate, settings: SliceSettings, strength: Strength, planning: Planning) -> Report {
    let plan = s.plan_with(plate, settings, strength, &HashMap::new(), planning);
    s.slice(plan, &AtomicBool::new(false)).unwrap()
}
fn run(s: &Slicer, plate: &Plate, strength: Strength, options: &HashMap<ObjectId, Overrides>) -> Report {
    let plan = s.plan_with(plate, SliceSettings::default(), strength, options, planning());
    let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
    assert!(r.plan.branches.iter().all(|b| b.is_native()));
    r
}
fn plate_with(shape: Mesh) -> Plate {
    let mut plate = Plate::default();
    plate.add("part", shape).unwrap();
    plate
}
fn ran(r: &Report) -> impl Iterator<Item = &Event> {
    r.run.events.values().filter(|e| e.action == Action::Computed)
}
fn names(r: &Report) -> BTreeSet<&'static str> {
    ran(r).map(|e| e.node.name).collect()
}
/// The layers that a stage ran for.
fn layers(r: &Report, name: &str) -> BTreeSet<usize> {
    let runs = r.run.events.iter().filter(|(_, e)| e.node.name == name && e.action == Action::Computed);
    runs.map(|(run, _)| run.layer.unwrap().0).collect()
}
/// Names of the stages that ran for one of the objects.
fn ran_for(r: &Report, object: usize) -> BTreeSet<&'static str> {
    let stages = r.plan.branches[object].stage_views();
    stages.filter(|s| r.run.stats(s).reused < r.run.stats(s).logical).map(|s| s.name).collect()
}
fn no_skins() -> Strength {
    Strength {
        top_layers: 0,
        bottom_layers: 0,
        ..Strength::default()
    }
}
fn block(x: f32) -> Mesh {
    Mesh::cuboid([0.; 3], [x, 20., 2.])
}
fn add(mesh: &mut Mesh, low: [f32; 3], high: [f32; 3]) {
    for &[a, b, c] in Mesh::cuboid(low, high).positions.as_chunks::<3>().0 {
        mesh.push_triangle(a, b, c);
    }
}
/// Points along lines, at most 0.1 mm from each other.
fn along(lines: &InfillPaths) -> impl Iterator<Item = [i64; 2]> {
    lines.segments.iter().flat_map(|&[a, b]| {
        let steps = a[0].abs_diff(b[0]).max(a[1].abs_diff(b[1])) as i64 / 100 + 1;
        (0..=steps).map(move |i| [0, 1].map(|axis| a[axis] + (b[axis] - a[axis]) * i / steps))
    })
}
/// Stages of objects that are equal run once, an edit of one object runs nothing of the others, and
/// what was there before runs nothing.
#[test]
fn three_instances_two_slices_and_undo() {
    let mut p = Plate::default();
    let a = p.add("a", block(20.)).unwrap();
    let b = p.add("b", block(12.)).unwrap();
    let copy = p.duplicate(a).unwrap();
    let s = Slicer::default();
    let mut opts = HashMap::new();
    let base = run(&s, &p, no_skins(), &opts);
    assert_eq!(base.layers.len(), 10);
    let keys: BTreeSet<_> = base.run.events.values().map(|e| e.key.short()).collect();
    assert_eq!(ran(&base).count(), keys.len());
    let keys = |object: usize| -> Vec<_> {
        let stages = base.plan.branches[object].stage_views();
        let of = |node: &slicer::Node| {
            let runs = base.run.events.iter().filter(|(run, _)| run.node == node.id);
            runs.map(|(run, e)| (run.layer, e.key.short())).collect::<BTreeSet<_>>()
        };
        stages.map(|stage| (stage.name, of(stage))).collect()
    };
    assert!(keys(0).iter().any(|(name, runs)| *name == "Classic walls" && runs.len() == 10));
    assert_eq!(keys(0), keys(2));
    assert_ne!(keys(0), keys(1));
    // The paths are around the centre of the object.
    let corners = base.plate.objects[0].walls[0].loops.iter().map(|wall| {
        let least = |axis: usize| wall.points.iter().map(|p| p[axis]).min().unwrap();
        (wall.depth, [least(0), least(1)])
    });
    let corner = |inset| [inset - 10_000; 2];
    assert_eq!(corners.collect::<BTreeSet<_>>(), [(0, corner(OUTER)), (1, corner(OUTER + SPACING))].into());

    let density = Density::new(30);
    opts.insert(copy, Overrides { density, ..Overrides::default() });
    let changed = run(&s, &p, no_skins(), &opts);
    assert_eq!([0, 1].map(|i| ran_for(&changed, i).len()), [0, 0]);
    let of_copy = ran_for(&changed, 2);
    assert!(of_copy.contains("Fills") && !of_copy.contains("Classic walls"), "{of_copy:?}");
    // At full density the lines are as far from each other as the walls.
    for (object, density) in [(0, 0.15), (2, 0.3)] {
        let long = |line: &&Segment| line[0][0].abs_diff(line[1][0]) > 10_000;
        let lines = &changed.plate.objects[object].infill[0].segments;
        let rows: BTreeSet<_> = lines.iter().filter(long).map(|line| line[0][1]).collect();
        let steps = rows.iter().zip(rows.iter().skip(1)).map(|(a, b)| (b - a) as f64);
        assert!(rows.len() > 5);
        assert!(steps.into_iter().all(|step| (step * density - SPACING as f64).abs() < 1.), "{rows:?}");
    }

    p.get_mut(b).unwrap().offset[0] += 2.;
    let moved = run(&s, &p, no_skins(), &opts);
    assert_eq!([0, 1, 2].map(|i| ran_for(&moved, i).len()), [0; 3]);
    assert!(names(&moved).is_superset(&["Plate", "Print order", "G-code"].into()));

    opts.get_mut(&copy).unwrap().walls = Some(3);
    let walls = run(&s, &p, no_skins(), &opts);
    assert_eq!([0, 1].map(|i| ran_for(&walls, i).len()), [0, 0]);
    let of_copy = ran_for(&walls, 2);
    assert!(of_copy.is_superset(&["Classic walls", "Fills"].into()), "{of_copy:?}");
    for shared in ["Layer heights", "Contours", "Slice closing", "Footprint"] {
        assert!(!names(&walls).contains(shared), "{shared}");
    }
    let cold = run(&Slicer::default(), &p, no_skins(), &opts);
    assert_eq!(walls.plate.fingerprint(), cold.plate.fingerprint());
    assert_eq!(walls.machine.print.fingerprint(), cold.machine.print.fingerprint());
    assert_eq!(walls.gcode.fingerprint(), cold.gcode.fingerprint());

    opts.clear();
    p.get_mut(b).unwrap().offset[0] -= 2.;
    assert!(names(&run(&s, &p, no_skins(), &opts)).is_empty());
}

#[test]
fn holes_expand_and_split_infill() {
    let mut shape = block(20.);
    let hole = Mesh::cuboid([6., 6., 0.], [14., 14., 2.]);
    for t in hole.positions.as_chunks::<3>().0 {
        shape.push_triangle(t[2], t[1], t[0]);
    }
    let r = run(&Slicer::default(), &plate_with(shape), no_skins(), &HashMap::new());
    let part = &r.plate.objects[0];
    // How far a point is from the centre, on the axis where it is farther.
    let far = |p: [i64; 2]| p[0].abs().max(p[1].abs());
    let walls = part.walls[0].loops.iter().map(|w| w.points.iter().map(|&p| far(p)).max().unwrap());
    let second = OUTER + SPACING;
    let expected = [4000 + OUTER, 4000 + second, 10_000 - second, 10_000 - OUTER];
    assert_eq!(walls.collect::<BTreeSet<_>>(), expected.into());
    let lines: Vec<_> = along(&part.infill[0]).map(far).collect();
    assert!(lines.iter().all(|far| (4000 + second..10_000 - second).contains(far)));
    // Between these walls there are 4.7 mm.
    assert!(lines.iter().any(|&far| far < 5500) && lines.iter().any(|&far| far > 8500));
}

#[test]
fn zero_and_full_density_and_inheritance() {
    let mut p = Plate::default();
    let a = p.add("a", block(20.)).unwrap();
    p.duplicate(a).unwrap();
    let s = Slicer::default();
    let mut d = Strength {
        walls: 0,
        density: Density::new(0).unwrap(),
        ..no_skins()
    };
    let empty = run(&s, &p, d, &HashMap::new());
    assert!(empty.layers.iter().all(|l| l.contours == 2 && l.walls == 0 && l.infill == 0 && l.solid_paths == 0));
    assert!(empty.machine.print.moves.is_empty());
    let own = Overrides { density: Some(d.density), ..Overrides::default() };
    let opts = HashMap::from([(a, own)]);
    assert!(names(&run(&s, &p, d, &opts)).is_empty());
    d.density = Density::new(100).unwrap();
    let r = run(&s, &p, d, &opts);
    assert!(ran_for(&r, 0).is_empty());
    let paths = |object: usize| {
        let object = &r.plate.objects[object];
        (0..10).map(|i| [object.infill[i].segments.len(), object.solid_paths[i].paths.len()]).collect::<Vec<_>>()
    };
    assert!(paths(0).iter().all(|n| *n == [0, 0]));
    assert!(paths(1).iter().all(|n| n[0] > 0), "{:?}", paths(1));
    // Lines at the distance of their cross-section fill the block.
    let volume = r.machine.extrusion.volumes.total_mm3;
    assert!((volume / (20. * 20. * 2.) - 1.).abs() < 0.03, "{volume} mm³");
    assert!(Density::new(101).is_none());
}

#[test]
fn thin_features_stop_and_inspection_is_lazy() {
    let p = plate_with(block(1.6));
    let s = Slicer::default();
    let mut d = Strength::default();
    let plan = s.plan_with(&p, SliceSettings::default(), d, &HashMap::new(), planning());
    let r = s.engine.evaluate(&plan.branches[0].cut, &AtomicBool::new(false)).unwrap();
    let asked: BTreeSet<_> = r.events.values().map(|e| e.node.name).collect();
    assert_eq!(asked, ["Contours", "Layer heights"].into());
    assert_eq!(r.events.len(), 2);
    let first = run(&s, &p, d, &HashMap::new());
    let only_walls = |l: &slicer::Summary| [l.walls, l.infill, l.top_skin, l.bottom_skin, l.gap_paths] == [2, 0, 0, 0, 0];
    assert!(first.layers.iter().all(only_walls));
    // A third wall finds no room. Two stages read how many there should be, and what they find is
    // the same, so nothing after them runs again.
    d.walls = 3;
    let third = run(&s, &p, d, &HashMap::new());
    assert_eq!(names(&third), ["Classic walls", "External surfaces"].into());
}

#[test]
fn disconnected_islands_and_concave_boundaries_clip_lines() {
    // The overlap becomes one L-shaped region. The right block stays separate.
    let boxes = [[[0, 0], [8, 20]], [[4, 0], [16, 8]], [[22, 0], [30, 20]]];
    let mut shape = Mesh::new();
    for [low, high] in boxes {
        let corner = |p: [i32; 2], z| [p[0] as f32, p[1] as f32, z];
        add(&mut shape, corner(low, 0.), corner(high, 2.));
    }
    let r = run(&Slicer::default(), &plate_with(shape), no_skins(), &HashMap::new());
    let part = &r.plate.objects[0];
    assert_eq!(part.walls[0].loops.len(), 4);
    for layer in 0..2 {
        // The paths are around the centre of all.
        let lines: Vec<_> = along(&part.infill[layer]).map(|[x, y]| [x + 15_000, y + 10_000]).collect();
        // Inside of the second wall, in one of the blocks.
        let within = |[x, y]: [i64; 2], [low, high]: [[i32; 2]; 2]| {
            let inside = |v: i64, axis: usize| {
                let inset = OUTER + SPACING;
                (i64::from(low[axis]) * 1000 + inset..=i64::from(high[axis]) * 1000 - inset).contains(&v)
            };
            inside(x, 0) && inside(y, 1)
        };
        assert!(lines.iter().all(|&p| boxes.iter().any(|&b| within(p, b))));
        for only in [[[0, 9], [8, 20]], [[9, 0], [16, 8]], boxes[2]] {
            assert!(lines.iter().any(|&p| within(p, only)), "{only:?} has none on layer {layer}");
        }
    }
}

#[test]
fn an_open_surface_is_inspectable_but_has_no_print_paths() {
    let mut sheet = Mesh::new();
    // The import drops a facet without neighbours, and joins open edges that
    // are not much farther apart than the shortest edge.
    for [low, high] in [[0., 1.], [1., 2.]] {
        sheet.push_triangle([0., 0., low], [5., 0., low], [0., 0., high]);
        sheet.push_triangle([5., 0., low], [5., 0., high], [0., 0., high]);
    }
    // Studio refuses an object without a first layer, but its cuts are there to look at.
    let s = Slicer::default();
    let plan = || {
        s.plan_with(&plate_with(sheet.clone()), SliceSettings::default(), no_skins(), &HashMap::new(), planning())
    };
    let cuts = s.engine.evaluate(&plan().branches[0].cut, &AtomicBool::new(false)).unwrap().value;
    assert_eq!(cuts.open, 10);
    assert!(cuts.layers.iter().all(|contours| contours.len() == 1 && !contours[0].closed));
    assert!(s.slice(plan(), &AtomicBool::new(false)).is_err());

    add(&mut sheet, [10., 0., 0.], [20., 10., 2.]);
    let both = run(&s, &plate_with(sheet), no_skins(), &HashMap::new());
    assert_eq!(both.open_contours, 10);
    assert!(both.layers.iter().all(|l| l.contours == 2 && l.walls == 2));
    // The paths are around the centre of both, and the block begins there.
    let walls = both.plate.objects[0].walls.iter().flat_map(|walls| &walls.loops);
    assert!(walls.flat_map(|wall| &wall.points).all(|p| p[0] >= OUTER));
    assert!(both.plate.objects[0].infill.iter().flat_map(|lines| along(lines)).all(|p| p[0] > OUTER));
}

#[test]
fn independent_imports_share_content() {
    let mut p = Plate::default();
    p.add("a", block(15.)).unwrap();
    let b = p.add("b", block(15.)).unwrap();
    let s = Slicer::default();
    let both = run(&s, &p, no_skins(), &HashMap::new());
    for (a, b) in both.plan.branches[0].stage_views().zip(both.plan.branches[1].stage_views()) {
        let [a, b] = [a, b].map(|stage| both.run.stats(stage));
        assert_eq!(a.logical, b.logical);
    }
    for name in ["Layer heights", "Contours"] {
        assert_eq!(ran(&both).filter(|e| e.node.name == name).count(), 1, "{name}");
    }
    assert_eq!(layers(&both, "Classic walls").len(), ran(&both).filter(|e| e.node.name == "Classic walls").count());
    p.set_visible(b, false);
    let single = run(&s, &p, no_skins(), &HashMap::new());
    assert_eq!((single.plan.branches.len(), single.layers.len()), (1, 10));
    assert!(ran_for(&single, 0).is_empty());
    assert!(names(&single).contains("Print order"));
}

#[test]
fn sloped_faces_cut_at_layer_midpoints_and_clip_diagonal_edges() {
    // At height z, the tetrahedron occupies x + y <= 20 - 10z.
    let [a, b, c, d] = [[0., 0., 0.], [20., 0., 0.], [0., 20., 0.], [0., 0., 2.]];
    let mut shape = Mesh::new();
    for [i, j, k] in [[a, c, b], [a, b, d], [a, d, c], [b, c, d]] {
        shape.push_triangle(i, j, k);
    }
    let r = run(&Slicer::default(), &plate_with(shape), no_skins(), &HashMap::new());
    let part = &r.plate.objects[0];
    assert_eq!(r.layers.len(), 10);
    assert_eq!(r.layers[0].walls, 2);
    assert!(r.layers[0].infill > 0);
    assert_eq!(r.layers[9].infill, 0);
    for (layer, walls) in part.walls.iter().enumerate() {
        let outer = walls.loops.iter().find(|wall| wall.depth == 0).unwrap();
        // The paths are around the centre, at 10 mm on both axes.
        let along = outer.points.iter().map(|p| p[0] + p[1] + 20_000).max().unwrap();
        // The last triangle has no room for a full line. Studio's narrow ones are less wide by half
        // of 22 % of the distance between walls.
        let width = 450. - if layer == 9 { 0.11 * SPACING as f64 } else { 0. };
        assert!((outer.width_um as f64 - width).abs() <= 1., "{} on {layer}", outer.width_um);
        // The wall is half a line inside of the slope, which is at 45°.
        let wall = 19_000. - 2000. * layer as f64 - width * 0.5_f64.sqrt();
        assert!((along as f64 - wall).abs() <= 2., "{along} {wall} on {layer}");
    }
}

#[test]
fn a_coplanar_step_obeys_the_vertex_policy_after_rounding_the_midplane_once() {
    // The short island ends one f32 step below, on, or above the cut.
    // A taller island keeps the cut internal in all three cases.
    let s = Slicer::default();
    for (first_layer_height, index, plane) in [(0.2, 25, 5.1_f32), (0.23, 3, 0.73_f32)] {
        let settings = SliceSettings { first_layer_height, layer_height: 0.2 };
        for z in [plane.next_down(), plane, plane.next_up()] {
            let mut mesh = Mesh::cuboid([0.; 3], [4., 4., z]);
            add(&mut mesh, [6., 0., 0.], [10., 4., plane + 1.]);
            let plate = plate_with(mesh);
            for plane_side in [PlaneSide::Above, PlaneSide::Solid] {
                let planning = Planning { plane_side, ..planning() };
                let plan = s.plan_with(&plate, settings, no_skins(), &HashMap::new(), planning);
                let regions = &plan.branches[0].regions.at(LayerId(index));
                let section = s.engine.evaluate(regions, &AtomicBool::new(false)).unwrap().value;
                let include = z > plane || (z == plane && plane_side == PlaneSide::Solid);
                assert_eq!(section.len(), 1 + usize::from(include), "{z:?} {plane_side:?}");
            }
        }
    }
}

#[test]
fn centered_height_and_face_ties_are_independent_cut_inputs() {
    use PlaneSide::{Below, Solid};
    use SectionZ::{Centered, Direct};

    // The top at 0.3 becomes 0.29999995 after the two f32 transforms.
    // The underside at 0.5 remains an exact tie. The third island sets
    // the mesh center at 1.5 and supplies an unchanged section above it.
    let mut steps = Mesh::cuboid([0.; 3], [4., 4., 0.3]);
    for (x, z) in [(6., 0.5), (12., 0.)] {
        add(&mut steps, [x, 0., z], [x + 4., 4., 3.]);
    }
    let plate = plate_with(steps);
    let s = Slicer::default();
    for (section_z, plane_side, expected, computed) in [
        (Direct, Below, [2, 1], 1),
        (Centered, Below, [1, 1], 1),
        (Centered, Solid, [1, 2], 1),
        (Centered, Below, [1, 1], 0),
        (Direct, Below, [2, 1], 0),
    ] {
        let planning = Planning { plane_side, section_z, ..planning() };
        let r = run_with(&s, &plate, SliceSettings::default(), no_skins(), planning);
        assert_eq!(r.run.stats(&r.plan.branches[0].cut.node).computed, computed);
        assert_eq!([r.layers[1].contours, r.layers[2].contours], expected);
        assert_eq!(r.layers[3].contours, 2);
        if (section_z, plane_side) == (Centered, Below) {
            // The first slice had the same shapes, on other layers.
            assert!(!names(&r).contains("Slice closing"));
        }
    }
}

#[test]
fn recutting_at_new_heights_runs_only_the_first_layer_again() {
    let p = plate_with(block(20.));
    let s = Slicer::default();
    let before = run(&s, &p, Strength::default(), &HashMap::new());
    // Same ten XY sections as before, but new Z spans for assembly and the GPU.
    let settings = SliceSettings {
        first_layer_height: 0.21,
        layer_height: 0.2,
    };
    let after = run_with(&s, &p, settings, Strength::default(), planning());
    for name in ["Layer heights", "Contours", "Plate", "Print order", "G-code"] {
        assert!(names(&after).contains(name), "{name}");
    }
    assert!(!names(&after).contains("Slice closing"));
    for stage in after.plan.branches[0].stage_views().filter(|s| after.run.stats(s).logical > 1) {
        let expected = match stage.name {
            // No area depends on the height of lines above.
            "Surface visibility" | "Infill below bridges" | "Overhangs under travels" => 0..0,
            // The bottom is three layers, a bridge lies on the layer below, and a seam has a height.
            "Vertical shells" => 0..3,
            "Bridge candidates" => 0..2,
            "Seam candidates" => 0..10,
            _ => 0..1,
        };
        assert_eq!(layers(&after, stage.name), expected.collect(), "{}", stage.name);
    }
    assert_eq!(after.layers[0].span.top, 0.21);
    assert_eq!(after.plate.heights.settings(), settings);
    assert_ne!(before.plate.fingerprint(), after.plate.fingerprint());
    assert_ne!(before.machine.print.fingerprint(), after.machine.print.fingerprint());
}

#[test]
fn a_hundred_identical_sections_compute_few_wall_sets_and_two_infill_directions() {
    let p = plate_with(Mesh::cuboid([0.; 3], [20., 20., 20.]));
    let s = Slicer::default();
    let r = run(&s, &p, no_skins(), &HashMap::new());
    assert_eq!(r.layers.len(), 100);
    assert_eq!(r.run.stats(&r.plan.branches[0].cut.node).computed, 1);
    let stats = |name| {
        let mut runs = r.run.events.values().filter(|e| e.node.name == name);
        r.run.stats(&runs.next().unwrap().node)
    };
    // The first layer has none below that its walls could hang over.
    for (name, unique) in [("Slice closing", 1), ("External walls", 1), ("Classic walls", 2), ("Fills", 2)] {
        let stats = stats(name);
        assert_eq!((stats.logical, stats.unique_keys, stats.computed), (100, unique, unique), "{name}");
        assert_eq!(stats.joined + stats.reused, 100 - unique);
    }
    let obj = &r.plate.objects[0];
    assert_eq!(obj.infill[10].segments, obj.infill[12].segments);
    assert_ne!(obj.infill[10].segments, obj.infill[11].segments);
    assert!(names(&run(&s, &p, no_skins(), &HashMap::new())).is_empty());
}

#[test]
fn a_request_for_one_layer_skips_unrelated_layers_objects_and_assembly() {
    let mut p = plate_with(block(20.));
    p.add("second", block(10.)).unwrap();
    let s = Slicer::default();
    let plan = s.plan_with(&p, SliceSettings::default(), no_skins(), &HashMap::new(), planning());
    let b = &plan.branches[0];
    let id = LayerId(7);
    let result = s.engine.evaluate(&b.interior.at(id), &AtomicBool::new(false)).unwrap();
    assert_eq!(result.output(&b.cut).unwrap().layers.len(), 10);
    assert!(result.output(&plan.branches[1].cut).is_none());
    assert!(result.output(&plan.plate).is_none());
    assert!(result.layer_output(&b.walls, id).is_none());
    assert!(result.events.values().any(|e| e.node.name == "Inside walls"));
    for (run, event) in &result.events {
        let read = match (event.node.name, run.layer) {
            // Of the whole object, and the repair near the bed reads all closed sections.
            (_, None) | ("Slice closing", _) => continue,
            // Walls depend on what is below, and can leave out some where nothing is above.
            ("Islands", Some(layer)) => (6..=8).contains(&layer.0),
            (_, layer) => layer == Some(id),
        };
        assert!(read, "{} on {:?}", event.node.name, run.layer);
    }
    let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
    let inside = r.run.layer_output(&r.plan.branches[0].interior, id).unwrap();
    assert_eq!(result.value.fingerprint(), inside.fingerprint());
    for (run, event) in &result.events {
        assert_eq!(r.run.events[run].action, Action::Reused, "{} on {:?}", event.node.name, run.layer);
    }
}
