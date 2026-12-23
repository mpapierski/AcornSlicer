//! The labels of a plate with several objects. The printer skips what is inside the label of an
//! object that it leaves out, so that this has to be all that belongs to the object, and
//! nothing that the others need.
use super::{
    Blocks, Checks, Frame, Gcode, HookKind, Instruction, Issue, Parsed, Section, Severity, language,
    section,
};
use crate::native::{Ordered, Strokes};
use crate::{MoveKind, ObjectId, PrintPlan};
use clipper6::EPSILON;
use pipeline::{Artifact, Result, Stage};
use studio::labels::{Label, Objects};

#[derive(Hash)]
pub(super) struct Audit {
    /// In the order of the plate.
    pub objects: Vec<ObjectId>,
}

/// The labels that the listing has to have, and the layers with one for the picture.
fn expected(layers: &[Artifact<Ordered>]) -> Option<(Vec<Label>, Vec<usize>)> {
    let all = Objects::all(layers.first()?.strokes.len() as u32)?;
    let mut labels = vec![Label::Remaining(all)];
    // An object is left until its last layer, also before its first.
    let last_layer = |slot: usize| layers.iter().rposition(|layer| layer.strokes[slot].is_some());
    let last_layers: Vec<_> = (0..all.count as usize).map(last_layer).collect();
    let (mut started, mut left, mut last) = (Vec::new(), all, None);
    for (i, layer) in layers.iter().enumerate().filter(|(_, layer)| !layer.order.is_empty()) {
        started.push(i);
        labels.extend(last.take().map(Label::Stop));
        let now = all.only((0..all.count).filter(|&slot| last_layers[slot as usize] >= Some(i)));
        if std::mem::replace(&mut left, now) != now {
            labels.push(Label::Remaining(now));
        }
        let number = started.len() as u32;
        let printed = all.only(layer.order.iter().map(|&slot| slot as u32));
        labels.extend([Label::LayerStart(number, printed), Label::LayerStop(number, printed)]);
        for (slot, _) in layer.printed().filter(|(_, strokes)| !strokes.strokes.is_empty()) {
            let object = all.only([slot as u32]);
            labels.extend(last.replace(object).map(Label::Stop));
            labels.push(Label::Start(object));
        }
    }
    labels.extend(last.map(Label::Stop));
    labels.push(Label::Remaining(all.none()));
    Some((labels, started))
}

/// Whether Studio goes to the last path of an object without printing any of it.
fn ends_in_a_point(strokes: &Artifact<Strokes>) -> bool {
    let last = strokes.strokes.last().and_then(|stroke| stroke.paths.last());
    last.is_some_and(|path| path.polyline.lines().iter().all(|line| studio::unscale(line.length()) < EPSILON))
}

/// Whether a comment and the command after it are the label.
fn is_label(label: Label, comment: Option<&str>, command: Option<&Instruction>) -> bool {
    use language::Objects::{Remaining, Start, Stop};
    let objects = match label {
        Label::Remaining(o) => Remaining(o.bits),
        Label::Start(o) | Label::LayerStart(_, o) => Start(o.bits),
        Label::Stop(_) | Label::LayerStop(..) => Stop,
    };
    label.to_string().lines().next() == comment && command == Some(&Instruction::Objects(objects))
}

/// What a line does for an object.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    Travel,
    /// Only filament.
    Push,
    /// Also wipes.
    Pull,
    Print,
}

fn act(instruction: &Instruction, wipes: bool) -> Option<Act> {
    let (Instruction::Linear { motion, .. } | Instruction::Arc { motion, .. }) = instruction else {
        return None;
    };
    let across = motion.xyz[..2].iter().any(Option::is_some);
    match motion.e {
        Some(e) if e < 0. => Some(Act::Pull),
        _ if wipes => across.then_some(Act::Pull),
        Some(_) if across => Some(Act::Print),
        Some(_) => Some(Act::Push),
        None => across.then_some(Act::Travel),
    }
}

