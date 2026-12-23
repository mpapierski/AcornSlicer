use mesh::{Mesh, ObjectId, Plate, SliceSettings};
use slicer::{Action, Density, Direction, LayerId, Overrides, Report, Slicer, Strength};
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

fn run(s: &Slicer, plate: &Plate, strength: Strength, options: &HashMap<ObjectId, Overrides>) -> Report {
    let plan = s.plan(plate, SliceSettings::default(), strength, options);
    s.slice(plan, &AtomicBool::new(false)).unwrap()
}
fn computed(r: &Report) -> Vec<&'static str> {
    let mut names: Vec<_> = r
        .run
        .events
        .values()
        .filter(|e| e.action == Action::Computed)
        .map(|e| e.node.name)
        .collect();
    names.sort();
    names
}
// Keep the 2A path fixtures for the zero-skin configuration.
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

#[test]
fn three_instances_two_slices_and_undo() {
    let mut p = Plate::default();
    let a = p.add("a", block(20.)).unwrap();
    let b = p.add("b", block(12.)).unwrap();
    let copy = p.duplicate(a).unwrap();
    let s = Slicer::default();
    let defaults = no_skins();
    let mut opts = HashMap::new();
    let base = run(&s, &p, defaults, &opts);
    assert_eq!(
        computed(&base),
        [
            "Commands",
            "Connect infill",
            "Connect infill",
            "Connect infill",
            "Connect infill",
            "Contours",
            "Contours",
            "Cooling",
            "Deposits",
            "Estimate",
            "Extrusion",
            "Filament",
            "G-code",
            "Infill",
            "Infill",
            "Infill",
            "Infill",
            "Kinematics",
            "Layer heights",
            "Layer times",
            "Lifecycle",
            "Motion limits",
            "Order paths",
            "Order paths",
            "Order paths",
            "Order paths",
            "Plate",
            "Print job",
            "Regions",
            "Regions",
            "Retraction",
            "Route candidates",
            "Route candidates",
            "Route candidates",
            "Route candidates",
            "Schedule",
            "Select routes",
            "Skin mask",
            "Skin mask",
            "Skin mask",
            "Skin mask",
            "Solid lines",
            "Solid lines",
            "Sparse contours",
            "Sparse contours",
            "Speed",
            "Split fill",
            "Split fill",
            "Thermal",
            "Timing",
            "Transfers",
            "Travel",
            "Validation",
            "Wall nesting",
            "Wall nesting",
            "Wall starts",
            "Wall starts",
            "Walls",
            "Walls"
        ]
    );
    assert_eq!(base.layers.len(), 10);
    let obj = &base.plate.objects[0];
    assert_eq!(obj.walls[0].loops[0].points[0], [225, 225]);
    assert_eq!(obj.walls[0].loops[1].points[0], [675, 675]);
    let branch = &base.plan.branches[0];
    let interior = base.run.layer_output(&branch.interior, LayerId(0)).unwrap();
    let axis = base.run.layer_output(&branch.direction, LayerId(0)).unwrap();
    assert_eq!(**axis, Direction::Horizontal);
    let grid = pipeline::Artifact::new((**axis, 10_000_000_i64));
    let input = slicer::Fingerprint::of(&(interior, grid));
    assert_eq!(base.layer_event(&branch.infill, LayerId(0)).unwrap().input, input);
    let pair = &branch.infill.node.inputs[0];
    assert_eq!(pair.inputs[0].id, branch.sparse_area.node.id);
    assert_eq!(pair.inputs[1].inputs[0].id, branch.direction.node.id);
    assert_eq!(branch.interior.node.inputs[0].id, branch.perimeters.node.id);
    assert_eq!(branch.walls.node.inputs[0].id, branch.perimeters.node.id);
    let lines = &obj.infill;
    assert_eq!(lines[0].segments.len(), 7);
    assert_eq!(lines[0].segments[0], [[900, 1000], [19100, 1000]]);
    assert_eq!(lines[1].segments[0], [[1000, 900], [1000, 19100]]);
    opts.insert(
        copy,
        Overrides {
            density: Density::new(30),
            ..Overrides::default()
        },
    );
    let changed = run(&s, &p, defaults, &opts);
    assert_eq!(
        computed(&changed),
        [
            "Commands",
            "Connect infill",
            "Connect infill",
            "Cooling",
            "Deposits",
            "Estimate",
            "Extrusion",
            "Filament",
            "G-code",
            "Infill",
            "Infill",
            "Kinematics",
            "Layer times",
            "Lifecycle",
            "Motion limits",
            "Order paths",
            "Order paths",
            "Plate",
            "Print job",
            "Retraction",
            "Route candidates",
            "Route candidates",
            "Select routes",
            "Speed",
            "Timing",
            "Transfers",
            "Travel",
            "Validation"
        ]
    );
    assert_eq!(changed.plate.objects[2].infill[0].segments.len(), 13);
    assert_eq!(
        changed.run.stats(&changed.plan.branches[2].infill.node).computed,
        2
    );
    p.get_mut(b).unwrap().offset[0] += 2.;
    assert_eq!(
        computed(&run(&s, &p, defaults, &opts)),
        [
            "Commands",
            "Cooling",
            "Deposits",
            "Estimate",
            "Extrusion",
            "G-code",
            "Kinematics",
            "Layer times",
            "Motion limits",
            "Plate",
            "Print job",
            "Retraction",
            "Select routes",
            "Timing",
            "Transfers",
            "Travel",
            "Validation"
        ]
    );
    opts.get_mut(&copy).unwrap().walls = Some(3);
    let walls = run(&s, &p, defaults, &opts);
    assert_eq!(
        computed(&walls),
        [
            "Commands",
            "Connect infill",
            "Connect infill",
            "Cooling",
            "Deposits",
            "Estimate",
            "Extrusion",
            "Filament",
            "G-code",
            "Infill",
            "Infill",
            "Kinematics",
            "Layer times",
            "Lifecycle",
            "Motion limits",
            "Order paths",
            "Order paths",
            "Plate",
            "Print job",
            "Retraction",
            "Route candidates",
            "Route candidates",
            "Select routes",
            "Sparse contours",
            "Speed",
            "Split fill",
            "Timing",
            "Transfers",
            "Travel",
            "Validation",
            "Wall nesting",
            "Wall starts",
            "Walls"
        ]
    );
    let cold = run(&Slicer::default(), &p, defaults, &opts);
    assert_eq!(walls.plate.fingerprint(), cold.plate.fingerprint());
    assert_eq!(
        walls.machine.print.fingerprint(),
        cold.machine.print.fingerprint()
    );
    opts.clear();
    p.get_mut(b).unwrap().offset[0] -= 2.;
    assert!(computed(&run(&s, &p, defaults, &opts)).is_empty());
}

