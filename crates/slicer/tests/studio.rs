//! Plans whose paths come from Bambu Studio's own algorithms.
use mesh::{Mesh, Plate, SliceSettings};
use slicer::procedures::{Expansion, FirmwarePolicy, Procedure, Procedures};
use slicer::{
    Action, Fill, LayerId, LoopDirection, MoveKind, OptionKey, Overrides, Planning, PrintArea, PrintOptions,
    Report, Routing, Sequence, Slicer, SparsePattern, Speed, Strength, WarningKind,
};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

#[path = "studio/architecture.rs"]
mod architecture;
#[path = "studio/exceptions.rs"]
mod exceptions;
#[path = "studio/preview.rs"]
mod preview;
#[path = "studio/prints.rs"]
mod prints;
#[path = "studio/shown.rs"]
mod shown;
use prints::{
    leaning, plan_for_x1_carbon, plan_with_templates, planning, plate_for_one_by_one, plate_with,
    plate_with_post, plate_with_several, standard, strength, table, table_of, x1_carbon,
};

/// The motion from the first deposit to the last, each line with the feed that it has.
fn motion(listing: &str) -> Vec<String> {
    let mut feed = "";
    let mut lines = Vec::new();
    for line in listing.lines() {
        let (words, rates): (Vec<_>, Vec<_>) =
            line.split(';').next().unwrap().split_whitespace().partition(|w| !w.starts_with('F'));
        feed = rates.last().copied().unwrap_or(feed);
        if words.len() > 1 && ["G1", "G2", "G3"].contains(&words[0]) {
            lines.push(format!("{} {feed}", words.join(" ")));
        }
    }
    let deposits = |l: &String| l.contains(['X', 'Y']) && l.contains(" E") && !l.contains(" E-");
    lines.truncate(lines.iter().rposition(deposits).unwrap() + 1);
    lines.drain(..lines.iter().position(deposits).unwrap());
    lines
}

fn slice(engine: &Slicer, plate: &Plate, planning: Planning, density: u8) -> Report {
    let plan = engine.plan_with(
        plate,
        SliceSettings::default(),
        strength(density),
        &Default::default(),
        planning,
    );
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

#[test]
fn a_plan_uses_studio_for_every_object_or_for_none() {
    let engine = Slicer::default();
    let mut plate = Plate::default();
    plate.add("block", Mesh::cuboid([0.; 3], [12., 9., 3.])).unwrap();
    let r = slice(&engine, &plate, planning(), 15);
    let b = &r.plan.branches[0];
    assert!(b.is_native());
    assert!(r.plan.studio.is_some());
    assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
    for stage in &b.studio_stages {
        assert!(r.run.stats(stage).logical > 0, "{}", stage.name);
    }
    let print = r.run.output(&r.plan.print).unwrap();
    assert!(print.moves.iter().any(|m| m.kind != MoveKind::Travel));

    let other = slice(&engine, &plate, Planning { routing: Routing::Shorter, ..planning() }, 15);
    assert!(!other.plan.branches[0].is_native());
    assert!(other.plan.studio.is_none());
    assert!(other.plan.branches[0].studio_stages.is_empty());
}

/// Blocks from one corner to another, as one part.
fn blocks(corners: &[[[f32; 3]; 2]]) -> Plate {
    let mut part = Mesh::default();
    for &[from, to] in corners {
        for &[a, b, c] in Mesh::cuboid(from, to).positions.as_chunks().0 {
            part.push_triangle(a, b, c);
        }
    }
    let mut plate = Plate::new([256.; 2]);
    plate.add("part", part).unwrap();
    plate
}

/// The kinds of all paths that come after another kind of path or a travel.
fn paths(plate: &Plate, strength: Strength, planning: Planning) -> Vec<MoveKind> {
    let engine = Slicer::default();
    let plan = plan_for_x1_carbon(&engine, plate, strength, 0.2, planning).with_replay();
    let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
    assert!(r.plan.branches[0].is_native());
    assert_eq!(r.checks().unwrap().errors(), 0);
    let print = r.run.output(&r.plan.print).unwrap();
    let mut kinds: Vec<_> = print.moves.iter().map(|m| m.kind).collect();
    kinds.dedup();
    kinds.retain(|&kind| kind != MoveKind::Travel);
    kinds
}

/// `slice_closing_radius`
#[test]
fn a_closing_radius_of_zero_keeps_narrow_gaps() {
    let plate = blocks(&[[[0.; 3], [8., 9., 2.]], [[8.05, 0., 0.], [16., 9., 2.]]]);
    let loops = |slice_closing_radius_um| {
        let planning = Planning { slice_closing_radius_um, ..x1_carbon() };
        let kinds = paths(&plate, standard(), planning);
        kinds.into_iter().filter(|&kind| kind == MoveKind::Wall { depth: 0 }).count()
    };
    assert_eq!([loops(49), loops(0)], [10, 20]);
}

/// `wall_loops`
#[test]
fn a_part_without_walls_has_infill_up_to_its_edge() {
    let kinds = |walls| {
        paths(&blocks(&[[[0.; 3], [12., 9., 3.]]]), Strength { walls, ..standard() }, x1_carbon())
    };
    assert!(kinds(1).into_iter().any(MoveKind::is_wall));
    let bare = kinds(0);
    assert!(!bare.iter().any(|kind| kind.is_wall()));
    assert!(bare.iter().any(|kind| kind.is_fill()));
}

/// `detect_overhang_wall`
#[test]
fn walls_can_ignore_what_they_hang_over() {
    let plate = blocks(&[[[0.; 3], [12., 9., 2.]], [[0., 0., 2.], [13., 9., 4.]]]);
    let hanging = |detect_overhang_wall| {
        let mut planning = x1_carbon();
        planning.classic.as_mut().unwrap().detect_overhang_wall = detect_overhang_wall;
        let kinds = paths(&plate, standard(), planning);
        kinds.into_iter().filter(|kind| matches!(kind, MoveKind::OverhangWall { .. })).count()
    };
    assert!(hanging(true) > 0);
    assert_eq!(hanging(false), 0);
}

/// Each object has its own, also for loops that are cut to speed up gradually.
#[test]
fn one_of_two_parts_can_ignore_overhangs() {
    let mut plate = blocks(&[[[0.; 3], [12., 9., 2.]], [[0., 0., 2.], [12.2, 9., 4.]]]);
    let first = plate.objects()[0].id;
    let second = plate.duplicate(first).unwrap();
    let engine = Slicer::default();
    let walls = |ignoring: &[mesh::ObjectId]| {
        let off = Overrides { detect_overhang_wall: Some(false), ..Default::default() };
        let local = ignoring.iter().map(|&id| (id, off)).collect();
        let plan = engine.plan_with(&plate, SliceSettings::default(), standard(), &local, x1_carbon());
        let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
        let print = r.run.output(&r.plan.print).unwrap();
        let of = |id| print.moves.iter().filter(|m| m.object == id && m.kind.is_wall()).count();
        [first, second].map(of)
    };
    let ([a, b], [c, d]) = (walls(&[]), walls(&[first, second]));
    assert!(a > c && b > d, "{a} {b} {c} {d}");
    assert_eq!(walls(&[second]), [a, d]);
    assert_eq!(walls(&[first]), [c, b]);
}

#[test]
fn density_changes_only_what_reads_it() {
    let engine = Slicer::default();
    let mut plate = Plate::default();
    plate.add("block", Mesh::cuboid([0.; 3], [12., 9., 3.])).unwrap();
    let first = slice(&engine, &plate, planning(), 15);
    let second = slice(&engine, &plate, planning(), 25);
    let computed = |r: &Report| {
        let stages = r.plan.branches[0].studio_stages.iter();
        stages.filter(|s| r.run.stats(s).computed > 0).map(|s| s.name).collect::<Vec<_>>()
    };
    assert_eq!(computed(&first).len(), first.plan.branches[0].studio_stages.len());
    let changed = computed(&second);
    for name in ["Classic walls", "Surface types", "Vertical shells", "Seam candidates", "Aligned seams"] {
        assert!(!changed.contains(&name), "{name} ran again");
    }
    assert!(changed.contains(&"Fills"));
    assert_ne!(first.gcode.as_str(), second.gcode.as_str());

    let again = slice(&engine, &plate, planning(), 15);
    assert_eq!(computed(&again), [""; 0]);
    assert_eq!(first.gcode.as_str(), again.gcode.as_str());
}

/// Two tables, of which the second has bridges of its own.
#[test]
fn an_object_can_have_bridges_of_its_own() {
    let engine = Slicer::default();
    let mut plate = Plate::new([256.; 2]);
    let ids = [100., 140.].map(|x| {
        let id = plate.add("table", table()).unwrap();
        plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[x, 100.]);
        id
    });
    let slice = |planning: Planning, own: Overrides| {
        let local = [(ids[1], own)].into();
        let plan = engine.plan_with(&plate, Default::default(), standard(), &local, planning);
        let r = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
        assert_eq!(r.checks().unwrap().errors(), 0, "{:?}", r.checks().unwrap().issues);
        r
    };
    // The lines over air and those over infill: whether they lead across, and their widths.
    let bridges = |r: &Report, object: usize, internal| {
        let b = &r.plan.branches[object];
        let layers = (0..r.layers.len()).map(LayerId);
        let mut lines = Vec::new();
        for layer in layers {
            lines.extend(r.bridge_lines(b, internal, layer).unwrap().paths.iter().cloned());
        }
        assert!(!lines.is_empty(), "object {object} has none");
        let long = |[a, b]: [[i64; 2]; 2]| a[0].abs_diff(b[0]).max(a[1].abs_diff(b[1])) > 2000;
        let edges = lines.iter().flat_map(|line| line.points.windows(2).map(|w| [w[0], w[1]]));
        let mut turned = edges.filter(|&edge| long(edge)).map(|[a, b]| {
            let [dx, dy] = [0, 1].map(|i| a[i].abs_diff(b[i]) as f64);
            dy.atan2(dx).to_degrees().round() as i64
        });
        let first = turned.next().unwrap();
        assert!(turned.all(|angle| angle == first));
        let widths = lines.iter().map(|line| line.width_um);
        (first, widths.clone().min().unwrap(), widths.max().unwrap())
    };
    let base = x1_carbon();
    let before = slice(base, Overrides::default());
    let own = Overrides {
        bridge_angle_degrees: Some(45),
        bridge_flow_permille: Some(810),
        thick_bridges: Some(true),
        ..Default::default()
    };
    let after = slice(base, own);
    for r in [&before, &after] {
        let (angle, least, most) = bridges(r, 0, false);
        assert!(angle == 0 && least >= 420 && most <= 420 + 76, "{angle}° {least} {most}");
    }
    // Nine tenths of the nozzle and up to a fifth of the distance more.
    for internal in [false, true] {
        let (angle, least, most) = bridges(&after, 1, internal);
        assert!(least >= 360 && most <= 360 + 82, "{least} {most}");
        assert!(internal || angle == 45, "{angle}°");
    }
    let walls = |r: &Report| {
        let print = &r.machine.print.moves;
        let free = |object| {
            let of = print.iter().filter(move |m| m.object == object);
            of.filter(|m| matches!(m.kind, MoveKind::OverhangWall { .. })).map(|m| m.width_um)
        };
        ids.map(|id| free(id).collect::<BTreeSet<_>>())
    };
    assert_eq!(walls(&before), [450, 450].map(|um| BTreeSet::from([um])));
    assert_eq!(walls(&after), [450, 360].map(|um| BTreeSet::from([um])));
    for stage in &after.plan.branches[0].studio_stages {
        assert_eq!(after.run.stats(stage).computed, 0, "{}", stage.name);
    }

    // The older algorithms have one kind of bridges for all objects.
    let shorter = Planning { routing: Routing::Shorter, ..base };
    let listing = |own| slice(shorter, own).gcode.fingerprint();
    assert_eq!(listing(Overrides::default()), listing(own));
}

