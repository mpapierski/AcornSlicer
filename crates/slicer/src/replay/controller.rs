//! Verify the emitted legacy Marlin limit preamble and modal acceleration
//! transitions. Advance the move index from parsed XYZ words independently
//! of the emitter's command, motion and E-only indices.
use super::{
    Blocks, Checks, Frame, Gcode, HookKind, Instruction, Issue, Parsed, Plan, Section, Severity,
    language::Control, nm, section,
};
use crate::{AccelerationPlan, AxisLimits, ControllerLimits};
use pipeline::{Artifact, Port, Result, Stage};

#[derive(Default, Hash)]
pub struct ControllerAudit {
    pub setup_commands: usize,
    pub transitions: usize,
    pub moves: usize,
    pub issues: Vec<Issue>,
}

/// A new acceleration between two paths or travels.
#[derive(Clone, Copy, Debug, Hash)]
struct Change {
    line: usize,
    /// How many moves come before it.
    moves: usize,
    mm_s2: u32,
    /// Which axes the next line has, if no other change comes first. An arc has all of them.
    next: Option<[bool; 3]>,
}

#[derive(Default, Hash)]
pub struct Observed {
    blocked: bool,
    setup: Vec<(usize, Control)>,
    startup: Vec<(usize, u32)>,
    approach: Vec<(usize, u32)>,
    changes: Vec<Change>,
    /// After the last path.
    departure: Vec<(usize, u32)>,
    unexpected: Vec<usize>,
    moves: usize,
    /// Lines with axis words that do not move the nozzle.
    still: Vec<usize>,
    first: Option<usize>,
    // Largest E-only feed commanded during transfer or model motion.
    e_feed: (u64, usize),
}

impl Observed {
    pub fn setup_count(&self) -> usize {
        self.setup.len()
    }
    pub fn change_count(&self) -> usize {
        self.changes.len()
    }
    pub fn unexpected_count(&self) -> usize {
        self.unexpected.len()
    }
}

#[derive(Hash)]
pub(super) struct Observe;
impl Stage for Observe {
    type Input = (Artifact<Gcode>, Artifact<Blocks<Parsed>>);
    type Output = Observed;
    const NAME: &'static str = "Control words";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Read controller limits, modal changes and E-only feeds".into()
    }
    fn run(&self, input: &Self::Input) -> Result<Observed> {
        Ok(observe(input))
    }
    fn bytes(o: &Observed) -> usize {
        o.setup.capacity() * size_of::<(usize, Control)>()
            + (o.startup.capacity() + o.approach.capacity() + o.departure.capacity())
                * size_of::<(usize, u32)>()
            + o.changes.capacity() * size_of::<Change>()
            + (o.unexpected.capacity() + o.still.capacity()) * size_of::<usize>()
    }
}

