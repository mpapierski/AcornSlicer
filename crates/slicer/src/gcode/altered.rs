//! Listings in Studio's order with one fault, which the checks have to find.
use super::*;
use crate::native::Strand;
use crate::replay::Severity;
use crate::{Plan, RetractionDecision, Slicer};
use pipeline::Port;
use std::ops::Range;
use std::sync::atomic::AtomicBool;

#[path = "../../tests/studio/prints.rs"]
#[allow(dead_code)]
mod prints;

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Plain,
    Event(usize),
    Procedure(ProcedureLine),
    Frame(Frame),
    Progress,
}

#[derive(Clone)]
struct Line {
    text: String,
    class: Class,
    /// How many planned moves end here.
    moves: usize,
    body: bool,
}

fn lines(code: &Gcode) -> Vec<Line> {
    let class = |i| {
        code.event_for_line(i)
            .map(Class::Event)
            .or_else(|| code.procedure_for_line(i).map(Class::Procedure))
            .or_else(|| code.frame_for_line(i).map(Class::Frame))
            .or_else(|| code.progress_for_line(i).map(|_| Class::Progress))
            .unwrap_or(Class::Plain)
    };
    let line = |i| Line {
        text: code.line(i).unwrap().to_owned(),
        class: class(i),
        moves: code.motion_lines.iter().filter(|&&at| at == i).count(),
        body: i >= code.body_start,
    };
    (0..code.line_count()).map(line).collect()
}

fn listing(lines: &[Line]) -> Gcode {
    let mut code = Gcode { body_start: lines.iter().position(|l| l.body).unwrap(), ..Default::default() };
    for (at, line) in lines.iter().enumerate() {
        match line.class {
            Class::Plain => {}
            Class::Event(event) => code.event_lines.push((at, event)),
            Class::Procedure(source) => code.procedure_lines.push((at, source)),
            Class::Frame(frame) => code.frame_lines.push((at, frame)),
            Class::Progress => code.progress_lines.push(at),
        }
        code.motion_lines.extend(std::iter::repeat_n(at, line.moves));
        code.text.push_str(&line.text);
        code.end_line();
    }
    code
}

struct Print {
    engine: Slicer,
    plate: mesh::Plate,
    time_lapse: bool,
    seam_gap_um: u32,
    strength: crate::Strength,
    /// Without the printer's procedures.
    plain: bool,
    edit: fn(&mut crate::Planning),
}

impl Print {
    fn of(plate: mesh::Plate, time_lapse: bool) -> Self {
        let (engine, strength) = (Slicer::default(), prints::standard());
        Self { engine, plate, time_lapse, seam_gap_um: 60, strength, plain: false, edit: |_| {} }
    }

    fn new() -> Self {
        Self::of(prints::plate_with("joint", include_bytes!("../../tests/studio/joint.stl")), false)
    }

    fn several() -> Self {
        Self::of(prints::plate_with_several(), true)
    }

    /// Pyramids, given where they are, how high, and how wide at the bottom and at the top.
    fn pyramids(shapes: &[[f32; 4]]) -> Self {
        let mut pyramids = mesh::Mesh::new();
        for &[x, height, bottom, top] in shapes {
            let corner = |i: usize, half: f32, z| {
                let [dx, y] = [[half, 0.], [0., half], [-half, 0.], [0., -half]][i % 4];
                [x + dx, y, z]
            };
            for i in 0..4 {
                let [a, b] = [i, i + 1].map(|i| corner(i, bottom / 2., 0.));
                let [c, d] = [i + 1, i].map(|i| corner(i, top / 2., height));
                pyramids.push_triangle(b, a, [x, 0., 0.]);
                pyramids.push_triangle(a, b, c);
                if top > 0. {
                    pyramids.push_triangle(a, c, d);
                    pyramids.push_triangle(d, c, [x, 0., height]);
                }
            }
        }
        let mut plate = mesh::Plate::new([256.; 2]);
        plate.add("pyramids", pyramids).unwrap();
        Self { seam_gap_um: 0, ..Self::of(plate, false) }
    }

    fn plan(&self) -> Plan {
        let edit = |planning: &mut crate::Planning| {
            planning.seam_gap_um = self.seam_gap_um;
            (self.edit)(planning);
        };
        if self.plain {
            let mut planning = prints::x1_carbon();
            edit(&mut planning);
            return prints::plan_for_x1_carbon(&self.engine, &self.plate, self.strength, 0.2, planning);
        }
        prints::plan_with_templates(&self.engine, &self.plate, self.strength, self.time_lapse, edit)
    }

    fn get<T: Send + Sync + 'static>(&self, port: &Port<T>) -> Artifact<T> {
        self.engine.engine.evaluate(port, &AtomicBool::new(false)).unwrap().value
    }

    /// What the checks report.
    fn errors(&self, plan: Plan) -> Vec<String> {
        let plan = plan.with_replay();
        let checks = self.get(&plan.replay.as_ref().unwrap().check);
        assert!(!checks.blocked);
        let errors = checks.issues.iter().filter(|issue| issue.severity == Severity::Error);
        errors.map(|issue| issue.message.to_string()).collect()
    }

    fn altered(&self, lines: &[Line]) -> Vec<String> {
        let mut plan = self.plan();
        plan.gcode = Port::source("Altered listing", Artifact::new(listing(lines)));
        self.errors(plan)
    }
}

/// The value of a word with another number.
fn with_word(text: &str, axis: char, change: impl Fn(f64) -> f64) -> String {
    let words = text.split(' ').map(|word| match word.strip_prefix(axis) {
        Some(value) => format!("{axis}{:.3}", change(value.parse().unwrap())),
        None => word.to_owned(),
    });
    words.collect::<Vec<_>>().join(" ")
}