/// A thread is as thick as the nozzle is wide, so it can touch the bed from the second layer.
/// Then Studio prints it as fast as the first layer, and lets walls speed up from there.
#[test]
fn bridges_that_touch_the_bed_have_the_speed_of_the_first_layer() {
    let mut plate = Plate::new([256.; 2]);
    let id = plate.add("low table", table_of(0.2, 0.32)).unwrap();
    plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[100., 100.]);
    let slice = |thick, speed| {
        let mut own = x1_carbon();
        own.bridges.thick_external = thick;
        own.machine.speed.bridge_mm_s = Speed::new(speed);
        // Walls next to the bridges are as fast as others.
        own.machine.speed.overhang_bands_mm_s = [Speed::new(0); 4];
        own.job.slowdown.enabled = false;
        let r = slice_for_x1_carbon(&plate, 0.12, own);
        assert_eq!(r.layers.len(), 2);
        assert_eq!(r.checks().unwrap().errors(), 0, "{:?}", r.checks().unwrap().issues);
        motion(r.gcode.as_str())
    };
    // The first layer has 50 mm/s.
    assert_eq!(slice(true, 20), slice(true, 50));
    assert_ne!(slice(false, 20), slice(false, 50));
}

/// With the replay of the listing.
fn slice_for_x1_carbon(plate: &Plate, layer_height: f32, planning: Planning) -> Report {
    let engine = Slicer::default();
    let plan = plan_for_x1_carbon(&engine, plate, standard(), layer_height, planning).with_replay();
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

/// `studio/shelf.gcode` has the motion that Bambu Studio 02.09.02.62 wrote for the same file.
#[test]
fn listing_equals_that_of_bambu_studio() {
    let plate = plate_with("shelf", include_bytes!("studio/shelf.stl"));
    let r = slice_for_x1_carbon(&plate, 0.2, x1_carbon());
    let theirs = motion(include_str!("studio/shelf.gcode"));
    let ours = motion(r.gcode.as_str());
    for (i, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
        assert_eq!(ours, theirs, "line {}", i + 1);
    }
    assert_eq!(ours.len(), theirs.len());
    assert_eq!(r.checks().unwrap().errors(), 0);
}

/// `print_in_clockwise`
#[test]
fn walls_and_brims_run_in_the_direction_of_the_settings() {
    let mut plate = Plate::new([256.; 2]);
    plate.add("block", Mesh::cuboid([0.; 3], [12., 9., 3.])).unwrap();
    for (direction, sign) in [(LoopDirection::CounterClockwise, 1.), (LoopDirection::Clockwise, -1.)] {
        let engine = Slicer::default();
        let plan = plan_with_templates(&engine, &plate, standard(), false, |p| p.loop_direction = direction);
        let r = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
        assert_eq!(r.checks().unwrap().errors(), 0);
        let mut outer = false;
        let (mut from, mut areas) = ([0.; 2], Vec::new());
        for line in r.gcode.as_str().lines() {
            if let Some(feature) = line.strip_prefix("; FEATURE: ") {
                outer = feature == "Outer wall";
                areas.extend(outer.then_some(0.));
            }
            let word = |axis: char| line.split(' ').find_map(|w| w.strip_prefix(axis)?.parse::<f64>().ok());
            let (Some(x), Some(y)) = (word('X'), word('Y')) else { continue };
            if outer && word('E').is_some_and(|e| e > 0.) {
                *areas.last_mut().unwrap() += (from[0] - 128.) * (y - 128.) - (x - 128.) * (from[1] - 128.);
            }
            from = [x, y];
        }
        assert_eq!(areas.len(), 15);
        assert!(areas.iter().all(|area| area * sign > 100.), "{direction:?}: {areas:?}");
    }
}

/// The corners of the brim, if there is one.
fn brim(plate: &Plate, planning: Planning) -> Option<[[i64; 2]; 2]> {
    brim_of(&slice_for_x1_carbon(plate, 0.2, planning))
}

fn brim_of(r: &Report) -> Option<[[i64; 2]; 2]> {
    let print = r.run.output(&r.plan.print).unwrap();
    let moves = print.moves.iter().filter(|m| m.kind == MoveKind::Line(Fill::Brim));
    let corners = moves.map(|m| [[m.to[0], m.to[1]]; 2]);
    corners.reduce(|[low, high], [_, p]| {
        [[0, 1].map(|i| low[i].min(p[i])), [0, 1].map(|i| high[i].max(p[i]))]
    })
}

/// Studio takes the speed of supports for one of the print, which has none.
#[test]
fn the_fastest_speed_of_a_brim_may_be_that_of_supports() {
    let mut plate = Plate::new([256.; 2]);
    plate.add("post", Mesh::cuboid([0.; 3], [8., 8., 60.])).unwrap();
    let mut p = x1_carbon();
    let slow = slicer::Speed::new(60);
    let s = &mut p.machine.speed;
    (s.wall_mm_s, s.infill_mm_s, s.skin_mm_s) = (slow, slow, slow);
    (s.inner_wall_mm_s, s.top_mm_s) = (slicer::OwnSpeed::At(slow), slicer::OwnSpeed::At(slow));
    assert!(brim(&plate, p).is_some());
    p.brim.support_mm_s = slow;
    assert_eq!(brim(&plate, p), None);
}

/// Studio takes a volume's height from its ends in doubles. Here that is just enough for one
/// more pair of loops than the difference of the ends in single precision.
#[test]
fn a_brim_has_as_many_loops_as_the_height_in_doubles_asks_for() {
    let mut plate = Plate::new([256.; 2]);
    let (bottom, top) = (-61.603_386, 15.190_493);
    plate.add("post", Mesh::cuboid([0., 0., bottom], [12., 12., top])).unwrap();
    // Studio's brim starts at 115.501 mm, half a line before.
    assert_eq!(brim(&plate, x1_carbon()), Some([[115_730; 2], [140_270; 2]]));
}

/// Studio ends a brim where the nozzle that prints cannot go, or else at the end of the bed.
#[test]
fn a_brim_ends_with_the_area_of_the_active_tool() {
    let mut plate = Plate::new([256.; 2]);
    plate.add("post", Mesh::cuboid([0.; 3], [8., 8., 60.])).unwrap();
    let engine = Slicer::default();
    let slice = |area: PrintArea| {
        let layers = SliceSettings { layer_height: 0.2, first_layer_height: 0.2 };
        let plan = engine.plan_in_area(&plate, layers, standard(), &Default::default(), x1_carbon(), area);
        let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
        let ran = r.run.events.values().any(|e| e.node.name == "Brims" && e.action == Action::Computed);
        (brim_of(&r).unwrap(), ran)
    };
    let up_to = |x: i64| vec![[0, 0], [x, 0], [x, 256_000], [0, 256_000]];
    // Studio, too, stops half a line before the end of the area.
    let whole = [[116_815, 116_815], [139_185, 139_185]];
    let cut = [whole[0], [135_771, 139_185]];
    assert_eq!(slice(PrintArea::default()), (whole, true));
    let reach = PrintArea { reach: up_to(136_000), ..Default::default() };
    assert_eq!(slice(reach.clone()), (cut, true));
    // The same area bounds the same brims, whatever else keeps the tool from something.
    let low = PrintArea { reach_height_um: Some(50_000), ..reach.clone() };
    let printable = PrintArea { printable: up_to(136_000), ..Default::default() };
    for same in [low, printable, PrintArea { printable: up_to(130_000), ..reach }] {
        assert_eq!(slice(same), (cut, false));
    }
    assert_eq!(slice(PrintArea { reach: up_to(150_000), ..Default::default() }), (whole, true));
}

/// Studio gives brims to the islands that touch the volume's second layer if no line fits in
/// the first, whether or not another layer replaces it.
#[test]
fn islands_of_a_thin_first_layer_need_a_second_layer_for_a_brim() {
    let mut mesh = Mesh::cuboid([0.; 3], [10., 0.45, 50.]);
    let sides = [([0., 9.55, 0.], [10., 10., 50.]), ([0.; 3], [0.45, 10., 50.]), ([9.55, 0., 0.], [10., 10., 50.])];
    let strip = ([30., 0., 0.], [30.45, 12., 0.25]);
    for (min, max) in sides.into_iter().chain([strip]) {
        for &[a, b, c] in Mesh::cuboid(min, max).positions.as_chunks().0 {
            mesh.push_triangle(a, b, c);
        }
    }
    let mut plate = Plate::new([256.; 2]);
    plate.add("tube and strip", mesh).unwrap();
    let mut p = x1_carbon();
    p.classic.as_mut().unwrap().detect_thin_wall = true;
    p.elephant_foot_um = 0;
    // The strip is at 142.775 mm.
    assert_eq!(brim(&plate, p), Some([[103_762, 112_987], [131_788, 141_013]]));
}

/// Everything that the printer runs.
fn executable(name: &str, plate: &Plate, strength: Strength, sequence: Sequence) -> String {
    let engine = Slicer::default();
    let plan = plan_with_templates(&engine, plate, strength, true, |planning| planning.sequence = sequence);
    let r = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
    assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
    let checks = r.checks().unwrap();
    assert_eq!(checks.errors(), 0, "{name}: {:?}", checks.issues);
    let listing = r.gcode.as_str();
    listing[listing.find("M73 P0 ").unwrap()..].to_owned()
}

/// The `.gcode` files have what Bambu Studio 02.09.02.62 writes for the same parts, settings
/// and templates. `joint` has all kinds of paths except brims. `sparse` has layers that are
/// empty or print nothing, below other layers and at the top. `plate` has several parts with
/// labels for the printer, and their order changes. In `objects` each of them is finished before
/// the next begins.
#[test]
fn executable_part_equals_that_of_bambu_studio() {
    let compare = |name: &str, plate: &Plate, sequence, theirs: &str| {
        let ours = executable(name, plate, standard(), sequence);
        for (i, (ours, theirs)) in ours.lines().zip(theirs.lines()).enumerate() {
            assert_eq!(ours, theirs, "{name}, line {}", i + 1);
        }
        assert_eq!(ours, theirs, "{name}");
    };
    let same = |name: &str, plate: &Plate, theirs: &str| compare(name, plate, Sequence::ByLayer, theirs);
    let joint = plate_with("joint", include_bytes!("studio/joint.stl"));
    same("joint", &joint, include_str!("studio/joint.gcode"));
    // There is no other object to finish.
    compare("joint alone", &joint, Sequence::ByObject, include_str!("studio/joint.gcode"));
    let sparse = plate_with("sparse", include_bytes!("studio/sparse.stl"));
    same("sparse", &sparse, include_str!("studio/sparse.gcode"));
    same("plate", &plate_with_several(), include_str!("studio/plate.gcode"));
    let objects = include_str!("studio/objects.gcode");
    compare("objects", &plate_for_one_by_one(), Sequence::ByObject, objects);
}

/// The nozzle goes up and down for the scan of the first layer, if no retraction has lifted it
/// before. The temperatures of the other layers come after that, and the fans before.
#[test]
fn temperatures_change_after_the_scan_of_the_first_layer() {
    let engine = Slicer::default();
    let joint = plate_with("joint", include_bytes!("studio/joint.stl"));
    let plan = plan_with_templates(&engine, &joint, standard(), true, |planning| {
        planning.machine.retraction.on_layer_change = false;
        planning.job.thermal.nozzle_c = 210;
        planning.job.thermal.bed_c = 50;
    });
    let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
    assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
    let listing = r.gcode.as_str();
    let layer = &listing[listing.find("; layer 2 of").unwrap()..];
    let places = ["M106 P2 S178", "M976 S1 P1", "M140 S50 ", "M104 M S210 "].map(|line| layer.find(line));
    assert!(places[0].is_some() && places.is_sorted(), "{places:?}");
}

/// `before_layer_change_gcode` comes before the nozzle leaves the last layer, inside the label of
/// its last object, with the values of the next layer.
#[test]
fn a_layer_can_begin_with_a_procedure_before_its_first_move() {
    let engine = Slicer::default();
    let sparse = plate_with("sparse", include_bytes!("studio/sparse.stl"));
    for plate in [sparse, plate_with_several()] {
        let listing = |text: Option<&str>| {
            let mut procedures = prints::templates(true);
            let before = text.map(|text| Procedure::new("before_layer_change_gcode", "Test", text));
            procedures.hooks.extend(before);
            let plan = plan_with_templates(&engine, &plate, standard(), true, |_| {});
            let plan = plan.with_procedures(procedures).with_replay();
            let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
            assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
            let checks = r.checks().unwrap();
            assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
            r.gcode.as_str().to_owned()
        };
        let with = listing(Some("; before {layer_num} at {layer_z} of {max_layer_z}"));
        let mut lines = with.lines();
        let mut height = "";
        let mut number = 0;
        while let Some(line) = lines.next() {
            if let Some(z) = line.strip_prefix("; Z_HEIGHT: ") {
                height = z;
            }
            if line.starts_with("; before") {
                assert_eq!(line, format!("; before {number} at {height} of {height}"));
                number += 1;
            } else if line == "; CHANGE_LAYER" {
                let next: Vec<_> = lines.clone().take(3).collect();
                assert!(next[1].starts_with("; LAYER_HEIGHT") && next[2].starts_with("; before"));
            }
        }
        assert_eq!(number, with.matches("; CHANGE_LAYER\n").count());
        let rest = with.split_inclusive('\n').filter(|line| !line.starts_with("; before"));
        assert_eq!(rest.collect::<String>(), listing(None));
        // A template without a line for a layer still ends one.
        let empty = listing(Some("{if layer_num == 2}; two{endif}"));
        assert_eq!(empty.matches("\n; two\n").count(), 1);
        assert_eq!(empty.lines().count(), with.lines().count());
    }
}

/// Studio sets the auxiliary fan only on printers that have one, and the exhaust fan after the
/// filament's procedure if it filters the air.
#[test]
fn a_listing_sets_only_the_fans_of_the_printer() {
    let engine = Slicer::default();
    let plate = plate_with("shelf", include_bytes!("studio/shelf.stl"));
    let listing = |routing, auxiliary: bool, exhaust_percent| {
        let plan = plan_with_templates(&engine, &plate, standard(), false, |planning| {
            planning.routing = routing;
            planning.job.firmware.exhaust_percent = exhaust_percent;
            planning.job.firmware.auxiliary_fan_p2 = auxiliary;
            planning.job.auxiliary_fan = planning.job.auxiliary_fan.filter(|_| auxiliary);
        });
        let r = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
        assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
        let checks = r.checks().unwrap();
        assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
        r.gcode.as_str().to_owned()
    };
    for routing in [slicer::Routing::Studio, slicer::Routing::Shorter] {
        let usual = listing(routing, true, None);
        for lines in ["\nM106 P2 S0\n; FEATURE", "\n;VT0 H-1\nG90\n", "\nM106 S0\nM106 P2 S0\nM981 S0 "] {
            assert!(usual.contains(lines), "{lines}");
        }
        let other = listing(routing, false, Some(70));
        assert!(!other.contains("M106 P2"));
        assert!(other.contains("\n;VT0 H-1\nM106 P3 S178\nG90\n"));
        assert!(other.contains("\nM106 S0\nM981 S0 P20000 ;"));
    }
}

/// The spaghetti detector, the power loss recovery and the scan of the first layer belong to the
/// printer. A listing has them at the same places in any order of the paths.
#[test]
fn the_printers_own_lines_do_not_depend_on_the_path_order() {
    use slicer::{Frame, Routing, Sequence};
    let engine = Slicer::default();
    let several = prints::plate_with_several();
    let print = |plate: &Plate, edit: &dyn Fn(&mut Planning)| {
        let plan = plan_with_templates(&engine, plate, standard(), false, |planning| edit(planning));
        let r = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
        assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
        let checks = r.checks().unwrap();
        assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
        r
    };
    // Each with the procedure before it.
    let own = |r: &Report, frame| {
        let mut after = None;
        let lines = (0..r.gcode.line_count()).filter_map(|i| {
            after = r.gcode.procedure_for_line(i).map(|line| (line.call.kind, line.call.occurrence)).or(after);
            let line = r.gcode.line(i).unwrap().to_owned();
            (r.gcode.frame_for_line(i) == Some(frame)).then_some((line, after?))
        });
        lines.collect::<Vec<_>>()
    };
    let is_studio = |r: &Report| r.plan.obstacle.is_none();

    let studio = print(&several, &|_| {});
    let shorter = print(&several, &|p| p.routing = Routing::Shorter);
    assert!(is_studio(&studio) && !is_studio(&shorter));
    let lines = own(&studio, Frame::Fixed);
    let texts: Vec<_> = lines.iter().map(|(line, _)| line.split(" ;").next().unwrap()).collect();
    assert_eq!(
        texts,
        [
            "; MACHINE_START_GCODE_END", ";VT0 H-1", "G90", "G21", "M83", "M981 S1 P20000",
            "; open powerlost recovery", "M1003 S1", "M976 S1 P1", "M400 P100",
            "; close powerlost recovery", "M1003 S0", "M106 S0", "M106 P2 S0", "M981 S0 P20000",
            "; FEATURE: Custom", "; MACHINE_END_GCODE_START",
        ]
    );
    assert_eq!(own(&shorter, Frame::Fixed), lines);
    // Paths in Studio's order pull the filament for the scan themselves.
    const SCAN: &str = "\nM1003 S1\nG1 E-0.800 F1800\nM976 S1 P1 ; scan model before printing 2nd layer\n\
        M400 P100\nG1 E0.800 F1800\n";
    assert_eq!(own(&studio, Frame::Filament), []);
    assert_eq!(shorter.gcode.as_str().matches(SCAN).count(), 1);

    // One after the other, the printer looks at the first layer of each.
    let each = print(&several, &|p| {
        p.routing = Routing::Shorter;
        p.sequence = Sequence::ByObject;
    });
    assert_eq!(each.gcode.as_str().matches(SCAN).count(), 3);
    let recovery = |(line, _): &(String, _)| line.starts_with("M1003").then(|| line.clone());
    let recovery: Vec<_> = own(&each, Frame::Fixed).iter().filter_map(recovery).collect();
    assert_eq!(recovery, ["M1003 S1", "M1003 S0"].repeat(3));

    // Nothing to pull, nothing to scan, and no second layer.
    let still = print(&several, &|p| {
        p.routing = Routing::Shorter;
        p.machine.retraction.distance_um = 0;
    });
    assert_eq!((own(&still, Frame::Fixed), own(&still, Frame::Filament)), (lines, vec![]));
    let mut low = Plate::new([256.; 2]);
    low.add("low", Mesh::cuboid([0.; 3], [20., 20., 0.2])).unwrap();
    for (plate, scans) in [(&several, false), (&low, true)] {
        let of = |routing| {
            let r = print(plate, &|p| {
                p.routing = routing;
                p.job.firmware.scan_first_layer = scans;
            });
            assert!(!r.gcode.as_str().contains("M976"));
            assert_eq!(own(&r, Frame::Filament), []);
            own(&r, Frame::Fixed)
        };
        let [studio, shorter] = [Routing::Studio, Routing::Shorter].map(of);
        assert_eq!(studio, shorter);
        assert_eq!(studio.iter().any(|(line, _)| line == "M1003 S1"), !scans);
    }
}

/// Studio's cooling reads the procedures of a layer with the rest of it. One of them can keep the
/// auxiliary fan as it is, and what else the cooling would understand is not for them to write.
#[test]
fn procedures_of_layers_can_only_keep_the_auxiliary_fan() {
    let engine = Slicer::default();
    let plate = plate_with("shelf", include_bytes!("studio/shelf.stl"));
    let print = |hook: &str, text: &str| {
        let mut procedures = prints::templates(true);
        procedures.hooks.retain(|procedure| *procedure.name != *hook);
        procedures.hooks.push(Procedure::new(hook, "Test", text));
        let plan = plan_with_templates(&engine, &plate, standard(), true, |_| {});
        engine.slice(plan.with_procedures(procedures).with_replay(), &AtomicBool::new(false)).unwrap()
    };
    // The lines for the fan, each with the number of the layer.
    let fans = |hook: &str, layer: Option<usize>| {
        let mark = layer.map_or(String::new(), |i| {
            format!("{{if layer_num == {i}}}M106 P2 S9\n  ;not reset fan{{endif}}")
        });
        let r = print(hook, &format!("; {{layer_num}}\n{mark}"));
        assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
        let checks = r.checks().unwrap();
        assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
        let mut layer = 0;
        let mut fans = vec![];
        for line in r.gcode.as_str().lines() {
            layer += usize::from(line == "; CHANGE_LAYER");
            if line.starts_with("M106 P2") {
                fans.push((layer, line.strip_prefix("M106 P2 S").unwrap().to_owned()));
            }
        }
        let at_last = fans.pop().unwrap();
        assert_eq!((at_last.0, &*at_last.1), (layer, "0"));
        fans
    };
    let fan = |layer: usize, speed: &str| (layer, speed.to_owned());
    for hook in ["before_layer_change_gcode", "layer_change_gcode", "time_lapse_gcode"] {
        assert_eq!(fans(hook, None), [fan(0, "0"), fan(1, "0"), fan(2, "178")]);
        assert_eq!(fans(hook, Some(0))[1..], [fan(1, "9"), fan(2, "178")]);
        // Later layers do not make up for it.
        assert_eq!(fans(hook, Some(1)), [fan(0, "0"), fan(1, "0"), fan(2, "9")]);
        for mark in [";_EXTRUDE_END", ";_FORCE_RESUME_FAN_SPEED", "; Slow Down Start", "M624 AQAAAAAAAAA="] {
            let r = print(hook, &format!("; {{layer_num}}\n{mark}"));
            let [error] = &r.gcode.diagnostics[..] else { panic!("{:?}", r.gcode.diagnostics) };
            assert!(error.contains(hook) && error.contains(mark.split(' ').next().unwrap()), "{error}");
            assert_eq!(r.gcode.line_count(), 0);
        }
    }
}

/// Studio cuts the layer below a tip, but nothing is left of it, and the object is one layer lower.
/// The other object is then alone on that layer already.
#[test]
fn an_object_ends_below_a_layer_that_stays_empty() {
    let mut pyramid = Mesh::new();
    let base = [[5., 0., 0.], [0., 5., 0.], [-5., 0., 0.], [0., -5., 0.]];
    for i in 0..4 {
        let [a, b] = [base[i], base[(i + 1) % 4]];
        pyramid.push_triangle(b, a, [0.; 3]);
        pyramid.push_triangle(a, b, [0., 0., 3.1005]);
    }
    let mut plate = Plate::new([256.; 2]);
    for (mesh, x) in [(pyramid, 100.), (Mesh::cuboid([0.; 3], [12., 9., 4.]), 130.)] {
        let id = plate.add("object", mesh).unwrap();
        plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[x, 100.]);
    }
    let engine = Slicer::default();
    let plan = plan_with_templates(&engine, &plate, standard(), true, |_| {}).with_replay();
    let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
    assert_eq!(r.checks().unwrap().errors(), 0, "{:?}", r.checks().unwrap().issues);
    assert_eq!(r.run.output(&r.plan.branches[0].cut).unwrap().layers.len(), 16);
    let mut height = "";
    let mut left = Vec::new();
    for line in r.gcode.as_str().lines() {
        height = line.strip_prefix("; Z_HEIGHT: ").unwrap_or(height);
        left.extend(line.strip_prefix("; remaining object ids: ").map(|ids| (height, ids)));
    }
    assert_eq!(left, [("", "47,58"), ("3.2", "58"), ("4", "")]);
}

