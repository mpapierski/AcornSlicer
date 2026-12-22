//! Listings in Studio's order with one fault, which the checks have to find.
use super::*;
use crate::fitted::Fits;
use crate::replay::Severity;
use crate::{Plan, RetractionDecision, Slicer};
use pipeline::Port;
use std::sync::atomic::AtomicBool;

#[path = "../../tests/studio/prints.rs"]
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
}

impl Print {
    fn new() -> Self {
        let plate = prints::plate_with("joint", include_bytes!("../../tests/studio/joint.stl"));
        Self { engine: Slicer::default(), plate }
    }

    fn plan(&self) -> Plan {
        prints::plan_with_templates(&self.engine, &self.plate, prints::standard(), false)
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
    check("The other way around", "Arc differs from planned curve", &|lines| {
        let text = &mut lines[single].text;
        let other = if text.starts_with("G2") { "G3" } else { "G2" };
        text.replace_range(..2, other);
    });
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

    // The fixed lines of a layer change, in the middle of the layer.
    let fixed = find(above, &|line| line.text.starts_with("M976 S1"));
    assert_eq!(good[fixed + 1].text, "M400 P100");
    check("The camera's lines too late", "Unexpected line around the layers", &|lines| {
        let moved: Vec<_> = lines.drain(fixed..fixed + 2).collect();
        lines.splice(fixed + 30..fixed + 30, moved);
    });
}

#[test]
fn the_checks_find_a_wrong_plan() {
    let print = Print::new();

    let mut plan = print.plan();
    let geometry = print.get(&plan.flow_geometry);
    let Some(Fits::Exact(strands)) = &*geometry.1 else { panic!("no exact paths") };
    let mut strands = strands.clone();
    let one = strands.len() / 2;
    strands[one].mm3_per_mm *= 1.3;
    let changed = (geometry.0.clone(), Artifact::new(Some(Fits::Exact(strands))));
    plan.flow_geometry = Port::source("Altered strands", Artifact::new(changed));
    let errors = print.errors(plan);
    assert!(errors.iter().any(|e| e.contains("Material differs")), "{errors:?}");

    // Under pressure to the next layer.
    let mut plan = print.plan();
    let policy = plan.transfer_policy.as_mut().unwrap();
    let (routes, decisions) = (print.get(&policy.routes), print.get(&policy.decisions));
    let mut decisions = (*decisions).clone();
    let gap = routes.iter().position(|t| t.gap.from[2] != t.gap.to[2]).unwrap();
    assert_eq!(std::mem::replace(&mut decisions[gap], RetractionDecision::Infill), RetractionDecision::Retract);
    policy.decisions = Port::source("Altered decisions", Artifact::new(decisions));
    let errors = print.errors(plan);
    assert!(errors.iter().any(|e| e.contains("Invalid retraction decision")), "{errors:?}");
}