fn observe((code, blocks): &(Artifact<Gcode>, Artifact<Blocks<Parsed>>)) -> Observed {
    let mut result = Observed {
        blocked: !code.diagnostics.is_empty(),
        ..Default::default()
    };
    let mut base = 0;
    let mut started = false;
    let mut feed = None;
    // The body and the way to it have absolute positions.
    let mut at_nm = [None; 3];
    for block in blocks.iter() {
        let kind = section(code, base);
        started |= matches!(kind, Section::Hook(_));
        for (i, op) in block.instructions.iter().enumerate() {
            let at = base + i;
            let mut moved = false;
            if let Instruction::Linear { motion, .. } | Instruction::Arc { motion, .. } = op {
                feed = motion.feed.or(feed);
                if matches!(kind, Section::Body | Section::Event(_)) {
                    let to = std::array::from_fn(|i| motion.xyz[i].map(nm).or(at_nm[i]));
                    moved = std::mem::replace(&mut at_nm, to) != to;
                }
                let arc = matches!(op, Instruction::Arc { .. });
                let axes = motion.xyz.map(|word| arc || word.is_some());
                if let Some(last) = result.changes.last_mut().filter(|_| axes != [false; 3]) {
                    last.next.get_or_insert(axes);
                }
            }
            match op {
                Instruction::Control(c) => match (kind, *c) {
                    (Section::Header, _) if !started => result.setup.push((at, *c)),
                    (Section::Hook(call), Control::SharedAcceleration(s))
                        if call.kind == HookKind::MachineStart =>
                    {
                        result.startup.push((at, s))
                    }
                    (Section::Header, Control::SharedAcceleration(s)) => result.approach.push((at, s)),
                    (Section::Body, Control::SharedAcceleration(s)) => {
                        let moves = result.moves;
                        result.changes.push(Change { line: at, moves, mm_s2: s, next: None })
                    }
                    (Section::Frame(Frame::Departure), Control::SharedAcceleration(s)) => {
                        result.departure.push((at, s))
                    }
                    _ => result.unexpected.push(at),
                },
                Instruction::Linear { motion, .. }
                    if matches!(kind, Section::Body | Section::Event(_) | Section::Frame(_)) =>
                {
                    if motion.xyz.iter().any(Option::is_some) {
                        if kind == Section::Body && !moved {
                            result.still.push(at);
                        } else if kind == Section::Body {
                            result.moves += 1;
                            result.first.get_or_insert(at);
                        }
                    } else if motion.e.is_some() {
                        let feed = feed.map_or(u64::MAX, |v| (v * 1000.).round() as u64);
                        if feed > result.e_feed.0 {
                            result.e_feed = (feed, at);
                        }
                    }
                }
                Instruction::Arc { .. } if kind == Section::Body => {
                    // As many moves as the listing says; their shape is checked elsewhere.
                    let moves = code.moves_until(at);
                    if moved && moves == result.moves {
                        result.unexpected.push(at);
                    }
                    result.moves = moves;
                    result.first.get_or_insert(at);
                }
                Instruction::Invalid(s) | Instruction::Unknown(s) => {
                    let s = s.trim_start().as_bytes();
                    if s.len() >= 4
                        && s[0].eq_ignore_ascii_case(&b'M')
                        && matches!(&s[1..4], b"201" | b"203" | b"204" | b"205")
                        && s.get(4).is_none_or(|c| !c.is_ascii_digit() && *c != b'.')
                    {
                        result.unexpected.push(at);
                    }
                }
                _ => (),
            }
        }
        base += block.instructions.len();
    }
    result
}

#[derive(Hash)]
struct Audit {
    /// Studio leaves out a feed in the same whole mm/min as the last, and has lines that are
    /// too short for their decimals.
    native: bool,
    /// Of short travels, if Studio gives them another one.
    short_mm_s2: Option<u32>,
    axes: AxisLimits,
    controller: Option<ControllerLimits>,
}