#[test]
fn holes_expand_and_split_infill() {
    let mut shape = block(20.);
    let hole = Mesh::cuboid([6., 6., 0.], [14., 14., 2.]);
    for t in hole.positions.as_chunks::<3>().0 {
        shape.push_triangle(t[2], t[1], t[0]);
    }
    let mut p = Plate::default();
    p.add("tube", shape).unwrap();
    let r = run(&Slicer::default(), &p, no_skins(), &HashMap::new());
    let part = &r.plate.objects[0];
    let walls = &part.walls[0].loops;
    assert_eq!(walls.len(), 4);
    assert!(walls.iter().any(|w| w.points[0] == [5775, 5775]));
    let lines = &part.infill[0].segments;
    assert!(lines.iter().any(|[_, b]| b[0] == 5100));
    for [a, b] in lines {
        if (5101..14900).contains(&a[1]) {
            assert!(b[0] <= 5100 || a[0] >= 14900)
        }
    }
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
    let mut opts = HashMap::new();
    let empty = run(&s, &p, d, &opts);
    assert!(empty.plate.objects[0].walls[0].loops.is_empty());
    assert!(empty.plate.objects[0].infill[0].segments.is_empty());
    opts.insert(
        a,
        Overrides {
            density: Some(d.density),
            ..Overrides::default()
        },
    );
    assert!(computed(&run(&s, &p, d, &opts)).is_empty());
    d.density = Density::new(100).unwrap();
    let r = run(&s, &p, d, &opts);
    assert_eq!(
        computed(&r),
        [
            "Commands",
            "Connect infill",
            "Connect infill",
            "Cooling",
            "Deposits",
            "Estimate",
            "Extrusion",
            "Filament",
            "G-code",
            "Infill",
            "Infill",
            "Kinematics",
            "Layer times",
            "Lifecycle",
            "Motion limits",
            "Order paths",
            "Order paths",
            "Plate",
            "Print job",
            "Retraction",
            "Route candidates",
            "Route candidates",
            "Schedule",
            "Select routes",
            "Sparse contours",
            "Speed",
            "Thermal",
            "Timing",
            "Transfers",
            "Travel",
            "Validation"
        ]
    );
    assert!(r.plate.objects[0].infill[0].segments.is_empty());
    assert_eq!(r.plate.objects[1].infill[0].segments.len(), 44);
    assert!(Density::new(101).is_none());
}

