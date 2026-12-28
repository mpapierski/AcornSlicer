//! Optional, read-only verification of the bytes emitted by this plan.
//! Cache keys omit absolute line numbers. Diagnostics get their offsets only
//! when the checked blocks are assembled into a publication.
use crate::{
    Command, Curve, Dialect, FilamentMapping, Firmware, Frame, Gcode, Heater, JobAction, JobPhase, Plan,
    HopStrategy, Position, PrintJob, ProcedureLine, ProgressUpdate, Report, Speed,
    procedures::{Approach, HookKind, ScheduledCall},
};
pub use ::gcode::{self as language, Instruction, Mode, State, Step};
use pipeline::{Artifact, Fingerprint, Port, Result, Stage};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use ::studio::cooling::leaves_auxiliary_fan;

mod controller;
pub mod coverage;
pub use controller::{ControllerAudit, Observed as ControllerWords};
mod body;
mod flow;
mod frame;
mod inside;
mod labels;
mod transfers;
pub use transfers::TransferAudit;
mod x1c;
pub use flow::FlowAudit;
pub use x1c::{HookLines, VendorLine, X1cAudit, X1cRequirements};

const BLOCK: usize = 256;
/// The most filament that Studio may write for a line too short for its three decimals: 1.4 µm of
/// the thickest bead that a nozzle of 0.8 mm prints.
const STILL_NM: i64 = 400;
/// The largest radius of an arc too short for its decimals. The printer may turn once around
/// its centre, which has to stay on the line.
const STILL_RADIUS_NM: f64 = 200_000.;
type Blocks<T> = Vec<Artifact<T>>;

pub struct ReplayPlan {
    pub blocks: Port<Vec<BlockRange>>,
    pub parse: Port<Blocks<Parsed>>,
    pub replay: Port<Blocks<Replayed>>,
    pub flow: Port<FlowAudit>,
    pub travel: Option<Port<TransferAudit>>,
    pub controller_words: Option<Port<ControllerWords>>,
    pub hook_lines: Option<Port<HookLines>>,
    pub controller: Option<Port<ControllerAudit>>,
    pub x1c: Option<Port<X1cAudit>>,
    /// What is wrong with the labels of objects.
    pub labels: Option<Port<Vec<Issue>>>,
    pub check: Port<Checks>,
}

/// The target of a heater and whether the printer waited for it.
fn heating(state: &State, heater: Heater) -> (Option<f64>, bool) {
    match heater {
        Heater::Nozzle => (state.nozzle, state.nozzle_wait),
        Heater::Bed => (state.bed, state.bed_wait),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Body,
    Hook(ScheduledCall),
    Event(usize),
    Progress(usize),
    /// Around the layers.
    Frame(Frame),
    Header,
}

fn section(code: &Gcode, line: usize) -> Section {
    if let Some(p) = code.procedure_for_line(line) {
        Section::Hook(p.call)
    } else if let Some(i) = code.event_for_line(line) {
        Section::Event(i)
    } else if code.move_for_line(line).is_some() {
        Section::Body
    } else if let Some(i) = code.progress_for_line(line) {
        Section::Progress(i)
    } else if let Some(frame) = code.frame_for_line(line) {
        Section::Frame(frame)
    } else {
        Section::Header
    }
}

/// A range in the published listing. Keep a single copy of the large
/// motion text, even when several firmware variants are cached.
#[derive(Clone, Hash)]
pub struct BlockRange {
    pub bytes: std::ops::Range<usize>,
    digest: Fingerprint,
}

#[derive(Hash)]
struct Split;
impl Stage for Split {
    type Input = Gcode;
    type Output = Vec<BlockRange>;
    const NAME: &'static str = "Listing blocks";
    fn settings(&self) -> String {
        format!("Up to {BLOCK} lines per block")
    }
    fn bytes(out: &Self::Output) -> usize {
        out.capacity() * size_of::<BlockRange>()
    }
    fn run(&self, code: &Gcode) -> Result<Self::Output> {
        let mut result = Vec::new();
        let mut previous = Section::Header;
        let mut start = 0;
        let mut end = 0;
        let mut count = 0;
        let range = |bytes: std::ops::Range<usize>| {
            let text = &code.as_str()[bytes.clone()];
            BlockRange {
                digest: Fingerprint::of(&text),
                bytes,
            }
        };
        for (line, text) in code.as_str().split_inclusive('\n').enumerate() {
            let kind = section(code, line);
            if count == BLOCK || (count > 0 && kind != previous) {
                result.push(range(start..end));
                start = end;
                count = 0;
            }
            end += text.len();
            previous = kind;
            count += 1;
        }
        if count > 0 {
            result.push(range(start..end));
        }
        Ok(result)
    }
}

// This view lives only in the current evaluation. Parse outputs own their
// instructions and never pin a previous variant's entire G-code listing.
struct SourceBlock {
    code: Artifact<Gcode>,
    range: BlockRange,
}
impl Hash for SourceBlock {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // The digest is that of the lines, wherever they are in the listing.
        let Self { code: _, range: BlockRange { bytes: _, digest } } = self;
        digest.hash(state)
    }
}

pub struct Parsed {
    digest: Fingerprint,
    pub instructions: Vec<Instruction>,
}
impl Hash for Parsed {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // That of the lines that the instructions come from.
        let Self { digest, instructions: _ } = self;
        digest.hash(state)
    }
}

