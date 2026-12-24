//! Static checks on the emitted X1 Carbon 0.4 mm procedures. The conditions
//! below describe the supported preset's command structure. This is not a
//! simulation of undocumented firmware, calibration, sensors or the AMS.
use super::{Checks, Gcode, HookKind, Instruction, Issue, Mode, Plan, Severity, State, language, nm, xyz};
use crate::procedures::{ProbeArea, ScheduledCall};
use ::studio::cooling::leaves_auxiliary_fan;
use pipeline::{Artifact, Port, Result, Stage};

#[derive(Clone, Copy, Debug, Hash)]
pub struct X1cRequirements {
    pub textured_pei: bool,
}

#[derive(Default, Hash)]
pub struct X1cAudit {
    pub startup_cases: usize,
    pub shutdown_cases: usize,
    pub layers: usize,
    pub issues: Vec<Issue>,
}

#[derive(Hash)]
struct Audit {
    requirements: X1cRequirements,
    first_nozzle_c: u32,
    first_bed_c: u32,
    height_um: u32,
}

#[derive(Hash)]
struct Expected {
    probe: Option<ProbeArea>,
    /// Where the nozzle deposits the first layer.
    contact_um: Option<[[i64; 2]; 2]>,
    layers: usize,
    max_z_um: Option<i64>,
}

#[derive(Hash)]
struct Line {
    index: usize,
    call: ScheduledCall,
    text: String,
    invalid_ascii: bool,
}

/// The fixed procedure policy does not depend on absolute line numbers
/// or on per-layer notifications. The full audit still sees every line.
#[derive(Hash)]
pub struct VendorLine {
    pub kind: HookKind,
    /// The layer, for a hook that runs on each.
    pub occurrence: usize,
    pub text: String,
    pub invalid_ascii: bool,
}

#[derive(Hash)]
pub struct HookLines {
    all: Vec<Line>,
    pub fixed: Artifact<Vec<VendorLine>>,
}

impl HookLines {
    pub fn line_count(&self) -> usize {
        self.all.len()
    }
}

#[derive(Hash)]
pub(super) struct Extract;
impl Stage for Extract {
    type Input = Gcode;
    type Output = HookLines;
    const NAME: &'static str = "Hook lines";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        "Extract executable procedure lines and source positions".into()
    }
    fn run(&self, code: &Gcode) -> Result<Self::Output> {
        let all = commands(code);
        let fixed = all
            .iter()
            .filter(|l| l.call.kind != HookKind::LayerChange)
            .map(|l| VendorLine {
                kind: l.call.kind,
                occurrence: l.call.occurrence,
                text: l.text.clone(),
                invalid_ascii: l.invalid_ascii,
            })
            .collect();
        Ok(HookLines {
            all,
            fixed: Artifact::new(fixed),
        })
    }
    fn bytes(out: &Self::Output) -> usize {
        out.all.capacity() * size_of::<Line>()
            + out.all.iter().map(|l| l.text.capacity()).sum::<usize>()
            + out.fixed.capacity() * size_of::<VendorLine>()
            + out.fixed.iter().map(|l| l.text.capacity()).sum::<usize>()
    }
}

fn commands(code: &Gcode) -> Vec<Line> {
    code.procedure_lines()
        .filter_map(|(index, source)| {
            let line = code.line(index)?;
            // Studio's cooling also reads one comment, which changes what the program does.
            let kept = source.call.kind.is_of_layer() && leaves_auxiliary_fan(line);
            let raw = if kept { line } else { line.split(';').next()? };
            let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            (!text.is_empty()).then_some(Line {
                index,
                call: source.call,
                invalid_ascii: raw.bytes().any(|b| b != b'\t' && !(32..127).contains(&b)),
                text,
            })
        })
        .collect()
}

pub(super) fn attach(plan: &Plan, procedures: &Port<HookLines>) -> Option<Port<X1cAudit>> {
    plan.composition.as_ref()?;
    let p = plan.procedures.as_ref()?;
    let requirements = p.x1c?;
    let t = plan.planning.job.thermal;
    let expected = p.facts.derive("X1C boundaries", |f| Expected {
        probe: f.probe_area,
        contact_um: f.first_path_um,
        layers: f.runs.len(),
        max_z_um: f.max_z_um,
    });
    Some(procedures.zip(&expected).then(Audit {
        requirements,
        first_nozzle_c: t.first_nozzle_c,
        first_bed_c: t.first_bed_c,
        height_um: plan.planning.profile.build_height_um,
    }))
}