/// The splinter on this block is a line in micrometres. Studio prints nothing for it, but has a layer
/// there, which the listing counts and the seams see.
#[test]
fn a_splinter_that_is_a_line_in_micrometres_makes_a_layer() {
    let mut block = Mesh::cuboid([-5., -5., 0.], [5., 5., 1.]);
    let ring = [[0., 0.], [0.14, -0.112], [0.0702, -0.056]];
    let [a, b, c] = ring.map(|[x, y]| [x, y, 1.]);
    let [d, e, f] = ring.map(|[x, y]| [x, y, 1.2]);
    for [a, b, c] in [[a, c, b], [d, e, f], [a, b, e], [a, e, d], [b, c, f], [b, f, e], [c, a, d], [c, d, f]] {
        block.push_triangle(a, b, c);
    }
    let mut plate = Plate::new([256.; 2]);
    plate.add("block", block).unwrap();
    let engine = Slicer::default();
    let plan = plan_with_templates(&engine, &plate, standard(), false, |_| {});
    let r = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
    assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
    assert_eq!(r.checks().unwrap().errors(), 0, "{:?}", r.checks().unwrap().issues);
    assert_eq!(r.gcode.as_str().matches("; CHANGE_LAYER").count(), 5);
    assert_eq!(r.gcode.as_str().matches("; 6 layers up to ").count(), 1);
}