#[derive(Hash)]
struct Parse;
impl Stage for Parse {
    type Input = SourceBlock;
    type Output = Parsed;
    const NAME: &'static str = "Parse G-code";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        format!("Up to {BLOCK} lines · split at procedure and job boundaries")
    }
    fn run(&self, block: &SourceBlock) -> Result<Parsed> {
        let text = &block.code.as_str()[block.range.bytes.clone()];
        Ok(Parsed {
            digest: block.range.digest,
            instructions: text.lines().map(language::parse).collect(),
        })
    }
    fn bytes(out: &Parsed) -> usize {
        out.instructions.capacity() * size_of::<Instruction>()
            + out
                .instructions
                .iter()
                .map(|i| match i {
                    Instruction::Invalid(s) | Instruction::Unknown(s) => s.capacity(),
                    _ => 0,
                })
                .sum::<usize>()
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Severity {
    Error,
    Unknown,
}

#[derive(Clone, Debug, Hash)]
pub struct Issue {
    pub severity: Severity,
    /// First affected line, zero based.
    pub line: usize,
    pub message: String,
    pub count: usize,
}

#[derive(Default, Hash)]
pub struct Checks {
    pub checked_moves: usize,
    pub checked_commands: usize,
    pub checked_progress: usize,
    pub issues: Vec<Issue>,
    pub blocked: bool,
    starts: Vec<usize>,
}
impl Checks {
    pub fn errors(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .map(|i| i.count)
            .sum()
    }
    pub fn unknowns(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| i.severity == Severity::Unknown)
            .map(|i| i.count)
            .sum()
    }
    // M73 has no modal effect. Verify its exact bytes and location against
    // the planned update and the number of XYZ moves actually replayed.
    // Studio's times also count within the procedures around the moves.
    fn matches_progress(
        &self,
        code: &Gcode,
        line: usize,
        updates: &[ProgressUpdate],
        shutdown: bool,
        studio: bool,
    ) -> bool {
        let i = self.checked_progress;
        let Some(update) = updates.get(i) else {
            return false;
        };
        let expected = format!("M73 P{} R{}", update.percent, update.remaining_minutes);
        if update.before_move != self.checked_moves || code.line(line) != Some(expected.as_str()) {
            return false;
        }
        if i == 0 {
            return updates.len() >= 2
                && update.percent == 0
                // Studio rounds less than half a minute down.
                && (studio || update.remaining_minutes > 0)
                && code.as_str().lines().take(line).all(|s| s.starts_with(';'));
        }
        let prev = &updates[i - 1];
        if prev.before_move + usize::from(!studio) > update.before_move
            || prev.percent > update.percent
            || prev.remaining_minutes < update.remaining_minutes
            || (prev.percent, prev.remaining_minutes) == (update.percent, update.remaining_minutes)
        {
            return false;
        }
        if i + 1 == updates.len() {
            shutdown
                && line + 1 == code.line_count()
                && update.percent == 100
                && update.remaining_minutes == 0
        } else {
            update.percent < 100 && (studio || !shutdown && update.remaining_minutes > 0)
        }
    }

    fn note(&mut self, line: usize, severity: Severity, message: impl Into<String>) {
        let message = message.into();
        if let Some(old) = self
            .issues
            .iter_mut()
            .find(|i| i.severity == severity && i.message == message)
        {
            old.count += 1;
        } else {
            self.issues.push(Issue {
                line,
                severity,
                message,
                count: 1,
            });
        }
    }
}

// Quantize only at the emitter's precision for comparison. UI inspection
// replays at full precision from the nearest cached entry state.
#[derive(Clone, Copy, Hash)]
enum SampleKind {
    /// Does not move anything.
    Comment,
    Acceleration,
    /// Only sets the feed of the lines after it.
    Feed,
    Spatial,
    /// Has axis words, but the nozzle is already there.
    Still,
    /// Moves with `E0`: a step of a path whose filament has too many decimals for Studio.
    Faint,
    Filament,
    Arc {
        center_nm: [i64; 2],
        clockwise: bool,
    },
}
#[derive(Clone, Copy, Hash)]
struct Sample {
    kind: SampleKind,
    xyz_nm: Option<[i64; 3]>,
    delta_nm: Option<i64>,
    feed_milli: Option<i64>,
}
fn nm(mm: f64) -> i64 {
    (mm * 1e6).round() as i64
}
fn xyz(state: &State) -> Option<[i64; 3]> {
    let [Some(x), Some(y), Some(z)] = state.xyz else {
        return None;
    };
    Some([x, y, z].map(nm))
}
#[derive(Hash)]
pub struct Replayed {
    pub before: State,
    pub after: State,
    samples: Vec<Option<Sample>>,
    net_e: i64,
    setup: Setup,
    barrier: Option<Barrier>,
    notes: Vec<(usize, Severity, String)>,
}
impl Replayed {
    /// Whether nothing here moves the nozzle or the filament, or changes where the nozzle is.
    /// `ends` allows for lines too short for their decimals at the end of the last path.
    fn is_still(&self, ends: bool) -> bool {
        use SampleKind::{Acceleration, Comment, Feed, Still};
        let still = |s: &Sample| match s.kind {
            Comment | Acceleration | Feed => true,
            Still => ends && s.delta_nm.is_some_and(|e| (0..=STILL_NM).contains(&e)),
            _ => false,
        };
        self.samples.iter().flatten().all(still)
            && (self.before.xyz, self.before.offset) == (self.after.xyz, self.after.offset)
    }
}
#[derive(Default, Hash)]
struct Setup {
    metric: bool,
    absolute_xyz: bool,
    relative_e: bool,
}

#[derive(Hash, PartialEq, Eq)]
enum Barrier {
    Finish,
    DwellMicros(u64),
}
#[derive(Hash)]
struct Replay;
impl Stage for Replay {
    type Input = (Artifact<Parsed>, Artifact<State>);
    type Output = Replayed;
    const NAME: &'static str = "Replay";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Ordered blocks · modal state, motion, filament and targets".into()
    }
    fn run(&self, (block, initial): &Self::Input) -> Result<Replayed> {
        let mut state = **initial;
        let mut samples = Vec::with_capacity(block.instructions.len());
        let mut notes = Vec::new();
        let mut net_e = 0i64;
        let mut setup = Setup::default();
        for (i, instruction) in block.instructions.iter().enumerate() {
            let step = state.apply(instruction);
            if let Some(e) = step.delta_e {
                net_e = net_e.saturating_add(nm(e));
            }
            samples.push(match instruction {
                Instruction::Millimetres(true) => {
                    setup.metric = true;
                    None
                }
                Instruction::AbsoluteXyz(true) => {
                    setup.absolute_xyz = true;
                    None
                }
                Instruction::AbsoluteE(false) => {
                    setup.relative_e = true;
                    None
                }
                Instruction::Arc { .. } if step.distance.is_none() => {
                    notes.push((i, Severity::Unknown, "Arc length unavailable".into()));
                    None
                }
                Instruction::Arc { arc, motion } if arc.turns == 1 => {
                    let start = xyz(&step.before);
                    let center = arc.center_offset.map(nm);
                    let radius = (center[0] as f64).hypot(center[1] as f64);
                    let wide = radius > STILL_RADIUS_NM;
                    // Procedures have circles, too, but do not print them.
                    let still = start == xyz(&state)
                        && step.delta_e.is_some_and(|e| nm(e) <= STILL_NM)
                        && (!wide || motion.e.is_some());
                    if still && wide {
                        let circle = "The printer turns once around the centre of a tiny arc";
                        notes.push((i, Severity::Unknown, circle.into()));
                    }
                    start.map(|[x, y, _]| Sample {
                        kind: if still {
                            SampleKind::Still
                        } else {
                            SampleKind::Arc {
                                center_nm: [x + center[0], y + center[1]],
                                clockwise: arc.clockwise,
                            }
                        },
                        xyz_nm: xyz(&state),
                        delta_nm: step.delta_e.map(nm),
                        feed_milli: state.feed.map(|v| (v * 1000.).round() as i64),
                    })
                }
                Instruction::Empty
                | Instruction::Plane(17)
                | Instruction::Control(language::Control::SharedAcceleration(_)) => {
                    Some(Sample {
                        kind: if matches!(instruction, Instruction::Control(_)) {
                            SampleKind::Acceleration
                        } else {
                            SampleKind::Comment
                        },
                        xyz_nm: xyz(&state),
                        delta_nm: Some(0),
                        feed_milli: None,
                    })
                }
                Instruction::Linear { motion, .. } => Some(Sample {
                    kind: if motion.xyz.iter().any(Option::is_some) {
                        match xyz(&state) {
                            Some(at) if xyz(&step.before) == Some(at) => SampleKind::Still,
                            _ if motion.e.is_some() && step.delta_e.map(nm) == Some(0) => SampleKind::Faint,
                            _ => SampleKind::Spatial,
                        }
                    } else if motion.e.is_some() {
                        SampleKind::Filament
                    } else {
                        SampleKind::Feed
                    },
                    xyz_nm: xyz(&state),
                    delta_nm: step.delta_e.map(nm),
                    feed_milli: state.feed.map(|v| (v * 1000.).round() as i64),
                }),
                Instruction::Invalid(_) => {
                    notes.push((i, Severity::Error, "Malformed instruction".into()));
                    None
                }
                Instruction::Unknown(s) => {
                    let opcode = s
                        .split(';')
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .next()
                        .unwrap_or("?")
                        .chars()
                        .take(32)
                        .collect::<String>();
                    notes.push((
                        i,
                        Severity::Unknown,
                        format!("{opcode} · firmware effects unknown"),
                    ));
                    None
                }
                _ => None,
            });
        }
        Ok(Replayed {
            before: **initial,
            after: state,
            samples,
            net_e,
            setup,
            barrier: match block.instructions.as_slice() {
                [Instruction::Finish] => Some(Barrier::Finish),
                [Instruction::DwellMs(ms)] => Some(Barrier::DwellMicros((ms * 1000.).round() as u64)),
                _ => None,
            },
            notes,
        })
    }
    fn bytes(out: &Replayed) -> usize {
        size_of::<Replayed>()
            + out.samples.capacity() * size_of::<Option<Sample>>()
            + out.notes.capacity() * size_of::<(usize, Severity, String)>()
            + out.notes.iter().map(|n| n.2.capacity()).sum::<usize>()
    }
}