impl Stage for Audit {
    type Input = (Artifact<Observed>, Artifact<AccelerationPlan>);
    type Output = ControllerAudit;
    const NAME: &'static str = "Check limits";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        "X1C · XYZE maxima, jerk, E-only feeds and per-move acceleration".into()
    }
    fn run(&self, (trace, plan): &Self::Input) -> Result<Self::Output> {
        use Control::*;
        let mut out = ControllerAudit::default();
        if trace.blocked || plan.mm_s2.is_empty() {
            return Ok(out);
        }
        let mut errors = Checks::default();
        let first = trace.first.unwrap_or(0);
        out.moves = trace.moves;
        out.setup_commands = trace.setup.len();
        out.transitions = trace.changes.len();
        if let Some(c) = self.controller {
            let [ax, ay, az] = self.axes.acceleration_mm_s2;
            let [vx, vy, vz] = self.axes.velocity_mm_s;
            let expected = [
                AxisAcceleration([ax, ay, az, c.e_acceleration_mm_s2]),
                AxisVelocity([vx, vy, vz, c.e_velocity_mm_s]),
                Acceleration {
                    print: c.print_mm_s2,
                    retract: c.retract_mm_s2,
                    travel: c.print_mm_s2,
                },
                JerkHundredths(c.jerk_hundredths),
            ];
            if let Some(i) =
                (0..4.max(trace.setup.len())).find(|&i| trace.setup.get(i).map(|p| &p.1) != expected.get(i))
            {
                errors.note(
                    trace.setup.get(i).map_or(first, |p| p.0),
                    Severity::Error,
                    "X1C machine limit preamble differs from profile",
                );
            }
            let slack = if self.native { 999 } else { 0 };
            if trace.e_feed.0 > u64::from(c.e_velocity_mm_s) * 60000 + slack {
                errors.note(
                    trace.e_feed.1,
                    Severity::Error,
                    "E-only feed exceeds machine maximum",
                );
            }
            for &(line, value) in trace.startup.iter().chain(&trace.approach) {
                if value > c.print_mm_s2 {
                    errors.note(
                        line,
                        Severity::Error,
                        "Startup acceleration exceeds machine maximum",
                    );
                }
            }
            let body = trace.changes.iter().map(|change| (change.line, change.mm_s2));
            for (line, value) in body.chain(trace.departure.iter().copied()) {
                if value > c.print_mm_s2 {
                    errors.note(line, Severity::Error, "Body acceleration exceeds machine maximum");
                }
            }
        } else {
            errors.note(
                first,
                Severity::Error,
                "X1C machine limit settings are incomplete",
            );
        }
        for &line in trace.still.iter().filter(|_| !self.native) {
            errors.note(line, Severity::Error, "Line without motion");
        }
        for &line in &trace.unexpected {
            errors.note(
                line,
                Severity::Error,
                "Unsupported or misplaced machine limit command",
            );
        }
        let approach = trace.approach.first().copied();
        if trace.approach.len() != 1 || approach.map(|p| p.1) != Some(plan.approach_mm_s2) {
            errors.note(
                approach.map_or(first, |p| p.0),
                Severity::Error,
                "Incorrect X1C approach acceleration",
            );
        }
        // Verify each run of equal acceleration against all spatial moves.
        // An omitted reset must be visible even when the previous hook used
        // exactly the same rate as the first move.
        let mut changes = trace.changes.iter().copied().peekable();
        // Studio also writes paths that round to a point.
        let prints = |from: usize, to: usize| {
            self.native && trace.still.iter().any(|line| (from..to).contains(line))
        };
        let mut current = approach;
        // Studio sets the acceleration of a short move after that of the lift or descent, but
        // writes it before them. So it takes the first for the active one, and may repeat the other.
        let mut swapped = false;
        // It also writes the first again if nothing else has set one since such a move, because
        // it has already set the other.
        let before_descent = |change: &Change, next: Option<&Change>| {
            self.native
                && change.next == Some([true, true, false])
                && next.is_some_and(|next| {
                    next.next == Some([false, false, true])
                        && next.moves <= change.moves + 1
                        && next.mm_s2 != change.mm_s2
                })
        };
        // The short move has no line at all if it ends in the micrometre where it starts.
        let after_short = |change: &Change, unused: u32| {
            self.native && change.next == Some([false, false, true]) && self.short_mm_s2 == Some(unused)
        };
        let mut last = None;
        let mut mismatch = None;
        for (i, &expected) in plan.mm_s2.iter().enumerate() {
            let mut changed = false;
            while let Some(change) = changes.next_if(|change| change.moves == i) {
                let Change { line, mm_s2: rate, .. } = change;
                let repeats = current.is_some_and(|p| p.1 == rate);
                let again = repeats && !before_descent(&change, changes.peek());
                let unused = changed
                    && current.is_some_and(|p| !after_short(&change, p.1) && !prints(p.0, line));
                if again && !swapped || unused {
                    errors.note(line, Severity::Error, "Redundant acceleration change");
                }
                swapped = self.native && !again && last.replace(i).is_some_and(|at| at + 1 >= i);
                current = Some((line, rate));
                changed = true;
            }
            let wrong = (current.map(|p| p.1) != Some(expected)).then_some((current, expected));
            if wrong.is_some() && mismatch != wrong {
                errors.note(
                    current.map_or(first, |p| p.0),
                    Severity::Error,
                    "Active acceleration differs from planned move",
                );
            }
            mismatch = wrong;
        }
        if let Some(change) = changes.next() {
            errors.note(change.line, Severity::Error, "Extra or misplaced acceleration change");
        }
        if trace.moves != plan.mm_s2.len() {
            errors.note(
                first,
                Severity::Error,
                "Acceleration schedule differs from parsed XYZ move count",
            );
        }
        out.issues = errors.issues;
        Ok(out)
    }
    fn bytes(out: &ControllerAudit) -> usize {
        out.issues.capacity() * size_of::<Issue>()
            + out.issues.iter().map(|e| e.message.capacity()).sum::<usize>()
    }
}