/// The ridge of this roof is as high as the middle of layer 14. The cut goes there and back on it.
#[test]
fn a_ridge_at_the_height_of_a_cut_makes_no_layer() {
    let mut house = Mesh::new();
    let [a, b, c, d] = [[-5., -5.], [5., -5.], [5., 5.], [-5., 5.]].map(|[x, y]| [x, y, 0.]);
    let (p, q) = ([-5., 0., 2.7], [5., 0., 2.7]);
    for [a, b, c] in [[a, c, b], [a, d, c], [a, b, q], [a, q, p], [c, d, p], [c, p, q], [d, a, p], [b, c, q]] {
        house.push_triangle(a, b, c);
    }
    let mut plate = Plate::new([256.; 2]);
    plate.add("house", house).unwrap();
    let plan = plan_with_templates(&Slicer::default(), &plate, standard(), false, |_| {});
    let r = Slicer::default().slice(plan, &AtomicBool::new(false)).unwrap();
    assert_eq!(r.layers.len(), 13);
    assert_eq!(r.gcode.as_str().matches("; 13 layers up to ").count(), 1);
}

/// A low box without half of its front. Only the layers from 4.4 mm have contours.
fn torn() -> Mesh {
    let mut mesh = Mesh::new();
    let faces = Mesh::cuboid([0.; 3], [13., 4.3, 5.]);
    for (_, &[a, b, c]) in faces.positions.as_chunks().0.iter().enumerate().filter(|&(i, _)| i != 4) {
        mesh.push_triangle(a, b, c);
    }
    mesh
}