#[derive(Hash)]
struct Check {
    firmware: Firmware,
    max_flow_milli: u32,
    approach: Option<Approach>,
    has_acceleration: bool,
    /// The layers are Studio's, with its way to the first of them.
    studio: Option<StudioApproach>,
}

/// What Studio does before the first path, where the nozzle is still at zero, and after the last.
#[derive(Hash)]
struct StudioApproach {
    /// None if it does not lift.
    hop_um: Option<u32>,
    /// Whether `GCode::change_layer()` retracts and lifts before it leaves for the part.
    on_layer_change: bool,
    /// Whether it lifts straight up.
    straight: bool,
    /// Shorter travels do not retract.
    min_travel_um: u32,
    travel_mm_s: Speed,
    /// Whether it wipes, retracts or lifts at the end.
    departs: bool,
    /// Whether the printer looks at the first layer.
    scans: bool,
    /// Paths that start higher are not on the bed.
    first_um: u32,
}

/// The way to the first path. Studio writes other lines between those that move.
struct Arrival<'a> {
    event: usize,
    before: &'a State,
    after: &'a State,
    lines: Vec<(usize, &'a Option<Sample>)>,
    net_e: i64,
}

fn modes(checks: &mut Checks, line: usize, state: &State) {
    if !state.millimetres {
        checks.note(line, Severity::Error, "Expected millimetres (G21)")
    }
    if state.xyz_mode != Mode::Absolute {
        checks.note(line, Severity::Error, "Expected absolute XYZ (G90)")
    }
    if state.extrusion_mode() != Mode::Relative {
        checks.note(line, Severity::Error, "Expected relative extrusion (M83)")
    }
    if state.tool.is_some_and(|t| t != 0) {
        checks.note(
            line,
            Severity::Error,
            "Unexpected active tool in single-tool body",
        )
    }
}

fn hook_transition(out: &mut Checks, start: usize, before: &State, after: &State, net_e: i64) {
    if xyz(before) != xyz(after) || before.offset != after.offset || before.homed != after.homed {
        out.note(
            start,
            Severity::Error,
            "Layer hook changed position, homing or coordinate origin",
        );
    }
    if before.xyz_mode != after.xyz_mode
        || before.extrusion_mode() != after.extrusion_mode()
        || before.millimetres != after.millimetres
        || before.plane != after.plane
    {
        out.note(start, Severity::Error, "Layer hook changed motion modes");
    }
    if before.controller != after.controller {
        out.note(start, Severity::Error, "Layer hook changed motion limits");
    }
    if before.tool != after.tool {
        out.note(start, Severity::Error, "Layer hook changed active tool");
    }
    if net_e != 0 {
        out.note(
            start,
            Severity::Error,
            "Layer hook left unbalanced filament displacement",
        );
    }
}

impl Check {
    fn machine(&self, [x, y, z]: Position) -> [i64; 3] {
        let [u, v] = self.firmware.origin_um;
        let [a, b] = self.firmware.tool_offset_um;
        [(x + u - a) * 1000, (y + v - b) * 1000, z * 1000]
    }

    /// E with six decimals, which carries its rounding error to the next deposit, and the feed
    /// that keeps it within the flow limit.
    fn encoded(
        &self,
        start: Option<[i64; 3]>,
        end: [i64; 3],
        mut feed: f64,
        length_mm: f64,
        mapping: &FilamentMapping,
        residual: &mut f64,
    ) -> (i64, f64) {
        let exact = length_mm + *residual;
        let rounded = nm(exact);
        *residual = exact - rounded as f64 / 1e6;
        if let Some(start) = start
            && rounded > 0
        {
            let d = (0..3)
                .map(|i| (end[i].abs_diff(start[i]) / 1000) as f64)
                .map(|x| x * x)
                .sum::<f64>()
                .sqrt()
                / 1000.;
            let max_e = mapping.length_mm(f64::from(self.max_flow_milli) / 1000.);
            feed = feed.min(max_e * d / (rounded as f64 / 1e6));
        }
        (rounded, feed)
    }

    /// Whether Studio pulls the filament for the scan of the first layer on the way to the first
    /// path. If it prints nothing on the bed, all that comes before the second layer is there.
    fn scans_before(&self, to: Position) -> bool {
        self.studio.as_ref().is_some_and(|studio| studio.scans && to[2] > i64::from(studio.first_um))
    }