#[test]
fn the_checks_find_one_wrong_line() {
    let print = Print::new();
    let good = lines(&print.get(&print.plan().gcode));
    assert_eq!(print.altered(&good), [""; 0]);
    let find = |from: usize, what: &dyn Fn(&Line) -> bool| {
        from + good[from..].iter().position(what).expect("no such line")
    };
    let check = |what: &str, message: &str, change: &dyn Fn(&mut Vec<Line>)| {
        let mut lines = good.clone();
        change(&mut lines);
        assert_eq!(print.altered(&lines), [message], "{what}");
    };
    let is_arc = |line: &Line| line.text.starts_with("G2 X") || line.text.starts_with("G3 X");

    // An arc in place of one planned line, which any radius passes.
    let single = find(0, &|line| is_arc(line) && line.moves == 1);
    // That is a longer way as well, with too little filament.
    let mut other = good.clone();
    let text = &mut other[single].text;
    let turn = if text.starts_with("G2") { "G3" } else { "G2" };
    text.replace_range(..2, turn);
    let volume = "Volume differs from the length and cross-section of its path";
    assert_eq!(print.altered(&other), [volume, "Arc differs from planned curve"]);
    check("Another centre", "Arc differs from planned curve", &|lines| {
        lines[single].text = with_word(&lines[single].text, 'I', |i| i + 0.05);
    });
    let rated = (0..good.len() - 1)
        .find(|&i| good[i].text.starts_with("M204 S") && is_arc(&good[i + 1]))
        .expect("no arc after a change of the acceleration");
    check("An arc before its acceleration", "Unsupported or misplaced machine limit command", &|lines| {
        let (a, b) = lines.split_at_mut(rated + 1);
        std::mem::swap(&mut a[rated].text, &mut b[0].text);
    });

    // Motion on lines that say they do something else.
    let moving = |text: &str, class, body| Line { text: text.into(), class, moves: 0, body };
    let above = find(0, &|line| line.text == "M204 S6000") + 2;
    assert!(good[above].text.starts_with("; OBJECT_ID"));
    check("Down before the part", "Motion that no command of the plan has", &|lines| {
        lines.insert(above, moving("G1 Z-1", Class::Plain, false));
    });
    let fan = find(above, &|line| line.text == "M106 S255");
    check("Filament while the fan starts", "Motion that no command of the plan has", &|lines| {
        let class = lines[fan].class;
        assert!(matches!(class, Class::Event(_)));
        lines.insert(fan + 1, moving("G1 E3 F1800", class, true));
    });

    // The auxiliary fan of the second layer, which only its procedures can keep as it was.
    let auxiliary = find(fan, &|line| line.text == "M106 P2 S178");
    check("No auxiliary fan", "Auxiliary fan differs from planned speed", &|lines| {
        lines.remove(auxiliary);
    });
    let keep = |lines: &mut Vec<Line>| {
        let layer = lines[..auxiliary].iter().rposition(|line| line.text.starts_with("; layer 2 of"));
        lines[layer.unwrap()].text = "  ;not reset fan".into();
    };
    check("An auxiliary fan to keep", "Auxiliary fan set against the procedures", &keep);
    let mut kept = good.clone();
    keep(&mut kept);
    kept.remove(auxiliary);
    assert_eq!(print.altered(&kept), [""; 0]);
    // It then stays like that until the plan has another speed.
    let later = kept.iter().position(|line| line.text.starts_with("; layer 4 of")).unwrap();
    kept[later].text = "M106 P2 S255".into();
    assert_eq!(print.altered(&kept), ["Auxiliary fan differs from planned speed"]);

    // Also if the plan has no other.
    let mut kept = good.clone();
    let layer = |lines: &[Line], i: usize| {
        lines.iter().position(|line| line.text.starts_with(&format!("; layer {i} of"))).unwrap()
    };
    let third = layer(&kept, 3);
    kept[third].text = "  ;not reset fan".into();
    assert_eq!(print.altered(&kept), [""; 0]);
    let tenth = layer(&kept, 10);
    kept[tenth].text = "M106 P2 S0".into();
    assert_eq!(print.altered(&kept), ["Auxiliary fan differs from planned speed"]);

    // The fixed lines of a layer change, in the middle of the layer.
    let fixed = find(above, &|line| line.text.starts_with("M976 S1"));
    assert_eq!(good[fixed + 1].text, "M400 P100");
    check("The camera's lines too late", "Unexpected line around the layers", &|lines| {
        let moved: Vec<_> = lines.drain(fixed..fixed + 2).collect();
        lines.splice(fixed + 30..fixed + 30, moved);
    });
}

/// The progress, the limits of the machine, and the first way to the part.
#[test]
fn the_checks_find_wrong_commands_around_the_paths() {
    let print = Print::new();
    let good = lines(&print.get(&print.plan().gcode));
    for (before, after, reason) in [
        ("M73 P0 R", "M73 P9 R", "X1C progress"),
        ("M73 P100 R0", "M73 P100 R1", "X1C progress"),
        ("M203 X500", "M203 X900", "preamble"),
        ("M204 P20000 R5000", "M204 P20000 R9000", "preamble"),
        ("M205 X9.00", "M205 X9.99", "preamble"),
        ("M204 S6000", "M204 S9000", "approach acceleration"),
        ("M204 S500", "M204 S600", "planned move"),
        ("M204 S10000", "M204 S90000", "machine maximum"),
        ("M204 S5000", "M204 P5000", "misplaced"),
        ("G1 Z.4 ", "G1 Z.2 ", "Approach axes"),
    ] {
        let mut lines = good.clone();
        let line = lines.iter_mut().find(|line| line.text.starts_with(before)).expect(before);
        line.text = line.text.replacen(before, after, 1);
        let errors = print.altered(&lines);
        assert!(errors.iter().any(|e| e.contains(reason)), "{before} {errors:?}");
        assert!(reason != "planned move" || errors.len() == 1, "{errors:?}");
    }
}

/// Each of the printer's own lines has to be there, at its place in the listing.
#[test]
fn the_checks_demand_the_printers_own_lines() {
    const MISSING: &str = "Missing lines around the layers";
    const UNEXPECTED: &str = "Unexpected line around the layers";
    let mut plate = mesh::Plate::new([256.; 2]);
    for x in [60., 120.] {
        let id = plate.add("block", mesh::Mesh::cuboid([0.; 3], [10., 10., 0.6])).unwrap();
        plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[x, 100.]);
    }
    let print = Print::of(plate, false);
    let good = lines(&print.get(&print.plan().gcode));
    assert_eq!(print.altered(&good), [""; 0]);
    let own = |line: &Line| line.class == Class::Frame(Frame::Fixed);
    let own: Vec<_> = (0..good.len()).filter(|&i| own(&good[i])).collect();
    assert_eq!(own.len(), 11 + 6);

    for &i in &own {
        let mut lines = good.clone();
        lines.remove(i);
        let errors = print.altered(&lines);
        assert!(errors.iter().any(|e| e == MISSING), "{} {errors:?}", good[i].text);
    }
    let check = |what: &str, change: &dyn Fn(&mut Vec<Line>)| {
        let mut lines = good.clone();
        change(&mut lines);
        let errors = print.altered(&lines);
        assert!(errors.iter().any(|e| e == UNEXPECTED), "{what} {errors:?}");
    };
    // The one of the last object.
    let find = |start: &str| good.iter().rposition(|line| line.text.starts_with(start)).unwrap();
    let line = |lines: &mut Vec<Line>, from: usize, to: usize| {
        let line = lines.remove(from);
        lines.insert(if to > from { to - 1 } else { to }, line);
    };
    let after_a_move = |i: usize| i + good[i..].iter().position(|line| line.moves > 0).unwrap() + 1;
    let last_move = |i: usize| good[..i].iter().rposition(|line| line.moves > 0).unwrap();
    for (what, start) in [("The detector", "M981 S1"), ("The recovery", "; open"), ("The scan", "M976")] {
        let i = find(start);
        check(what, &|lines| line(lines, i, after_a_move(i)));
    }
    let (open, close) = (find("; open powerlost"), find("; close powerlost"));
    let layer = good[..open].iter().rposition(|line| line.text.starts_with("; layer ")).unwrap();
    check("The recovery before its layer", &|lines| line(lines, open, layer));
    check("The end of the recovery before the last path", &|lines| line(lines, close, last_move(close)));
    for start in ["M981 S0", "; MACHINE_END"] {
        let i = find(start);
        check("The end before the last path", &|lines| line(lines, i, last_move(i)));
    }
    check("Another line", &|lines| lines[find("M981 S1")].text = "M981 S0 P20000".into());
}

/// Paths that fit each other but not what the settings make bridges of.
#[test]
fn the_checks_find_bridges_of_other_settings() {
    let mut plate = mesh::Plate::new([256.; 2]);
    let id = plate.add("table", prints::table()).unwrap();
    plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[100., 100.]);
    let mut print = Print::of(plate, false);
    let of = |plan: &mut Plan, permille, thick| {
        let own = &mut plan.branches[0].overrides;
        (own.bridge_flow_permille, own.thick_bridges) = (Some(permille), Some(thick));
    };
    type Edit = fn(&mut crate::Planning);
    let edits: [(u32, bool, Edit); 5] = [
        (1000, false, |_| {}),
        (1000, true, |p| p.bridges.thick_external = true),
        (700, false, |p| p.bridges.flow_permille = 700),
        (400, false, |p| p.bridges.flow_permille = 400),
        (1300, false, |p| p.bridges.flow_permille = 1300),
    ];
    for (made, thick, edit) in edits {
        print.edit = edit;
        assert_eq!(print.errors(print.plan()), [""; 0], "{made} {thick}");
        for (permille, also_thick, _) in edits.into_iter().filter(|e| (e.0, e.1) != (made, thick)) {
            let mut plan = print.plan();
            of(&mut plan, permille, also_thick);
            let errors = print.errors(plan);
            let known = |e: &String| {
                e == "Bridge is not as wide as its settings say"
                    || e == "Material differs from the width and height of its path"
            };
            let what = format!("{made} {thick} in place of {permille} {also_thick}: {errors:?}");
            assert!(!errors.is_empty() && errors.iter().all(known), "{what}");
        }
    }
}