#[test]
fn thin_features_stop_and_inspection_is_lazy() {
    let mut p = Plate::default();
    p.add("thin", block(1.6)).unwrap();
    let s = Slicer::default();
    let mut d = Strength::default();
    let plan = s.plan(&p, SliceSettings::default(), d, &HashMap::new());
    let r = s
        .engine
        .evaluate(&plan.branches[0].cut, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(r.events.len(), 2);
    let first = run(&s, &p, d, &HashMap::new());
    assert_eq!(first.layers[0].walls, 2);
    assert_eq!(first.layers[0].infill, 0);
    assert!(first.layers.iter().all(|l| l.top_skin == 0 && l.bottom_skin == 0));
    d.walls = 3;
    assert_eq!(computed(&run(&s, &p, d, &HashMap::new())), ["Walls"]);
}

#[test]
fn disconnected_islands_and_concave_boundaries_clip_lines() {
    let mut shape = block(8.);
    // The overlap becomes one L-shaped region. The right block stays separate.
    for solid in [
        Mesh::cuboid([4., 0., 0.], [16., 8., 2.]),
        Mesh::cuboid([22., 0., 0.], [30., 20., 2.]),
    ] {
        shape.positions.extend(solid.positions);
    }
    let mut p = Plate::default();
    p.add("islands", shape).unwrap();
    let r = run(&Slicer::default(), &p, no_skins(), &HashMap::new());
    let part = &r.plate.objects[0];
    assert_eq!(part.walls[0].loops.len(), 4);
    let lines = &part.infill[0].segments;
    assert!(lines.iter().any(|[_, b]| b[0] == 15100));
    assert!(lines.iter().any(|[_, b]| b[0] == 7100));
    for [a, b] in lines {
        assert!(b[0] <= 15100 || a[0] >= 22900);
        if a[1] > 7100 {
            assert!(b[0] <= 7100 || a[0] >= 22900);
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
    let mut p = Plate::default();
    p.add("sheet", sheet).unwrap();
    let r = run(&Slicer::default(), &p, Strength::default(), &HashMap::new());
    assert_eq!(r.open_contours, 10);
    assert!(r.layers.iter().all(|l| l.contours == 1
        && l.walls == 0
        && l.infill == 0
        && l.top_skin == 0
        && l.bottom_skin == 0));
}

#[test]
fn independent_imports_share_content_but_z_changes_recut() {
    let mut p = Plate::default();
    let a = p.add("a", block(15.)).unwrap();
    let b = p.add("b", block(15.)).unwrap();
    let s = Slicer::default();
    let initial = run(&s, &p, no_skins(), &HashMap::new());
    assert_eq!(
        computed(&initial),
        [
            "Commands",
            "Connect infill",
            "Connect infill",
            "Contours",
            "Cooling",
            "Deposits",
            "Estimate",
            "Extrusion",
            "Filament",
            "G-code",
            "Infill",
            "Infill",
            "Kinematics",
            "Layer heights",
            "Layer times",
            "Lifecycle",
            "Motion limits",
            "Order paths",
            "Order paths",
            "Plate",
            "Print job",
            "Regions",
            "Retraction",
            "Route candidates",
            "Route candidates",
            "Schedule",
            "Select routes",
            "Skin mask",
            "Skin mask",
            "Solid lines",
            "Solid lines",
            "Sparse contours",
            "Speed",
            "Split fill",
            "Thermal",
            "Timing",
            "Transfers",
            "Travel",
            "Validation",
            "Wall nesting",
            "Wall starts",
            "Walls"
        ]
    );
    p.get_mut(b).unwrap().offset[2] += 1.;
    let lifted = run(&s, &p, no_skins(), &HashMap::new());
    assert_eq!(lifted.layers.len(), 15);
    assert_eq!(lifted.plan.branches[0].id, a);
    assert_eq!(
        lifted.event(&lifted.plan.branches[0].cut).unwrap().action,
        Action::Reused
    );
    assert_eq!(
        lifted.event(&lifted.plan.branches[1].cut).unwrap().action,
        Action::Computed
    );
    assert!(
        lifted.plate.objects[1].walls[..5]
            .iter()
            .all(|w| w.loops.is_empty())
    );
    p.set_visible(b, false);
    let single = run(&s, &p, no_skins(), &HashMap::new());
    assert_eq!(
        computed(&single),
        [
            "Commands",
            "Cooling",
            "Deposits",
            "Estimate",
            "Extrusion",
            "Filament",
            "G-code",
            "Kinematics",
            "Layer times",
            "Lifecycle",
            "Motion limits",
            "Plate",
            "Print job",
            "Retraction",
            "Schedule",
            "Select routes",
            "Speed",
            "Timing",
            "Transfers",
            "Travel",
            "Validation"
        ]
    );
    assert_eq!(single.plan.branches.len(), 1);
    assert_eq!(single.layers.len(), 10);
}

#[test]
fn sloped_faces_cut_at_layer_midpoints_and_clip_diagonal_edges() {
    // At height z, the tetrahedron occupies x + y <= 20 - 10z.
    let [a, b, c, d] = [[0., 0., 0.], [20., 0., 0.], [0., 20., 0.], [0., 0., 2.]];
    let mut shape = Mesh::new();
    for [i, j, k] in [[a, c, b], [a, b, d], [a, d, c], [b, c, d]] {
        shape.push_triangle(i, j, k);
    }
    let mut p = Plate::default();
    p.add("tetrahedron", shape).unwrap();
    let r = run(&Slicer::default(), &p, no_skins(), &HashMap::new());
    let part = &r.plate.objects[0];
    assert_eq!(r.layers.len(), 10);
    assert_eq!(r.layers[0].walls, 2);
    assert!(r.layers[0].infill > 0);
    assert_eq!(r.layers[9].infill, 0);
    for (layer, paths) in part.infill.iter().enumerate() {
        let diagonal = 19000 - 2000 * layer as i64;
        for [start, end] in &paths.segments {
            // Inset a 45° line by 900 µm along its normal.
            assert!(start.iter().all(|&x| x >= 900));
            assert!((end[0] + end[1] - (diagonal - 1273)).abs() <= 2);
        }
    }
}

#[test]
fn a_coplanar_step_obeys_the_vertex_policy_after_rounding_the_midplane_once() {
    // The short island ends one f32 step below, on, or above the cut.
    // A taller island keeps the cut internal in all three cases.
    let s = Slicer::default();
    for (first, index, plane) in [(0.2, 25, 5.1_f32), (0.23, 3, 0.73_f32)] {
        let settings = SliceSettings {
            first_layer_height: first,
            layer_height: 0.2,
        };
        for z in [plane.next_down(), plane, plane.next_up()] {
            let mut mesh = Mesh::cuboid([0.; 3], [4., 4., z]);
            let tall = Mesh::cuboid([6., 0., 0.], [10., 4., plane + 1.]);
            for &[a, b, c] in tall.positions.as_chunks::<3>().0 {
                mesh.push_triangle(a, b, c);
            }
            let mut plate = Plate::default();
            plate.add("steps", mesh).unwrap();
            for side in [mesh::PlaneSide::Above, mesh::PlaneSide::Solid] {
                let plan = s.plan_with(
                    &plate,
                    settings,
                    no_skins(),
                    &HashMap::new(),
                    slicer::Planning {
                        plane_side: side,
                        ..Default::default()
                    },
                );
                let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
                let section = r
                    .run
                    .layer_output(&r.plan.branches[0].regions, LayerId(index))
                    .unwrap();
                let include = z > plane || (z == plane && side == mesh::PlaneSide::Solid);
                assert_eq!(section.len(), 1 + usize::from(include), "{z:?} {side:?}");
            }
        }
    }
}

#[test]
fn centered_height_and_face_ties_are_independent_cut_inputs() {
    use mesh::PlaneSide::{Below, Solid};
    use slicer::SectionZ::{Centered, Direct};

    // The top at 0.3 becomes 0.29999995 after the two f32 transforms.
    // The underside at 0.5 remains an exact tie. The third island sets
    // the mesh center at 1.5 and supplies an unchanged section above it.
    let mut steps = Mesh::cuboid([0.; 3], [4., 4., 0.3]);
    for (x, z) in [(6., 0.5), (12., 0.)] {
        let tower = Mesh::cuboid([x, 0., z], [x + 4., 4., 3.]);
        for &[a, b, c] in tower.positions.as_chunks::<3>().0 {
            steps.push_triangle(a, b, c);
        }
    }
    let mut plate = Plate::default();
    plate.add("steps", steps).unwrap();
    let s = Slicer::default();
    let slice = |section_z, plane_side| {
        let plan = s.plan_with(
            &plate,
            SliceSettings::default(),
            no_skins(),
            &HashMap::new(),
            slicer::Planning {
                plane_side,
                section_z,
                ..Default::default()
            },
        );
        s.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    for (frame, side, expected, computed) in [
        (Direct, Below, [2, 1], 1),
        (Centered, Below, [1, 1], 1),
        (Centered, Solid, [1, 2], 1),
        (Centered, Below, [1, 1], 0),
        (Direct, Below, [2, 1], 0),
    ] {
        let r = slice(frame, side);
        let b = &r.plan.branches[0];
        assert_eq!(r.run.stats(&b.cut.node).computed, computed);
        assert_eq!([r.layers[1].contours, r.layers[2].contours], expected);
        assert_eq!(r.layers[3].contours, 2);
        if frame == Centered {
            // Both shapes are already cached from the same object.
            assert_eq!(r.run.stats(&b.perimeters.node).computed, 0);
        }
    }
}

#[test]
fn recutting_at_new_heights_preserves_identical_local_paths() {
    let mut p = Plate::default();
    p.add("block", block(20.)).unwrap();
    let s = Slicer::default();
    let before = run(&s, &p, Strength::default(), &HashMap::new());
    // Same ten XY sections as before, but new Z spans for assembly and the GPU.
    let settings = SliceSettings {
        first_layer_height: 0.21,
        layer_height: 0.2,
    };
    let plan = s.plan(&p, settings, Strength::default(), &HashMap::new());
    let after = s.slice(plan, &AtomicBool::new(false)).unwrap();
    assert_eq!(
        computed(&after),
        [
            "Commands",
            "Contours",
            "Deposits",
            "Estimate",
            "Extrusion",
            "Filament",
            "G-code",
            "Kinematics",
            "Layer heights",
            "Lifecycle",
            "Motion limits",
            "Plate",
            "Print job",
            "Retraction",
            "Speed",
            "Timing",
            "Transfers",
            "Travel",
            "Validation"
        ]
    );
    assert_eq!(after.layers[0].span.top, 0.21);
    assert_eq!(after.plate.heights.settings(), settings);
    assert_ne!(before.plate.fingerprint(), after.plate.fingerprint());
    assert_ne!(
        before.machine.print.fingerprint(),
        after.machine.print.fingerprint()
    );
}

#[test]
fn five_hundred_identical_sections_compute_one_wall_set_and_two_infill_directions() {
    let mut p = Plate::default();
    p.add("tower", Mesh::cuboid([0.; 3], [20., 20., 100.])).unwrap();
    let s = Slicer::default();
    let r = run(&s, &p, no_skins(), &HashMap::new());
    let b = &r.plan.branches[0];
    assert_eq!(r.layers.len(), 500);
    assert_eq!(r.run.stats(&b.cut.node).computed, 1);
    for (node, unique) in [
        (&b.regions.node, 1),
        (&b.perimeters.node, 1),
        (&b.infill.node, 2),
        (&b.connected_infill.node, 2),
    ] {
        let stats = r.run.stats(node);
        assert_eq!(
            (stats.logical, stats.unique_keys, stats.computed),
            (500, unique, unique),
            "{}",
            node.name
        );
        assert_eq!(stats.joined + stats.reused, 500 - unique);
    }
    let obj = &r.plate.objects[0];
    assert!(std::ptr::eq(&*obj.walls[0], &*obj.walls[499]));
    assert!(std::ptr::eq(&*obj.infill[0], &*obj.infill[498]));
    assert_ne!(obj.infill[0].fingerprint(), obj.infill[1].fingerprint());
    let warm = run(&s, &p, no_skins(), &HashMap::new());
    assert!(computed(&warm).is_empty());
}

#[test]
fn a_new_island_on_one_layer_leaves_other_layers_warm() {
    let mut p = Plate::default();
    p.add("original", block(20.)).unwrap();
    let s = Slicer::default();
    let initial = run(&s, &p, no_skins(), &HashMap::new());
    let mut changed = block(20.);
    // Extend symmetrically to leave the object-local grid origin fixed.
    changed.positions.extend(Mesh::cuboid([-15., 0., 0.82], [-5., 10., 0.98]).positions);
    changed
        .positions
        .extend(Mesh::cuboid([25., 0., 0.82], [35., 10., 0.98]).positions);
    let mut p = Plate::default();
    p.add("edited", changed).unwrap();
    let r = run(&s, &p, no_skins(), &HashMap::new());
    let b = &r.plan.branches[0];
    assert_eq!(r.event(&b.cut).unwrap().action, Action::Computed);
    for i in 0..10 {
        let expected = if i == 4 {
            Action::Computed
        } else {
            Action::Reused
        };
        for node in [
            &b.regions.node,
            &b.perimeters.node,
            &b.infill.node,
            &b.connected_infill.node,
        ] {
            assert_eq!(
                r.run.event(node, Some(LayerId(i))).unwrap().action,
                expected,
                "{} on {i}",
                node.name
            );
        }
        let paths = |report: &Report| report.plate.objects[0].walls[i].fingerprint();
        assert_eq!(paths(&initial) == paths(&r), i != 4);
    }
    let cold = run(&Slicer::default(), &p, no_skins(), &HashMap::new());
    assert_eq!(r.plate.fingerprint(), cold.plate.fingerprint());
    assert_eq!(r.machine.print.fingerprint(), cold.machine.print.fingerprint());
}

#[test]
fn a_change_to_the_mesh_x_center_rephases_only_vertical_scanlines() {
    let s = Slicer::default();
    let slice = |mesh| {
        let mut plate = Plate::default();
        plate.add("model", mesh).unwrap();
        run(&s, &plate, no_skins(), &HashMap::new())
    };
    let original = slice(block(20.));
    let mut m = block(20.);
    m.positions.extend(Mesh::cuboid([25., 0., 0.82], [35., 10., 0.98]).positions);
    let shifted = slice(m);
    let b = &shifted.plan.branches[0];
    for layer in [0, 1] {
        let id = LayerId(layer);
        assert_eq!(shifted.layer_event(&b.perimeters, id).unwrap().action, Action::Reused);
        let same = layer == 0;
        // An identical vertical layer may win the parallel computation.
        // Compare the actual keys and require one computation for each new key.
        let old = &original.plan.branches[0];
        for (before, after) in [
            (&old.infill.node, &b.infill.node),
            (&old.connected_infill.node, &b.connected_infill.node),
        ] {
            let key = shifted.run.event(after, Some(id)).unwrap().key;
            assert_eq!(
                original.run.event(before, Some(id)).unwrap().key == key,
                same
            );
            assert_eq!(
                shifted
                    .run
                    .events
                    .values()
                    .filter(|e| e.key == key && e.action == Action::Computed)
                    .count(),
                usize::from(!same)
            );
        }
        let paths = |r: &Report| r.plate.objects[0].infill[layer].fingerprint();
        assert_eq!(paths(&original) == paths(&shifted), same);
    }
}

#[test]
fn sparse_phase_reuses_the_placement_grid_but_preserves_fractional_pitch() {
    // Move the far edge in a different section. On the layer under test
    // only the mesh centre can change, by half the edge displacement.
    let slicer = Slicer::default();
    let slice = |max| {
        let mut mesh = block(20.);
        mesh.positions
            .extend(Mesh::cuboid([25., 0., 0.82], [max, 10., 0.98]).positions);
        let mut plate = Plate::default();
        plate.add("model", mesh).unwrap();
        let strength = Strength {
            density: Density::new(19).unwrap(),
            ..no_skins()
        };
        run(&slicer, &plate, strength, &HashMap::new())
    };
    let original = slice(35.);
    let within = slice(35.0008);
    let next = slice(35.0012);
    let segments = |r: &Report| r.plate.objects[0].infill[1].segments.clone();
    let rows = segments(&original);
    let mut x: Vec<_> = rows.iter().map(|s| s[0][0]).collect();
    x.sort_unstable();
    // 450 µm at 19% density gives a 2368.42 µm pitch. Rounding
    // individual increments would give identical steps throughout.
    let steps: Vec<_> = x.array_windows().map(|[a, b]| b - a).collect();
    assert!(steps.contains(&2368) && steps.contains(&2369));
    assert_eq!(rows, segments(&within));
    let branch = &within.plan.branches[0];
    for node in [&branch.infill.node, &branch.connected_infill.node] {
        assert_eq!(
            within.run.event(node, Some(LayerId(1))).unwrap().action,
            Action::Reused
        );
    }
    let shifted = segments(&next);
    assert_eq!(rows.len(), shifted.len());
    for (a, b) in rows.iter().zip(shifted) {
        assert_eq!(a.map(|[x, y]| [x + 1, y]), b);
    }
}

#[test]
fn indexed_infill_request_skips_unrelated_layers_objects_and_assembly() {
    let mut p = Plate::default();
    p.add("first", block(20.)).unwrap();
    p.add("second", block(10.)).unwrap();
    let s = Slicer::default();
    let plan = s.plan(&p, SliceSettings::default(), no_skins(), &HashMap::new());
    let b = &plan.branches[0];
    let id = LayerId(7);
    let result = s
        .engine
        .evaluate(&b.infill.at(id), &AtomicBool::new(false))
        .unwrap();
    assert_eq!(result.events.len(), 8);
    assert_eq!(result.output(&b.cut).unwrap().layers.len(), 10);
    assert!(result.output(&plan.branches[1].cut).is_none());
    assert!(result.output(&plan.plate).is_none());
    assert!(result.layer_output(&b.regions, LayerId(6)).is_none());
    assert!(result.layer_output(&b.walls, id).is_none());
    assert!(result.layer_output(&b.interior, id).is_some());
    assert_eq!(result.value.segments[0], [[1000, 900], [1000, 19100]]);
    let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
    let b = &r.plan.branches[0];
    assert_eq!(r.run.stats(&b.infill.node).computed, 1);
    assert_eq!(r.layer_event(&b.infill, id).unwrap().action, Action::Reused);
    assert_eq!(
        result.value.fingerprint(),
        r.plate.objects[0].infill[7].fingerprint()
    );
}