// A flag has one value throughout an invocation. Check both choices for
// calibration success even though that flag only matters inside calibration.
const LEVEL: u8 = 1;
const CALIBRATE: u8 = 2;
const SUCCESS: u8 = 4;
const CAPTURE: u8 = 8;

struct Op<'a> {
    line: &'a Line,
    when: Vec<(u8, bool)>,
    instruction: Instruction,
}

impl Op<'_> {
    fn active(&self, flags: u8) -> bool {
        self.when
            .iter()
            .all(|&(key, expected)| (flags & key != 0) == expected)
    }
}

fn program(lines: &[Line]) -> std::result::Result<Vec<Op<'_>>, (usize, &'static str)> {
    let mut ops = Vec::new();
    let mut scope = Vec::new();
    let mut pending = None;
    for line in lines {
        let code = line.text.as_str();
        let bad = |msg| (line.index, msg);
        if let Some(flag) = pending.take() {
            let yes = match code {
                "M622 J1" => true,
                "M622 J0" => false,
                _ => return Err(bad("Expected M622 after X1C condition")),
            };
            if scope.len() >= 2 {
                return Err(bad("Unsupported X1C condition nesting"));
            }
            scope.push((flag, yes));
            continue;
        }
        let start = line.call.kind == HookKind::MachineStart;
        match code {
            "M1002 judge_flag g29_before_print_flag" if start => pending = Some(LEVEL),
            "M1002 judge_flag extrude_cali_flag" if start => pending = Some(CALIBRATE),
            "M1002 judge_last_extrude_cali_success" if start => pending = Some(SUCCESS),
            "M1002 judge_flag timelapse_record_flag"
                if matches!(line.call.kind, HookKind::MachineEnd | HookKind::TimeLapse) =>
            {
                pending = Some(CAPTURE)
            }
            "M622.1 S1" => (),
            "M623" => {
                if scope.pop().is_none() {
                    return Err(bad("Unmatched X1C branch end"));
                }
            }
            s if s.starts_with("M1002 judge") || s.starts_with("M622") || s.starts_with("M623") => {
                return Err(bad("Unsupported X1C condition"));
            }
            _ => {
                let instruction = language::parse(code);
                if matches!(instruction, Instruction::Progress)
                    && line.call.kind != HookKind::LayerChange
                {
                    return Err(bad("Unexpected progress command in X1C procedure"));
                }
                ops.push(Op {
                    line,
                    when: scope.clone(),
                    instruction,
                });
            }
        }
    }
    if pending.is_some() || !scope.is_empty() {
        return Err((lines.last().unwrap().index, "Unclosed X1C condition"));
    }
    Ok(ops)
}

fn probe_matches(text: &str, area: ProbeArea) -> bool {
    let Some(rest) = text.strip_prefix("G29 A ") else {
        return false;
    };
    let mut words = rest.split_whitespace();
    let [x, y] = area.min.map(nm);
    let [u, v] = area.max.map(nm);
    let [width, depth] = area.size().map(nm);
    if x < 0 || y < 0 || x >= u || y >= v || u > 256_000_000 || v > 256_000_000 {
        return false;
    }
    for (key, target) in [('X', x), ('Y', y), ('I', width), ('J', depth)] {
        let Some(n) = words
            .next()
            .and_then(|s| s.strip_prefix(key)?.parse::<f64>().ok())
        else {
            return false;
        };
        // Six significant digits on a 256 mm bed can round by 0.0005 mm.
        if !n.is_finite() || n < 0. || (matches!(key, 'I' | 'J') && n == 0.) || nm(n).abs_diff(target) > 500
        {
            return false;
        }
    }
    words.next().is_none()
}

/// Studio's rectangle does not come from the paths, so check that it reaches all of them.
/// The edge of the outermost bead can stick out, because a line is wider than its spacing.
/// A path is rounded to a micrometre at each end.
fn covers(area: ProbeArea, [min, max]: [[i64; 2]; 2]) -> bool {
    let [low, high] = [area.min, area.max].map(|p| p.map(nm));
    (0..2).all(|i| low[i] - 1000 <= min[i] * 1000 && max[i] * 1000 <= high[i] + 1000)
}

