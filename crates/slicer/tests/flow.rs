use mesh::{Mesh, ObjectId, Plate, SliceSettings};
use slicer::{Action, Density, Overrides, Report, Slicer, Strength};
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
    let defaults = Strength::default();
    let mut opts = HashMap::new();
    let base = run(&s, &p, defaults, &opts);
    assert_eq!(
        computed(&base),
        [
            "Contours", "Contours", "Infill", "Infill", "Plate", "Regions", "Regions", "Walls", "Walls"
        ]
    );
    assert_eq!(base.layers.len(), 10);
    let obj = &base.run.value.objects[0];
    assert_eq!(obj.walls.layers[0][0].points[0], [225, 225]);
    assert_eq!(obj.walls.layers[0][1].points[0], [675, 675]);
    let branch = &base.plan.branches[0];
    let interior = base.run.output(&branch.interior).unwrap().fingerprint();
    assert_eq!(base.event(&branch.infill).unwrap().input, interior);
    assert_eq!(branch.infill.node.inputs[0].id, branch.interior.node.id);
    assert_eq!(branch.interior.node.inputs[0].id, branch.perimeters.node.id);
    assert_eq!(branch.walls.node.inputs[0].id, branch.perimeters.node.id);
    let lines = &obj.infill.layers;
    assert_eq!(lines[0].len(), 6);
    assert_eq!(lines[0][0], [[900, 2500], [19100, 2500]]);
    assert_eq!(lines[1][0], [[2500, 900], [2500, 19100]]);
    opts.insert(
        copy,
        Overrides {
            density: Density::new(30),
            walls: None,
        },
    );
    let changed = run(&s, &p, defaults, &opts);
    assert_eq!(computed(&changed), ["Infill", "Plate"]);
    assert_eq!(changed.run.value.objects[2].infill.layers[0].len(), 12);
    assert_eq!(
        changed.event(&changed.plan.branches[2].infill).unwrap().action,
        Action::Computed
    );
    p.get_mut(b).unwrap().offset[0] += 2.;
    assert_eq!(computed(&run(&s, &p, defaults, &opts)), ["Plate"]);
    opts.get_mut(&copy).unwrap().walls = Some(3);
    let walls = run(&s, &p, defaults, &opts);
    assert_eq!(computed(&walls), ["Infill", "Plate", "Walls"]);
    let cold = run(&Slicer::default(), &p, defaults, &opts);
    assert_eq!(walls.run.value.fingerprint(), cold.run.value.fingerprint());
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
    let r = run(&Slicer::default(), &p, Strength::default(), &HashMap::new());
    let part = &r.run.value.objects[0];
    let walls = &part.walls.layers[0];
    assert_eq!(walls.len(), 4);
    assert!(walls.iter().any(|w| w.points[0] == [5775, 5775]));
    let lines = &part.infill.layers[0];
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
    };
    let mut opts = HashMap::new();
    let empty = run(&s, &p, d, &opts);
    assert!(empty.run.value.objects[0].walls.layers[0].is_empty());
    assert!(empty.run.value.objects[0].infill.layers[0].is_empty());
    opts.insert(
        a,
        Overrides {
            walls: None,
            density: Some(d.density),
        },
    );
    assert!(computed(&run(&s, &p, d, &opts)).is_empty());
    d.density = Density::new(100).unwrap();
    let r = run(&s, &p, d, &opts);
    assert_eq!(computed(&r), ["Infill", "Plate"]);
    assert!(r.run.value.objects[0].infill.layers[0].is_empty());
    assert_eq!(r.run.value.objects[1].infill.layers[0].len(), 44);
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
        .evaluate(&plan.branches[0].contours, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(r.events.len(), 1);
    let first = run(&s, &p, d, &HashMap::new());
    assert_eq!(first.layers[0].walls, 2);
    assert_eq!(first.layers[0].infill, 0);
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
    let r = run(&Slicer::default(), &p, Strength::default(), &HashMap::new());
    let part = &r.run.value.objects[0];
    assert_eq!(part.walls.layers[0].len(), 4);
    let lines = &part.infill.layers[0];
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
    sheet.push_triangle([0., 0., 0.], [5., 0., 0.], [0., 0., 2.]);
    let mut p = Plate::default();
    p.add("sheet", sheet).unwrap();
    let r = run(&Slicer::default(), &p, Strength::default(), &HashMap::new());
    assert_eq!(r.open_contours, 10);
    assert!(
        r.layers
            .iter()
            .all(|l| l.contours == 1 && l.walls == 0 && l.infill == 0)
    );
}

#[test]
fn independent_imports_share_content_but_z_changes_recut() {
    let mut p = Plate::default();
    let a = p.add("a", block(15.)).unwrap();
    let b = p.add("b", block(15.)).unwrap();
    let s = Slicer::default();
    let initial = run(&s, &p, Strength::default(), &HashMap::new());
    assert_eq!(
        computed(&initial),
        ["Contours", "Infill", "Plate", "Regions", "Walls"]
    );
    p.get_mut(b).unwrap().offset[2] += 1.;
    let lifted = run(&s, &p, Strength::default(), &HashMap::new());
    assert_eq!(lifted.layers.len(), 15);
    assert_eq!(lifted.plan.branches[0].id, a);
    assert_eq!(
        lifted.event(&lifted.plan.branches[0].contours).unwrap().action,
        Action::Reused
    );
    assert_eq!(
        lifted.event(&lifted.plan.branches[1].contours).unwrap().action,
        Action::Computed
    );
    assert!(
        lifted.run.value.objects[1].walls.layers[..5]
            .iter()
            .all(Vec::is_empty)
    );
    p.set_visible(b, false);
    let single = run(&s, &p, Strength::default(), &HashMap::new());
    assert_eq!(computed(&single), ["Plate"]);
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
    let r = run(&Slicer::default(), &p, Strength::default(), &HashMap::new());
    let part = &r.run.value.objects[0];
    assert_eq!(r.layers.len(), 10);
    assert_eq!(r.layers[0].walls, 2);
    assert!(r.layers[0].infill > 0);
    assert_eq!(r.layers[9].infill, 0);
    for (layer, lines) in part.infill.layers.iter().enumerate() {
        let diagonal = 19000 - 2000 * layer as i64;
        for [start, end] in lines {
            // Inset a 45° line by 900 µm along its normal.
            assert!(start.iter().all(|&x| x >= 900));
            assert!((end[0] + end[1] - (diagonal - 1273)).abs() <= 2);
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
    assert_eq!(computed(&after), ["Contours", "Plate"]);
    assert_eq!(after.layers[0].span.top, 0.21);
    assert_eq!(after.run.value.heights.settings(), settings);
    assert_ne!(before.run.value.fingerprint(), after.run.value.fingerprint());
}