/// What a layer prints, how wide and fast, and what it does before that, as in Studio's listing.
fn beginning(plate: &Plate, edit: impl FnOnce(&mut Planning)) -> Vec<String> {
    let engine = Slicer::default();
    let plan = plan_with_templates(&engine, plate, standard(), true, |planning| {
        planning.job.thermal.nozzle_c = 210;
        edit(planning);
    });
    let r = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
    assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
    let checks = r.checks().unwrap();
    assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
    let listing = r.gcode.as_str();
    let layers = &listing[listing.find("; CHANGE_LAYER").unwrap()..listing.find("; close powerlost").unwrap()];
    let tells = ["; Z_HEIGHT", "; FEATURE", "; LINE_WIDTH", "G1 F", "M10", "M14", "M97"];
    let told = layers.lines().filter(|line| tells.iter().any(|start| line.starts_with(start)));
    told.map(str::to_owned).collect()
}

/// Studio deletes the empty layers below an object. The first one left has the lines, surfaces
/// and fans of a first layer, but nothing holds it, so that its bottom prints as a bridge. The
/// printer does before it what it does before the second layer.
#[test]
fn the_first_layer_with_contours_is_the_first_of_the_object() {
    let mut plate = Plate::new([256.; 2]);
    plate.add("torn", torn()).unwrap();
    let theirs = [
        "; Z_HEIGHT: 4.4", "M106 S0", "M106 P2 S0", "M1003 S1",
        "M976 S1 P1 ; scan model before printing 2nd layer", "M104 M S210 ; set nozzle temperature",
        "; FEATURE: Inner wall", "; LINE_WIDTH: 0.5", "G1 F2076", "; FEATURE: Outer wall", "G1 F2076",
        "G1 F12000", "; FEATURE: Bottom surface", "; LINE_WIDTH: 0.5561", "G1 F2076",
        "; Z_HEIGHT: 4.6", "G1 F3000", "M106 S255", "M106 P2 S178",
        "; FEATURE: Inner wall", "; LINE_WIDTH: 0.45", "G1 F2246", "; FEATURE: Outer wall", "; LINE_WIDTH: 0.42",
    ];
    let ours = beginning(&plate, |planning| planning.raft_gap_nm = 100_000);
    assert_eq!(ours[..theirs.len()], theirs);
    // Without a gap to a raft it is solid infill. The gap can be rounded to whole layers.
    for (gap, feed) in [(0, "G1 F12276.394"), (-99_900, "G1 F12276.394"), (-100_000, "G1 F3000")] {
        assert_eq!(beginning(&plate, |planning| planning.raft_gap_nm = gap)[16], feed);
    }
}

/// On the way to a first path above the bed the nozzle gets another temperature, for which Studio
/// does not wait. It has to be as hot as the first layer wants it before that.
#[test]
fn a_print_that_starts_above_the_bed_waits_for_the_heaters() {
    let mut plate = Plate::new([256.; 2]);
    plate.add("torn", torn()).unwrap();
    let moves = "G1 X20 Y20 F9000\nG1 X30 Y20 F9000\n".repeat(200);
    let start = |heat: &str| {
        let engine = Slicer::default();
        let mut procedures = prints::templates(true);
        let start = &mut procedures.hooks[0];
        let source = start.source.replace("M109 S220\n", &heat.replace("..", &moves));
        *start = Procedure::new("machine_start_gcode", "Test", source);
        let plan = plan_with_templates(&engine, &plate, standard(), true, |planning| {
            planning.job.thermal.nozzle_c = 210;
        });
        let plan = plan.with_procedures(procedures).with_replay();
        let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
        let checks = r.checks().unwrap();
        let errors = checks.issues.iter().filter(|issue| issue.severity == slicer::replay::Severity::Error);
        errors.map(|issue| issue.message.to_string()).collect::<Vec<_>>()
    };
    assert_eq!(start("M109 S220\n..G90\n"), [""; 0]);
    for heat in ["M109 S140\n..M104 S220\n", "M109 S140\n..", "M104 S220\n.."] {
        assert_eq!(start(heat), ["Missing startup temperature wait"], "{heat}");
    }
}