type Problem = (usize, &'static str);

impl Audit {
    fn startup(&self, ops: &[Op<'_>], flags: u8, probe: ProbeArea) -> std::result::Result<(), Problem> {
        let mut state = State::default();
        let (mut leveled, mut homed) = (0, false);
        let mut trim = vec![];
        let mut endstop_saved = false;
        let mut overrides = [false; 2];
        let mut last = 0;
        for op in ops.iter().filter(|o| o.active(flags)) {
            last = op.line.index;
            let text = op.line.text.as_str();
            match text {
                "M220 S100" => overrides[0] = true,
                "M221 S100" => overrides[1] = true,
                "M221 S" if !endstop_saved => endstop_saved = true,
                "M221 R" if endstop_saved => endstop_saved = false,
                "M221 Z0" if endstop_saved => (),
                "M221 X0 Y0 Z0" => (),
                s if s.starts_with("M220") || s.starts_with("M221") => {
                    return Err((last, "Unexpected X1C speed or flow override"));
                }
                s if s.starts_with("G29.1") => trim.push(s),
                s if s.starts_with("G29 ") || s == "G29" => {
                    if !probe_matches(s, probe) {
                        return Err((
                            last,
                            "X1C leveling rectangle differs from model and first-layer bounds",
                        ));
                    }
                    leveled += 1;
                }
                _ => (),
            }
            if matches!(op.instruction, Instruction::Home([true, true, true])) {
                homed = true;
            }
            state.apply(&op.instruction);
        }
        if leveled != usize::from(flags & LEVEL != 0) || (flags & LEVEL == 0 && !homed) {
            return Err((last, "Missing X1C leveling or full homing alternative"));
        }
        let expected = if self.requirements.textured_pei {
            &["G29.1 Z0", "G29.1 Z-0.04"][..]
        } else {
            &["G29.1 Z0"][..]
        };
        if trim != expected {
            return Err((last, "X1C Z trim sequence differs from selected surface"));
        }
        if endstop_saved {
            return Err((last, "Unbalanced X1C soft endstop save and restore"));
        }
        if !overrides.into_iter().all(|v| v) {
            return Err((last, "Missing X1C speed or flow reset"));
        }
        if state.bed != Some(self.first_bed_c.into())
            || state.nozzle != Some(self.first_nozzle_c.into())
            || !state.nozzle_wait
            || !state.bed_wait
        {
            return Err((last, "X1C startup branch lacks planned temperature waits"));
        }
        if !state.millimetres
            || state.xyz_mode != Mode::Absolute
            || state.extrusion_mode() != Mode::Relative
            || xyz(&state) != Some([239_000_000, 12_000_000, 200_000])
            || state.tool != Some(0)
            || state.offset != [Some(0.); 3]
        {
            return Err((last, "X1C startup branch changed the purge handoff"));
        }
        Ok(())
    }

    fn shutdown(&self, ops: &[Op<'_>], flags: u8, top_um: i64) -> std::result::Result<(), Problem> {
        let mut state = State {
            e_mode: Mode::Relative,
            ..State::default()
        };
        let mut last = 0;
        let mut parked = false;
        // Bambu Lab's template lifts by half a millimetre from any height that can be printed.
        let highest = 1000 * i64::from(self.height_um) + 500_000;
        let mut capture_end = 0;
        for op in ops.iter().filter(|o| o.active(flags)) {
            last = op.line.index;
            state.apply(&op.instruction);
            if op.line.text == "M991 S0 P-1" {
                capture_end += 1;
            }
            match op.instruction {
                Instruction::Linear { motion, .. } if motion.xyz.iter().any(Option::is_some) => {
                    let xy = motion.xyz[..2].iter().any(Option::is_some);
                    // Beside the part, the nozzle may go down below its top.
                    let lowest = if parked && !xy { 0 } else { top_um * 1000 };
                    if !state.millimetres
                        || state.xyz_mode != Mode::Absolute
                        || state.xyz[2].is_none_or(|z| nm(z) <= lowest || nm(z) > highest)
                        || (!parked && xy && motion.xyz[2].is_some())
                    {
                        return Err((
                            last,
                            "X1C shutdown must lift clear before parking and stay within Z travel",
                        ));
                    }
                    parked |= xy;
                }
                Instruction::Arc { .. }
                | Instruction::Home(_)
                | Instruction::SetPosition {
                    xyz: [Some(_), _, _] | [_, Some(_), _] | [_, _, Some(_)],
                    ..
                } => return Err((last, "Unsupported X1C parking motion or axis reset")),
                _ => (),
            }
        }
        if !parked
            || state.nozzle != Some(0.)
            || state.bed != Some(0.)
            || [0, 2, 3].iter().any(|&i| state.fans[i] != Some(0))
        {
            return Err((last, "X1C shutdown branch lacks park, fan or heater shutdown"));
        }
        if capture_end != usize::from(flags & CAPTURE != 0) {
            return Err((last, "X1C capture end must be conditional"));
        }
        Ok(())
    }
}

impl Stage for Audit {
    type Input = (Artifact<HookLines>, Artifact<Expected>);
    type Output = X1cAudit;
    const NAME: &'static str = "Check X1C";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        format!(
            "0.4 mm · {} · startup, notifications and parking",
            if self.requirements.textured_pei {
                "Textured PEI"
            } else {
                "standard trim"
            }
        )
    }
    fn run(&self, (commands, expected): &Self::Input) -> Result<Self::Output> {
        let mut audit = X1cAudit::default();
        let (Some(probe), Some(top)) = (expected.probe, expected.max_z_um) else {
            return Ok(audit);
        };
        let contact = expected.contact_um.ok_or("Missing the first deposited layer")?;
        let commands = &commands.all;
        if commands.is_empty() {
            return Ok(audit);
        }
        let mut issues = Checks::default();
        let mut start = Vec::new();
        let mut end = Vec::new();
        let mut bad_start = false;
        let mut bad_end = false;
        let mut lines = commands.as_slice();
        while let Some(first) = lines.first() {
            let size = lines.iter().take_while(|l| l.call == first.call).count();
            let (batch, rest) = lines.split_at(size);
            lines = rest;
            let ops = match program(batch) {
                Ok(ops) => ops,
                Err((line, reason)) => {
                    issues.note(line, Severity::Error, reason);
                    match first.call.kind {
                        HookKind::MachineStart | HookKind::FilamentStart => bad_start = true,
                        HookKind::MachineEnd | HookKind::FilamentEnd => bad_end = true,
                        _ => (),
                    }
                    continue;
                }
            };
            match first.call.kind {
                HookKind::LayerChange => {
                    let i = audit.layers;
                    if first.call.occurrence != i
                        || batch.len() != 2
                        || batch[0].text != format!("M73 L{}", i + 1)
                        || batch[1].text != format!("M991 S0 P{i}")
                    {
                        issues.note(
                            first.index,
                            Severity::Error,
                            "X1C layer notification pair differs from print order",
                        );
                    }
                    audit.layers += 1;
                }
                HookKind::MachineStart | HookKind::FilamentStart => start.extend(ops),
                HookKind::MachineEnd | HookKind::FilamentEnd => end.extend(ops),
                // Their commands are not read here. The export refuses the first kind, and takes
                // only the reviewed lines of the second.
                HookKind::BeforeLayerChange | HookKind::TimeLapse => (),
            }
        }
        if audit.layers != expected.layers {
            issues.note(
                commands[0].index,
                Severity::Error,
                "Missing or extra X1C layer notifications",
            );
        }
        if !covers(probe, contact) {
            issues.note(
                commands[0].index,
                Severity::Error,
                "First layer leaves the X1C leveling rectangle",
            );
        }
        // Keep one diagnostic per affected command across flag assignments.
        let mut seen = std::collections::BTreeSet::new();
        if !bad_start {
            if start.is_empty() {
                issues.note(commands[0].index, Severity::Error, "Missing X1C startup commands");
            } else {
                for flags in 0..8 {
                    audit.startup_cases += 1;
                    if let Err(problem) = self.startup(&start, flags, probe) {
                        seen.insert(problem);
                    }
                }
            }
        }
        if !bad_end {
            if end.is_empty() {
                issues.note(
                    commands.last().unwrap().index,
                    Severity::Error,
                    "Missing X1C shutdown commands",
                );
            } else {
                for flags in [0, CAPTURE] {
                    audit.shutdown_cases += 1;
                    if let Err(problem) = self.shutdown(&end, flags, top) {
                        seen.insert(problem);
                    }
                }
            }
        }
        for (line, msg) in seen {
            issues.note(line, Severity::Error, msg);
        }
        audit.issues = issues.issues;
        Ok(audit)
    }
    fn bytes(out: &X1cAudit) -> usize {
        out.issues.capacity() * size_of::<Issue>()
            + out.issues.iter().map(|s| s.message.capacity()).sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leveling_rectangle_reaches_every_path_of_the_first_layer() {
        let area = ProbeArea { min: [10., 20.000004], max: [30., 40.] };
        assert!(covers(area, [[10_000, 20_000], [30_000, 40_000]]));
        // Rounding of a path.
        assert!(covers(area, [[9_999, 20_000], [30_001, 40_000]]));
        for path in [
            [[9_998, 25_000], [15_000, 30_000]],
            [[15_000, 19_998], [16_000, 30_000]],
            [[15_000, 25_000], [30_002, 30_000]],
            [[15_000, 25_000], [16_000, 40_002]],
        ] {
            assert!(!covers(area, path), "{path:?}");
        }
    }
}
