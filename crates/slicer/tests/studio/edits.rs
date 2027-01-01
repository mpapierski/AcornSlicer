// SPDX-License-Identifier: AGPL-3.0-only
//! Where the work of an edit starts, and what copies and other files share. That edits equal a cold
//! slice and that undoing them runs nothing is also in `architecture.rs`, for other parts.
use super::prints::{leaning, plate_with, standard, x1_carbon_job};
use mesh::{Mesh, ObjectId, Plate, SliceSettings};
use slicer::OptionKey::{self, *};
use slicer::{
    Action, LayerId, LoopDirection, MoveKind, Node, Overrides, Planning, PrintOptions, Report, Sequence, Slicer,
    VerticalShell,
};
use std::sync::atomic::AtomicBool;

fn options() -> PrintOptions {
    PrintOptions {
        slice: SliceSettings { layer_height: 0.2, first_layer_height: 0.2 },
        strength: standard(),
        planning: x1_carbon_job(),
        ..Default::default()
    }
}

fn slice(engine: &Slicer, plate: &Plate, o: &PrintOptions, own: &[(ObjectId, Overrides)]) -> Report {
    let own = own.iter().copied().collect();
    let plan = engine.plan_with(plate, o.slice, o.strength, &own, o.planning);
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

/// The stages of some objects that ran, in the order of their work.
fn ran(r: &Report, objects: &[usize]) -> Vec<&'static str> {
    let stages = |object: &usize| {
        let b = &r.plan.branches[*object];
        let all: Vec<&Node> = [&*b.cut.node].into_iter().chain(b.stage_views().map(|stage| &**stage)).collect();
        all
    };
    let all: Vec<_> = objects.iter().map(stages).collect();
    let runs = |i: usize| all.iter().any(|stages| r.run.stats(stages[i]).computed > 0);
    (0..all[0].len()).filter(|&i| runs(i)).map(|i| all[0][i].name).collect()
}

fn nothing_ran(r: &Report) -> bool {
    r.run.events.values().all(|event| event.action == Action::Reused)
}

const CUT: &str = "Contours";

/// Settings, another value, and the first stage of an object that reads them. All before it keeps its
/// results.
const NUMBERS: [(OptionKey, f32, Option<&str>); 41] = [
    // Material, speeds and ways between paths are not for objects.
    (Multiplier, 0.9, None),
    (Diameter, 1.7, None),
    (GapSpeed, 100., None),
    (BridgeSpeed, 20., None),
    (TopSpeed, 100., None),
    (VerticalShellSpeed, 50., None),
    (WallSpeed, 100., None),
    (HopHeight, 0.2, None),
    // Loops lose their ends when they are put on the plate.
    (SeamGap, 0.1, None),
    (LayerHeight, 0.16, Some(CUT)),
    // Outlines. The mesh is cut already.
    (SliceClosingRadius, 0.02, Some("Bottom repair")),
    (ElephantFoot, 0.1, Some("Bottom repair")),
    (FirstWidth, 0.45, Some("Bottom repair")),
    // Walls from the outside to the inside.
    (WallResolution, 0.05, Some("External walls")),
    (OuterWidth, 0.45, Some("External walls")),
    (ThinWalls, 1., Some("External walls")),
    (InnerWidth, 0.5, Some("Open tops")),
    (TopAreaThreshold, 100., Some("Open tops")),
    (Walls, 3., Some("Classic walls")),
    (SingleTopWall, 0., Some("Classic walls")),
    (SingleFirstWall, 1., Some("Classic walls")),
    (OverhangWalls, 0., Some("Classic walls")),
    // The room that walls leave for infill.
    (InfillOverlap, 25., Some("Inside walls")),
    (SolidWidth, 0.5, Some("Inside walls")),
    (FirstFillWidth, 0.45, Some("Inside walls")),
    (SparseWidth, 0.5, Some("Inside walls")),
    // Walls over air have the lines of bridges.
    (BridgeFlow, 0.8, Some("Overhang lines")),
    (ThickBridges, 1., Some("Overhang lines")),
    // What is solid. Sparse infill in small areas would be as well.
    (TopLayers, 6., Some("Vertical shells")),
    (BottomLayers, 4., Some("Vertical shells")),
    (MinimumSparseArea, 1., Some("Vertical shells")),
    (BridgeAngle, 30., Some("External surfaces")),
    // Bridges over sparse infill need to know where its lines are.
    (Infill, 30., Some("Infill below bridges")),
    (SparsePattern, 2., Some("Infill below bridges")),
    (InfillDirection, 45., Some("Infill below bridges")),
    // The same areas with other lines.
    (TopWidth, 0.5, Some("Fill groups")),
    (MonotonicTop, 0., Some("Fill groups")),
    (MonotonicBottom, 0., Some("Fill groups")),
    (MonotonicSubTop, 0., Some("Fill groups")),
    (WallSeam, 2., Some("Seam candidates")),
    (SeamsAvoidOverhangs, 1., Some("Seam candidates")),
];