/// Each label has to be there once, around all that belongs to its object and nothing else.
#[test]
fn the_checks_find_wrong_labels() {
    let print = Print::several();
    let good = lines(&print.get(&print.plan().gcode));
    assert_eq!(print.altered(&good), [""; 0]);
    let find = |from: usize, start: &str| {
        from + good[from..].iter().position(|line| line.text.starts_with(start)).expect("no such line")
    };
    let check = |what: &str, messages: &[&str], change: &dyn Fn(&mut Vec<Line>)| {
        let mut lines = good.clone();
        change(&mut lines);
        assert_eq!(print.altered(&lines), messages, "{what}");
    };
    const DIFFERS: &str = "Label differs from the objects of the plate";
    const FOREIGN: &str = "Label with motion for another object";
    const OUTSIDE: &str = "Motion outside the labels of objects";
    const LOST: &str = "Path outside the label of its object";
    const MISSING: &str = "Missing label of an object";
    const UNEXPECTED: &str = "Unexpected label of an object";

    // Between the first two objects of the second layer.
    let layer = find(find(0, "; object ids of this layer1 end"), "; object ids of layer 2 start");
    let wipe = find(layer, "; WIPE_START");
    let stop = find(wipe, "; stop printing object");
    let start = stop + 2;
    assert_eq!(good[start].text, "; start printing object, unique label id: 88");
    check("Another object for the printer", &[DIFFERS], &|lines| {
        lines[start + 1].text = "M624 AQAAAAAAAAA=".into();
    });
    check("Another object for a reader", &[DIFFERS], &|lines| {
        lines[start].text = "; start printing object, unique label id: 77".into();
    });
    check("The wipe of the object before", &[FOREIGN], &|lines| {
        lines[wipe..start + 2].rotate_right(4);
    });
    check("The way to the next object", &[FOREIGN], &|lines| {
        assert_eq!(lines[start + 3].moves, 1);
        lines[stop..start + 4].rotate_left(4);
    });
    check("Too early an end", &[OUTSIDE, "Motion between the labels of two objects"], &|lines| {
        lines[wipe..stop + 2].rotate_right(2);
    });
    check("Paths of the next object", &[LOST], &|lines| {
        let wipe = find(start, "; WIPE_START");
        let print = find(wipe, "; FEATURE: ") + 3;
        assert!(lines[print].moves == 1 && lines[print].text.contains(" E"));
        let next = find(wipe, "; stop printing object");
        lines[next..print + 1].rotate_left(4);
    });
    check("No label", &[OUTSIDE, LOST, MISSING], &|lines| {
        lines.drain(start..start + 2);
    });

    let picture = find(layer, "; picture at");
    check("The camera of a single object", &["Procedure with a wrong label"], &|lines| {
        let label = find(picture, "M625") + 1;
        lines[picture..label].rotate_left(label - picture - 2);
    });
    check("A label in a procedure", &[UNEXPECTED], &|lines| {
        lines[picture].text = "M625".into();
    });
    check("Another label at the end", &[UNEXPECTED], &|lines| {
        let last = lines.iter().rposition(|line| line.text.starts_with("M639")).unwrap();
        lines.splice(last + 1..last + 1, good[last - 1..last + 1].iter().cloned());
    });
    check("No last label", &[MISSING], &|lines| {
        let last = lines.iter().rposition(|line| line.text.starts_with("M639")).unwrap();
        lines.drain(last - 1..last + 1);
    });
}

/// Printed one after another, each object is finished before the next begins, which the nozzle
/// reaches above all that is printed.
#[test]
fn the_checks_find_a_wrong_way_to_the_next_object() {
    let mut print = Print::of(prints::plate_for_one_by_one(), true);
    // Studio does not lift from every height, or not at all, but always goes above the print.
    const EDITS: [fn(&mut crate::Planning); 4] = [
        |p| p.job.thermal.nozzle_c = 215,
        |p| p.hop.height_um = 0,
        |p| (p.hop.above_um, p.hop.below_um) = (1000, Some(4000)),
        |p| p.machine.retraction.distance_um = 0,
    ];
    fn edit<const EDIT: usize>(p: &mut crate::Planning) {
        p.sequence = crate::Sequence::ByObject;
        EDITS[EDIT](p);
    }
    for (i, edit) in [edit::<1>, edit::<2>, edit::<3>].into_iter().enumerate() {
        print.edit = edit;
        let good = lines(&print.get(&print.plan().gcode));
        let mut errors = print.altered(&good);
        // Such a nozzle does not rise on its way from the purge line either.
        errors.retain(|error| error != "Approach does not clear the end of the purge procedure");
        assert_eq!(errors, [""; 0], "{i}");
    }

    // Each object starts with the temperature of the first layer.
    print.edit = edit::<0>;
    let good = lines(&print.get(&print.plan().gcode));
    assert_eq!(print.altered(&good), [""; 0]);
    let find = |from: usize, start: &str| {
        from + good[from..].iter().position(|line| line.text.starts_with(start)).expect("no such line")
    };
    let check = |what: &str, messages: &[&str], change: &dyn Fn(&mut Vec<Line>)| {
        let mut lines = good.clone();
        change(&mut lines);
        assert_eq!(print.altered(&lines), messages, "{what}");
    };
    const DIFFERS: &str = "Label differs from the objects of the plate";
    const FOREIGN: &str = "Label with motion for another object";
    const OUTSIDE: &str = "Motion outside the labels of objects";
    const LOST: &str = "Path outside the label of its object";
    const MISSING: &str = "Missing label of an object";
    // From the second object to the third.
    let left = find(find(0, "; start printing object, unique label id: 77"), "; remaining object ids: 88");
    let (stop, closed) = (left - 2, left + 2);
    assert!(good[stop].text.starts_with("; stop printing object"));
    assert_eq!([&*good[closed].text, &good[closed + 2].text], ["; close powerlost recovery", "; WIPE_START"]);
    check("Another object left", &[DIFFERS], &|lines| {
        lines[left].text = "; remaining object ids: 77,88".into();
    });
    check("Another object left for the printer", &[DIFFERS], &|lines| {
        lines[left + 1].text = "M639 BgAAAAAAAAA=".into();
    });
    check("No end of the object", &[MISSING, "Motion between the labels of two objects"], &|lines| {
        lines.drain(stop..left);
    });
    check("A path after the end", &[FOREIGN, LOST, OUTSIDE], &|lines| {
        lines[stop - 1..closed].rotate_left(1);
    });
    let start = find(left, "; start printing object");
    check("The next object without a label", &[OUTSIDE, LOST, MISSING], &|lines| {
        lines.drain(start..start + 2);
    });
    const AROUND: [&str; 2] = ["Unexpected line around the layers", "Missing lines around the layers"];
    check("Recovery on the way", &AROUND, &|lines| drop(lines.drain(closed..closed + 2)));
    let heats = find(left, "M104 S220");
    assert!(heats < start);
    check("The temperature of other layers", &["Nozzle target differs from planned temperature"], &|lines| drop(lines.remove(heats)));

    // The way itself, also in the plan.
    let altered = |change: &dyn Fn(&mut Vec<crate::Position>)| {
        let mut plan = print.plan();
        let policy = &mut plan.transfer_policy;
        let mut routes = (*print.get(&policy.routes)).clone();
        let way = routes.iter_mut().rfind(|t| t.gap.to[2] < t.gap.from[2]).unwrap();
        let first = way.wipe_count;
        let mut points = way.points[first..].to_vec();
        change(&mut points);
        way.points.splice(first.., points);
        policy.routes = Port::source("Altered way", Artifact::new(routes));
        print.errors(plan).iter().any(|error| error.starts_with("The nozzle does not rise above the print"))
    };
    assert!(!altered(&|_| {}));
    // It rises and lifts in a spiral, and goes on 0.8 mm above the print. The lift alone is enough.
    let lower = |points: &mut [crate::Position], by: i64| {
        let last = points.len() - 1;
        points[..last].iter_mut().for_each(|point| point[2] -= by);
    };
    assert!(!altered(&|points| lower(points, 400)));
    assert!(altered(&|points| lower(points, 401)));
    assert!(altered(&|points| lower(points, 1400)));
    // Across before it is above the print.
    assert!(altered(&|points| {
        let origin = points.len() - 3;
        let [x, y, _] = points[origin];
        points[..origin].iter_mut().for_each(|point| (point[0], point[1]) = (x, y));
    }));
}

