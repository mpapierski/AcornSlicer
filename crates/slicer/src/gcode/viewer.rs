//! What a desktop reader takes from the labels of a listing, and whether it may have it.
use super::Gcode;
use crate::native::Strand;
use crate::{MoveKind, PrintPlan};
use pipeline::{Artifact, Result, Stage};

#[derive(Default, Hash)]
pub struct ViewerTags {
    pub layers: usize,
    pub features: usize,
    pub widths: usize,
    /// Arcs in the paths of the model.
    pub arcs: usize,
    pub max_z_um: i64,
}

/// What the labels of a listing say, which go on across layers.
#[derive(Hash)]
pub(crate) struct ReadTags;

impl Stage for ReadTags {
    type Input = Gcode;
    type Output = ViewerTags;
    const NAME: &'static str = "Viewer tags";

    fn settings(&self) -> String {
        "X1C · labels and arcs of the written listing".into()
    }
    fn run(&self, code: &Gcode) -> Result<ViewerTags> {
        let mut out = ViewerTags::default();
        for (i, line) in code.as_str().lines().enumerate() {
            // Those of a procedure are the printer's own.
            let counts = |start: &str| usize::from(line.starts_with(start) && code.procedure_for_line(i).is_none());
            if line.starts_with("; ") {
                out.features += counts("; FEATURE: ");
                out.widths += counts("; LINE_WIDTH: ");
                out.layers += counts("; CHANGE_LAYER");
                if counts("; Z_HEIGHT: ") > 0 {
                    let z: f64 = line["; Z_HEIGHT: ".len()..].parse().map_err(|_| "A layer has no height")?;
                    out.max_z_um = out.max_z_um.max((z * 1000.).round() as i64);
                }
            } else {
                // Lifts turn without X and Y.
                out.arcs += counts("G2 X") + counts("G3 X");
            }
        }
        Ok(out)
    }
    fn bytes(_: &ViewerTags) -> usize {
        size_of::<ViewerTags>()
    }
}

impl crate::Report {
    pub fn x1c_viewer_tags(&self) -> Option<&ViewerTags> {
        Some(
            self.run
                .output(self.plan.composition.as_ref()?.viewer.as_ref()?)?,
        )
    }

    /// A diagnostic copy for a desktop reader. Firmware effects in vendor
    /// procedures remain unresolved. This is never a printer-ready artifact.
    pub fn checked_x1c_preview(&self) -> Result<&str> {
        let checks = self.checks().ok_or("Preview requires replay")?;
        let listing = self
            .run
            .output(&self.plan.gcode)
            .ok_or("Missing evaluated G-code")?;
        if listing.fingerprint() != self.gcode.fingerprint() {
            return Err("The listing changed after replay".into());
        }
        let tags = self.x1c_viewer_tags().ok_or("Missing X1C viewer metadata")?;
        PreviewEvidence {
            refusal: self.machine.validation.refusal(&self.machine.print, |id| self.plan.name(id)),
            incomplete: self.truncated || self.open_contours > 0,
            moves: self.machine.print.moves.len(),
            layers: self.layer_times.len(),
            commands: self.job.body.steps.len(),
            overhangs: Overhangs::new(
                &self.machine.print,
                self.run.output(&self.plan.strands).ok_or("Missing cross-sections")?,
            ),
        }
        .verify(
            &self.gcode,
            checks,
            tags,
            self.controller_audit().ok_or("Missing X1C motion checks")?,
            self.x1c_audit().ok_or("Missing X1C procedure checks")?,
            self.flow_audit().ok_or("Missing flow checks")?,
        )?;
        Ok(self.gcode.as_str())
    }
}

use crate::replay::{Checks, ControllerAudit, FlowAudit, Severity, X1cAudit};
use pipeline::Port;

#[derive(Hash)]
struct PreviewEvidence {
    /// The first warning that a print would fail with.
    refusal: Option<String>,
    incomplete: bool,
    moves: usize,
    layers: usize,
    commands: usize,
    overhangs: Overhangs,
}

/// The walls over air, whose speeds have to be checked.
#[derive(Hash)]
struct Overhangs {
    count: usize,
    /// Whether any move of the plan is one.
    any: bool,
}

impl Overhangs {
    fn new(print: &PrintPlan, strands: &[Strand]) -> Self {
        let over_air = |m: &crate::Move| matches!(m.kind, MoveKind::OverhangWall { .. });
        Self {
            count: strands.iter().filter(|strand| strand.is_overhang()).count(),
            any: print.moves.iter().any(over_air),
        }
    }

    fn were_checked(&self, flow: &FlowAudit) -> bool {
        self.count == flow.overhang_walls && (self.count > 0 || !self.any)
    }
}