type Turn = (&'static str, fn(&mut Planning), Option<Overrides>, Option<&'static str>);

/// The same for settings that are no numbers, and what an object of its own has for them.
fn turns() -> [Turn; 5] {
    let none = Overrides::default;
    let shells = Overrides { vertical_shell: Some(VerticalShell::Partial), ..none() };
    let narrow = Overrides { detect_narrow_internal_solid_infill: Some(false), ..none() };
    let floating = Overrides { detect_floating_vertical_shell: Some(false), ..none() };
    [
        ("Sequence", |p| p.sequence = Sequence::ByLayer, None, None),
        ("Loop direction", |p| p.loop_direction = LoopDirection::Clockwise, None, None),
        ("Shells", |p| p.vertical_shell = VerticalShell::Partial, Some(shells), Some("Vertical shells")),
        ("Narrow", |p| p.detect_narrow_internal_solid_infill = false, Some(narrow), Some("Fill groups")),
        ("Floating", |p| p.detect_floating_vertical_shell = false, Some(floating), Some("Fills")),
    ]
}

/// Two copies of a part, one printed after the other. They share all work. What one of them has of
/// its own does not reach the one before it, and later the whole plate needs no work for the same
/// setting.
#[test]
fn an_edit_starts_at_the_stage_that_reads_it_and_an_object_can_have_it_alone() {
    let mut plate = plate_with("joint", include_bytes!("joint.stl"));
    let mut start = options();
    start.planning.sequence = Sequence::ByObject;
    let engine = Slicer::default();
    slice(&engine, &plate, &start, &[]);
    let first = plate.objects()[0].id;
    let second = plate.duplicate(first).unwrap();
    let usual = slice(&engine, &plate, &start, &[]);
    assert_eq!(ran(&usual, &[0, 1]), [""; 0]);
    let paths = |r: &Report, id| -> Vec<_> {
        r.machine.print.moves.iter().filter(|m| m.object == id && m.kind != MoveKind::Travel).copied().collect()
    };
    let check = |name: &str, edited: &PrintOptions, own: Option<Overrides>, stage: Option<&str>| {
        let starts = |ran: Vec<&'static str>| {
            assert_eq!(ran.first().copied(), stage, "{name}: {ran:?}");
            // Seams follow walls and nothing else.
            let all = usual.plan.branches[0].stage_views();
            let walls: Vec<_> = all.map(|stage| stage.name).take_while(|&name| name != "Inside walls").collect();
            let seams = stage.is_some_and(|name| [CUT, "Seam candidates"].contains(&name) || walls.contains(&name));
            assert_eq!(ran.contains(&"Seam candidates"), seams, "{name}: {ran:?}");
        };
        if let Some(own) = own {
            let r = slice(&engine, &plate, &start, &[(second, own)]);
            assert_eq!(ran(&r, &[0]), [""; 0], "{name}");
            assert!(paths(&r, first) == paths(&usual, first), "{name}");
            assert!(paths(&r, second) != paths(&usual, second), "{name}");
            starts(ran(&r, &[1]));
        }
        let r = slice(&engine, &plate, edited, &[]);
        if own.is_some() {
            assert_eq!(ran(&r, &[0, 1]), [""; 0], "{name}");
        } else {
            starts(ran(&r, &[0, 1]));
        }
        assert!(!nothing_ran(&r), "{name}");
        assert!(nothing_ran(&slice(&engine, &plate, &start, &[])), "{name}, undone");
    };
    let mut alone = 0;
    for (key, value, stage) in NUMBERS {
        let mut edited = start;
        key.set(&mut edited, value);
        let mut own = Overrides::default();
        let own = own.capture(key, &edited).then_some(own);
        alone += usize::from(own.is_some());
        check(&format!("{key:?}"), &edited, own, stage);
    }
    // All that `Overrides` has for these keys. This part has no gap between walls for a filter.
    assert_eq!(alone, 21);
    for (name, turn, own, stage) in turns() {
        let mut edited = start;
        turn(&mut edited.planning);
        check(name, &edited, own, stage);
    }
}

