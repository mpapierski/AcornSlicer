//! Sparse reader annotations. A layer starts at its first transfer, whose
//! destination may be a lift. Derive the plane from the first deposit.
use super::Gcode;
use crate::fitted::Fits;
use crate::procedures::Layers;
use crate::{Fill, LayerRun, MoveKind, PrintPlan};
use pipeline::{Artifact, Result, Stage};
use std::fmt::Write;

#[derive(Default, Hash)]
pub struct ViewerTags {
    pub layers: usize,
    pub features: usize,
    pub widths: usize,
    /// Arcs in the paths of the model.
    pub arcs: usize,
    pub max_z_um: i64,
    pub(super) tags: Vec<(usize, Tag)>,
}

#[derive(Hash)]
pub(super) enum Tag {
    Layer { z_um: i64, height_um: u32 },
    Feature(&'static str),
    Width(i64),
}

impl Tag {
    pub(super) fn write(&self, code: &mut Gcode) {
        let mm = |um: i64| um as f64 / 1000.;
        match *self {
            Self::Layer { z_um, height_um } => {
                code.text.push_str("; CHANGE_LAYER");
                code.end_line();
                write!(code.text, "; Z_HEIGHT: {}", mm(z_um)).unwrap();
                code.end_line();
                write!(code.text, "; LAYER_HEIGHT: {}", mm(height_um.into())).unwrap();
            }
            Self::Feature(role) => write!(code.text, "; FEATURE: {role}").unwrap(),
            Self::Width(um) => write!(code.text, "; LINE_WIDTH: {}", mm(um)).unwrap(),
        }
        code.end_line();
    }
}

#[derive(Hash)]
pub(crate) struct Annotate;

impl Stage for Annotate {
    type Input = (
        Artifact<(Artifact<PrintPlan>, Artifact<(Artifact<Vec<LayerRun>>, Artifact<Layers>)>)>,
        Artifact<(Artifact<Vec<usize>>, Artifact<Vec<crate::WallChange>>)>,
    );
    type Output = ViewerTags;
    const NAME: &'static str = "Viewer tags";
    const VERSION: u32 = 4;

    fn settings(&self) -> String {
        "X1C · layer planes, feature changes and line widths".into()
    }
    fn run(&self, (paths, roles): &Self::Input) -> Result<ViewerTags> {
        let (exposed, overhangs) = &**roles;
        let mut walls = overhangs
            .iter()
            .filter(|w| !matches!(w.band, crate::WallBand::Partial(_)))
            .map(|w| w.index)
            .peekable();
        let (print, layers) = &**paths;
        let (runs, layers) = &**layers;
        let mut out = ViewerTags::default();
        let mut tops = exposed.iter().copied().peekable();
        for run in runs.iter() {
            let at = run.moves.start;
            let moves = &print.moves[run.moves.clone()];
            let (z_um, height_um) = layers.plane_um(run.object, run.layer)?;
            out.max_z_um = out.max_z_um.max(z_um);
            out.layers += 1;
            out.tags.push((at, Tag::Layer { z_um, height_um }));
            let mut last = ("", 0);
            for (i, m) in run.moves.clone().zip(moves) {
                let role = match m.kind {
                    MoveKind::Travel => continue,
                    kind if kind.is_wall() && walls.next_if_eq(&i).is_some() => "Overhang wall",
                    MoveKind::OverhangWall { .. } => "Overhang wall",
                    MoveKind::Wall { depth: 0 } => "Outer wall",
                    MoveKind::Wall { .. } => "Inner wall",
                    MoveKind::Line(Fill::Bridge | Fill::InternalBridge) => "Bridge",
                    MoveKind::Line(Fill::Bottom) => "Bottom surface",
                    MoveKind::Line(Fill::Top) if tops.next_if_eq(&i).is_some() => "Top surface",
                    MoveKind::Line(Fill::Top | Fill::Solid) => "Internal solid infill",
                    MoveKind::Line(Fill::VerticalShell | Fill::FloatingShell) => {
                        "Floating vertical shell"
                    }
                    MoveKind::Line(Fill::Brim) => "Brim",
                    MoveKind::Line(Fill::Gap) => "Gap infill",
                    MoveKind::Line(Fill::ThinWall) => "Outer wall",
                    MoveKind::Line(Fill::Sparse) => "Sparse infill",
                };
                if role != last.0 {
                    out.tags.push((i, Tag::Feature(role)));
                    out.features += 1;
                }
                if m.width_um != last.1 {
                    out.tags.push((i, Tag::Width(m.width_um)));
                    out.widths += 1;
                }
                last = (role, m.width_um);
            }
        }
        if tops.next().is_some() || walls.next().is_some() {
            return Err("Viewer surface indices disagree with motion".into());
        }
        Ok(out)
    }
    fn bytes(out: &ViewerTags) -> usize {
        out.tags.capacity() * size_of::<(usize, Tag)>()
    }
}

/// The same of a listing with the lines of Studio's algorithms, whose labels go on across layers.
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
            incomplete: self.truncated || self.open_contours > 0,
            support: self.plan.has_support_audit(),
            moves: self.machine.print.moves.len(),
            layers: self.layer_times.len(),
            commands: self.job.body.steps.len(),
            overhangs: Overhangs::new(
                &self.machine.print,
                self.run.output(&self.plan.fits).ok_or("Missing cross-sections")?,
                self.run.output(&self.plan.overhangs).ok_or("Missing overhang audit")?,
            ),
        }
        .verify(
            &self.gcode,
            checks,
            &self.machine.validation,
            tags,
            self.controller_audit().ok_or("Missing X1C motion checks")?,
            self.x1c_audit().ok_or("Missing X1C procedure checks")?,
            self.flow_audit().ok_or("Missing flow checks")?,
        )?;
        Ok(self.gcode.as_str())
    }
}