impl PreviewEvidence {
    #[allow(clippy::too_many_arguments)]
    fn verify(
        &self,
        code: &Gcode,
        checks: &Checks,
        tags: &ViewerTags,
        limits: &ControllerAudit,
        procedures: &X1cAudit,
        flow: &FlowAudit,
    ) -> Result<()> {
        if checks.blocked || !code.diagnostics.is_empty() {
            let why = code.diagnostics.first().map_or("It is empty", String::as_str);
            return Err(format!("There is no G-code to check. {why}"));
        }
        // What is wrong with the object can be behind the errors in the listing.
        if let Some(refusal) = &self.refusal {
            return Err(refusal.clone());
        }
        if self.incomplete {
            return Err("The outlines of a layer are not closed, or there are too many layers".into());
        }
        if let Some(error) = checks.issues.iter().find(|issue| issue.severity == Severity::Error) {
            return Err(format!("The check of the G-code found an error in line {}. {}", error.line + 1, error.message));
        }
        if tags.layers == 0
            || tags.layers != procedures.layers
            || tags.layers != self.layers
            || limits.setup_commands != 4
            || limits.moves != self.moves
            || procedures.startup_cases != 8
            || procedures.shutdown_cases != 2
            || flow.moves != self.moves
            || flow.deposits == 0
            || !self.overhangs.were_checked(flow)
            || checks.checked_moves != self.moves
            || checks.checked_commands != self.commands
            || checks.checked_progress < 2
        {
            return Err("Incomplete X1C preview checks".into());
        }
        if !code
            .as_str()
            .starts_with("; Inspection only - X1 Carbon vendor preview, do not print\n")
        {
            return Err("Missing inspection warning".into());
        }
        Ok(())
    }
}

type Pair<A, B> = (Artifact<A>, Artifact<B>);
#[derive(Hash)]
struct CheckPreview;
impl Stage for CheckPreview {
    type Input = Pair<
        Pair<Pair<Gcode, Checks>, ViewerTags>,
        Pair<Pair<ControllerAudit, X1cAudit>, Pair<FlowAudit, PreviewEvidence>>,
    >;
    type Output = Result<()>;
    const NAME: &'static str = "Check preview";
    const VERSION: u32 = 5;
    fn settings(&self) -> String {
        "Complete contours, replay, geometry and motion coverage".into()
    }
    fn run(&self, (listing, audits): &Self::Input) -> Result<Self::Output> {
        Ok(audits.1.1.verify(
            &listing.0.0,
            &listing.0.1,
            &listing.1,
            &audits.0.0,
            &audits.0.1,
            &audits.1.0,
        ))
    }
    fn bytes(out: &Self::Output) -> usize {
        out.as_ref().err().map_or(0, String::capacity)
    }
}

impl crate::Plan {
    /// The same verification used by the diagnostic reader, with every input
    /// taken from the plan that generated the listing.
    pub fn x1c_preview_gate(&self) -> Option<Port<Result<()>>> {
        let r = self.replay.as_ref()?;
        let tags = self.composition.as_ref()?.viewer.as_ref()?;
        let contours = Port::gather(
            self.branches
                .iter()
                .map(|b| {
                    b.cut
                        .derive("Incomplete contours", |c| c.open != 0 || c.truncated)
                })
                .collect(),
        );
        let names: Vec<_> = self.branches.iter().map(|b| (b.id, b.name.clone())).collect();
        let refusal = self.validation.zip(&self.print).derive("First warning", move |(validation, print)| {
            validation.refusal(print, |id| names.iter().find(|(own, _)| *own == id).map(|(_, name)| &**name))
        });
        let evidence = self
            .print
            .zip(&self.layer_times)
            .zip(&self.job.zip(&self.strands))
            .zip(&contours.zip(&refusal))
            .derive("Preview counts", |(facts, parts)| PreviewEvidence {
                refusal: (*parts.1).clone(),
                incomplete: parts.0.iter().any(|v| **v),
                moves: facts.0.0.moves.len(),
                layers: facts.0.1.len(),
                commands: facts.1.0.body.steps.len(),
                overhangs: Overhangs::new(&facts.0.0, &facts.1.1),
            });
        Some(
            self.gcode
                .zip(&r.check)
                .zip(tags)
                .zip(
                    &r.controller
                        .as_ref()?
                        .zip(r.x1c.as_ref()?)
                        .zip(&r.flow.zip(&evidence)),
                )
                .then(CheckPreview),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walls_over_air_have_to_be_known_and_checked() {
        let checked = |count, any, overhang_walls| {
            Overhangs { count, any }.were_checked(&FlowAudit { overhang_walls, ..Default::default() })
        };
        assert!(checked(0, false, 0) && checked(3, false, 3) && checked(3, true, 3));
        assert!(!checked(3, true, 0) && !checked(3, false, 2) && !checked(0, false, 1));
        // The plan has some, but its paths do not say how much is over air.
        assert!(!checked(0, true, 0));
    }
}