/// A bed that is cold in the first layer needs no wait, also if it heats up on the way to the
/// first path.
#[test]
fn a_print_that_starts_above_a_cold_bed_does_not_wait_for_it() {
    let mut plate = Plate::new([256.; 2]);
    plate.add("torn", torn()).unwrap();
    let heats = |bed_c| {
        let lines = beginning(&plate, |planning| {
            planning.job.thermal.first_bed_c = 0;
            planning.job.thermal.bed_c = bed_c;
        });
        lines.iter().any(|line| line.starts_with("M140 S60"))
    };
    assert_eq!([0, 60].map(heats), [false, true]);
}

/// The settings of first layers belong to the first one that the object has.
#[test]
fn a_run_tells_the_settings_of_the_first_layer_of_an_object() {
    let mut plate = Plate::new([256.; 2]);
    plate.add("torn", torn()).unwrap();
    let r = slice_for_x1_carbon(&plate, 0.2, x1_carbon());
    let stages = &r.plan.branches[0].studio_stages;
    let walls = stages.iter().find(|stage| stage.name == "Classic walls").unwrap();
    let wide = |layer| r.setting_inputs(walls, LayerId(layer)).numeric.contains(&OptionKey::FirstWidth);
    assert_eq!([21, 22].map(wide), [true, false]);
}

/// Fans go by the layers of the first object on the plate that has the height.
#[test]
fn fans_count_the_layers_that_an_object_still_has() {
    let fans = |boxes: [Mesh; 2]| {
        let mut plate = Plate::new([256.; 2]);
        for (mesh, x) in boxes.into_iter().zip([100., 130.]) {
            let id = plate.add("box", mesh).unwrap();
            plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[x, 100.]);
        }
        let mut at = String::new();
        let mut turns = Vec::new();
        for line in beginning(&plate, |_| {}) {
            match line.split_once(": ") {
                Some(("; Z_HEIGHT", z)) => at = z.to_owned(),
                _ if line.starts_with("M106 S") => turns.push(format!("{at} {}", &line[5..])),
                _ => {}
            }
        }
        turns
    };
    let whole = Mesh::cuboid([0.; 3], [13., 4.3, 5.]);
    assert_eq!(fans([torn(), whole.clone()]), ["0.2 S0", "0.4 S255", "4.4 S0", "4.6 S255"]);
    assert_eq!(fans([whole, torn()]), ["0.2 S0", "0.4 S255"]);
}

/// A square tube around a hole that is not in its middle. Its sides have room for one line each,
/// of another width.
#[test]
fn loops_of_thin_walls_keep_their_widths() {
    let square = |[x, y]: [f32; 2], size: f32| {
        [[x, y], [x + size, y], [x + size, y + size], [x, y + size]]
    };
    let (outer, inner) = (square([0., 0.], 10.), square([0.45, 0.5], 8.95));
    let mut tube = Mesh::default();
    let mut face = |a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]| {
        tube.push_triangle(a, b, c);
        tube.push_triangle(a, c, d);
    };
    for i in 0..4 {
        let j = (i + 1) % 4;
        let at = |[x, y]: [f32; 2], z| [x, y, z];
        face(at(outer[i], 0.), at(outer[j], 0.), at(outer[j], 2.), at(outer[i], 2.));
        face(at(inner[j], 0.), at(inner[i], 0.), at(inner[i], 2.), at(inner[j], 2.));
        face(at(outer[i], 2.), at(outer[j], 2.), at(inner[j], 2.), at(inner[i], 2.));
        face(at(outer[j], 0.), at(outer[i], 0.), at(inner[i], 0.), at(inner[j], 0.));
    }
    let mut plate = Plate::new([256.; 2]);
    plate.add("tube", tube).unwrap();
    let engine = Slicer::default();
    let plan = plan_with_templates(&engine, &plate, standard(), false, |planning| {
        planning.classic.as_mut().unwrap().detect_thin_wall = true;
    });
    let r = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
    assert!(r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
    let checks = r.checks().unwrap();
    assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
    let print = r.run.output(&r.plan.print).unwrap();
    let thin = print.moves.iter().filter(|m| m.kind == MoveKind::Line(Fill::ThinWall));
    let widths: BTreeSet<_> = thin.map(|m| m.width_um).collect();
    assert!(widths.len() > 1, "{widths:?}");
}

/// `studio/grid.gcode` and `studio/gyroid.gcode` have the sparse infill that Bambu Studio
/// 02.09.02.62 writes for `joint` with these patterns at 45 degrees.
#[test]
fn patterns_equal_those_of_bambu_studio() {
    let same = |sparse_pattern, theirs: &str| {
        let strength = Strength { sparse_pattern, infill_degrees: 45, ..standard() };
        let plate = plate_with("joint", include_bytes!("studio/joint.stl"));
        let listing = executable("joint", &plate, strength, Sequence::ByLayer);
        let mut sparse = false;
        let ours = listing.lines().filter(|line| {
            if line.starts_with("; FEATURE: ") || line.starts_with("; CHANGE_LAYER") {
                sparse = line.ends_with("Sparse infill");
            }
            sparse && !line.starts_with("M73")
        });
        assert!(ours.eq(theirs.lines()), "{sparse_pattern:?}");
    };
    same(SparsePattern::Grid, include_str!("studio/grid.gcode"));
    same(SparsePattern::Gyroid, include_str!("studio/gyroid.gcode"));
}

/// `enable_arc_fitting`. Lifts are spirals in any case.
#[test]
fn round_walls_are_arcs_only_if_the_process_fits_them() {
    let engine = Slicer::default();
    let plate = plate_with("collar", include_bytes!("studio/collar.stl"));
    let slice = |curves| {
        let planning = Planning { curves, ..x1_carbon() };
        let plan = plan_for_x1_carbon(&engine, &plate, standard(), 0.2, planning).with_replay();
        let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
        let checks = r.checks().unwrap();
        assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
        r
    };
    let count = |r: &Report| {
        let listing = r.gcode.as_str().lines().filter(|line| line.contains(" E") && line.contains(['X', 'Y']));
        let (arcs, lines): (Vec<_>, Vec<_>) =
            listing.partition(|line| line.starts_with("G2 ") || line.starts_with("G3 "));
        [arcs.len(), lines.len()]
    };
    let [arcs, lines] = [slicer::Curves::Arcs, slicer::Curves::Lines].map(slice);
    assert!(count(&arcs)[0] > 0);
    assert_eq!(count(&lines)[0], 0);
    assert!(count(&lines)[1] > count(&arcs)[1]);
    let mut events = lines.run.events.values().filter(|e| e.node.name == "Islands").peekable();
    assert!(events.peek().is_some() && events.all(|e| e.action == Action::Reused));
}

/// The bed of many printers does not start at zero, or has zero in its middle. What is printed and
/// the way there have to agree on every half of a micrometre, also for brims.
#[test]
fn a_bed_can_start_anywhere() {
    let mut posts = Plate::new([256.; 2]);
    for (name, [x, y]) in [("post", [60., 60.]), ("another", [140.0123, 90.0457])] {
        let id = posts.add(name, Mesh::cuboid([0.; 3], [5., 5., 40.])).unwrap();
        posts.get_mut(id).unwrap().offset[..2].copy_from_slice(&[x, y]);
    }
    let collar = plate_with("collar", include_bytes!("studio/collar.stl"));
    for (plate, resolution_um) in [(collar, 1), (posts, 10)] {
        let slice = |origin_um| {
            let mut planning = Planning { curves: slicer::Curves::Lines, ..x1_carbon() };
            planning.wall_resolution.max_deviation_um = resolution_um;
            planning.job.firmware.origin_um = origin_um;
            let r = slice_for_x1_carbon(&plate, 0.2, planning);
            assert!(r.plan.branches.iter().all(slicer::Branch::is_native));
            let checks = r.checks().unwrap();
            assert_eq!(checks.errors(), 0, "{origin_um:?} {:?}", checks.issues);
            brim_of(&r)
        };
        let usual = slice([0; 2]);
        assert_eq!(usual.is_some(), resolution_um == 10);
        for origin_um in [[5_000, 0], [-110_000, -110_000], [-7_300, 1_700]] {
            let there = slice(origin_um);
            assert_eq!(there.is_some(), usual.is_some());
            for (a, b) in usual.iter().zip(&there).flat_map(|(a, b)| a.iter().flatten().zip(b.iter().flatten())) {
                assert!((a - b).abs() <= 1, "{origin_um:?} {usual:?} {there:?}");
            }
        }
    }
}