/// Side by side, given where they start and how high they are.
fn boxes<const N: usize>(boxes: [[f32; 2]; N]) -> (mesh::Plate, [mesh::ObjectId; N]) {
    let mut plate = mesh::Plate::new([256.; 2]);
    let ids = boxes.map(|[_, height]| {
        plate.add("box", mesh::Mesh::cuboid([0.; 3], [12., 12., height])).unwrap()
    });
    // Another object moves those that are there.
    for (id, [x, _]) in std::iter::zip(ids, boxes) {
        plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[x.into(), 122.]);
    }
    (plate, ids)
}

/// Studio always pulls filament back on the way to the next object, however short it is.
#[test]
fn the_next_object_can_be_nearer_than_the_shortest_travel_with_retraction() {
    // The first has a single layer, so that both ends of the way are at the same height.
    let plate = boxes([[60., 0.2], [160., 1.]]).0;
    let edit = |p: &mut crate::Planning| {
        p.sequence = crate::Sequence::ByObject;
        p.machine.retraction.min_travel_um = 200_000;
    };
    let print = Print { edit, ..Print::of(plate, false) };
    assert_eq!(print.errors(print.plan()), [""; 0]);
}

/// Without a hop Studio rises to the highest layer so far, and sinks to that of the last object on the
/// way to the next. A higher object can be in between. Studio only looks at the distances of the
/// objects and prints such a plate, and so do we, with a note.
#[test]
fn the_way_to_the_next_object_can_lead_through_a_finished_one() {
    fn by_object(p: &mut crate::Planning) {
        p.sequence = crate::Sequence::ByObject;
        p.profile.clearance = crate::ToolheadClearance::STUDIO;
    }
    let (plate, [column, _, last]) = boxes([[122., 30.], [24., 1.4], [220., 1.4]]);
    let mut print = Print { edit: by_object, ..Print::of(plate, false) };
    let warnings = |print: &Print| {
        let validation = print.get(&print.plan().validation);
        validation.warnings.iter().map(|w| (w.object, w.kind)).collect::<Vec<_>>()
    };
    assert_eq!(warnings(&print), []);
    print.edit = |p| {
        by_object(p);
        p.hop.height_um = 0;
    };
    let good = lines(&print.get(&print.plan().gcode));
    let risen = good.iter().rposition(|line| line.text.starts_with("G1 Z30 ")).unwrap();
    assert!(good[risen + 1].text.starts_with("G1 X226 Y126 Z1.4 "), "{}", good[risen + 1].text);
    assert_eq!(warnings(&print), [(last, crate::WarningKind::Nozzle { obstacle: column })]);
}

/// The last paths of an object can round to points, on layers above all that it prints. The nozzle
/// leaves for the next object from there.
#[test]
fn a_finished_object_can_end_with_a_path_without_length() {
    const EDITS: [fn(&mut crate::Planning); 5] = [
        |_| {},
        |p| p.hop.below_um = Some(1000),
        |p| p.machine.retraction.on_layer_change = false,
        |p| p.hop.height_um = 0,
        |p| p.machine.retraction.distance_um = 0,
    ];
    fn edit<const EDIT: usize>(p: &mut crate::Planning) {
        p.sequence = crate::Sequence::ByObject;
        EDITS[EDIT](p);
    }
    // Each has a needle that is as thick as a line.
    let mut print = Print::pyramids(&[[0., 0.7, 6., 5.], [0., 2., 0.56, 0.54]]);
    let other = (*print.plate.objects()[0].mesh).clone();
    print.plate.add("other", other).unwrap();
    let ids: Vec<_> = print.plate.objects().iter().map(|object| object.id).collect();
    for (id, x) in ids.into_iter().zip([60., 170.]) {
        print.plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[x, 120.]);
    }
    for (i, edit) in [edit::<0>, edit::<1>, edit::<2>, edit::<3>, edit::<4>].into_iter().enumerate() {
        print.edit = edit;
        let good = lines(&print.get(&print.plan().gcode));
        let left = good.iter().position(|line| line.text.starts_with("; close powerlost recovery")).unwrap();
        let before = |start: &str| good[..left].iter().rposition(|line| line.text.starts_with(start)).unwrap();
        let prints = good[..left].iter().rposition(|line| line.text.starts_with("G1 X") && line.text.contains(" E"));
        assert!(prints.unwrap() < before("; CHANGE_LAYER"), "{i}");
        let mut errors = print.altered(&good);
        errors.retain(|error| error != "Approach does not clear the end of the purge procedure");
        assert_eq!(errors, [""; 0], "{i}");
    }
}

/// Studio goes to a path that rounds to a point and starts the next object from there.
#[test]
fn an_object_can_end_on_the_way_to_its_last_path() {
    let mut print = Print::pyramids(&[[0., 3.06, 0.56 * 3.06, 0.]]);
    let other = (*print.plate.objects()[0].mesh).clone();
    let other = print.plate.add("other", other).unwrap();
    print.plate.get_mut(other).unwrap().offset[0] += 12.;
    let good = lines(&print.get(&print.plan().gcode));
    // The label of the object goes on until the nozzle is on its way to the next one.
    let too_long = |print: &Print, good: &[Line], messages: &[&str]| {
        let starts = (0..good.len()).filter(|&i| good[i].text.starts_with("; start printing object"));
        let stops = starts.filter(|&i| good[i - 2].text.starts_with("; stop printing object"));
        for stop in stops.map(|start| start - 2) {
            let way = stop + good[stop..].iter().position(|line| line.text.starts_with("G1 X")).unwrap();
            let mut lines = good.to_vec();
            lines[stop..=way].rotate_left(4);
            assert_eq!(print.altered(&lines), messages, "from line {stop}");
        }
    };
    const FOREIGN: &str = "Label with motion for another object";
    assert_eq!(print.altered(&good), [""; 0]);
    too_long(&print, &good, &[FOREIGN]);

    print.edit = |p| p.machine.retraction.distance_um = 0;
    let good = lines(&print.get(&print.plan().gcode));
    let ends_with_travel = |line: usize| {
        let before = good[..line].iter().rev().find(|line| line.text.starts_with("G1 X"));
        before.is_some_and(|line| !line.text.contains(" E"))
    };
    let stops = (0..good.len()).filter(|&i| good[i].text.starts_with("; stop printing object"));
    assert!(stops.filter(|&i| ends_with_travel(i)).count() > 0);
    // Without retraction the nozzle does not rise on its way from the purge line either.
    const APPROACH: &str = "Approach does not clear the end of the purge procedure";
    assert_eq!(print.altered(&good), [APPROACH]);
    too_long(&print, &good, &[APPROACH, FOREIGN]);
}