type Pair<A, B> = (Artifact<A>, Artifact<B>);
impl Stage for Audit {
    type Input = Pair<Pair<Gcode, Blocks<Parsed>>, Pair<PrintPlan, Vec<Artifact<Ordered>>>>;
    type Output = Vec<Issue>;
    const NAME: &'static str = "Check labels";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        "Every path, and the way to it, inside the label of its object".into()
    }
    fn run(&self, (listing, planned): &Self::Input) -> Result<Vec<Issue>> {
        let ((code, blocks), (print, layers)) = (&**listing, &**planned);
        if !code.diagnostics.is_empty() {
            return Ok(Vec::new());
        }
        let expected = expected(layers);
        let has_labels = expected.is_some();
        let (labels, started) = expected.unwrap_or_default();
        let mut out = Checks::default();
        let mut note = |line, message: &str| out.note(line, Severity::Error, message);
        let mut next = 0;
        let mut open = None;
        // What is first and last in the open label.
        let mut ends: Option<[Act; 2]> = None;
        // Nothing has moved since a label.
        let mut still = false;
        let (mut pictures, mut moves, mut wipes, mut line) = (0_usize, 0, false, 0);
        for block in blocks.iter() {
            let section = section(code, line);
            let mut lines = (line..).zip(&block.instructions);
            match section {
                Section::Frame(Frame::Label) => {
                    while let Some((at, _)) = lines.next() {
                        let command = lines.next().map(|(_, command)| command);
                        let is_here = |label: &Label| is_label(*label, code.line(at), command);
                        let mut label = labels.get(next);
                        if !label.is_some_and(is_here) && labels.get(next + 1).is_some_and(is_here) {
                            note(at, "Missing label of an object");
                            next += 1;
                            label = labels.get(next);
                        }
                        let Some(&label) = label else {
                            note(at, "Unexpected label of an object");
                            continue;
                        };
                        if !is_here(&label) {
                            note(at, "Label differs from the objects of the plate");
                        }
                        let ended = next > 0 && matches!(labels[next - 1], Label::Stop(_));
                        if ended && !still && matches!(label, Label::Start(_) | Label::Remaining(_)) {
                            note(at, "Motion between the labels of two objects");
                        }
                        // An object takes its filament first and gives it back last, unless its
                        // last path rounds to a point.
                        let to_a_point = || match (open, pictures.checked_sub(1)) {
                            (Some(Label::Start(o)), Some(picture)) => {
                                let strokes = &layers[started[picture]].strokes;
                                o.slots().any(|slot| strokes[slot as usize].as_ref().is_some_and(ends_in_a_point))
                            }
                            _ => false,
                        };
                        if let Some([first, last]) = ends.take()
                            && (first == Act::Pull
                                || matches!(last, Act::Push | Act::Travel) && !to_a_point())
                        {
                            note(at, "Label with motion for another object");
                        }
                        open = matches!(label, Label::Start(_) | Label::LayerStart(..)).then_some(label);
                        pictures += usize::from(matches!(label, Label::LayerStart(..)));
                        next += 1;
                        still = true;
                    }
                }
                Section::Hook(call) if has_labels => {
                    // The label of the last object goes on until the nozzle leaves it.
                    let fits = match call.kind {
                        HookKind::TimeLapse => matches!(open, Some(Label::LayerStart(..))),
                        HookKind::BeforeLayerChange => matches!(open, None | Some(Label::Start(_))),
                        _ => open.is_none(),
                    };
                    if !fits {
                        note(line, "Procedure with a wrong label");
                    }
                    still = false;
                }
                Section::Body | Section::Event(_) | Section::Frame(_) if has_labels => {
                    still &= section != Section::Frame(Frame::Fixed);
                    // The filament can move for the camera, and before the way to an object.
                    let loose = |still| next < labels.len()
                        && !(still && matches!(labels[next - 1], Label::Stop(_) | Label::Remaining(_)));
                    let own = match open {
                        Some(Label::Start(o)) => o.slots().next().map(|slot| self.objects[slot as usize]),
                        _ => None,
                    };
                    for (at, instruction) in lines {
                        if matches!(instruction, Instruction::Empty) {
                            match code.line(at) {
                                Some("; WIPE_START") => wipes = true,
                                Some("; WIPE_END") => wipes = false,
                                _ => {}
                            }
                        }
                        let Some(act) = act(instruction, wipes) else { continue };
                        let done = std::mem::replace(&mut moves, code.moves_until(at));
                        let paths = print.moves.get(done..moves).unwrap_or_default();
                        let layer = pictures.checked_sub(1).map(|picture| started[picture]);
                        let is_own = |object, at| Some(object) == own && Some(at) == layer;
                        if paths.iter().any(|m| m.kind != MoveKind::Travel && !is_own(m.object, m.layer.0)) {
                            note(at, "Path outside the label of its object");
                        }
                        if own.is_some() {
                            ends.get_or_insert([act; 2])[1] = act;
                        } else if matches!(act, Act::Travel | Act::Print) || !loose(still) {
                            note(at, "Motion outside the labels of objects");
                        }
                        still = false;
                    }
                }
                _ => {}
            }
            if section != Section::Frame(Frame::Label) {
                let is_objects = |i: &Instruction| matches!(i, Instruction::Objects(_));
                if let Some(i) = block.instructions.iter().position(is_objects) {
                    note(line + i, "Unexpected label of an object");
                }
            }
            line += block.instructions.len();
        }
        if next < labels.len() {
            note(line.saturating_sub(1), "Missing label of an object");
        }
        Ok(out.issues)
    }
    fn bytes(out: &Vec<Issue>) -> usize {
        out.capacity() * size_of::<Issue>()
    }
}