/// Where walls start: each deposit after a move without one.
fn wall_starts(listing: &str) -> Vec<String> {
    let (mut at, mut wall, mut deposits) = ([""; 2], false, false);
    let mut starts = Vec::new();
    for line in listing.lines() {
        if let Some(feature) = line.strip_prefix("; FEATURE: ") {
            wall = feature.ends_with(" wall");
        }
        let mut words = line.split(';').next().unwrap().split_whitespace();
        if !words.next().is_some_and(|word| ["G1", "G2", "G3"].contains(&word)) {
            continue;
        }
        let value = |axis| words.clone().find_map(|word| word.strip_prefix(axis));
        let to = ['X', 'Y'].map(value);
        if to == [None; 2] {
            continue;
        }
        let continues = std::mem::replace(&mut deposits, value('E').is_some_and(|e| !e.starts_with('-')));
        if wall && deposits && !continues {
            starts.push(at.join(" "));
        }
        at = [0, 1].map(|i| to[i].unwrap_or(at[i]));
    }
    starts
}

/// `studio/seams.txt` has where Bambu Studio 02.09.02.62 starts the walls of `joint` with each
/// place for seams, and if they stay away from overhangs. Random seams depend on the last bit of a
/// sine, for which the list has that of Linux.
#[test]
fn walls_start_where_those_of_bambu_studio_do() {
    use slicer::Seam::*;
    let joint = plate_with("joint", include_bytes!("studio/joint.stl"));
    let studio = include_str!("studio/seams.txt").split("; ").skip(1);
    let mut all = BTreeSet::new();
    for (name, theirs) in studio.map(|part| part.split_once('\n').unwrap()) {
        let (seam, away) = name.split_once(", ").map_or((name, false), |(seam, _)| (seam, true));
        let seam = match seam {
            "nearest" => Nearest,
            "aligned" => Aligned,
            "back" => Rear,
            "random" => Random,
            _ => panic!("{name}"),
        };
        let engine = Slicer::default();
        let plan = plan_with_templates(&engine, &joint, standard(), true, |planning| {
            planning.seam = seam;
            planning.seam_placement_away_from_overhangs = away;
        });
        let r = engine.slice(plan.with_replay(), &AtomicBool::new(false)).unwrap();
        assert!(r.plan.studio.is_some() && r.gcode.diagnostics.is_empty(), "{:?}", r.gcode.diagnostics);
        let checks = r.checks().unwrap();
        assert_eq!(checks.errors(), 0, "{name}: {:?}", checks.issues);
        let (ours, theirs) = (wall_starts(r.gcode.as_str()), theirs.lines().collect::<Vec<_>>());
        if seam != Random || cfg!(target_os = "linux") {
            assert_eq!(ours, theirs, "{name}");
        }
        assert!(all.insert(theirs), "{name} is like another");
    }
    assert_eq!(all.len(), 5);
}

/// The nozzle begins its way to the next object right on the finished one, whose model can end
/// above the last layer. Without a lift Studio sinks to the height of this object on the way, also
/// where another one is higher.
#[test]
fn the_head_keeps_clear_of_the_finished_objects() {
    let hits = |blocks: &[(f64, f32)], hop: u32| {
        let mut plate = Plate::new([256.; 2]);
        let add = |&(x, height): &(f64, f32)| {
            (plate.add("block", Mesh::cuboid([0.; 3], [10., 10., height])).unwrap(), x)
        };
        // Each arranges those before it.
        let places: Vec<_> = blocks.iter().map(add).collect();
        for (id, x) in places {
            plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[x, 120.]);
        }
        let mut planning = x1_carbon();
        planning.sequence = Sequence::ByObject;
        planning.profile.clearance.radius_um = 68_000;
        planning.hop.height_um = hop;
        let r = slice_for_x1_carbon(&plate, 0.2, planning);
        assert!(r.plan.studio.is_some());
        let object = |id| plate.objects().iter().position(|object| object.id == id).unwrap();
        let hits = r.machine.validation.warnings.iter().filter_map(|w| match w.kind {
            WarningKind::Toolhead { obstacle } => Some((object(obstacle), object(w.object))),
            _ => None,
        });
        hits.collect::<Vec<_>>()
    };
    assert_eq!(hits(&[(60., 1.09), (170., 1.09)], 400), []);
    // Between the blocks the head has 48 mm to one side.
    assert_eq!(hits(&[(60., 1.09), (118., 1.09)], 400), [(0, 1)]);
    let around = [(128., 3.), (40., 1.), (216., 1.)];
    assert_eq!(hits(&around, 400), []);
    assert_eq!(hits(&around, 0), [(0, 2)]);
}

/// Studio leaves out a feed in the same whole mm/min as the last.
#[test]
fn replay_accepts_the_feeds_that_studio_leaves_out() {
    let accept = |r: Report| {
        assert!(r.plan.branches[0].is_native());
        let checks = r.checks().unwrap();
        assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
        r
    };
    // Lines of slowly changing width.
    let collar = plate_with("collar", include_bytes!("studio/collar.stl"));
    accept(slice_for_x1_carbon(&collar, 0.2, x1_carbon()));

    // The limit of the flow gives the outer wall and its wipe nearly the feed of a retraction.
    let mut plate = Plate::new([256.; 2]);
    for (name, size) in [("small", [30., 25., 3.]), ("wide", [40., 40., 2.])] {
        plate.add(name, Mesh::cuboid([0.; 3], size)).unwrap();
    }
    let mut planning = x1_carbon();
    planning.machine.speed.max_flow_milli = 1420;
    let r = accept(slice_for_x1_carbon(&plate, 0.12, planning));
    let mut feed = "";
    let retracts_at_other_feed = r.gcode.as_str().lines().any(|line| {
        feed = line.split_whitespace().find(|w| w.starts_with('F')).unwrap_or(feed);
        line.starts_with("G1 E-") && feed.starts_with("F1800.")
    });
    assert!(retracts_at_other_feed);
}

/// Studio's limits are both part of the range. This one has a single height.
#[test]
fn replay_accepts_lifts_from_a_single_height() {
    let mut planning = x1_carbon();
    (planning.hop.above_um, planning.hop.below_um) = (400, Some(400));
    let joint = plate_with("joint", include_bytes!("studio/joint.stl"));
    let r = slice_for_x1_carbon(&joint, 0.2, planning);
    let checks = r.checks().unwrap();
    assert_eq!(checks.errors(), 0, "{:?}", checks.issues);
    let routes = r.run.output(&r.plan.transfers).unwrap();
    assert!(routes.iter().any(|route| route.lift_um > 0));
}

/// A post in two pieces, with nothing between 1 and 1.6 mm.
fn post(size: f32) -> Mesh {
    let mut mesh = Mesh::cuboid([0.; 3], [size, size, 1.]);
    let upper = Mesh::cuboid([0., 0., 1.6], [size, size, 40.]);
    for &[a, b, c] in upper.positions.as_chunks::<3>().0 {
        mesh.push_triangle(a, b, c);
    }
    mesh
}

fn templates(engine: &Slicer, plate: &Plate, density: u8) -> Report {
    let hooks = [
        ("machine_start_gcode", "N{total_layer_count} T{max_print_z}"),
        ("layer_change_gcode", "L{layer_num+1} Z{layer_z} M{max_layer_z}"),
        (
            "machine_end_gcode",
            "X{first_layer_print_min[0]} Y{first_layer_print_min[1]} \
             I{first_layer_print_size[0]} J{first_layer_print_size[1]}",
        ),
    ];
    let mut planning = x1_carbon();
    planning.elephant_foot_um = 0;
    let settings = SliceSettings { layer_height: 0.2, first_layer_height: 0.2 };
    let plan = engine
        .plan_with(plate, settings, strength(density), &Default::default(), planning)
        .with_procedures(Procedures {
            policy: FirmwarePolicy::Generic,
            hooks: hooks.map(|(name, source)| Procedure::new(name, "Test", source)).into(),
            ..Default::default()
        });
    engine.slice(plan, &AtomicBool::new(false)).unwrap()
}

fn rendered(r: &Report, name: &str) -> Vec<String> {
    let hooks = &r.plan.procedures.as_ref().unwrap().hooks;
    let hook = hooks.iter().find(|h| h.hook.name.as_ref() == name).unwrap();
    let expansions = r.run.output(&hook.expand).unwrap();
    let text = |e: &Expansion| match e {
        Expansion::Rendered(e) => e.output.to_string(),
        other => panic!("{name} · {other:?}"),
    };
    expansions.iter().map(|e| text(e)).collect()
}