/// Studio refuses an object with a first layer that is too thin for any path, also if others print
/// on the bed.
#[test]
fn the_checks_find_an_object_that_starts_in_the_air() {
    let foot = |depth: f32| {
        let mut foot = mesh::Mesh::cuboid([0.; 3], [10., depth, 1.5]);
        for [a, b, c] in mesh::Mesh::cuboid([0., 0., 1.5], [10., 8., 1.]).positions.as_chunks().0 {
            foot.push_triangle(*a, *b, *c);
        }
        foot
    };
    let errors = |depths: &[f32]| {
        let mut plate = mesh::Plate::new([256.; 2]);
        for (i, &depth) in depths.iter().enumerate() {
            let id = plate.add("foot", foot(depth)).unwrap();
            plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[100. + 20. * i as f64, 100.]);
        }
        let print = Print::of(plate, false);
        print.errors(print.plan())
    };
    let message = "An object has no paths on its first layer";
    assert_eq!(errors(&[0.2]), [message]);
    assert_eq!(errors(&[0.2, 3.]), [message]);
    assert_eq!(errors(&[3., 3.]), [""; 0]);
}

#[test]
fn the_checks_find_a_wrong_plan() {
    let print = Print::new();

    let mut plan = print.plan();
    let geometry = print.get(&plan.flow_geometry);
    let mut strands = (*geometry.1).clone();
    let one = strands.len() / 2;
    strands[one].mm3_per_mm *= 1.3;
    let changed = (geometry.0.clone(), Artifact::new(strands));
    plan.flow_geometry = Port::source("Altered strands", Artifact::new(changed));
    let errors = print.errors(plan);
    assert!(errors.iter().any(|e| e.contains("Material differs")), "{errors:?}");

    // Under pressure to the next layer.
    let mut plan = print.plan();
    let policy = &mut plan.transfer_policy;
    let (routes, decisions) = (print.get(&policy.routes), print.get(&policy.decisions));
    let mut decisions = (*decisions).clone();
    let gap = routes.iter().position(|t| t.gap.from[2] != t.gap.to[2]).unwrap();
    assert_eq!(std::mem::replace(&mut decisions[gap], RetractionDecision::Infill), RetractionDecision::Retract);
    policy.decisions = Port::source("Altered decisions", Artifact::new(decisions));
    let errors = print.errors(plan);
    assert!(errors.iter().any(|e| e.contains("Invalid retraction decision")), "{errors:?}");
}

/// Without a gap at the seam the last loops of a pyramid can round to a point. They print nothing,
/// but the nozzle goes there and leaves again as from any other path.
#[test]
fn the_checks_follow_the_nozzle_to_paths_without_length() {
    let pyramid = |x: f32, height: f32| [x, height, 0.56 * height, 0.];
    // Where the filament comes back and is pulled again without a line in between that needs it.
    let empty = |lines: &[Line]| -> Vec<usize> {
        let uses = |line: &Line| line.text.starts_with('G') && line.text.contains('E');
        let next = |i: usize| lines[i + 1..].iter().find(|line| uses(line));
        let stops = |i: &usize| {
            lines[*i].text == "G1 E.8 F1800" && next(*i).is_some_and(|line| line.text.starts_with("G1 E-"))
        };
        (0..lines.len()).filter(stops).collect()
    };
    let edits: [fn(&mut crate::Planning); 3] = [
        |_| {},
        |p| p.machine.retraction.min_travel_um = 0,
        |p| p.machine.retraction.min_travel_um = 30_000,
    ];
    // The first two end on the same layer, far apart or a short way from each other.
    for (apart, edit) in [12., 0.9].into_iter().flat_map(|apart| edits.map(|edit| (apart, edit))) {
        let mut print = Print::pyramids(&[pyramid(0., 3.06), pyramid(apart, 3.06), pyramid(24., 3.46)]);
        print.edit = edit;
        let good = lines(&print.get(&print.plan().gcode));
        assert!(!empty(&good).is_empty());
        assert_eq!(print.altered(&good), [""; 0]);
    }

    // Those of a needle are above each other, with nothing but a step up in between.
    let mut print = Print::pyramids(&[[0., 0.7, 6., 5.], [0., 2., 0.56, 0.54]]);
    print.edit = |p| p.hop.below_um = Some(1000);
    let good = lines(&print.get(&print.plan().gcode));
    let last = good.iter().rposition(|line| line.moves > 0).unwrap();
    assert_eq!(empty(&good).iter().filter(|&&stop| stop > last).count(), 4);
    assert_eq!(print.altered(&good), [""; 0]);

    let print = Print::pyramids(&[pyramid(0., 3.06), pyramid(12., 3.06), pyramid(24., 3.46)]);
    let good = lines(&print.get(&print.plan().gcode));
    let [_, way, end] = empty(&good)[..] else { panic!("other paths without length") };
    let last = good.iter().rposition(|line| line.moves > 0).unwrap();
    assert!(way < last && last < end);
    let find = |from: usize, start: &str| {
        from + good[from..].iter().position(|line| line.text.starts_with(start)).expect("no such line")
    };
    let altered = |change: &dyn Fn(&mut Vec<Line>)| {
        let mut lines = good.clone();
        change(&mut lines);
        print.altered(&lines)
    };
    let lower = |line: &mut Line, by: f64| line.text = with_word(&line.text, 'Z', |z| z - by);

    let lift = find(way, "G3 Z");
    let errors = altered(&|lines| lower(&mut lines[lift], 0.2));
    assert!(errors.iter().any(|e| e.contains("Transfer clearance differs")), "{errors:?}");

    const UNEXPECTED: &str = "Unexpected motion after the last path";
    const INCOMPLETE: &str = "Incomplete retraction or lift after the last path";
    let check = |what: &str, messages: &[&str], change: &dyn Fn(&mut Vec<Line>)| {
        assert_eq!(altered(change), messages, "{what}");
    };
    let to = find(last + 1, "G1 X139.945 Y126");
    check("Beside the bed", &[UNEXPECTED], &|lines| {
        lines[to].text = with_word(&lines[to].text, 'X', |x| x + 200.);
    });
    assert_eq!(good[end - 1].text, "G1 Z2.6");
    check("Into the print", &[INCOMPLETE, UNEXPECTED], &|lines| lower(&mut lines[end - 1], 0.4));
    check("Some of the filament", &[INCOMPLETE, UNEXPECTED], &|lines| {
        lines[end].text = "G1 E.5 F1800".into();
    });
    let pull = find(last, "G1 E-");
    check("Under pressure", &[INCOMPLETE, UNEXPECTED], &|lines| {
        lines.remove(end);
        lines.remove(pull);
    });
    let (pull, lift) = (find(end, "G1 E-"), find(end, "G3 Z"));
    check("No retraction in the end", &[INCOMPLETE, UNEXPECTED], &|lines| {
        lines.remove(pull);
    });
    check("Too low in the end", &[INCOMPLETE], &|lines| lower(&mut lines[lift], 0.2));
}