pub(super) fn attach(plan: &Plan, words: &Port<Observed>) -> Option<Port<ControllerAudit>> {
    plan.composition.as_ref()?;
    let rates = &plan.acceleration.as_ref()?.plan;
    let profile = plan.planning.profile;
    let limit = profile.controller.map_or(u32::MAX, |limits| limits.print_mm_s2);
    let short = plan.planning.acceleration.short_travel;
    Some(words.zip(rates).then(Audit {
        native: plan.studio.is_some(),
        short_mm_s2: (short > 0).then_some(short.min(limit)),
        axes: profile.axes,
        controller: profile.controller,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const XY: Option<[bool; 3]> = Some([true, true, false]);
    const Z: Option<[bool; 3]> = Some([false, false, true]);

    /// The first line with a change that the check calls redundant, and how many there are.
    fn redundant(native: bool, changes: &[(usize, u32, Option<[bool; 3]>)], rates: &[u32]) -> Option<(usize, usize)> {
        let changes = changes.iter().enumerate();
        let changes = changes.map(|(line, &(moves, mm_s2, next))| Change { line: line + 1, moves, mm_s2, next });
        let trace = Observed {
            approach: vec![(0, 6000)],
            changes: changes.collect(),
            moves: rates.len(),
            ..Default::default()
        };
        let plan = AccelerationPlan { approach_mm_s2: 6000, mm_s2: rates.to_vec() };
        let axes = AxisLimits { velocity_mm_s: [500; 3], acceleration_mm_s2: [20_000; 3] };
        let audit = Audit { native, short_mm_s2: Some(250), axes, controller: None };
        let issues = audit.run(&(Artifact::new(trace), Artifact::new(plan))).unwrap().issues;
        let redundant = issues.iter().find(|issue| issue.message.starts_with("Redundant"));
        redundant.map(|issue| (issue.line, issue.count))
    }

    /// After a loop that writes nothing, a short move sets its acceleration again if it changes
    /// the height, too.
    #[test]
    fn a_short_move_may_repeat_its_acceleration_before_a_descent_with_another_one() {
        let rates = [250, 250, 250, 10_000];
        let short = [(0, 250, XY), (2, 250, XY), (3, 10_000, Z)];
        assert_eq!(redundant(true, &short, &rates), None);
        // Studio takes the first of the two for the active one.
        let after = [&short[..], &[(4, 10_000, XY)]].concat();
        assert_eq!(redundant(true, &after, &[250, 250, 250, 10_000, 10_000]), None);

        assert_eq!(redundant(false, &short, &rates), Some((2, 1)));
        // Nothing else explains a repeated one.
        for next in [vec![], vec![(3, 10_000, XY)], vec![(3, 10_000, None)], vec![(4, 10_000, Z)]] {
            let changes = [&short[..2], &next].concat();
            assert_eq!(redundant(true, &changes, &rates), Some((2, 1)), "{next:?}");
        }
        let up = [(0, 250, XY), (2, 250, Z), (3, 10_000, Z)];
        assert_eq!(redundant(true, &up, &rates), Some((2, 1)));
        let same = [(0, 250, XY), (2, 250, XY), (3, 250, Z)];
        assert_eq!(redundant(true, &same, &[250; 4]), Some((2, 2)));
    }

    /// A wipe around a small loop can end where the next path starts.
    #[test]
    fn a_short_move_without_a_line_leaves_its_acceleration_before_a_descent() {
        let rates = [5000, 10_000, 5000];
        let left = |next| [(0, 5000, XY), (1, 250, None), (1, 10_000, next), (2, 5000, XY)];
        assert_eq!(redundant(true, &left(Z), &rates), None);
        assert_eq!(redundant(false, &left(Z), &rates), Some((3, 1)));
        for next in [XY, None, Some([true; 3])] {
            assert_eq!(redundant(true, &left(next), &rates), Some((3, 1)), "{next:?}");
        }
        // Only a short move has this one.
        let other = [(0, 5000, XY), (1, 300, None), (1, 10_000, Z), (2, 5000, XY)];
        assert_eq!(redundant(true, &other, &rates), Some((3, 1)));
    }
}