#[test]
fn templates_get_the_values_of_the_objects_and_not_of_the_paths() {
    let engine = Slicer::default();
    let mut plate = Plate::new([256.; 2]);
    let id = plate.add("post", post(9.)).unwrap();
    let first = templates(&engine, &plate, 15);
    assert!(first.plan.branches[0].is_native());
    // Three layers are empty, and 200 heights of 0.2 add up to slightly more than 40.
    let layers = rendered(&first, "layer_change_gcode");
    assert_eq!(layers.len(), 197);
    assert_eq!(rendered(&first, "machine_start_gcode"), ["N200 T41"]);
    assert_eq!(layers[4..6], ["L5 Z1 M1", "L6 Z1.8 M1.8"]);
    let area = rendered(&first, "machine_end_gcode");

    let computed = |r: &Report, name| {
        let mut events = r.run.events.values().filter(|e| e.node.name == name).peekable();
        assert!(events.peek().is_some(), "{name}");
        events.any(|e| e.action == Action::Computed)
    };
    assert!(computed(&first, "Leveling area"));
    let denser = templates(&engine, &plate, 25);
    assert_eq!(rendered(&denser, "machine_end_gcode"), area);
    assert!(computed(&denser, "Fills") && !computed(&denser, "Leveling area"));

    plate.get_mut(id).unwrap().offset[0] += 10.;
    let moved = templates(&engine, &plate, 25);
    assert_ne!(rendered(&moved, "machine_end_gcode"), area);
    assert!(computed(&moved, "Leveling area") && !computed(&moved, "Fills"));
}

/// The app shows this. Settings that only Studio's algorithms know do nothing then.
#[test]
fn a_plan_says_what_keeps_it_from_studio() {
    let engine = Slicer::default();
    let mut plate = plate_with("shelf", include_bytes!("studio/shelf.stl"));
    let first = plate.objects()[0].id;
    let second = plate.duplicate(first).unwrap();
    let base = PrintOptions { planning: x1_carbon(), strength: standard(), ..Default::default() };
    let slice = |plate: &Plate, o: &PrintOptions, infill_connections| {
        let of_second = Overrides { infill_connections, ..Default::default() };
        let local = [(second, of_second)].into();
        let plan = engine.plan_with(plate, o.slice, o.strength, &local, o.planning);
        engine.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    let r = slice(&plate, &base, None);
    assert!(r.plan.studio.is_some());
    assert_eq!(r.plan.obstacle, None);

    let mut front = base;
    front.planning.seam = slicer::Seam::Front;
    let apart = Some(slicer::InfillConnections::Separate);
    for (o, connections, object, reason) in [
        (&base, apart, second, "Max infill turn is not Auto"),
        (&front, None, first, "Wall seam is Front"),
        (&front, apart, first, "Wall seam is Front"),
    ] {
        let plain = slice(&plate, o, connections);
        assert!(plain.plan.studio.is_none());
        assert_eq!(plain.plan.obstacle, Some(slicer::Obstacle { object, reason }));
        // Rectilinear tops need no surface settings of their own.
        let unknown = [
            (OptionKey::SparsePattern, 0., 2.),
            (OptionKey::InfillDirection, 0., 45.),
            (OptionKey::TopWidth, 0.42, 0.6),
            (OptionKey::FirstFillWidth, 0.5, 0.7),
            (OptionKey::MonotonicTop, 0., 2.),
            (OptionKey::AutoBrim, 0., 1.),
            (OptionKey::SmallLoopRadius, 0., 50.),
            (OptionKey::RaftGap, 0., 0.1),
            // Less than half a layer is none.
            (OptionKey::RaftGap, -0.09, -0.1),
        ];
        for (key, usual, value) in unknown {
            let listing = |value| {
                let mut edited = *o;
                key.set(&mut edited, value);
                assert_eq!(key.needs_studio(&edited), value != usual, "{key:?} {value}");
                slice(&plate, &edited, connections).gcode.fingerprint()
            };
            assert_eq!(listing(usual), listing(value), "{key:?}");
        }
    }

    // The other algorithms take the back for the seams that only Studio's have.
    let of_seam = |value| {
        let mut edited = base;
        OptionKey::WallSeam.set(&mut edited, value);
        let studio = OptionKey::WallSeam.needs_studio(&edited);
        (studio, slice(&plate, &edited, apart).gcode.fingerprint())
    };
    let ((none, aligned), (_, rear)) = (of_seam(0.), of_seam(2.));
    assert!(!none && aligned != rear);
    assert_eq!([1., 3.].map(of_seam), [(true, rear); 2]);

    plate.get_mut(second).unwrap().offset[2] += 0.01;
    let r = slice(&plate, &base, None);
    let reason = "The object does not stand on the bed";
    assert_eq!(r.plan.obstacle, Some(slicer::Obstacle { object: second, reason }));
    let empty = slice(&Plate::default(), &front, None);
    assert!(empty.plan.studio.is_none() && empty.plan.obstacle.is_none());
}

/// Profiles also bring settings that have no field and that only Studio's algorithms know. The
/// app names those that ask for something.
#[test]
fn a_plan_names_the_settings_of_profiles_that_need_studio() {
    use slicer::{FanSettings, OverhangFan};
    let engine = Slicer::default();
    // It has walls that are partly over air.
    let plate = plate_with("joint", include_bytes!("studio/joint.stl"));
    let slice = |edit: &dyn Fn(&mut Planning), front: bool| {
        let mut planning = x1_carbon();
        planning.machine.speed.smooth_coefficient_milli = 0;
        let usual = FanSettings { min_percent: 60, max_percent: 80, ..Default::default() };
        // Every layer takes longer, so the fan runs at its minimum.
        planning.job.slowdown.min_layer_ms = 1;
        planning.job.fan = FanSettings { threshold_ms: 2, ..usual };
        edit(&mut planning);
        if front {
            planning.seam = slicer::Seam::Front;
        }
        let plan = engine.plan_with(&plate, Default::default(), standard(), &Default::default(), planning);
        engine.slice(plan, &AtomicBool::new(false)).unwrap()
    };
    // Those with nothing to name, by the layers at the first speed of the fan.
    let usual = |first| move |p: &mut Planning| p.job.fan.first_layers = first;
    let fan = |degree, percent, lead_ms| {
        move |p: &mut Planning| p.job.fan.overhang = Some(OverhangFan { degree, percent, lead_ms })
    };
    let full = |first, full| {
        move |p: &mut Planning| (p.job.fan.first_layers, p.job.fan.full_layer) = (first, full)
    };
    type Edit<'a> = &'a dyn Fn(&mut Planning);
    let named: [(Edit, u32, &str); 5] = [
        (&fan(Some(1), 90, 500), 1, "Fan 90% for overhangs from 10%, 0.5 s early"),
        (&fan(Some(0), 61, 0), 1, "Fan 61% for all outer walls"),
        (&full(1, 3), 1, "Full fan from layer 3"),
        (&full(0, 1), 0, "Full fan from layer 1"),
        (&|p| p.machine.speed.smooth_coefficient_milli = 150_000, 1, "Smooth changes of wall speeds"),
    ];
    for (edit, first, name) in named {
        let [without, with] = [&usual(first), edit].map(|edit: Edit| slice(edit, true));
        assert!(with.plan.obstacle.is_some());
        assert_eq!(with.plan.planning.needs_studio(), [name]);
        assert_eq!(with.gcode.fingerprint(), without.gcode.fingerprint(), "{name}");
        // Nor does the stage say that it does what it does not.
        let cooling = |r: &Report| r.plan.cooling.node.settings.clone();
        assert_eq!(cooling(&with), cooling(&without));
        assert_eq!(with.event(&with.plan.cooling).unwrap().action, Action::Reused);

        // With Studio's algorithms it has an effect.
        let [without, with] = [&usual(first), edit].map(|edit: Edit| slice(edit, false));
        assert_ne!(with.gcode.fingerprint(), without.gcode.fingerprint(), "{name}");
    }

    // A fan that is as fast anyway asks for nothing.
    let nothing: [(Edit, u32); 5] = [
        (&usual(1), 1),
        (&fan(None, 90, 500), 1),
        (&fan(Some(1), 60, 500), 1),
        (&full(1, 2), 1),
        (&full(2, 3), 2),
    ];
    for (edit, first) in nothing {
        let r = slice(edit, false);
        assert!(r.plan.planning.needs_studio().is_empty());
        assert_eq!(r.gcode.fingerprint(), slice(&usual(first), false).gcode.fingerprint());
    }
}