/// Nor does a path without length explain filament that comes back above the print.
#[test]
fn the_checks_find_filament_that_comes_back_before_the_descent() {
    let mut print = Print::new();
    print.edit = |p| p.machine.retraction.on_layer_change = false;
    let good = lines(&print.get(&print.plan().gcode));
    // Without a retraction at the first layer the nozzle does not rise from the purge line either.
    assert_eq!(print.altered(&good), ["Approach does not clear the end of the purge procedure"]);
    let descends = |pair: &[Line]| pair[0].text.starts_with("G1 Z") && pair[1].text == "G1 E.8 F1800";
    let early: Vec<_> = (0..good.len() - 1).filter(|&i| good[i].moves > 0 && descends(&good[i..])).collect();
    // Also where the nozzle goes on to the next layer.
    let height = |i: usize| good[i].text.strip_prefix("G1 Z").unwrap().parse::<f64>().unwrap();
    assert!(early.windows(2).any(|pair| height(pair[0]) < height(pair[1])));
    for i in early {
        let mut lines = good.clone();
        lines.swap(i, i + 1);
        let errors = print.altered(&lines);
        assert!(errors.iter().any(|e| e.contains("E during lifted travel")), "{i}: {errors:?}");
    }
}

/// Filament that is missing before a path, comes out on the way or is pulled too slowly, and a move
/// that is missing in the end.
#[test]
fn the_checks_find_wrong_filament_between_the_paths() {
    for plain in [false, true] {
        let print = Print { plain, ..Print::new() };
        let good = lines(&print.get(&print.plan().gcode));
        assert_eq!(print.altered(&good), [""; 0]);
        let find = |what: &dyn Fn(usize) -> bool| {
            let own = |&i: &usize| good[i].body && good[i].class == Class::Plain && what(i);
            (0..good.len()).rfind(own).expect("no such line")
        };
        let check = |what: &str, messages: &[&str], change: &dyn Fn(&mut Vec<Line>)| {
            let mut lines = good.clone();
            change(&mut lines);
            let errors = print.altered(&lines);
            assert!(messages.iter().all(|message| errors.iter().any(|e| e == message)), "{what} {errors:?}");
            errors.len()
        };
        let primes = |i: usize| good[i].text == "G1 E.8 F1800";
        let next = |i: usize| good[i..].iter().find(|line| line.moves > 0).map_or("", |line| &*line.text);
        // An arc stands for all commands of the plan up to its end, so that no other check finds it.
        let prime = find(&|i| primes(i) && next(i).starts_with("G3"));
        let found = check("No filament before an arc", &["Unbalanced transfer or missing endpoint"], &|lines| {
            lines.remove(prime);
        });
        assert_eq!(found, 1);
        let way = find(&|i| good[i].moves == 1 && good[i].text.starts_with("G1 X") && primes(i + 2));
        check("Filament on the way", &["Unexpected E during travel"], &|lines| {
            lines[way].text.push_str(" E.05");
        });
        let pull = find(&|i| good[i].text.starts_with("G1 E-"));
        let found = check("A slow retraction", &["Invalid stationary retraction feed or amount"], &|lines| {
            lines[pull].text = lines[pull].text.replace("F1800", "F600");
        });
        assert_eq!(found, 2);
        let last = find(&|i| good[i].moves > 0);
        check("No last move", &["Incomplete motion body"], &|lines| drop(lines.remove(last)));

        // A plan that pulls filament on every way, also on a short one, and may go along a wall.
        let edit: fn(&mut crate::Planning) = |p| p.machine.retraction.min_travel_um = 0;
        let mut plan = Print { edit, plain, ..Print::new() }.plan();
        plan.planning.machine.retraction = prints::x1_carbon().machine.retraction;
        const OTHERS: [&str; 2] =
            ["Invalid retraction decision for original gap", "No retraction on a long way beside a wall"];
        assert_eq!(print.errors(plan), OTHERS, "{plain}");
    }
}

/// A line of infill can round to a point as well. Studio does not pull the filament on the way to
/// infill, however long it is, but always does before a wall.
#[test]
fn the_checks_know_what_a_path_without_length_is() {
    let mut print = Print::of(prints::plate_with("rib", include_bytes!("../../tests/studio/rib.stl")), false);
    let grid = crate::SparsePattern::Grid;
    print.strength = crate::Strength { sparse_pattern: grid, infill_degrees: 45, ..print.strength };
    let mut lines = lines(&print.get(&print.plan().gcode));
    assert_eq!(print.altered(&lines), [""; 0]);

    let dot = lines.iter().position(|line| line.text == "G1 X137.28 Y119.928 E.00002").unwrap();
    let feature = lines[..dot].iter().rposition(|line| line.text.starts_with("; FEATURE: ")).unwrap();
    assert_eq!(lines[feature].text, "; FEATURE: Sparse infill");
    assert_eq!(lines[feature - 1].text, "G1 X137.28 Y119.928 F30000");
    lines[feature].text = "; FEATURE: Inner wall".into();
    assert_eq!(print.altered(&lines), ["Invalid retraction decision for original gap"]);
}

/// Parts whose walls lean out: straight ones by less than their width on each layer and by nearly
/// all of it, a round one by more, and a roof between two feet.
fn leaning() -> mesh::Plate {
    let mut mesh = mesh::Mesh::new();
    let cones = [(0., 4, 3., 3., 5.), (20., 4, 1.2, 2.5, 5.5), (40., 24, 1., 3., 6.)];
    for (x, sides, height, bottom, top) in cones {
        let corner = |i: usize, radius: f32, z| {
            let (y, dx) = (std::f32::consts::TAU * (i % sides) as f32 / sides as f32).sin_cos();
            [x + radius * dx, radius * y, z]
        };
        for i in 0..sides {
            let [a, b] = [i, i + 1].map(|i| corner(i, bottom, 0.));
            let [c, d] = [i + 1, i].map(|i| corner(i, top, height));
            mesh.push_triangle(b, a, [x, 0., 0.]);
            mesh.push_triangle(a, b, c);
            mesh.push_triangle(a, c, d);
            mesh.push_triangle(d, c, [x, 0., height]);
        }
    }
    let feet = [[[-3., 14., 0.], [3., 20., 1.]], [[13., 14., 0.], [19., 20., 1.]]];
    for [min, max] in feet.into_iter().chain([[[-3., 14., 1.], [19., 20., 2.]]]) {
        for [a, b, c] in mesh::Mesh::cuboid(min, max).positions.as_chunks().0 {
            mesh.push_triangle(*a, *b, *c);
        }
    }
    let mut plate = mesh::Plate::new([256.; 2]);
    plate.add("leaning", mesh).unwrap();
    plate
}

/// Whether the feeds are those of the plan is another question. Here a plan is made with some
/// settings and checked with others.
#[test]
fn the_checks_find_walls_that_print_too_fast_over_air() {
    use crate::Speed;
    const FAST: &str = "Overhang wall exceeds its feed limit";
    let print = Print::of(leaning(), false);
    let settings = prints::x1_carbon().machine.speed;
    let checked = |edit: fn(&mut crate::Planning)| {
        let print = Print { edit, plate: print.plate.clone(), ..Print::new() };
        let mut plan = print.plan();
        plan.planning.machine.speed = settings;
        print.errors(plan)
    };
    let flow = |plan: Plan| print.get(&plan.with_replay().replay.unwrap().flow);
    let good = flow(print.plan());
    assert!(good.overhang_walls > 50 && good.issues.is_empty(), "{:?}", good.issues);
    // Cooling slows them down, and small loops. That is no fault.
    let slower: [fn(&mut crate::Planning); 3] = [
        |_| {},
        |p| p.job.slowdown.min_layer_ms = 60_000,
        |p| {
            p.machine.speed.small_loop = crate::SpeedOrPercent::percent(5);
            p.machine.speed.small_loop_um = 20_000;
        },
    ];
    for edit in slower {
        assert_eq!(checked(edit), [""; 0]);
    }
    // Free ones, straight ones that land on both sides, and those that are partly on the layer below.
    let faster: [fn(&mut crate::Planning); 5] = [
        |p| p.machine.speed.overhang_wall_mm_s = Some(Speed::new(60)),
        |p| p.machine.speed.bridge_mm_s = Speed::new(60),
        |p| p.machine.speed.overhang_wall_mm_s = None,
        |p| p.machine.speed.overhang_bands_mm_s = [Speed::ZERO; 4],
        |p| p.machine.speed.overhang_bands_mm_s[1] = Speed::new(52),
    ];
    for (i, edit) in faster.into_iter().enumerate() {
        assert_eq!(checked(edit), [FAST], "{i}");
    }

    // Nor is it enough that the listing alone is wrong.
    let good = lines(&print.get(&print.plan().gcode));
    let feature = |name: &str| good.iter().position(|line| line.text == format!("; FEATURE: {name}")).unwrap();
    let feed = feature("Overhang wall");
    let feed = feed + good[feed..].iter().position(|line| line.text.starts_with("G1 F")).unwrap();
    assert_eq!(good[feed].text, "G1 F600");
    let mut lines = good.clone();
    lines[feed].text = "G1 F12000".into();
    let errors = print.altered(&lines);
    assert!(errors.iter().any(|e| e == FAST), "{errors:?}");
}