/// What only the first layer has does not reach those above it.
#[test]
fn an_edit_of_the_first_layer_stays_there() {
    let plate = plate_with("joint", include_bytes!("joint.stl"));
    let engine = Slicer::default();
    slice(&engine, &plate, &options(), &[]);
    for (key, value) in [(ElephantFoot, 0.1), (FirstWidth, 0.45), (FirstFillWidth, 0.45), (SingleFirstWall, 1.)] {
        let mut edited = options();
        key.set(&mut edited, value);
        let r = slice(&engine, &plate, &edited, &[]);
        for stage in r.plan.branches[0].stage_views() {
            // Three solid layers at the bottom look for what is below them, and bridges too.
            let reach = match stage.name {
                "Vertical shells" => 3,
                "Bridge candidates" => 2,
                _ => 1,
            };
            let runs = |&i: &usize| {
                let event = r.run.event(stage, Some(LayerId(i)));
                event.is_some_and(|event| event.action != Action::Reused)
            };
            let layers: Vec<_> = (0..r.layers.len()).filter(runs).collect();
            assert!(layers.iter().all(|&layer| layer < reach), "{key:?}: {} on {layers:?}", stage.name);
        }
    }
}

#[test]
fn a_part_without_walls_has_no_work_for_seams() {
    let plate = plate_with("joint", include_bytes!("joint.stl"));
    let seams = |walls| {
        let mut o = options();
        o.strength.walls = walls;
        let r = slice(&Slicer::default(), &plate, &o, &[]);
        let stages = ran(&r, &[0]);
        ["Surface visibility", "Seam candidates", "Aligned seams"].map(|name| stages.contains(&name))
    };
    assert_eq!([seams(1), seams(0)], [[true; 3], [false; 3]]);
}

/// Equal layers are the same work, wherever they are.
#[test]
fn a_higher_block_has_the_layers_of_a_lower_one() {
    let engine = Slicer::default();
    let block = |height| {
        let mut plate = Plate::new([256.; 2]);
        plate.add("block", Mesh::cuboid([0.; 3], [12., 9., height])).unwrap();
        slice(&engine, &plate, &options(), &[])
    };
    // Infill turns from layer to layer, so that the top has the same only after an even number.
    let (low, high) = (block(3.), block(7.));
    assert_eq!([low.layers.len(), high.layers.len()], [15, 35]);
    // These look at the object as a whole. Walls and infill are there already.
    let whole = [
        CUT,
        "Layer heights",
        "Bottom repair",
        "Bridge clusters",
        "Bridges over infill",
        "Surface visibility",
        "Seam candidates",
        "Aligned seams",
    ];
    assert_eq!(ran(&high, &[0]), whole);
}

/// Where a file has the part does not matter.
#[test]
fn the_origin_of_a_file_changes_nothing() {
    let engine = Slicer::default();
    let usual = slice(&engine, &leaning(), &options(), &[]);
    let print = |r: &Report| r.machine.print.moves.clone();
    for (shift, exact) in [([64., 0., 8.], true), ([-64., -32.5, 0.], false)] {
        let mut mesh = (*leaning().objects()[0].mesh).clone();
        mesh.positions.iter_mut().for_each(|p| (0..3).for_each(|i| p[i] += shift[i]));
        let mut plate = Plate::new([256.; 2]);
        plate.add("leaning", mesh).unwrap();
        let moved = slice(&engine, &plate, &options(), &[]);
        if exact {
            assert!(print(&moved) == print(&usual));
            // After the cut only seams look at the mesh, for the sides that one sees.
            assert_eq!(ran(&moved, &[0]), [CUT, "Surface visibility"]);
        }
        // Studio counts from the origin and cuts to 10 nm, so that a path can come to the next
        // micrometre.
        assert_eq!(print(&moved).len(), print(&usual).len());
        for (a, b) in print(&usual).iter().zip(&print(&moved)) {
            assert!((0..3).all(|i| a.to[i].abs_diff(b.to[i]) <= 1) && a.kind == b.kind, "{a:?} {b:?}");
        }
    }
}