use crate::replay::{Checks, ControllerAudit, FlowAudit, X1cAudit};
use pipeline::Port;

#[derive(Hash)]
struct PreviewEvidence {
    incomplete: bool,
    support: bool,
    moves: usize,
    layers: usize,
    commands: usize,
    overhangs: Overhangs,
}

/// The walls over air, whose speeds have to be checked.
#[derive(Hash)]
struct Overhangs {
    count: usize,
    /// Studio's paths say it once more by what they are for the rest of the plan.
    any: bool,
}

impl Overhangs {
    fn new(print: &PrintPlan, fits: &Option<Fits>, changes: &[crate::WallChange]) -> Self {
        let studio = fits.as_ref().and_then(Fits::overhangs);
        let over_air = |m: &crate::Move| matches!(m.kind, MoveKind::OverhangWall { .. });
        Self {
            count: studio.unwrap_or(changes.len()),
            any: studio.is_some() && print.moves.iter().any(over_air),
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
        validation: &crate::Validation,
        tags: &ViewerTags,
        limits: &ControllerAudit,
        procedures: &X1cAudit,
        flow: &FlowAudit,
    ) -> Result<()> {
        if checks.blocked || checks.errors() != 0 || !code.diagnostics.is_empty() {
            return Err("Cannot write an invalid X1C preview".into());
        }
        if self.incomplete {
            return Err("Incomplete contours".into());
        }
        if !self.support {
            return Err("X1C preview requires shell and layer support checks".into());
        }
        if let Some(first) = validation.warnings.iter().find(|w| !w.kind.permits_export()) {
            let at = first
                .first_layer
                .map(|i| format!(" on layer {}", i.0 + 1))
                .unwrap_or_default();
            return Err(format!(
                "Geometry warning {:?}{at} (count {})",
                first.kind, first.occurrences
            ));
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
        Pair<Pair<Gcode, Checks>, Pair<crate::Validation, ViewerTags>>,
        Pair<Pair<ControllerAudit, X1cAudit>, Pair<FlowAudit, PreviewEvidence>>,
    >;
    type Output = Result<()>;
    const NAME: &'static str = "Check preview";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        "Complete contours, replay, geometry and motion coverage".into()
    }
    fn run(&self, (listing, audits): &Self::Input) -> Result<Self::Output> {
        Ok(audits.1.1.verify(
            &listing.0.0,
            &listing.0.1,
            &listing.1.0,
            &listing.1.1,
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
    fn has_support_audit(&self) -> bool {
        self.planning.support_check == Some(crate::SupportSettings::default())
            && self.branches.iter().all(|b| b.support.is_some())
    }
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
        let support = self.has_support_audit();
        let evidence = self
            .print
            .zip(&self.layer_times)
            .zip(&self.job.zip(&self.fits.zip(&self.overhangs)))
            .zip(&contours)
            .derive("Preview counts", move |(facts, cuts)| PreviewEvidence {
                support,
                incomplete: cuts.iter().any(|v| **v),
                moves: facts.0.0.moves.len(),
                layers: facts.0.1.len(),
                commands: facts.1.0.body.steps.len(),
                overhangs: Overhangs::new(&facts.0.0, &facts.1.1.0, &facts.1.1.1),
            });
        Some(
            self.gcode
                .zip(&r.check)
                .zip(&self.validation.zip(tags))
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