/// A bridge speed or bands of zero leave the speed to the filament, and without speeds for
/// overhangs only the bridge speed counts.
#[test]
fn the_checks_know_the_limits_over_air_from_the_settings() {
    use crate::{OwnSpeed, Speed};
    let edits: [fn(&mut crate::Planning); 6] = [
        |p| p.machine.speed.overhang_wall_mm_s = None,
        |p| p.machine.speed.bridge_mm_s = Speed::ZERO,
        |p| p.machine.speed.overhang_wall_mm_s = Some(Speed::ZERO),
        |p| p.machine.speed.inner_wall_mm_s = OwnSpeed::FlowLimit,
        // Faster than walls on the layer below.
        |p| p.machine.speed.overhang_bands_mm_s = [400, 350, 300, 250].map(Speed::new),
        |p| p.machine.speed.wall_mm_s = Speed::new(30),
    ];
    for edit in edits {
        let mut print = Print::of(leaning(), false);
        print.edit = edit;
        assert_eq!(print.errors(print.plan()), [""; 0]);
    }
}

/// A thread as thick as the nozzle reaches down to the bed from the second layer. Studio prints a
/// wall like that as fast as the first layer, whatever the speed over air is.
#[test]
fn the_checks_know_the_speed_of_bridges_that_touch_the_bed() {
    use crate::Speed;
    let print = |edit| {
        let mut plate = mesh::Plate::new([256.; 2]);
        plate.add("low table", prints::table_of(0.2, 0.4)).unwrap();
        Print { edit, ..Print::of(plate, false) }
    };
    let good: [fn(&mut crate::Planning); 3] = [
        |p| p.bridges.thick_external = true,
        |p| p.bridges.flow_permille = 2000,
        // These end above the bed.
        |_| {},
    ];
    for edit in good {
        let print = print(edit);
        assert_eq!(print.errors(print.plan()), [""; 0]);
    }
    let checked = |edit, first| {
        let mut plan = print(edit).plan();
        plan.planning.machine.speed.first_layer_mm_s = Some(Speed::new(first));
        print(edit).errors(plan)
    };
    for edit in &good[..2] {
        assert_eq!(checked(*edit, 49), ["Overhang wall exceeds its feed limit"]);
    }
    assert_eq!(checked(good[2], 49), [""; 0]);
}

/// A print with the volumes of its paths.
struct Extruded<'a> {
    print: &'a Print,
    lines: Vec<Line>,
    strands: Vec<Strand>,
    /// In millimetres, of each strand.
    lengths: Vec<f64>,
    /// The strands of each line.
    paths: Vec<Range<usize>>,
}

impl<'a> Extruded<'a> {
    fn new(print: &'a Print) -> Self {
        let plan = print.plan();
        let lines = lines(&print.get(&plan.gcode));
        let geometry = print.get(&plan.flow_geometry);
        let travels = |m: &crate::Move| m.kind == crate::MoveKind::Travel;
        let length = |(from, m): (crate::Position, &crate::Move)| {
            let [x, y] = [0, 1].map(|i| (m.to[i] - from[i]) as f64 / 1000.);
            x.hypot(y)
        };
        let lengths = geometry.0.segments().filter(|(_, m)| !travels(m)).map(length).collect();
        let (mut moves, mut end) = (geometry.0.moves.iter(), 0);
        let paths = lines.iter().map(|line| {
            let start = end;
            end += moves.by_ref().take(line.moves).filter(|m| !travels(m)).count();
            start..end
        });
        let paths = paths.collect();
        Self { print, lines, strands: (*geometry.1).clone(), lengths, paths }
    }

    /// A line or an arc as long as this or a little longer, which is no wall over air.
    fn find(&self, words: [&str; 2], millimetres: f64) -> usize {
        let fits = |line: &usize| {
            let paths = self.paths[*line].clone();
            let length: f64 = self.lengths[paths.clone()].iter().sum();
            let text = &self.lines[*line].text;
            words.iter().any(|word| text.starts_with(word))
                && (millimetres..1.5 * millimetres).contains(&length)
                && !self.strands[paths].iter().any(Strand::is_overhang)
        };
        (0..self.lines.len()).find(fits).expect("no such line")
    }

    fn straight(&self, millimetres: f64) -> usize {
        self.find(["G1 X"; 2], millimetres)
    }

    fn arc(&self, millimetres: f64) -> usize {
        self.find(["G2 X", "G3 X"], millimetres)
    }

    /// What Check flow says if a line has so many times its volume, and filament for so many times
    /// what it had.
    fn issues(&self, line: usize, volume: f64, filament: f64) -> Vec<String> {
        let mut plan = self.print.plan();
        let (mut strands, mut lines) = (self.strands.clone(), self.lines.clone());
        let area = std::f64::consts::PI * (1.75_f64 / 2.).powi(2);
        let paths = &mut strands[self.paths[line].clone()];
        let own: f64 = paths.iter().map(|strand| strand.volume_mm3).sum();
        paths.iter_mut().for_each(|strand| strand.volume_mm3 *= volume);
        let words = lines[line].text.split(' ').map(|word| match word.strip_prefix('E') {
            Some(_) => format!("E{:.5}", own * filament * 0.98 / area),
            None => word.to_owned(),
        });
        lines[line].text = words.collect::<Vec<_>>().join(" ");
        let geometry = self.print.get(&plan.flow_geometry);
        let changed = (geometry.0.clone(), Artifact::new(strands));
        plan.flow_geometry = Port::source("Altered strands", Artifact::new(changed));
        plan.gcode = Port::source("Altered listing", Artifact::new(listing(&lines)));
        let flow = self.print.get(&plan.with_replay().replay.unwrap().flow);
        assert!(flow.issues.iter().all(|issue| (issue.line, issue.count) == (line, 1)));
        flow.issues.iter().map(|issue| issue.message.clone()).collect()
    }
}