    // Check axis words as well as endpoints. A diagonal move straight to the
    // first path has the correct endpoint and net E but can drag the nozzle.
    fn check_approach(&self, out: &mut Checks, code: &Gcode, arrival: &Arrival<'_>, to: Position) {
        let Some(a) = self.approach else { return };
        let line = arrival.lines.first().map_or(0, |first| first.0);
        modes(out, line, arrival.before);
        let [x, y, z] = self.machine(to);
        let high = match &self.studio {
            Some(studio) => studio.hop_um.map(|um| 1000 * i64::from(um)),
            None => Some(z + 1000 * i64::from(a.lift_um)),
        };
        // Without a retraction at the layer change, Studio retracts for this travel if that is
        // long enough. Only a straight lift comes before it, at least to the path, and all of
        // them have the nozzle above the path once it is there.
        let late = self.studio.as_ref().filter(|studio| !studio.on_layer_change);
        let near = |studio: &StudioApproach| {
            (to[0] as f64).hypot(to[1] as f64) < f64::from(studio.min_travel_um)
        };
        let retracts = !late.is_some_and(near);
        let high = high.filter(|_| retracts);
        let (before, after) = match late {
            Some(studio) => {
                let lift = high.map(|high| high.max(z));
                (lift.filter(|_| studio.straight), high.filter(|&high| high > z))
            }
            None => (high, None),
        };
        if xyz(arrival.before).is_none() {
            out.note(
                line,
                Severity::Unknown,
                "Unknown position at the end of the purge procedure",
            );
        }
        if arrival.before.xyz[2].is_some_and(|v| before.is_none_or(|high| nm(v) >= high)) {
            out.note(
                line,
                Severity::Error,
                "Approach does not clear the end of the purge procedure",
            );
        }
        let retract = 1000 * i64::from(a.retract_um);
        // Studio leaves the limits of the axes to the printer.
        let [z_mm_s, xy_mm_s] = self.studio.as_ref().map_or([a.z_mm_s, a.xy_mm_s], |s| [s.travel_mm_s; 2]);
        let filament = |nm, mm_s, moves| {
            (retract != 0 && moves).then_some(([None; 3], Some(nm), Speed::new(mm_s)))
        };
        let scans = self.scans_before(to);
        let vertical = |z| ([None, None, Some(z)], None, z_mm_s);
        // Studio does not descend to where it is.
        let there = self.studio.is_some() && late.is_none() && before == Some(z);
        let down = (!there).then_some(z);
        let steps = [
            filament(-retract, a.retract_mm_s, scans),
            filament(retract, a.deretract_mm_s, scans),
            filament(-retract, a.retract_mm_s, retracts),
            before.map(vertical),
            Some(([Some(x), Some(y), None], None, xy_mm_s)),
            after.map(vertical),
            down.map(vertical),
            filament(retract, a.deretract_mm_s, retracts),
        ];
        let expected: Vec<_> = steps.into_iter().flatten().collect();
        if arrival.lines.len() != expected.len() || arrival.net_e != 0 {
            out.note(
                line,
                Severity::Error,
                "Incomplete or unbalanced X1 Carbon approach",
            );
        }
        for (i, &(axes, extrusion, speed)) in expected.iter().enumerate() {
            let step = arrival.lines.get(i).and_then(|&(at, sample)| {
                let parsed = code.line(at).map(language::parse);
                let Some(Instruction::Linear { motion, .. }) = parsed else { return None };
                Some((at, motion, sample.as_ref()?.feed_milli?))
            });
            let Some((at, motion, feed)) = step else {
                out.note(line + i, Severity::Error, "Missing approach motion");
                continue;
            };
            // Studio writes a feed only if it changes.
            if motion.xyz.map(|v| v.map(nm)) != axes
                || motion.e.map(nm) != extrusion
                || feed != (60_000. * speed.mm_s()).round() as i64
                || (motion.feed.is_none() && self.studio.is_none())
            {
                out.note(
                    at,
                    Severity::Error,
                    "Approach axes, feed or extrusion differ from plan",
                );
            }
        }
    }

    /// What the firmware makes of the speed of the part's fan.
    fn fan(&self, percent: u32) -> u8 {
        let percent = percent * 255;
        (if self.studio.is_some() { percent / 100 } else { (percent + 50) / 100 }) as u8
    }

    fn matches_event(&self, action: JobAction, block: &Replayed, mapping: &FilamentMapping) -> bool {
        let end = &block.after;
        match action {
            JobAction::Home => end.homed == [true; 3],
            JobAction::Temperature {
                heater,
                celsius,
                wait,
            } => {
                let (target, waited) = heating(end, heater);
                target == Some(f64::from(celsius)) && (!wait || waited)
            }
            // The way to the first path has several parts.
            JobAction::Position { .. } => true,
            JobAction::Park { to } => xyz(end) == Some(self.machine(to)),
            JobAction::Prime { hundredths_mm3 } => {
                block.net_e == nm(mapping.length_mm(f64::from(hundredths_mm3) / 100.))
            }
            JobAction::HeatersOff => {
                end.nozzle == Some(0.) && (!self.firmware.heated_bed || end.bed == Some(0.))
            }
            JobAction::Fan { percent } => {
                !self.firmware.part_fan || end.fans[0] == Some(self.fan(percent))
            }
            JobAction::AuxiliaryFan { percent } => end.fans[2] == Some((percent * 255 / 100) as u8),
            JobAction::MotorsOff => end.motors == Some(false),
            JobAction::Dwell { ms } => block.barrier == Some(Barrier::DwellMicros(u64::from(ms) * 1000)),
            JobAction::FinishMoves => block.barrier == Some(Barrier::Finish),
        }
    }
}

