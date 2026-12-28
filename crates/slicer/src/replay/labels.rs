//! The labels of a plate with several objects. The printer skips what is inside the label of an
//! object that it leaves out, so that this has to be all that belongs to the object, and
//! nothing that the others need. This also finds objects that start in the air.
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
    let mut layers = layers.iter().enumerate().filter(|(_, layer)| !layer.order.is_empty()).peekable();
    while let Some((i, layer)) = layers.next() {
        started.push(i);
        labels.extend(last.take().map(Label::Stop));
        let object = layer.step.object;
        let now = all.only((0..all.count).filter(|&slot| last_layers[slot as usize] >= Some(i)));
        if object.is_none() && std::mem::replace(&mut left, now) != now {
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
        // An object that is printed by itself is finished before the nozzle leaves it.
        if object.is_some() && layers.peek().is_none_or(|(_, next)| next.step.object != object) {
            labels.extend(last.take().map(Label::Stop));
            left = left.only((0..all.count).filter(|&slot| !layer.order.contains(&(slot as usize))));
            labels.push(Label::Remaining(left));
        }
    }
    labels.extend(last.map(Label::Stop));
    labels.push(Label::Remaining(all.none()));
    Some((labels, started))
}

/// To how many paths at the end of an object Studio goes without printing any of them.
fn points_at_end(strokes: &Artifact<Strokes>) -> usize {
    let paths = strokes.strokes.iter().rev().flat_map(|stroke| stroke.paths.iter().rev());
    let is_point = |path: &&studio::extrusion::Path| {
        path.polyline.lines().iter().all(|line| studio::unscale(line.length()) < EPSILON)
    };
    paths.take_while(is_point).count()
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

fn pulls(instruction: &Instruction) -> bool {
    let (Instruction::Linear { motion, .. } | Instruction::Arc { motion, .. }) = instruction else {
        return false;
    };
    motion.e.is_some_and(|e| e < 0.)
}

type Pair<A, B> = (Artifact<A>, Artifact<B>);
impl Stage for Audit {
    type Input = Pair<Pair<Gcode, Blocks<Parsed>>, Pair<PrintPlan, Vec<Artifact<Ordered>>>>;
    type Output = Vec<Issue>;
    const NAME: &'static str = "Check labels";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        "Every path, and the way to it, inside the label of its object. Each object starts with its \
         first layer".into()
    }
    fn run(&self, (listing, planned): &Self::Input) -> Result<Vec<Issue>> {
        let ((code, blocks), (print, layers)) = (&**listing, &**planned);
        if !code.diagnostics.is_empty() {
            return Ok(Vec::new());
        }
        let expected = expected(layers);
        let has_labels = expected.is_some();
        let (labels, started) = expected.unwrap_or_default();
        let one_by_one = layers.first().is_some_and(|layer| layer.step.object.is_some());
        let mut out = Checks::default();
        let mut note = |line, message: &str| out.note(line, Severity::Error, message);
        // `collect_layers_to_print()`: Studio refuses these.
        for slot in 0..self.objects.len() {
            let first = |has: &dyn Fn(&Ordered) -> bool| layers.iter().position(|layer| has(layer));
            let prints = first(&|layer| layer.order.contains(&slot));
            if prints.is_none() || prints != first(&|layer| layer.strokes[slot].is_some()) {
                note(0, "An object has no paths on its first layer");
            }
        }
        let mut next = 0;
        let mut open = None;
        // What is first and last in the open label.
        let mut ends: Option<[Act; 2]> = None;
        // How often the nozzle has gone somewhere since the last path of the open label, and whether
        // it goes there without its filament.
        let (mut ways, mut pulled) = (0_usize, false);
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
                        // last paths round to points, where it goes and no further.
                        let points = || match (open, pictures.checked_sub(1)) {
                            (Some(Label::Start(o)), Some(picture)) => {
                                let strokes = &layers[started[picture]].strokes;
                                let own = o.slots().filter_map(|slot| strokes[slot as usize].as_ref());
                                own.map(points_at_end).sum()
                            }
                            _ => 0,
                        };
                        let at_a_point = || !pulled && ways.max(1) <= points();
                        if let Some([first, last]) = ends.take()
                            && (first == Act::Pull
                                || matches!(last, Act::Push | Act::Travel) && !at_a_point())
                        {
                            note(at, "Label with motion for another object");
                        }
                        open = matches!(label, Label::Start(_) | Label::LayerStart(..)).then_some(label);
                        pictures += usize::from(matches!(label, Label::LayerStart(..)));
                        next += 1;
                        (still, ways) = (true, 0);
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
                    // The nozzle leaves a finished object without a label, for the next or for good.
                    let leaves = one_by_one && next > 1 && matches!(labels[next - 1], Label::Remaining(_));
                    let goes_on = leaves && matches!(labels.get(next), Some(Label::LayerStart(..)));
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
                        match act {
                            // A wipe can do without filament.
                            Act::Pull => pulled |= pulls(instruction),
                            Act::Travel => ways += usize::from(!pulled),
                            Act::Push => ways += usize::from(std::mem::take(&mut pulled)),
                            Act::Print => (ways, pulled) = (0, false),
                        }
                        let done = std::mem::replace(&mut moves, code.moves_until(at));
                        let paths = print.moves.get(done..moves).unwrap_or_default();
                        let layer = pictures.checked_sub(1).map(|picture| layers[started[picture]].step.layer);
                        let is_own = |object, at| Some(object) == own && Some(at) == layer;
                        if paths.iter().any(|m| m.kind != MoveKind::Travel && !is_own(m.object, m.layer)) {
                            note(at, "Path outside the label of its object");
                        }
                        if own.is_some() {
                            ends.get_or_insert([act; 2])[1] = act;
                        } else if act == Act::Pull && leaves || act == Act::Travel && goes_on {
                            // It takes its filament along.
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