/// Studio's paths say how much they extrude, and the listing has it from them. Both can be wrong,
/// with and without the printer's procedures, and on short lines as well.
#[test]
fn the_checks_find_wrong_volumes() {
    const VOLUME: &str = "Volume differs from the length and cross-section of its path";
    const WRONG_E: &str = "Cumulative E differs from geometric bead volume";
    const FAST: [&str; 2] =
        ["Replayed extrusion exceeds E velocity limit", "Replayed move exceeds the volumetric flow limit"];
    for plain in [false, true] {
        let print = Print { plain, ..Print::new() };
        let all = Extruded::new(&print);
        let long = all.arc(4.);
        assert!(all.lines[long].moves > 1);
        for line in [all.straight(4.), long] {
            assert_eq!(all.issues(line, 1., 1.), [""; 0]);
            // A hundredth less, in the listing alike or not.
            assert_eq!(all.issues(line, 0.99, 0.99), [VOLUME]);
            assert_eq!(all.issues(line, 0.99, 1.), [VOLUME, WRONG_E]);
            assert_eq!(all.issues(line, 1., 0.99), [WRONG_E]);
            assert_eq!(all.issues(line, 1., 30.), [WRONG_E, FAST[0], FAST[1]]);
        }
        for line in [all.straight(0.2), all.straight(0.5), all.straight(1.), all.arc(0.5)] {
            assert_eq!(all.issues(line, 1., 1.), [""; 0]);
            for share in [0.5, 0.95, 1.05, 1.5] {
                assert_eq!(all.issues(line, share, share), [VOLUME], "{share} · {}", all.lines[line].text);
            }
        }
    }
}

/// The extruder has a limit of its own, which what is rounded on short lines does not hide.
#[test]
fn the_checks_find_filament_that_moves_too_fast() {
    const FAST: &str = "Replayed extrusion exceeds E velocity limit";
    let area = std::f64::consts::PI * (1.75_f64 / 2.).powi(2);
    for plain in [false, true] {
        let print = Print { plain, ..Print::new() };
        let all = Extruded::new(&print);
        let feed = |text: &str| text.split(' ').find_map(|word| word.strip_prefix('F')?.parse::<f64>().ok());
        // With so many millimetres of filament in a second.
        let audit = |line: usize, mm_s: f64| {
            let mut plan = print.plan();
            plan.planning.machine.speed.max_flow_milli = 1_000_000;
            let own = all.strands[all.paths[line].start].mm3_per_mm * 0.98;
            let before = all.lines[..=line].iter().rev().find_map(|line| feed(&line.text)).unwrap();
            let mut lines = all.lines.clone();
            let words = lines[line].text.split(' ').filter(|word| !word.starts_with('F'));
            lines[line].text = format!("{} F{:.0}", words.collect::<Vec<_>>().join(" "), mm_s * area / own * 60.);
            let after = Line { text: format!("G1 F{before}"), class: Class::Plain, moves: 0, body: true };
            lines.insert(line + 1, after);
            plan.gcode = Port::source("Altered listing", Artifact::new(listing(&lines)));
            print.get(&plan.with_replay().replay.unwrap().flow)
        };
        let short = all.straight(0.2);
        for line in [short, all.straight(5.)] {
            assert!(audit(line, 29.).issues.is_empty());
            let flow = audit(line, 30.1);
            let issues: Vec<_> = flow.issues.iter().map(|i| (i.line, i.count, &*i.message)).collect();
            assert_eq!(issues, [(line, 1, FAST)]);
            // The text alone does not prove it.
            let proven = flow.peak_encoded_flow_micros as f64 / 1e6 / area;
            assert_eq!(proven < 30., line == short, "{proven}");
        }
    }
}

/// `GCode::needs_retraction()`: the nozzle goes far under pressure only to a fill, not away from an
/// outer wall, and inside the part. A plan for which no way is far has all the others as well, and
/// Studio's own limit then has to find each of them.
#[test]
fn the_checks_find_long_ways_without_a_retraction() {
    const TO_WALL: &str = "Invalid retraction decision for original gap";
    const FROM_WALL: &str = "No retraction on a long way from an outer wall";
    const OUTSIDE: &str = "No retraction on a long way outside of the infill";
    const THROUGH: &str = "No retraction on a long way through a wall";
    const BESIDE: &str = "No retraction on a long way beside a wall";
    const NOT_SET: &str = "No retraction on a long way, against the settings";
    const LOST: &str = "Transfers do not fill the gaps of the plan";
    const UNKNOWN: &str = "No retraction on a long way to an unknown path";
    let messages = |issues: &[crate::replay::Issue]| {
        let mut all: Vec<_> = issues.iter().map(|issue| issue.message.clone()).collect();
        all.sort_unstable();
        all
    };
    let print = Print::new();
    let travel = |plan: Plan| print.get(&plan.with_replay().replay.unwrap().travel);
    let far = |strength| {
        let edit: fn(&mut crate::Planning) = |p| p.machine.retraction.min_travel_um = 60_000;
        let mut plan = Print { edit, strength, ..Print::new() }.plan();
        plan.planning.machine.retraction = prints::x1_carbon().machine.retraction;
        plan
    };
    // Exactly those without a retraction in the one plan and with one in the other.
    let find = |strength| {
        let good = travel(Print { strength, ..Print::new() }.plan());
        assert!(good.issues.is_empty(), "{:?}", good.issues);
        let bad = travel(far(strength));
        let count: usize = bad.issues.iter().map(|issue| issue.count).sum();
        assert_eq!(count, bad.direct - good.direct, "{:?}", bad.issues);
        (good, bad)
    };

    let (good, bad) = find(print.strength);
    assert!(good.direct > 5 && good.pairs > 50);
    let lines = lines(&print.get(&far(print.strength).gcode));
    let feature = |line: usize| {
        lines[..=line].iter().rev().find_map(|line| line.text.strip_prefix("; FEATURE: ")).unwrap()
    };
    for issue in &bad.issues {
        // What the nozzle comes from and goes to.
        let prints = |i: &usize| lines[*i].moves > 0 && lines[*i].text.contains(" E");
        let from = feature((0..issue.line).rev().find(prints).unwrap());
        let to = feature(issue.line);
        match issue.message.as_str() {
            TO_WALL => assert!(to.ends_with(" wall"), "{to}"),
            FROM_WALL => assert!(from == "Outer wall" && !to.ends_with(" wall"), "{from}, {to}"),
            _ => assert!(![from, to].iter().any(|f| f.ends_with(" wall")), "{from}, {to}"),
        }
    }
    assert_eq!(messages(&bad.issues), [TO_WALL, BESIDE, FROM_WALL, OUTSIDE, THROUGH]);

    // Nor if the plan does not say what its paths are.
    for known in [0, 10, 500] {
        let mut plan = far(print.strength);
        let geometry = print.get(&plan.flow_geometry);
        assert!(geometry.1.len() > known);
        let first = Artifact::new(geometry.1[..known].to_vec());
        plan.flow_geometry = Port::source("Missing strands", Artifact::new((geometry.0.clone(), first)));
        let found = messages(&travel(plan).issues);
        assert!([LOST, UNKNOWN].iter().all(|issue| found.iter().any(|e| e == issue)), "{found:?}");
    }

    // Without the setting, or without a sparse infill, none may.
    let mut plan = print.plan();
    plan.planning.reduce_infill_retraction = false;
    assert_eq!(print.errors(plan), [NOT_SET]);
    let (good, bad) = find(crate::Strength { density: crate::Density::NONE, ..print.strength });
    assert_eq!(good.direct, 0);
    assert_eq!(messages(&bad.issues), [TO_WALL, FROM_WALL, NOT_SET]);

    // Inside of another object is outside of its own.
    let several = Print::of(prints::plate_with_several(), false);
    let travel = |plan: Plan| several.get(&plan.with_replay().replay.unwrap().travel);
    let good = travel(several.plan());
    assert!(good.direct > 5 && good.issues.is_empty(), "{:?}", good.issues);
    let mut plan = several.plan();
    let mut places = (*several.get(&plan.placements)).clone();
    (places[0].xy, places[1].xy) = (places[1].xy, places[0].xy);
    plan.placements = Port::source("Swapped objects", Artifact::new(places));
    let bad = travel(plan);
    assert_eq!(messages(&bad.issues), [OUTSIDE]);
    assert!(bad.issues[0].count > 5);
}