type Audits = (
    Artifact<(Artifact<(Artifact<FlowAudit>, Artifact<TransferAudit>)>, Artifact<Vec<Issue>>)>,
    Artifact<(Artifact<X1cAudit>, Artifact<ControllerAudit>)>,
);
type Expected = (
    Artifact<(
        Artifact<(Artifact<PrintJob>, Artifact<FilamentMapping>)>,
        Artifact<(Artifact<Vec<ProgressUpdate>>, Artifact<frame::Expected>)>,
    )>,
    Artifact<Audits>,
);
impl Stage for Check {
    type Input = (
        Artifact<(Artifact<Gcode>, Artifact<Blocks<Replayed>>)>,
        Artifact<Expected>,
    );
    type Output = Checks;
    const NAME: &'static str = "Check moves";
    const VERSION: u32 = 10;
    fn settings(&self) -> String {
        "Body positions, feed, filament, progress and lifecycle transitions".into()
    }
    fn run(&self, (listing, expected): &Self::Input) -> Result<Checks> {
        let (code, blocks) = &**listing;
        let (inputs, audits) = &**expected;
        let (commands, around) = &**inputs;
        let (progress, own_lines) = &**around;
        let (physical, vendor) = &**audits;
        let (material, labels) = &**physical;
        let (flow, travel) = &**material;
        let (x1c, controller) = &**vendor;
        let (job, mapping) = &**commands;
        let mut out = Checks {
            blocked: !code.diagnostics.is_empty(),
            issues: flow
                .issues
                .iter()
                .chain(&travel.issues)
                .chain(&**labels)
                .chain(&x1c.issues)
                .chain(&controller.issues)
                .cloned()
                .collect(),
            ..Default::default()
        };
        if out.blocked || job.body.steps.is_empty() {
            return Ok(out);
        }
        let mut expected_at = job.body.start.map(|p| self.machine(p));
        let mut targets = [None; 2];
        // Whether the heaters that change on the way to the first path were ready before that.
        let mut warmed = [None; 2];
        let mut events = job.events.iter().enumerate().peekable();
        let mut seen = vec![false; job.events.len()];
        let mut fan = None;
        let mut auxiliary = None;
        let mut hook_start = None;
        let mut arrival: Option<Arrival<'_>> = None;
        // The schedule of the calls has its own check.
        let calls = code.procedure_lines().map(|(_, p)| p.call);
        let changes: BTreeMap<_, _> = calls
            .filter(|call| call.kind == HookKind::LayerChange)
            .map(|call| (call.occurrence, call.before_move))
            .collect();
        // Layers whose procedures keep Studio from setting the auxiliary fan, and where each of
        // them begins.
        let keeps_fan = |&(at, source): &(usize, ProcedureLine)| {
            source.call.kind.is_of_layer() && code.line(at).is_some_and(leaves_auxiliary_fan)
        };
        let keeps_fan = code.procedure_lines().filter(|_| self.studio.is_some()).filter(keeps_fan);
        let keeps_fan: BTreeMap<_, _> = keeps_fan
            .filter_map(|(_, source)| changes.get_key_value(&source.call.occurrence))
            .collect();
        let stays = self.studio.as_ref().is_none_or(|studio| !studio.departs);
        let mut frame = frame::Lines::new(own_lines, &changes, stays);
        // Filament of lines without motion, which goes with the next command.
        let mut carried = 0;
        let mut positioned = false;
        let mut shutdown = false;
        let mut setup = Setup::default();
        let mut line = 0;
        let mut residual = 0.;
        let mut last_body = None;
        let terse = job.body.notation.is_terse();
        let mut curves = job.body.notation.curves.iter().peekable();
        for block in blocks.iter() {
            out.starts.push(line);
            for (relative, severity, msg) in &block.notes {
                out.note(line + relative, *severity, msg.clone());
            }
            let section = section(code, line);
            let state = &block.before;
            if let Section::Event(i) = section
                && out.checked_commands == 0
                && job.events[i].phase == JobPhase::Layer
                && let JobAction::Temperature { heater, .. } = job.events[i].action
            {
                let planned = job.events[..i].iter().rev().find_map(|event| match event.action {
                    JobAction::Temperature { heater: other, celsius, .. } if other == heater => {
                        Some(f64::from(celsius))
                    }
                    _ => None,
                });
                let (target, waited) = heating(state, heater);
                // The job says nothing of a cold bed.
                let cold = heater == Heater::Bed && planned.is_none_or(|celsius| celsius == 0.);
                warmed[usize::from(heater == Heater::Bed)]
                    .get_or_insert(cold || waited && planned.is_some() && target == planned);
            }
            if let Section::Hook(call) = section
                && call.kind.is_of_layer()
                && keeps_fan.contains_key(&call.occurrence)
            {
                // It stays as the procedures leave it.
                auxiliary = block.after.fans[2];
            }
            if let Section::Progress(i) = section {
                let studio = self.studio.is_some();
                if i != out.checked_progress
                    || !out.matches_progress(code, line, progress, shutdown, studio)
                {
                    out.note(
                        line,
                        Severity::Error,
                        "Unexpected X1C progress command or position",
                    );
                }
                out.checked_progress += 1;
            }
            if let Section::Hook(call) = section {
                frame.after(call);
            }
            match section {
                Section::Frame(kind @ (Frame::Fixed | Frame::Filament)) => {
                    let complete = out.checked_commands == job.body.steps.len();
                    for at in line..line + block.samples.len() {
                        let text = code.line(at).unwrap_or_default();
                        if !frame.accepts(kind, text, out.checked_moves, complete) {
                            out.note(at, Severity::Error, "Unexpected line around the layers");
                        }
                    }
                }
                // Check travel follows it line by line.
                Section::Frame(Frame::Departure) => {
                    if frame.departs() {
                        modes(&mut out, line, state);
                        if xyz(state) != expected_at || shutdown {
                            out.note(line, Severity::Error, "Position changed before the departure");
                        }
                        if out.checked_commands != job.body.steps.len() {
                            out.note(line, Severity::Error, "Departure before motion completed");
                        }
                    }
                    expected_at = xyz(&block.after);
                }
                _ => {}
            }
            let still = match section {
                Section::Header | Section::Progress(_) | Section::Frame(Frame::Fixed | Frame::Label) => true,
                Section::Event(i) => {
                    use JobAction::{Home, Park, Position, Prime};
                    !matches!(job.events[i].action, Home | Park { .. } | Position { .. } | Prime { .. })
                }
                _ => false,
            };
            let ends = section == Section::Header
                && self.studio.is_some()
                && out.checked_commands == job.body.steps.len();
            if still && !block.is_still(ends) {
                out.note(line, Severity::Error, "Motion that no command of the plan has");
            }
            // Do not mistake interpreter defaults for explicit body setup.
            if matches!(section, Section::Header | Section::Frame(Frame::Fixed)) {
                setup.metric |= block.setup.metric;
                setup.absolute_xyz |= block.setup.absolute_xyz;
                setup.relative_e |= block.setup.relative_e;
            }
            if let Section::Hook(call) = section
                && call.kind.is_of_layer()
            {
                // A long hook may temporarily change state across a block
                // boundary. Compare only once at the end of the invocation.
                let (start, before, net) = hook_start.get_or_insert((line, *state, 0i64));
                *net = net.saturating_add(block.net_e);
                if code
                    .procedure_for_line(line + block.samples.len())
                    .is_none_or(|p| p.call != call)
                {
                    hook_transition(&mut out, *start, before, &block.after, *net);
                    hook_start = None;
                }
            }
            if let Section::Event(i) = section {
                let event = &job.events[i];
                seen[i] = true;
                if event.before_move != out.checked_moves {
                    out.note(line, Severity::Error, "Job event out of place");
                }
                if let JobAction::Position { .. } = event.action {
                    let way = arrival.get_or_insert_with(|| Arrival {
                        event: i,
                        before: &block.before,
                        after: &block.after,
                        lines: Vec::new(),
                        net_e: 0,
                    });
                    if positioned || out.checked_commands != 0 || way.event != i {
                        out.note(line, Severity::Error, "Unexpected repeated positioning");
                    }
                    way.lines.extend((line..).zip(&block.samples));
                    way.after = &block.after;
                    way.net_e = way.net_e.saturating_add(block.net_e);
                } else if !self.matches_event(event.action, block, mapping) {
                    out.note(
                        line,
                        Severity::Error,
                        format!("Unexpected event result · {}", event.action.description()),
                    )
                }
            }
            // Studio's way there ends with the last line before the body.
            if let Some(way) = arrival.take_if(|_| self.studio.is_none() || section == Section::Body)
                && let JobAction::Position { to } = job.events[way.event].action
            {
                positioned = true;
                self.check_approach(&mut out, code, &way, to);
                if xyz(way.after) != Some(self.machine(to)) {
                    let at = way.lines.first().map_or(line, |first| first.0);
                    let action = job.events[way.event].action.description();
                    out.note(at, Severity::Error, format!("Unexpected event result · {action}"));
                }
            }
            let ending = match section {
                Section::Event(i) => job.events[i].phase == JobPhase::Shutdown,
                Section::Hook(call) => {
                    matches!(call.kind, HookKind::FilamentEnd | HookKind::MachineEnd)
                }
                _ => false,
            };
            if ending && !shutdown {
                shutdown = true;
                modes(&mut out, line, state);
                if xyz(state) != expected_at {
                    out.note(line, Severity::Error, "Position changed before shutdown")
                }
                if out.checked_commands != job.body.steps.len() {
                    out.note(line, Severity::Error, "Shutdown before motion completed")
                }
            }
            if section == Section::Body {
                if shutdown {
                    out.note(line, Severity::Error, "Motion after shutdown")
                }
                modes(&mut out, line, state);
                if xyz(state) != expected_at {
                    out.note(
                        line,
                        Severity::Error,
                        "Motion discontinuity · check preceding procedure and initial positioning",
                    )
                }
                // Studio pulls filament between the last move of a layer and its events.
                while let Some((i, event)) = events.next_if(|&(i, e)| {
                    e.before_move <= out.checked_moves
                        && e.phase != JobPhase::Shutdown
                        && (seen[i] || code.line_for_event(i).is_none())
                }) {
                    if let JobAction::Fan { percent } = event.action {
                        fan = Some(self.fan(percent));
                    }
                    if let JobAction::AuxiliaryFan { percent } = event.action {
                        let kept = keeps_fan.values().any(|&&at| at == event.before_move);
                        if kept && seen[i] {
                            out.note(line, Severity::Error, "Auxiliary fan set against the procedures");
                        }
                        auxiliary = if kept { state.fans[2] } else { Some((percent * 255 / 100) as u8) };
                    }
                    if let JobAction::Temperature { heater, celsius, .. } = event.action {
                        targets[usize::from(heater == Heater::Bed)] = Some(f64::from(celsius));
                    }
                }
                if out.checked_commands == 0 {
                    if !positioned {
                        out.note(line, Severity::Error, "Missing first-path positioning");
                    }
                    if !setup.absolute_xyz
                        || !setup.relative_e
                        || (self.firmware.dialect == Dialect::Marlin && !setup.metric)
                    {
                        out.note(line, Severity::Error, "Missing explicit body mode setup");
                    }
                    if !state.homed.iter().all(|v| *v) {
                        out.note(line, Severity::Error, "Missing startup homing (G28)");
                    }
                    let ready = |i: usize, now: bool| warmed[i].unwrap_or(now);
                    let bed = targets[1].is_some_and(|t| t > 0.);
                    if !ready(0, state.nozzle_wait) || (bed && !ready(1, state.bed_wait)) {
                        out.note(line, Severity::Error, "Missing startup temperature wait");
                    }
                }
                if self.firmware.part_fan && fan != state.fans[0] {
                    out.note(line, Severity::Error, "Part fan differs from planned speed")
                }
                if auxiliary.is_some() && auxiliary != state.fans[2] {
                    out.note(line, Severity::Error, "Auxiliary fan differs from planned speed")
                }
                if targets[0] != state.nozzle {
                    out.note(
                        line,
                        Severity::Error,
                        "Nozzle target differs from planned temperature",
                    )
                }
                if targets[1].is_some() && targets[1] != state.bed {
                    out.note(
                        line,
                        Severity::Error,
                        "Bed target differs from planned temperature",
                    )
                }
                for (offset, sample) in block.samples.iter().enumerate() {
                    let at = line + offset;
                    match sample.as_ref().map(|s| &s.kind) {
                        Some(SampleKind::Comment) => continue,
                        Some(SampleKind::Acceleration) if self.has_acceleration => continue,
                        Some(SampleKind::Feed) if terse => continue,
                        Some(SampleKind::Still) if self.studio.is_some() => {
                            let nm = sample.as_ref().and_then(|s| s.delta_nm).unwrap_or(i64::MAX);
                            if nm > STILL_NM {
                                out.note(at, Severity::Error, "Filament without motion");
                            }
                            // What a wipe pulls here belongs to the rest of it.
                            carried += nm.min(0);
                            continue;
                        }
                        _ => (),
                    }
                    last_body = Some(at);
                    // An arc covers all commands up to its end.
                    let arc = sample.as_ref().filter(|s| matches!(s.kind, SampleKind::Arc { .. }));
                    let (from, first) = (expected_at, out.checked_moves);
                    let mut expected = None;
                    let mut material = 0.;
                    while let Some(&command) = job.body.steps.get(out.checked_commands) {
                        out.checked_commands += 1;
                        // Only Studio pulls the filament before the printer's own lines.
                        if self.studio.is_none() {
                            frame.leave();
                        }
                        let filament = |sign: i64, nm: u64| sign * nm as i64;
                        let (delta, feed) = match command {
                            Command::Extrude {
                                to,
                                volume_mm3,
                                feed_mm_s,
                            } => {
                                frame.leave();
                                let end = self.machine(to);
                                let start = expected_at.replace(end);
                                out.checked_moves += 1;
                                material += mapping.length_mm(volume_mm3);
                                if terse {
                                    // Studio multiplies in another order, so halves go either way.
                                    let steps = material * 1e5;
                                    let halfway = |nm: &i64| {
                                        nm % 10 == 0 && (steps - *nm as f64 / 10.).abs() < 0.500_001
                                    };
                                    let spelled = sample.as_ref().and_then(|s| s.delta_nm);
                                    let spelled = spelled.map(|nm| nm + carried).filter(halfway);
                                    (spelled.unwrap_or(steps.round() as i64 * 10), feed_mm_s)
                                } else {
                                    self.encoded(start, end, feed_mm_s, material, mapping, &mut residual)
                                }
                            }
                            Command::Wipe {
                                to,
                                feed_mm_s,
                                distance_nm,
                            } => {
                                expected_at = Some(self.machine(to));
                                out.checked_moves += 1;
                                (filament(-1, distance_nm), feed_mm_s)
                            }
                            Command::Travel { to, feed_mm_s } => {
                                // A wipe without a retraction is one, too.
                                if self.approach.is_none_or(|a| a.retract_um > 0) {
                                    frame.leave();
                                }
                                expected_at = Some(self.machine(to));
                                out.checked_moves += 1;
                                (0, feed_mm_s)
                            }
                            Command::Retract {
                                distance_nm,
                                speed_mm_s,
                            } => (filament(-1, distance_nm), f64::from(speed_mm_s)),
                            Command::Prime {
                                distance_nm,
                                speed_mm_s,
                            } => {
                                frame.leave();
                                (filament(1, distance_nm), f64::from(speed_mm_s))
                            }
                        };
                        expected = Some((delta, feed));
                        if arc.is_none_or(|arc| arc.xyz_nm == expected_at) {
                            break;
                        }
                    }
                    let Some((delta, feed)) = expected else {
                        out.note(at, Severity::Error, "Extra body instruction");
                        continue;
                    };
                    let Some(actual) = sample else {
                        out.note(at, Severity::Error, "Expected a linear body command");
                        continue;
                    };
                    if actual.xyz_nm != expected_at {
                        out.note(at, Severity::Error, "XYZ differs from planned position")
                    }
                    if let SampleKind::Arc { center_nm, clockwise } = actual.kind {
                        let curve = curves.next_if(|curve| curve.moves == (first..out.checked_moves));
                        let same = |curve: &Curve, from: [i64; 3]| {
                            let near = |i: usize| (center_nm[i] - from[i] - curve.center_um[i] * 1000).abs() <= 1000;
                            curve.counterclockwise != clockwise && near(0) && near(1)
                        };
                        if !curve.zip(from).is_some_and(|(curve, from)| same(curve, from)) {
                            out.note(at, Severity::Error, "Arc differs from planned curve")
                        }
                    }
                    if actual.delta_nm.map(|nm| nm + std::mem::take(&mut carried)) != Some(delta) {
                        out.note(
                            at,
                            Severity::Error,
                            "Filament displacement differs from planned E",
                        )
                    }
                    let milli = feed * 60000.;
                    let as_planned = |feed: i64| {
                        if terse {
                            // Studio leaves out a feed in the same whole mm/min as the last.
                            feed / 1000 == milli.round() as i64 / 1000
                        } else {
                            feed == milli.floor() as i64
                        }
                    };
                    if !actual.feed_milli.is_some_and(as_planned) {
                        out.note(at, Severity::Error, "Feed differs from planned limit")
                    }
                }
            }
            line += block.samples.len();
        }
        let last = line.saturating_sub(1);
        if out.checked_progress != progress.len() {
            out.note(last, Severity::Error, "Incomplete X1C progress updates");
        }
        if out.checked_commands != job.body.steps.len() || carried != 0 {
            out.note(last, Severity::Error, "Incomplete motion body")
        }
        if !frame.is_complete() {
            out.note(last, Severity::Error, "Missing lines around the layers");
        }
        if !shutdown || last_body.is_none() {
            out.note(last, Severity::Error, "Missing body or shutdown transition")
        }
        if let Some(end) = blocks.last().map(|b| &b.after)
            && (end.nozzle != Some(0.) || end.bed.is_some_and(|t| t != 0.))
        {
            out.note(last, Severity::Error, "Heaters still targeted after shutdown");
        }
        out.issues
            .sort_by_key(|i| (i.severity == Severity::Unknown, i.line));
        Ok(out)
    }
    fn bytes(out: &Checks) -> usize {
        out.starts.capacity() * size_of::<usize>()
            + out.issues.capacity() * size_of::<Issue>()
            + out.issues.iter().map(|i| i.message.capacity()).sum::<usize>()
    }
}

impl Plan {
    /// Attach verification after choosing the final firmware listing.
    pub fn with_replay(mut self) -> Self {
        self.export = None;
        let firmware = self.planning.job.firmware;
        let dialect = if firmware.dialect == Dialect::Klipper {
            language::Dialect::Klipper
        } else {
            language::Dialect::Marlin
        };
        // Studio's own lines are only in the listing with the printer's procedures.
        let written = self.written.as_ref().filter(|_| self.composition.is_some());
        let blocks = self.gcode.then(Split);
        let parse = self
            .gcode
            .zip(&blocks)
            .derive("Block text", |(code, ranges)| {
                ranges
                    .iter()
                    .map(|range| {
                        Artifact::new(SourceBlock {
                            code: code.clone(),
                            range: range.clone(),
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .map_items(Parse);
        let replay = parse.scan_items(State::new(dialect), Replay, |block| block.after);
        let listing = self.gcode.zip(&replay);
        let resolution_um = self.planning.wall_resolution.max_deviation_um;
        let unrolled = listing.zip(&self.print).then(body::Unroll::new(resolution_um));
        self.reads.bind(&unrolled.node, [crate::OptionKey::WallResolution]);
        let body = unrolled
            .zip(&replay)
            .derive("Blocks of the body", |(unrolled, blocks)| body::Body::new(unrolled, blocks));
        let flow = self
            .flow_geometry
            .zip(&body)
            .zip(&self.overhangs)
            .then(flow::Audit::new(&self.planning, self.studio.is_some(), &self.branches));
        use crate::{OptionKey::*, Switch};
        let travel = self.transfer_policy.as_ref().map(|t| {
            let native = t.grounds.is_some();
            let starts = if native {
                self.flow_geometry.derive("Starts of strands", |(_, fits)| {
                    (**fits).as_ref().map_or_else(Vec::new, crate::fitted::Fits::starts)
                })
            } else {
                Port::source("Gaps of the plan", Artifact::default())
            };
            let grounds = t.grounds.clone().unwrap_or_else(|| {
                Port::source("No travel without retraction", Artifact::default())
            });
            let arrivals = self.written.as_ref().map_or_else(
                || Port::source("One object", Artifact::default()),
                |written| {
                    written.marks.derive("Ways to the next object", |marks| {
                        marks.iter().filter_map(|marks| marks.restart).collect::<Vec<_>>()
                    })
                },
            );
            let check = body
                .zip(&self.deposits)
                .zip(&t.decisions.zip(&t.routes))
                .zip(&starts.zip(&arrivals).zip(&self.placements.zip(&grounds)))
                .then(transfers::Audit::new(
                    &self.planning, native, self.branches.len(), written.map(|w| w.bed_um),
                ));
            let mut keys = vec![RetractDistance, RetractSpeed, DeretractSpeed, MinTravel, HopHeight];
            if self.planning.hop.height_um > 0 {
                keys.extend([HopAbove, HopBelow]);
            }
            if t.wipes.is_some() {
                keys.extend([WipeDistance, BeforeWipe]);
            }
            if native && self.planning.reduce_infill_retraction {
                keys.extend([InnerWidth, Infill]);
            }
            if written.is_some() {
                keys.extend([BedWidth, BedDepth, BuildHeight]);
            }
            self.reads.bind(&check.node, keys);
            if self.branches.len() > 1 {
                self.reads.switches(&check.node, &[crate::Switch::PrintSequence]);
            }
            check
        });
        let travel_check = travel.clone().unwrap_or_else(|| {
            Port::source(
                "No coordinated transfers",
                Artifact::new(TransferAudit::default()),
            )
        });
        let mut flow_inputs = vec![
            Diameter, Multiplier, MaxFlow, MaxX, MaxY, MaxZ, OverhangWallSpeed, RetractDistance,
            WipeDistance, BeforeWipe,
        ];
        let slowdown = self.planning.machine.speed.overhang_wall_mm_s.is_some();
        if slowdown || self.studio.is_some() {
            flow_inputs.push(BridgeSpeed);
        }
        if slowdown {
            flow_inputs.extend([
                WallSpeed,
                InnerWallSpeed,
                OverhangQuarter,
                OverhangHalf,
                OverhangThreeQuarters,
                OverhangFull,
            ]);
        }
        self.reads
            .deposition(&flow.node, self.planning.bridges, flow_inputs);
        if self.branches.iter().any(crate::Branch::is_native) {
            self.reads.also(&flow.node, &[BridgeFlow, ThickBridges, SolidWidth, InnerWidth]);
            let own = |branch: &crate::Branch| branch.overrides.planning(self.planning, true).bridges;
            if self.branches.iter().any(|branch| flow::Bridges::are_high(own(branch))) {
                self.reads.also(&flow.node, &[FirstLayerSpeed]);
            }
        }
        let words = self.gcode.zip(&parse).then(controller::Observe);
        let controller = controller::attach(&self, &words);
        if let Some(port) = &controller {
            self.reads
                .bind(&port.node, [MaxX, MaxY, MaxZ, AccelX, AccelY, AccelZ, ShortTravelAccel]);
        }
        let control_check = controller.clone().unwrap_or_else(|| {
            Port::source("No controller overlay", Artifact::new(ControllerAudit::default()))
        });
        let lines = self.gcode.then(x1c::Extract);
        let x1c = x1c::attach(&self, &lines);
        if let Some(port) = &x1c {
            self.reads.bind(&port.node, [FirstNozzle, FirstBed, BuildHeight]);
        }
        let audit = x1c
            .clone()
            .unwrap_or_else(|| Port::source("No X1C contract", Artifact::new(X1cAudit::default())));
        let labels = written.map(|written| {
            let objects = self.branches.iter().map(|branch| branch.id).collect();
            let listing = self.gcode.zip(&parse);
            listing.zip(&self.print.zip(&written.order)).then(labels::Audit { objects })
        });
        let label_check =
            labels.clone().unwrap_or_else(|| Port::source("No labels", Artifact::default()));
        let progress = self.composition.as_ref().map_or_else(
            || Port::source("No progress commands", Artifact::default()),
            |plan| plan.progress.clone(),
        );
        let own_lines = self.composition.as_ref().map_or_else(
            || Port::source("No printer commands", Artifact::default()),
            |plan| plan.commands.clone(),
        );
        let around = own_lines.zip(&self.runs).derive("Lines around the layers", |(lines, runs)| {
            let ends = runs.iter().map(|run| run.moves.end).collect();
            frame::Expected { lines: lines.clone(), ends }
        });
        let check = listing
            .zip(
                &self
                    .job
                    .zip(&self.filament.select("Linear E", |f| &f.mapping))
                    .zip(&progress.zip(&around))
                    .zip(&flow.zip(&travel_check).zip(&label_check).zip(&audit.zip(&control_check))),
            )
            .then(Check {
                studio: written.map(|_| {
                    let (hop, retraction) = (self.planning.hop.effective(), self.planning.machine.retraction);
                    let lifts = hop.lifts_at(0) && retraction.distance_um > 0;
                    let wipe = self.planning.wipe;
                    StudioApproach {
                        hop_um: lifts.then_some(hop.height_um),
                        on_layer_change: retraction.on_layer_change,
                        straight: hop.strategy == HopStrategy::Normal,
                        min_travel_um: retraction.min_travel_um,
                        travel_mm_s: self.planning.machine.speed.travel_mm_s,
                        departs: retraction.distance_um > 0 || wipe.enabled && wipe.distance_um > 0,
                        first_um: self.heights.first_um,
                        scans: self.planning.scans_first_layer(),
                    }
                }),
                firmware: firmware.of_paths(),
                max_flow_milli: self.planning.machine.speed.max_flow_milli,
                approach: self.composition.as_ref().map(|_| Approach::from(&self.planning)),
                has_acceleration: controller.is_some(),
            });
        // Without acceleration there are no limits to check.
        let mut keys = vec![MaxFlow, DefaultAccel];
        if written.is_some() {
            keys.extend([
                HopHeight, HopAbove, MinTravel, WipeDistance, TravelSpeed, RetractDistance, FirstLayerHeight,
            ]);
        }
        self.reads.bind(&check.node, keys);
        if self.composition.is_some() {
            self.reads.also(&check.node, &Approach::KEYS);
        }
        // What they read without a number.
        use Switch::{FirstLayerScan, InfillRetraction, LayerRetraction, LiftStrategy, Wipe};
        let lift: &[_] = if self.planning.hop.height_um > 0 { &[LiftStrategy] } else { &[] };
        self.reads.switches(&flow.node, &[Wipe]);
        if let Some(travel) = &travel {
            let own = match &self.studio {
                Some(_) => vec![LayerRetraction, InfillRetraction],
                None => [&[LayerRetraction, Wipe], lift].concat(),
            };
            self.reads.switches(&travel.node, &own);
        }
        if written.is_some() {
            let own = [&[LayerRetraction, Wipe, FirstLayerScan], lift].concat();
            self.reads.switches(&check.node, &own);
        }
        self.replay = Some(ReplayPlan {
            blocks,
            parse,
            replay,
            flow,
            travel,
            controller_words: controller.as_ref().map(|_| words),
            hook_lines: x1c.as_ref().map(|_| lines),
            controller,
            x1c,
            labels,
            check,
        });
        self
    }
}
impl Report {
    pub fn controller_words(&self) -> Option<&ControllerWords> {
        Some(
            self.run
                .output(self.plan.replay.as_ref()?.controller_words.as_ref()?)?,
        )
    }
    pub fn hook_lines(&self) -> Option<&HookLines> {
        Some(self.run.output(self.plan.replay.as_ref()?.hook_lines.as_ref()?)?)
    }
    pub fn controller_audit(&self) -> Option<&ControllerAudit> {
        Some(self.run.output(self.plan.replay.as_ref()?.controller.as_ref()?)?)
    }
    pub fn x1c_audit(&self) -> Option<&X1cAudit> {
        Some(self.run.output(self.plan.replay.as_ref()?.x1c.as_ref()?)?)
    }
    pub fn transfer_audit(&self) -> Option<&TransferAudit> {
        Some(self.run.output(self.plan.replay.as_ref()?.travel.as_ref()?)?)
    }
    pub fn flow_audit(&self) -> Option<&FlowAudit> {
        Some(self.run.output(&self.plan.replay.as_ref()?.flow)?)
    }
    pub fn checks(&self) -> Option<&Checks> {
        Some(self.run.output(&self.plan.replay.as_ref()?.check)?)
    }
    /// Retrieve the cached parsed instruction at a zero-based source line.
    pub fn instruction(&self, line: usize) -> Option<&Instruction> {
        let plan = self.plan.replay.as_ref()?;
        let (i, offset) = self.block_index(line)?;
        self.run.output(&plan.parse)?.get(i)?.instructions.get(offset)
    }

    fn block_index(&self, line: usize) -> Option<(usize, usize)> {
        let starts = &self.checks()?.starts;
        let i = starts.partition_point(|&start| start <= line).checked_sub(1)?;
        Some((i, line - starts[i]))
    }

    /// Reconstruct one line from a checkpoint, with at most BLOCK applications.
    pub fn line_state(&self, line: usize) -> Option<Step> {
        let plan = self.plan.replay.as_ref()?;
        let (i, offset) = self.block_index(line)?;
        let mut state = self.run.output(&plan.replay)?.get(i)?.before;
        let instructions = &self.run.output(&plan.parse)?.get(i)?.instructions;
        let (last, prior) = instructions.get(..=offset)?.split_last()?;
        for op in prior {
            state.apply(op);
        }
        Some(state.apply(last))
    }
}
