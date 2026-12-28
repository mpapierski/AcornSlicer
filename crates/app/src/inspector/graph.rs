//! A semantic projection of the typed pipeline. Coordinates are presentation
//! data only. Trace the actual ports through zip, window and stack adapters.
use super::procedures::Step;
use super::{node, stage_status};
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, PathBuilder, Window, canvas, div, point, prelude::*, px, rgb};
use slicer::{Branch, LayerId, Node, Report, StageStats, StageView};
use std::collections::HashMap;
use viewport::Feature;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Selection {
    Geometry(Feature),
    /// One of Bambu Studio's algorithms for the object.
    Studio(usize),
    StudioBrims,
    StudioOrder,
    StudioTravels,
    StudioSpeeds,
    StudioText,
    StudioFan,
    LayerHeights,
    BottomRepair,
    Direction,
    OuterLoops,
    TopWallLimits,
    WallOffsets,
    WallTransitions,
    ClassicFill,
    WallNesting,
    IslandOrder,
    TopSweep,
    SeamVisibility,
    SeamContours,
    SeamCandidates,
    SeamScores,
    SeamAlignment,
    SeamTargets,
    WallStarts,
    Split,
    Reinforce,
    SurfaceTypes,
    ShellSeams,
    BridgeCandidates,
    BridgeGuideLines,
    GuideContours,
    InfillContours,
    SparseWalks,
    BridgeGuides,
    DirectionGuides,
    BridgeAreas,
    BridgeDraft,
    AirDraft,
    Order,
    RouteCandidates,
    SelectRoutes,
    InfillCrossings,
    InfillLinks,
    Plate,
    Schedule,
    Deposits,
    RetractGaps,
    Crossings,
    WipePaths,
    WipeLimits,
    CheckTravel,
    Transfers,
    Travel,
    Extrusion,
    Filament,
    Speed,
    Overhangs,
    Retraction,
    LocalTops,
    ExposedTops,
    Acceleration,
    Limits,
    Kinematics,
    Slowdown,
    LayerTimes,
    Thermal,
    Cooling,
    Lifecycle,
    Job,
    Shells,
    WallBands,
    WallBeads,
    Islands,
    Landings,
    Validation,
    Timing,
    Estimate,
    Commands,
    Gcode,
    Listing,
    Parse,
    Replay,
    CheckFlow,
    CheckX1c,
    ControlWords,
    HookLines,
    CheckLimits,
    CheckLabels,
    CheckMoves,
    HookSchedule,
    PrinterCommands,
    PlateLayout,
    ViewerTags,
    /// The G-code before the times are in it.
    StudioListing,
    PrintTime,
    Progress,
    Compose,
    Facts,
    Hook(usize, Step),
    Gate(usize),
    Eligibility,
    ExportFile,
    Other,
}
use Selection::*;

impl Selection {
    /// The stage, if it can tell and draw its result for a layer.
    pub(crate) fn view<'a>(self, r: &'a Report, b: &'a Branch) -> Option<&'a StageView> {
        let plate = r.plan.studio.as_ref().and_then(|stages| stages.of(b.id));
        match self {
            Studio(i) => b.studio_stages.get(i),
            LayerHeights => Some(&b.layer_heights),
            BottomRepair => b.bottom_repair.as_ref(),
            StudioBrims => plate.map(|p| &p.brims),
            StudioOrder => plate.map(|p| &p.order),
            StudioTravels => plate.map(|p| &p.travels),
            StudioSpeeds => plate.map(|p| &p.speeds),
            StudioText => plate.map(|p| &p.text),
            StudioFan => plate.map(|p| &p.fan),
            _ => None,
        }
    }

    /// Whether the viewport shows that result. Others tell all in their text.
    pub(crate) fn has_drawing(self) -> bool {
        matches!(
            self,
            Studio(_) | BottomRepair | StudioBrims | StudioOrder | StudioTravels | StudioSpeeds
        )
    }

    pub(super) fn port<'a>(self, r: &'a Report, b: &'a Branch) -> &'a Node {
        match self {
            Geometry(
                f @ (Feature::SliceClosing
                | Feature::GapInterior
                | Feature::BridgeRim
                | Feature::NarrowArea
                | Feature::HopAreas),
            ) => node(b, f),
            // The repairs come between this stage and the outlines that it shows.
            Geometry(Feature::Footprint) if b.bottom_repair.is_some() => &b.footprint_stage,
            Geometry(f) => f.regions(b).map_or_else(|| node(b, f), |p| &p.node),
            Studio(_) | StudioBrims | StudioOrder | StudioTravels | StudioSpeeds | StudioText
            | StudioFan | LayerHeights | BottomRepair => self.view(r, b).unwrap(),
            Direction => &b.direction.node,
            OuterLoops => &b.top_walls.as_ref().unwrap().outer.node,
            TopWallLimits => &b.top_walls.as_ref().unwrap().zones.node,
            WallOffsets => &b.perimeters.node,
            WallTransitions => &b.wall_transitions.as_ref().unwrap().node,
            ClassicFill => &b.classic_fill.as_ref().unwrap().node,
            IslandOrder => &b.island_order.as_ref().unwrap().node,
            TopSweep => &b.top_raster.as_ref().unwrap().sweep.node,
            WallNesting => &b.wall_nesting.as_ref().unwrap().node,
            SeamVisibility => &b.seams.as_ref().unwrap().visibility.node,
            SeamContours => &b.seam_contours.as_ref().unwrap().node,
            SeamCandidates => &b.seams.as_ref().unwrap().candidates.node,
            SeamScores => &b.seams.as_ref().unwrap().scores.node,
            SeamAlignment => &b.seams.as_ref().unwrap().alignment.node,
            SeamTargets => &b.seams.as_ref().unwrap().targets.node,
            WallStarts => &b.wall_starts.node,
            Split => &b.fill_areas.node,
            ShellSeams => &b.solids.seamed.node,
            Reinforce => &b.vertical_shell.as_ref().unwrap().areas.node,
            SurfaceTypes => &b.surfaces.as_ref().unwrap().node,
            BridgeCandidates => &b.bridges.as_ref().unwrap().candidates.node,
            BridgeGuideLines => &b.bridges.as_ref().unwrap().guide_lines.node,
            GuideContours => {
                &b.bridges
                    .as_ref()
                    .unwrap()
                    .guide_contours
                    .as_ref()
                    .unwrap()
                    .node
            }
            InfillContours => &b.sparse_contours.as_ref().unwrap().node,
            SparseWalks => &b.sparse_walks.as_ref().unwrap().node,
            BridgeGuides => b.bridges.as_ref().unwrap().guide_node(),
            DirectionGuides => {
                &b.bridges
                    .as_ref()
                    .unwrap()
                    .direction_guides
                    .as_ref()
                    .unwrap()
                    .node
            }
            AirDraft => &b.bridges.as_ref().unwrap().air_draft.node,
            BridgeDraft => b
                .bridges
                .as_ref()
                .map_or(&b.fill_areas.node, |p| &p.proposed.node),
            BridgeAreas => b.bridges.as_ref().map_or(&b.fill_areas.node, |p| &p.areas.node),
            Order => &b.order.node,
            RouteCandidates => &b.route_candidates.as_ref().unwrap().node,
            SelectRoutes => &r.plan.route_selection.as_ref().unwrap().node,
            InfillCrossings => &b.infill_crossings.as_ref().unwrap().node,
            InfillLinks => &b.infill_links.as_ref().unwrap().node,
            Plate => &r.plan.plate.node,
            Schedule => &r.plan.schedule.node,
            Deposits => &r.plan.deposits.node,
            RetractGaps => &r.plan.transfer_policy.as_ref().unwrap().decisions.node,
            Crossings => {
                let policy = r.plan.transfer_policy.as_ref().unwrap();
                &policy.crossings.as_ref().unwrap().node
            }
            WipePaths => {
                &r.plan
                    .transfer_policy
                    .as_ref()
                    .unwrap()
                    .wipes
                    .as_ref()
                    .unwrap()
                    .node
            }
            WipeLimits => &r.plan.speed.node,
            CheckTravel => &r.plan.replay.as_ref().unwrap().travel.as_ref().unwrap().node,
            Transfers => &r.plan.transfers.node,
            Travel => &r.plan.print.node,
            Extrusion => &r.plan.extrusion.node,
            Filament => &r.plan.filament.node,
            Speed => &r.plan.feature_speed.node,
            Overhangs => &r.plan.overhangs.node,
            Retraction => &r.plan.retraction.node,
            LocalTops => &b.exposed_tops.as_ref().unwrap().node,
            ExposedTops => {
                &r.plan.acceleration.as_ref().unwrap().exposed.as_ref().unwrap().node
            }
            Acceleration => &r.plan.acceleration.as_ref().unwrap().plan.node,
            Limits => &r.plan.limits.node,
            Kinematics => &r.plan.nominal.as_ref().unwrap_or(&r.plan.kinematics).node,
            Slowdown => &r.plan.kinematics.node,
            LayerTimes => &r.plan.layer_times.node,
            Thermal => &r.plan.thermal.node,
            Cooling => &r.plan.cooling.node,
            Lifecycle => &r.plan.lifecycle.node,
            Job => &r.plan.job.node,
            Shells => &b.support.as_ref().unwrap().mesh.node,
            WallBands => &b.wall_bands.as_ref().unwrap().node,
            WallBeads => &b.wall_beads.as_ref().unwrap().node,
            Islands => &b.support.as_ref().unwrap().islands.node,
            Landings => &r.plan.landings.node,
            Validation => &r.plan.validation.node,
            Timing => &r.plan.timing.node,
            Estimate => &r.plan.estimate.node,
            Commands => &r.plan.commands.node,
            Gcode => &r.plan.gcode.node,
            Listing => &r.plan.replay.as_ref().unwrap().blocks.node,
            Parse => &r.plan.replay.as_ref().unwrap().parse.node,
            Replay => &r.plan.replay.as_ref().unwrap().replay.node,
            CheckFlow => &r.plan.replay.as_ref().unwrap().flow.node,
            ControlWords => {
                &r.plan
                    .replay
                    .as_ref()
                    .unwrap()
                    .controller_words
                    .as_ref()
                    .unwrap()
                    .node
            }
            HookLines => &r.plan.replay.as_ref().unwrap().hook_lines.as_ref().unwrap().node,
            CheckLimits => &r.plan.replay.as_ref().unwrap().controller.as_ref().unwrap().node,
            CheckX1c => &r.plan.replay.as_ref().unwrap().x1c.as_ref().unwrap().node,
            CheckLabels => &r.plan.replay.as_ref().unwrap().labels.as_ref().unwrap().node,
            CheckMoves => &r.plan.replay.as_ref().unwrap().check.node,
            HookSchedule => &r.plan.composition.as_ref().unwrap().schedule.node,
            PrinterCommands => &r.plan.composition.as_ref().unwrap().commands.node,
            PlateLayout => &r.plan.composition.as_ref().unwrap().layout.as_ref().unwrap().node,
            ViewerTags => &r.plan.composition.as_ref().unwrap().viewer.as_ref().unwrap().node,
            StudioListing => &r.plan.composition.as_ref().unwrap().listing.as_ref().unwrap().node,
            PrintTime => &r.plan.composition.as_ref().unwrap().time.as_ref().unwrap().node,
            Progress => &r.plan.composition.as_ref().unwrap().progress.node,
            Compose => &r.plan.composition.as_ref().unwrap().compose.node,
            Facts => &r.plan.procedures.as_ref().unwrap().facts.node,
            Hook(i, step) => step.node(&r.plan.procedures.as_ref().unwrap().hooks[i]),
            Gate(i) => &r.plan.export.as_ref().unwrap().gates[i].node,
            Eligibility => &r.plan.export.as_ref().unwrap().checked.node,
            ExportFile => &r.plan.export.as_ref().unwrap().file.node,
            Other => unreachable!("other branches are grouped"),
        }
    }

    fn label(self, r: &Report, b: &Branch) -> String {
        match self {
            Geometry(Feature::Interior) if b.classic_fill.is_some() => "Project fill".into(),
            ClassicFill => "Classic fill".into(),
            Geometry(Feature::Interior) if b.raw_interior.node.id != b.interior.node.id => {
                "Infill overlap".into()
            }
            Geometry(Feature::Walls) if b.raw_walls.node.id != b.walls.node.id => "Simplify walls".into(),
            OuterLoops => "Outer loops".into(),
            WallTransitions => "Support cuts".into(),
            TopWallLimits => "Top limits".into(),
            WallOffsets if b.top_walls.is_some() => "Inner walls".into(),
            Geometry(Feature::Walls) if b.top_walls.is_some() => "Wall paths".into(),
            WallOffsets | Geometry(Feature::Walls) if b.strength.walls == 1 => "1 wall".into(),
            WallOffsets | Geometry(Feature::Walls) => format!("{} walls", b.strength.walls),
            Geometry(Feature::Infill) => format!("{}% infill", b.strength.density.percent()),
            BridgeCandidates => "Bridge seeds".into(),
            BridgeGuideLines => "Guide lines".into(),
            GuideContours => "Guide contours".into(),
            InfillContours => "Sparse contours".into(),
            Geometry(Feature::ConnectedInfill) if b.sparse_walks.is_some() => {
                "Fit sparse paths".into()
            }
            BridgeGuides => "Sparse guides".into(),
            DirectionGuides => "Direction guides".into(),
            BridgeDraft => "Internal rows".into(),
            AirDraft => "Air rows".into(),
            RouteCandidates => "Local routes".into(),
            SeamVisibility => "Visibility".into(),
            SeamCandidates => "Seam points".into(),
            SeamAlignment => "Align seams".into(),
            Geometry(Feature::TopMask) => format!("Top mask · {}", b.strength.top_layers),
            Geometry(Feature::BottomMask) => format!("Bottom mask · {}", b.strength.bottom_layers),
            Geometry(Feature::SolidPaths) if b.solids.detect_floating => "Floating shells".into(),
            Geometry(f) => f.label().into(),
            Other => format!("+{} more", r.plan.branches.len() - 1),
            HookSchedule => "Hook order".into(),
            PrinterCommands => "Printer lines".into(),
            Studio(i) => match b.studio_stages[i].name {
                "Bridges over infill" => "Infill bridges",
                "Bridge candidates" => "Bridge seeds",
                "Surface visibility" => "Visibility",
                "Seam candidates" => "Seam points",
                name => name,
            }
            .into(),
            _ => self.port(r, b).name.into(),
        }
    }

    pub(crate) fn available(self, r: &Report, object: Option<mesh::ObjectId>, hook: usize) -> bool {
        r.plan
            .branches
            .iter()
            .find(|b| Some(b.id) == object)
            .is_some_and(|b| layout_for(r, b, hook).iter().any(|card| card.key == self))
    }
    pub(super) fn failure(self, r: &Report) -> Option<&str> {
        let export = r.plan.export.as_ref()?;
        match self {
            Gate(i) => r.run.output(export.gates.get(i)?)?.as_ref().err(),
            Eligibility => r.run.output(&export.checked)?.as_ref().err(),
            ExportFile => r.run.output(&export.file)?.as_ref().err(),
            _ => None,
        }
        .map(String::as_str)
    }

    fn status(self, r: &Report, b: &Branch, layer: LayerId) -> (String, u32) {
        if self.failure(r).is_some() {
            return ("Blocked".into(), WARN);
        }
        let stage = match self {
            Compose
                if !r
                    .run
                    .output(&r.plan.composition.as_ref().unwrap().compose)
                    .unwrap()
                    .diagnostics
                    .is_empty() =>
            {
                return ("Blocked".into(), WARN);
            }
            Shells => {
                let mesh = &r.run.output(&b.cut).unwrap().mesh;
                return if mesh.shells == 0
                    || mesh.unbalanced_edges + mesh.invalid_faces + mesh.unsliced_shells > 0
                {
                    ("Check mesh".into(), WARN)
                } else {
                    ("Output".into(), TEXT_DIM)
                };
            }
            Islands => {
                let port = &b.support.as_ref().unwrap().islands;
                if let Some(a) = r.run.layer_output(port, layer) {
                    if !a.missing.is_empty()
                        || !a.detached.is_empty()
                        || a.max_reach_um
                            > u64::from(r.plan.planning.support_check.unwrap().max_cantilever_um)
                    {
                        return ("Check paths".into(), WARN);
                    }
                    if !a.details.is_empty() {
                        return ("Detail loss".into(), WARN);
                    }
                }
                &port.node
            }
            Landings
                if r.run
                    .output(&r.plan.landings)
                    .is_some_and(|a| !a.unsupported_moves.is_empty()) =>
            {
                return ("Check ends".into(), WARN);
            }
            CheckTravel if r.transfer_audit().is_some_and(|c| !c.issues.is_empty()) => {
                return ("Mismatch".into(), WARN);
            }
            CheckFlow if r.flow_audit().is_some_and(|c| !c.issues.is_empty()) => {
                return ("Mismatch".into(), WARN);
            }
            CheckLimits if r.controller_audit().is_some_and(|c| !c.issues.is_empty()) => {
                return ("Mismatch".into(), WARN);
            }
            CheckX1c if r.x1c_audit().is_some_and(|c| !c.issues.is_empty()) => {
                return ("Mismatch".into(), WARN);
            }
            CheckLabels if super::label_issues(r).is_some_and(|issues| !issues.is_empty()) => {
                return ("Mismatch".into(), WARN);
            }
            CheckMoves if r.checks().is_some_and(|c| c.errors() > 0) => {
                return ("Mismatch".into(), WARN);
            }
            Gcode | Listing | Parse | Replay | CheckFlow | CheckTravel | CheckX1c | CheckLimits
            | CheckLabels | CheckMoves
                if !r.gcode.diagnostics.is_empty() =>
            {
                return ("Blocked".into(), WARN);
            }
            Geometry(Feature::Footprint) if layer.0 != 0 => return ("Bypassed".into(), TEXT_DIM),
            Geometry(f) => node(b, f),
            Direction => {
                return (
                    match r.run.layer_output(&b.direction, layer).map(|d| **d) {
                        Some(slicer::Direction::Horizontal) => "0° · X",
                        Some(slicer::Direction::Vertical) => "90° · Y",
                        None => "No layer",
                    }
                    .into(),
                    TEXT_DIM,
                );
            }
            Other => {
                let mut total = StageStats::default();
                for other in r.plan.branches.iter().filter(|o| o.id != b.id) {
                    let stats = r.run.stats(&other.order.node);
                    total.logical += stats.logical;
                    total.computed += stats.computed;
                    total.joined += stats.joined;
                    total.reused += stats.reused;
                }
                return stage_status(total);
            }
            _ => self.port(r, b),
        };
        let (text, color) = stage_status(r.run.stats(super::producer(r, stage)));
        if matches!(
            self,
            Geometry(
                Feature::Interior
                    | Feature::TopArea
                    | Feature::BottomArea
                    | Feature::SparseArea
                    | Feature::InternalSpan
                    | Feature::ExternalSpan
            )
        ) {
            ("Output".into(), color)
        } else {
            (text, color)
        }
    }
}

const WIDTH: f32 = 100.;
const HEIGHT: f32 = 42.;
const PITCH: f32 = 58.;

#[derive(Clone, Copy)]
struct Card {
    key: Selection,
    col: usize,
    row: usize,
}
impl Card {
    fn x(self) -> f32 {
        60. + self.col as f32 * 112.
    }
    fn y(self) -> f32 {
        16. + self.row as f32 * PITCH
    }
}

#[cfg(test)]
fn layout(r: &Report) -> Vec<Card> {
    layout_for(r, &r.plan.branches[0], 0)
}

fn layout_for(r: &Report, b: &Branch, hook: usize) -> Vec<Card> {
    use Feature::*;
    let shift = usize::from(super::slows(r));
    let mut cards = vec![
        (Geometry(Contours), 0, 0),
        (Geometry(Regions), 1, 0),
        (Direction, 2, 0),
        (Geometry(Walls), 0, 1),
        (Geometry(TopMask), 1, 1),
        (Geometry(BottomMask), 2, 1),
        (Geometry(Interior), 0, 2),
        (Split, 1, 2),
        (Geometry(SparseArea), 0, 3),
        (Geometry(TopArea), 1, 3),
        (Geometry(BottomArea), 2, 3),
        (Geometry(Infill), 0, 4),
        (Geometry(TopSkin), 1, 4),
        (Geometry(BottomSkin), 2, 4),
        (Order, 0, 5),
        (Plate, 1, 5),
        (Schedule, 0, 6),
        (Travel, 1, 6),
        (Validation, 2, 6),
        (Extrusion, 0, 7),
        (Limits, 1, 7),
        (Retraction, 2, 7),
        (Speed, 0, 8),
        (Kinematics, 1, 8),
        (Filament, 0, 9 + shift),
        (Timing, 1, 9 + shift),
        (Commands, 2, 9 + shift),
        (Estimate, 0, 10 + shift),
        (LayerTimes, 1, 10 + shift),
        (Lifecycle, 2, 10 + shift),
        (Thermal, 0, 11 + shift),
        (Cooling, 1, 11 + shift),
        (Job, 1, 12 + shift),
    ];
    if r.plan.planning.wall_resolution.max_deviation_um > 0 || b.is_native() {
        for (key, col, row) in &mut cards {
            match *key {
                Geometry(Walls) => *row = 2,
                Geometry(Interior) | Split => *col += 1,
                _ => {}
            }
        }
        cards.push((WallOffsets, 0, 1));
    }
    if shift > 0 {
        cards.push((Slowdown, 1, 9));
    }
    if r.plan.procedures.is_some() {
        cards.extend([
            (Hook(hook, Step::Compile), 0, 13 + shift),
            (Hook(hook, Step::Bind), 1, 13 + shift),
            (Facts, 2, 13 + shift),
            (Hook(hook, Step::Project), 1, 14 + shift),
            (Hook(hook, Step::Expand), 2, 14 + shift),
        ]);
    }
    if let Some(c) = &r.plan.composition {
        if c.layout.is_some() {
            cards.push((PlateLayout, 0, 12 + shift));
        }
        if c.viewer.is_some() {
            cards.push((ViewerTags, 0, 14 + shift));
        }
        cards.extend([
            (PrinterCommands, 2, 12 + shift),
            (HookSchedule, 0, 15 + shift),
            (Compose, 1, 15 + shift),
        ]);
        if c.time.is_some() {
            // Studio reads the finished listing. Its times then go into it.
            cards.retain(|(key, _, _)| !matches!(key, Timing | Estimate));
            cards.iter_mut().filter(|c| c.0 == ViewerTags).for_each(|c| (c.1, c.2) = (2, 16 + shift));
            cards.extend([
                (StudioListing, 2, 15 + shift),
                (Progress, 0, 16 + shift),
                (PrintTime, 1, 16 + shift),
                (Estimate, 0, 17 + shift),
                (Gcode, 2, 17 + shift),
            ]);
        } else {
            cards.extend([(Progress, 2, 11 + shift), (Gcode, 2, 15 + shift)]);
        }
    } else {
        cards.push((Gcode, 2, 12 + shift));
    }
    if r.plan.replay.is_some() {
        let row = cards.iter().map(|c| c.2).max().unwrap() + 1;
        cards.extend([
            (Listing, 2, row),
            (Parse, 1, row),
            (Replay, 0, row),
            (CheckFlow, 0, row + 1),
            (CheckMoves, 1, row + 1),
        ]);
        if r.transfer_audit().is_some() {
            cards.push((CheckTravel, 0, row + 2));
            cards.iter_mut().find(|c| c.0 == CheckMoves).unwrap().2 = row + 3;
        }
        if r.x1c_audit().is_some() {
            cards.extend([(HookLines, 2, row + 1), (CheckX1c, 2, row + 2)]);
            for c in &mut cards {
                if c.0 == CheckMoves {
                    c.2 = row + 3;
                }
            }
        }
        if r.controller_audit().is_some() {
            cards.retain(|(key, _, _)| *key != CheckMoves);
            cards.extend([
                (ControlWords, 1, row + 1),
                (CheckLimits, 1, row + 2),
                (CheckMoves, 1, row + 3),
            ]);
        }
    }
    if r.plan.replay.as_ref().is_some_and(|replay| replay.labels.is_some()) {
        let row = cards.iter().find(|c| c.0 == CheckMoves).unwrap().2;
        let free = |col: &usize| !cards.iter().any(|c| (c.1, c.2) == (*col, row));
        cards.push((CheckLabels, [2, 0].into_iter().find(free).unwrap(), row));
    }
    if let Some(export) = &r.plan.export {
        let start = cards.iter().map(|c| c.2).max().unwrap() + 1;
        for i in 0..export.gates.len() {
            cards.push((Gate(i), i % 3, start + i / 3));
        }
        let row = start + export.gates.len().div_ceil(3);
        cards.extend([(Eligibility, 1, row), (ExportFile, 1, row + 1)]);
    }
    if let Some(branch) = &r.plan.acceleration {
        for (_, _, row) in &mut cards {
            if *row >= 7 {
                *row += 1;
            }
        }
        let read = r.plan.planning.acceleration.top != 0 || r.plan.planning.profile.controller.is_some();
        if read && branch.exposed.is_some() {
            cards.push((ExposedTops, 0, 7));
        }
        cards.push((Acceleration, 1, 7));
    }
    if r.plan.branches.len() > 1 {
        cards.push((Other, 2, 5));
    }
    if r.plan.planning.bridges.enabled {
        for (key, _, row) in &mut cards {
            match *key {
                Validation => *row = if r.plan.acceleration.is_some() { 10 } else { 11 },
                Geometry(SparseArea) => *row += 1,
                Geometry(Infill) => *row = 5,
                Geometry(TopArea | BottomArea | TopSkin | BottomSkin) => *row += 1,
                _ if *row >= 5 => *row += 3,
                _ => {}
            }
        }
        cards.extend([
            (Landings, 2, 9),
            (BridgeAreas, 1, 3),
            (Geometry(InternalSpan), 1, 6),
            (Geometry(ExternalSpan), 2, 6),
            (Geometry(InternalBridge), 1, 7),
            (Geometry(ExternalBridge), 2, 7),
        ]);
    }
    let connect_row = cards.iter().find(|c| c.0 == Geometry(Infill)).unwrap().2 + 1;
    for (_, _, row) in &mut cards {
        if *row >= connect_row {
            *row += 1;
        }
    }
    cards.push((Geometry(ConnectedInfill), 0, connect_row));
    // Only the active object's policy determines which geometry nodes exist.
    let mut insert_before = |key, extra| {
        let start = cards.iter().find(|c| c.0 == key).unwrap().2;
        for (_, _, row) in &mut cards {
            if *row >= start {
                *row += 1;
            }
        }
        cards.push((extra, 1, start));
    };
    if b.sparse_contours.is_some() {
        insert_before(Geometry(ConnectedInfill), InfillContours);
    }
    if b.sparse_walks.is_some() {
        insert_before(Geometry(ConnectedInfill), SparseWalks);
    }
    if b.wall_transitions.is_some() {
        insert_before(Geometry(Walls), WallTransitions);
    }
    if b.top_walls.is_some() {
        let walls = if b.raw_walls.node.id != b.walls.node.id {
            WallOffsets
        } else {
            Geometry(Walls)
        };
        insert_before(walls, OuterLoops);
        insert_before(walls, TopWallLimits);
    }
    if b.bridges.is_some() {
        insert_before(BridgeAreas, BridgeCandidates);
        insert_before(BridgeAreas, BridgeGuideLines);
        if b.bridges
            .as_ref()
            .is_some_and(|p| p.guide_contours.is_some())
        {
            insert_before(BridgeAreas, GuideContours);
        }
        insert_before(BridgeAreas, BridgeGuides);
        if b.bridges
            .as_ref()
            .is_some_and(|p| p.direction_guides.is_some())
        {
            insert_before(BridgeAreas, DirectionGuides);
        }
        insert_before(Geometry(InternalBridge), BridgeDraft);
    }
    if b.bottom_draft.is_some() {
        insert_before(Geometry(BottomSkin), Geometry(BottomRows));
    }
    if b.top_raster.is_some() {
        insert_before(Geometry(TopSkin), Geometry(TopMaterial));
        insert_before(Order, TopSweep);
        insert_before(Order, Geometry(TopResidual));
        insert_before(Order, Geometry(TopGaps));
    }
    if b.solids.rims.is_some() {
        insert_before(Geometry(SparseArea), Geometry(BridgeRim));
    }
    if b.solids.areas.is_some() {
        if NarrowArea.enabled(b) {
            insert_before(Geometry(TopArea), Geometry(NarrowArea));
        }
        if b.solids.band_interior.is_some() {
            insert_before(Order, Geometry(BandInterior));
        }
        if b.solids.bands.is_some() {
            insert_before(Order, Geometry(NarrowStrokes));
        }
        insert_before(Order, Geometry(Concentric));
        if b.solids.sub_top.is_some() {
            insert_before(Order, Geometry(SubTop));
        }
        insert_before(Order, Geometry(SolidContinuity));
    }
    if b.solids.detect_floating {
        insert_before(Order, ShellSeams);
    }
    if SolidPaths.enabled(b) {
        insert_before(Order, Geometry(SolidPaths));
    }
    if b.internal_regions.is_some() {
        insert_before(Order, Geometry(InternalRegions));
    }
    if b.island_order.is_some() {
        insert_before(Order, IslandOrder);
    }
    if b.wall_nesting.is_some() {
        insert_before(Order, WallNesting);
    }
    if let Some(&(_, _, row)) = cards.iter().find(|c| c.0 == BridgeDraft) {
        cards.push((AirDraft, 2, row));
    }
    let mut at = cards.iter().find(|c| c.0 == Split).unwrap().2 + 1;
    let extra = usize::from(b.vertical_shell.is_some()) * 2 + usize::from(b.surfaces.is_some());
    for (_, _, row) in &mut cards {
        if *row >= at {
            *row += extra;
        }
    }
    if b.vertical_shell.is_some() {
        cards.extend([(Geometry(VerticalShell), 0, at), (Reinforce, 1, at + 1)]);
        at += 2;
    }
    if b.surfaces.is_some() {
        cards.push((SurfaceTypes, 1, at));
    }
    if r.plan.planning.elephant_foot_um != 0 {
        for (_, _, row) in &mut cards {
            if *row > 0 {
                *row += 1;
            }
        }
        cards.push((Geometry(Footprint), 0, 1));
    }
    if b.slice_closing.is_some() {
        for (key, _, row) in &mut cards {
            if *row > 0 || *key == Geometry(Regions) {
                *row += 1;
            }
        }
        cards.push((Geometry(SliceClosing), 1, 0));
    }
    if r.plan.planning.machine.speed.overhang_wall_mm_s.is_some() {
        let start = cards.iter().find(|c| c.0 == Speed).unwrap().2;
        for (_, _, row) in &mut cards {
            if *row >= start {
                *row += 1;
            }
        }
        cards.push((Overhangs, 0, start));
    }
    if r.plan.planning.support_check.is_some() {
        let start = cards.iter().find(|c| c.0 == Order).unwrap().2;
        for (_, _, row) in &mut cards {
            if *row >= start {
                *row += 1;
            }
        }
        cards.extend([(Shells, 0, start), (Islands, 1, start)]);
    }
    // Visit membership branches off before the selected orders reach
    // assembly. Leave the local alternatives beside their plate selector.
    let order = cards.iter().find(|c| c.0 == Order).unwrap().2;
    let plate = order + 1 + usize::from(b.route_candidates.is_some());
    for (key, col, row) in &mut cards {
        match key {
            Schedule => {
                *col = 1;
                *row = order;
            }
            Plate => *row = plate,
            _ if *row > order => *row += plate - order,
            _ => {}
        }
    }
    if b.route_candidates.is_some() {
        cards.extend([
            (RouteCandidates, 0, order + 1),
            (SelectRoutes, 1, order + 1),
        ]);
    }
    if b.infill_crossings.is_some() {
        cards.push((InfillCrossings, 2, plate));
    }
    // Both contact checks and ordering consume the actual wall traversals.
    let start = cards
        .iter()
        .filter(|c| matches!(c.0, Islands | Order))
        .map(|c| c.2)
        .min()
        .unwrap();
    // The aligned contour can retain support boundaries independently
    // of dynamic wall speeds. Final start selection needs both branches.
    let rows = if b.seams.is_some() {
        4 + usize::from(b.seam_contours.is_some())
    } else {
        usize::from(b.wall_bands.is_some())
    };
    for (_, _, row) in &mut cards {
        if *row >= start {
            *row += 1 + rows + usize::from(b.wall_beads.is_some());
        }
    }
    if b.seams.is_some() {
        let start = if b.seam_contours.is_some() {
            cards.push((SeamContours, 0, start));
            start + 1
        } else {
            start
        };
        cards.extend([
            (SeamCandidates, 0, start),
            (SeamVisibility, 2, start),
            (SeamScores, 1, start + 1),
            (SeamAlignment, 1, start + 2),
            (SeamTargets, 1, start + 3),
        ]);
    }
    if b.wall_bands.is_some() {
        cards.push((WallBands, 0, start + rows - 1));
    }
    cards.push((WallStarts, 1, start + rows));
    if b.wall_beads.is_some() {
        cards.push((WallBeads, 1, start + rows + 1));
    }
    if GapStarts.enabled(b) {
        cards.push((Geometry(GapStarts), 2, start + rows));
    }
    if b.gap_fill.is_some() {
        let at = cards.iter().find(|c| c.0 == Geometry(Interior)).unwrap().2;
        for (_, _, row) in &mut cards {
            if *row >= at {
                *row += 3;
            }
        }
        cards.extend([
            (ClassicFill, 1, at + 2),
            (Geometry(GapAreas), 0, at),
            (Geometry(GapAxes), 1, at),
            (Geometry(GapPaths), 0, at + 1),
            (Geometry(GapCoverage), 1, at + 1),
            (Geometry(GapInterior), 2, at + 1),
        ]);
    }
    let travel_row = cards.iter().find(|c| c.0 == Travel).unwrap().2;
    for (key, _, row) in &mut cards {
        if *row >= travel_row && *key != Schedule {
            *row += 1;
        }
    }
    cards.extend([(Deposits, 1, travel_row), (Transfers, 2, travel_row)]);
    if b.infill_links.is_some() {
        cards.push((InfillLinks, 0, travel_row));
    }
    if let Some(t) = &r.plan.transfer_policy {
        for (key, _, row) in &mut cards {
            if *row > travel_row || *key == Transfers {
                *row += 2;
            }
        }
        cards.push((RetractGaps, 0, travel_row + 1));
        if t.crossings.is_some() {
            cards.push((Geometry(HopAreas), 2, travel_row));
            cards.push((Crossings, 2, travel_row + 1));
        }
        if t.wipes.is_some() {
            cards.push((WipePaths, 1, travel_row + 1));
            let speed = cards.iter().find(|c| c.0 == Speed).unwrap().2;
            for (key, _, row) in &mut cards {
                if *row > speed || *row == speed && *key != Speed {
                    *row += 1;
                }
            }
            cards.push((WipeLimits, 0, speed + 1));
        }
    }
    if r.plan.branches.first().is_some_and(|b| b.exposed_tops.is_some()) {
        let start = cards.iter().find(|c| c.0 == Order).unwrap().2;
        for (_, _, row) in &mut cards {
            if *row >= start {
                *row += 1;
            }
        }
        cards.push((LocalTops, 1, start));
    }
    if r.plan.studio.is_some() && b.is_native() {
        // The features below show the results of these stages.
        cards.retain(|c| !matches!(c.0, Direction | BridgeAreas));
        let stages = b.studio_stages.len();
        let mut insert = |before, keys: Vec<Selection>| {
            let start = cards.iter().find(|c| c.0 == before).unwrap().2;
            let rows = keys.len().div_ceil(3);
            for (_, _, row) in &mut cards {
                if *row >= start {
                    *row += rows;
                }
            }
            cards.extend(keys.into_iter().enumerate().map(|(i, key)| (key, i % 3, start + i / 3)));
        };
        insert(Speed, vec![StudioSpeeds, StudioText, StudioFan]);
        insert(Transfers, vec![StudioTravels]);
        let keys = (0..stages).map(Studio).chain([StudioBrims, StudioOrder]).collect();
        insert(WallOffsets, keys);
    }
    if b.bottom_repair.is_some() {
        // The repairs come between the first layer's outline and that of any other.
        let row = |key| cards.iter().find(|c| c.0 == Geometry(key)).map(|c| c.2);
        let (regions, footprint) = (row(Regions).unwrap(), row(Footprint));
        let below = footprint.unwrap_or(regions);
        for (key, _, row) in &mut cards {
            match *key {
                Geometry(Footprint) => *row = regions,
                Geometry(Regions) => *row = below,
                _ => {}
            }
        }
        cards.push((BottomRepair, 0, below));
    }
    cards.iter_mut().for_each(|(_, _, row)| *row += 1);
    cards.push((LayerHeights, 0, 0));
    cards
        .into_iter()
        .map(|(key, col, row)| Card { key, col, row })
        .collect()
}

fn edges(r: &Report, b: &Branch, cards: &[Card]) -> Vec<(Card, Card)> {
    fn nearest(
        input: &Node,
        visible: &HashMap<u64, Option<Card>>,
        into: Card,
        edges: &mut Vec<(Card, Card)>,
    ) {
        if let Some(&card) = visible.get(&input.id) {
            let Some(from) = card else { return };
            // Bundle geometry wires already represented by the local order.
            // Preserve both inputs to the projection of the chosen paths.
            match (into.key, from.key) {
                (
                    Plate,
                    Order
                    | Other
                    | RouteCandidates
                    | SelectRoutes
                    | WallBeads
                    | Geometry(Feature::SolidPaths),
                )
                | (RouteCandidates, Order) => {}
                (Plate | RouteCandidates, _) => return,
                // Most stages know the height of their layer.
                (Geometry(Feature::Contours), LayerHeights) => {}
                (_, LayerHeights) => return,
                _ => {}
            }
            edges.push((from, into));
        } else {
            for parent in &input.inputs {
                nearest(parent, visible, into, edges);
            }
        }
    }
    let mut visible = HashMap::new();
    if !Feature::SolidPaths.enabled(b) {
        visible.insert(b.solids.marked.node.id, None);
    }
    // Hide the other hook subgraphs at their expansion outputs. Otherwise
    // their print facts would look like a direct input of Compose.
    for h in r.plan.procedures.iter().flat_map(|p| &p.hooks) {
        visible.insert(h.expand.node.id, None);
    }
    for &card in cards {
        if card.key == Other {
            // One collapsed input per remaining object at the gather boundary.
            for branch in &r.plan.branches {
                if branch.id != b.id {
                    visible.insert(branch.order.node.id, Some(card));
                    if let Some(other) = &branch.route_candidates {
                        visible.insert(other.node.id, Some(card));
                    }
                    visible.insert(branch.wall_starts.node.id, Some(card));
                    if let Some(other) = &branch.exposed_tops {
                        visible.insert(other.node.id, Some(card));
                    }
                    visible.insert(branch.regions.node.id, Some(card));
                    if let Some(other) = &branch.hop_areas {
                        visible.insert(other.node.id, Some(card));
                    }
                    if let Some(other) = &branch.infill_links {
                        visible.insert(other.node.id, Some(card));
                    }
                    if let Some(other) = &branch.wall_beads {
                        visible.insert(other.node.id, Some(card));
                    }
                    if let Some(other) = &branch.wall_bands {
                        visible.insert(other.node.id, Some(card));
                    }
                    if let Some(other) = &branch.support {
                        visible.insert(other.mesh.node.id, Some(card));
                        visible.insert(other.islands.node.id, Some(card));
                    }
                }
            }
        } else {
            visible.insert(card.key.port(r, b).id, Some(card));
        }
    }
    let mut wires = Vec::new();
    for &card in cards.iter().filter(|c| c.key != Other) {
        for parent in &card.key.port(r, b).inputs {
            nearest(parent, &visible, card, &mut wires);
        }
    }
    let mut seen = std::collections::HashSet::new();
    wires.retain(|(a, b)| seen.insert(((a.col, a.row), (b.col, b.row))));
    wires
}

fn paint_wire(
    a: Card,
    b: Card,
    origin: gpui::Point<gpui::Pixels>,
    selected: Option<Selection>,
    window: &mut Window,
) {
    let bright = selected.is_some_and(|s| s == a.key || s == b.key);
    let context = a.key == Direction || b.key == Direction;
    let color = rgb(if bright {
        0xf0f5ff
    } else if context {
        0x8795ac
    } else {
        0xadb4c1
    });
    let p = |x, y| origin + point(px(x), px(y));
    let mut path = PathBuilder::stroke(px(if bright { 2.2 } else { 1.4 }));
    if context {
        path = path.dash_array(&[px(3.), px(2.)]);
    }
    let (x, y, u, v) = (a.x(), a.y() + HEIGHT, b.x(), b.y());
    let tip;
    let mut horizontal = 0.;
    if b.key == Direction {
        path.move_to(p(x, a.y()));
        path.line_to(p(x, a.y() - 11.));
        path.line_to(p(u, a.y() - 11.));
        tip = p(u, v);
    } else if a.key == Direction {
        // Schedule-derived direction fans out separately from the geometry.
        let bus = v - 10.;
        path.move_to(p(x + WIDTH / 2., a.y() + HEIGHT / 2.));
        path.line_to(p(342., a.y() + HEIGHT / 2.));
        path.line_to(p(342., bus));
        path.line_to(p(u + 26., bus));
        tip = p(u + 26., v);
    } else if a.row == b.row {
        horizontal = (u - x).signum();
        path.move_to(p(x + horizontal * WIDTH / 2., v + HEIGHT / 2.));
        tip = p(u - horizontal * WIDTH / 2., v + HEIGHT / 2.);
    } else if (b.key == Order && a.key == Geometry(Feature::Walls))
        || (b.key == Filament && a.key == Extrusion)
    {
        path.move_to(p(x - WIDTH / 2., a.y() + HEIGHT / 2.));
        path.line_to(p(2., a.y() + HEIGHT / 2.));
        path.line_to(p(2., v + HEIGHT / 2.));
        horizontal = 1.;
        tip = p(u - WIDTH / 2., v + HEIGHT / 2.);
    } else if b.row > a.row + 1 {
        // Route longer dependencies between the columns, clear of the cards.
        let side = if b.col > a.col || (a.col == b.col && a.col == 0) {
            1.
        } else {
            -1.
        };
        let lane = x + side * 56.;
        let entry = u + (lane - u).signum() * 32.;
        let bus = v - 5. - (a.row % 3) as f32 * 3.;
        path.move_to(p(x + side * 35., y));
        path.line_to(p(lane, y + 7.));
        path.line_to(p(lane, bus));
        path.line_to(p(entry, bus));
        tip = p(entry, v);
    } else {
        let offset = ((a.col as f32 - b.col as f32) * 17.).clamp(-34., 34.);
        let dest = u + offset;
        let start = x - offset;
        path.move_to(p(start, y));
        path.cubic_bezier_to(p(dest, v - 5.), p(start, y + 10.), p(dest, v - 14.));
        tip = p(dest, v);
    }
    path.line_to(tip);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
    let mut head = PathBuilder::fill();
    head.move_to(tip);
    for side in [-3., 3.] {
        let delta = if horizontal == 0. {
            point(px(side), px(-5.))
        } else {
            point(px(-horizontal * 5.), px(side))
        };
        head.line_to(tip + delta);
    }
    head.close();
    if let Ok(path) = head.build() {
        window.paint_path(path, color);
    }
}

impl Slicer {
    pub(super) fn choose_branch(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(r) = &self.slices.result else { return };
        let branches = &r.plan.branches;
        if branches.is_empty() {
            return;
        }
        let i = branches
            .iter()
            .position(|b| Some(b.id) == self.graph_object)
            .unwrap_or_default();
        let next = (i as isize + step).rem_euclid(branches.len() as isize) as usize;
        self.graph_object = Some(branches[next].id);
        self.inspection = None;
        self.playback.current = None;
        self.changed(cx);
    }

    pub(super) fn graph(&self, r: &Report, b: &Branch, cx: &mut Context<Self>) -> Div {
        let cards = layout_for(r, b, self.procedure_view.hook);
        let wires = edges(r, b, &cards);
        let selection = self.inspection;
        let height = r.run.output(&b.cut).unwrap().layers.len();
        let mut graph = div()
            .relative()
            .flex_none()
            .w(px(344.))
            .h(px(cards.iter().map(|c| c.y()).fold(0., f32::max) + HEIGHT))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        for (a, b) in wires {
                            paint_wire(a, b, bounds.origin, selection, window);
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        for (index, card) in cards.into_iter().enumerate() {
            let key = card.key;
            let active = selection == Some(key);
            let (status, color) = key.status(r, b, LayerId(self.top_layer));
            graph = graph.child(
                div()
                    .id(("pipeline-node", index))
                    .absolute()
                    .left(px(card.x() - WIDTH / 2.))
                    .top(px(card.y()))
                    .w(px(WIDTH))
                    .h(px(HEIGHT))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .border_1()
                    .cursor_pointer()
                    .bg(rgba(color, if active { 0.28 } else { 0.135 }))
                    .border_color(rgba(
                        if active { 0xffffff } else { color },
                        if active { 1. } else { 0.48 },
                    ))
                    .hover(|s| s.border_color(rgb(0xffffff)))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .whitespace_nowrap()
                            .when(key == Geometry(Feature::BottomMask) || matches!(key, Studio(_)), |d| d.text_size(px(11.)))
                            .child(key.label(r, b)),
                    )
                    .child(div().text_color(rgb(color)).text_xs().child(status))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if key == Other {
                            s.choose_branch(1, cx);
                            return;
                        }
                        if !matches!(
                            key,
                            Commands
                                | Job
                                | Thermal
                                | Cooling
                                | ViewerTags
                                | Progress
                                | HookSchedule
                                | PrinterCommands
                                | Compose
                                | Gcode
                                | Listing
                                | Parse
                                | Replay
                                | ControlWords
                                | HookLines
                                | CheckFlow
                                | CheckTravel
                                | CheckX1c
                                | CheckLimits
                                | CheckLabels
                                | CheckMoves
                                | StudioListing
                                | PrintTime
                                | StudioText
                                | StudioFan
                        ) {
                            s.playback.current = None;
                        }
                        s.inspection = (!active).then_some(key);
                        s.route_index = None;
                        if let Hook(i, step) = key {
                            s.procedure_view.select(i, step);
                        }
                        if !active {
                            match key {
                                Extrusion | Filament => s.playback.color = viewport::ColorMode::Extrusion,
                                Speed => s.playback.color = viewport::ColorMode::Requested,
                                Acceleration | Limits | Kinematics | Slowdown | Cooling | Timing => {
                                    s.playback.color = viewport::ColorMode::Speed
                                }
                                _ => {}
                            }
                            s.summary_scroll.scroll_to_bottom();
                        }
                        if !active
                            && matches!(
                                key,
                                Geometry(_)
                                    | Studio(_)
                                    | LayerHeights
                                    | BottomRepair
                                    | Direction
                                    | OuterLoops
                                    | TopWallLimits
                                    | WallOffsets
                                    | WallTransitions
                                    | ClassicFill
                                    | WallNesting
                                    | IslandOrder
                                    | TopSweep
                                    | SeamContours
                                    | SeamCandidates
                                    | SeamVisibility
                                    | SeamScores
                                    | SeamAlignment
                                    | SeamTargets
                                    | WallStarts
                                    | Split
                                    | Reinforce
                                    | SurfaceTypes
                                    | ShellSeams
                                    | BridgeCandidates
                                    | BridgeGuideLines
                                    | GuideContours
                                    | InfillContours
                                    | SparseWalks
                                    | BridgeGuides
                                    | DirectionGuides
                                    | AirDraft
                                    | BridgeDraft
                                    | BridgeAreas
                                    | Order
                                    | RouteCandidates
                                    | SelectRoutes
                                    | LocalTops
                                    | InfillCrossings
                                    | InfillLinks
                                    | WallBands
                                    | WallBeads
                                    | Islands
                                    | Schedule
                            )
                            && height > 0
                            && s.top_layer >= height
                        {
                            s.set_top_layer(height - 1, cx);
                        }
                        s.changed(cx);
                    })),
            );
        }
        graph
    }
}

#[cfg(test)]
pub(super) mod combinations;
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn installed_x1c_export_edges_and_blocked_preview_are_inspectable() {
        let supplied = std::env::var_os("SLICER_BBL_MANIFEST");
        let path = supplied
            .as_ref()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json".into());
        if supplied.is_none() && !path.is_file() {
            return;
        }
        let mut registry = profiles::Registry::default();
        registry.import_manifest(&path).unwrap();
        let job = registry
            .job_for(
                &profiles::Id::new("Bambulab", "Bambu Lab X1 Carbon 0.4 nozzle"),
                None,
            )
            .unwrap();
        let mut plate = mesh::Plate::new([256.; 2]);
        let id = plate
            .add("test", mesh::Mesh::cuboid([0.; 3], [20., 20., 5.]))
            .unwrap();
        let engine = slicer::Slicer::default();
        let preview = |overrides| {
            plate_archive::slice_preview(
                &engine,
                &registry,
                &job,
                &plate,
                None,
                &overrides,
                &AtomicBool::new(false),
            )
            .unwrap()
        };
        let eligible = preview(HashMap::new());
        eligible.file.unwrap();
        let r = &eligible.report;
        let cards = layout(r);
        let mut slots = std::collections::BTreeSet::new();
        for card in &cards {
            assert!(
                slots.insert((card.col, card.row)),
                "Overlapping card {:?}",
                card.key
            );
        }
        let wires = edges(r, &r.plan.branches[0], &cards);
        let connected = |a, b| wires.iter().any(|(start, end)| start.key == a && end.key == b);
        assert!(connected(ControlWords, CheckLimits));
        assert!(connected(HookLines, CheckX1c));
        assert!(connected(Gcode, Eligibility));
        assert!(connected(Eligibility, ExportFile));
        // Studio reads the listing for the time, which then goes into it.
        for end in [Gcode, Progress, Estimate] {
            assert!(connected(PrintTime, end), "{end:?}");
        }
        assert!(connected(Compose, StudioListing));
        assert!(connected(StudioListing, PrintTime));
        assert!(connected(StudioListing, ViewerTags));
        assert!(!cards.iter().any(|c| c.key == Slowdown));
        for card in cards.iter().filter(|c| !matches!(c.key, Geometry(_) | Hook(..))) {
            super::super::stage_detail(r, &r.plan.branches[0], card.key, LayerId(0), None);
        }
        let export = r.plan.export.as_ref().unwrap();
        assert!(
            export
                .gates
                .iter()
                .enumerate()
                .any(|(i, _)| connected(CheckMoves, Gate(i)))
        );
        for i in 0..export.gates.len() {
            assert!(connected(Gate(i), Eligibility));
            assert_eq!(Gate(i).failure(r), None);
        }
        let edited = preview(HashMap::from([(
            id,
            slicer::Overrides {
                walls: Some(3),
                ..Default::default()
            },
        )]));
        for report in [r, &edited.report] {
            assert_eq!(super::combinations::unexplained(report), [""; 0]);
        }
        let reason = edited.file.err().unwrap();
        assert_eq!(Eligibility.failure(&edited.report), Some(reason.as_str()));
        assert_eq!(ExportFile.failure(&edited.report), Some(reason.as_str()));
        assert!(
            export
                .gates
                .iter()
                .enumerate()
                .any(|(i, _)| Gate(i).failure(&edited.report) == Some(reason.as_str()))
        );
    }

    #[test]
    fn procedure_cards_follow_the_selected_branch_without_feeding_the_emitter() {
        use slicer::procedures::{Procedure, Procedures};
        let s = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        plate
            .add("test", mesh::Mesh::cuboid([0.; 3], [8., 8., 1.]))
            .unwrap();
        let mut spec = Procedures::default();
        spec.hooks
            .push(Procedure::new("machine_start_gcode", "printer", "G28"));
        spec.hooks
            .push(Procedure::new("layer_change_gcode", "printer", "L{layer_num+1}"));
        let plan = s
            .plan(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
            )
            .with_procedures(spec)
            .with_replay();
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let b = &r.plan.branches[0];
        for i in 0..2 {
            let cards = layout_for(&r, b, i);
            let wires = edges(&r, b, &cards);
            let inputs = |key| {
                wires
                    .iter()
                    .filter(|(_, end)| end.key == key)
                    .map(|(start, _)| start.key)
                    .collect::<Vec<_>>()
            };
            // Templates count the layers of the objects, not only the printed ones.
            assert_eq!(inputs(Facts), [Travel, Geometry(Feature::Regions)]);
            assert_eq!(inputs(Hook(i, Step::Bind)), [Hook(i, Step::Compile)]);
            assert_eq!(inputs(Hook(i, Step::Project)), [Hook(i, Step::Bind), Facts]);
            assert_eq!(inputs(Hook(i, Step::Expand)), [Hook(i, Step::Project)]);
            assert_eq!(inputs(Gcode), [Job, Filament]);
            assert_eq!(inputs(Listing), [Gcode]);
            assert_eq!(inputs(Parse), [Gcode, Listing]);
            assert_eq!(inputs(Replay), [Parse]);
            assert_eq!(inputs(CheckFlow), [Travel, Gcode, Replay]);
            // The lines of the printer may follow the last way of each layer.
            assert_eq!(inputs(CheckMoves), [Gcode, Replay, Job, Filament, Travel, CheckFlow]);
            assert_eq!(
                r.run.stats(Hook(i, Step::Expand).port(&r, b)).logical,
                if i == 0 { 1 } else { 5 }
            );
        }
    }

    #[test]
    fn vendor_graph_shows_only_scheduled_dependencies_and_flags_blocked_listings() {
        use slicer::procedures::{FirmwarePolicy, Procedure, Procedures};
        let s = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        plate
            .add("test", mesh::Mesh::cuboid([0.; 3], [8., 8., 1.]))
            .unwrap();
        let mut spec = Procedures {
            policy: FirmwarePolicy::X1Carbon { time_lapse: false },
            ..Default::default()
        };
        spec.x1c = Some(slicer::replay::X1cRequirements { textured_pei: true });
        for name in ["machine_start_gcode", "time_lapse_gcode", "machine_pause_gcode"] {
            spec.hooks.push(Procedure::new(name, "printer", "G28"));
        }
        let plan = s
            .plan(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
            )
            .with_procedures(spec)
            .with_replay();
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let b = &r.plan.branches[0];
        for i in 0..3 {
            let cards = layout_for(&r, b, i);
            let wires = edges(&r, b, &cards);
            let inputs = |key| {
                wires
                    .iter()
                    .filter(|(_, end)| end.key == key)
                    .map(|(start, _)| start.key)
                    .collect::<Vec<_>>()
            };
            assert_eq!(inputs(HookSchedule), [Travel]);
            assert_eq!(inputs(PrinterCommands), [Travel]);
            let mut compose = vec![Job, HookSchedule, PrinterCommands];
            if i == 0 {
                compose.push(Hook(i, Step::Expand));
            }
            assert_eq!(inputs(Compose), compose);
            assert_eq!(inputs(Progress), [Kinematics, Retraction]);
            assert_eq!(inputs(Gcode), [Job, Compose, Filament, Progress]);
            assert!(inputs(CheckMoves).contains(&Progress));
            assert!(inputs(CheckMoves).contains(&PrinterCommands));
            assert_eq!(inputs(HookLines), [Gcode]);
            assert_eq!(inputs(CheckX1c), [HookLines, Facts]);
            assert!(inputs(CheckMoves).contains(&CheckX1c));
            assert_eq!(Compose.status(&r, b, LayerId(0)).0, "Blocked");
            assert_eq!(Gcode.status(&r, b, LayerId(0)).0, "Blocked");
        }
    }

    #[test]
    fn wall_simplification_branches_after_offsets_before_ordering() {
        use Feature::*;
        let s = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        plate.add("a", mesh::Mesh::cuboid([0.; 3], [8., 8., 1.])).unwrap();
        let mut o = slicer::Planning {
            support_check: Some(Default::default()),
            ..Default::default()
        };
        o.machine.speed.overhang_wall_mm_s = Some(slicer::Speed::new(10));
        o.machine.speed.overhang_bands_mm_s = [0, 50, 30, 10].map(slicer::Speed::new);
        o.seam = slicer::Seam::Aligned;
        o.wall_resolution.max_deviation_um = 12;
        o.slice_closing_radius_um = 49;
        o.elephant_foot_um = 150;
        o.bridges.enabled = true;
        o.vertical_shell = slicer::VerticalShell::Enabled;
        o.classic = Some(slicer::ClassicSettings {
            top_one_wall: slicer::TopOneWall::All,
            ..Default::default()
        });
        o.surfaces = Some(slicer::SurfaceSettings {
            top_pattern: slicer::TopPattern::MonotonicLines,
            monotonic_bottom: true,
            monotonic_sub_top: true,
            ..Default::default()
        });
        o.machine.speed.gap_mm_s = slicer::Speed::new(250);
        o.detect_narrow_internal_solid_infill = true;
        o.detect_floating_vertical_shell = true;
        o.reduce_infill_retraction = true;
        o.infill_overlap_percent = 15;
        o.acceleration.default = 9000;
        o.acceleration = slicer::AccelerationSettings { default: 10_000, top: 2000, ..Default::default() };
        o.hop = slicer::HopSettings {
            height_um: 400,
            strategy: slicer::HopStrategy::Auto,
            ..Default::default()
        };
        o.wipe = slicer::WipeSettings {
            enabled: true,
            distance_um: 2000,
            before_percent: 0,
        };
        o.profile.controller = Some(slicer::ControllerLimits {
            axes: o.profile.axes,
            e_velocity_mm_s: 30,
            e_acceleration_mm_s2: 5000,
            print_mm_s2: 20000,
            retract_mm_s2: 5000,
            jerk_hundredths: [900, 900, 300, 250],
        });
        let mut spec = slicer::procedures::Procedures {
            policy: slicer::procedures::FirmwarePolicy::X1Carbon { time_lapse: false },
            ..Default::default()
        };
        spec.hooks.push(slicer::procedures::Procedure::new(
            "machine_start_gcode",
            "printer",
            "G28",
        ));
        let plan = s
            .plan_with(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
                o,
            )
            .with_procedures(spec)
            .with_replay();
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let cards = layout(&r);
        let cells = cards
            .iter()
            .map(|c| (c.col, c.row))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(cells.len(), cards.len());
        let wires = edges(&r, &r.plan.branches[0], &cards);
        let linked = |a, b| wires.iter().any(|(from, to)| from.key == a && to.key == b);
        assert!(!linked(Plate, PlateLayout));
        assert!(linked(Geometry(Contours), Geometry(SliceClosing)));
        assert!(linked(LayerHeights, Geometry(Contours)));
        assert!(linked(BottomRepair, Geometry(Regions)));
        assert!(linked(Geometry(Regions), PlateLayout));
        assert!(!linked(Geometry(Footprint), PlateLayout));
        assert!(!linked(PlateLayout, Gcode));
        assert!(linked(Travel, Landings));
        assert!(linked(Travel, ExposedTops));
        assert!(!linked(Geometry(Regions), LocalTops));
        assert!(linked(Geometry(Regions), Split));
        assert!(linked(Geometry(Interior), SurfaceTypes));
        assert!(linked(OuterLoops, TopWallLimits));
        assert!(linked(TopWallLimits, WallOffsets));
        assert!(linked(Geometry(TopSkin), LocalTops));
        assert!(linked(LocalTops, ExposedTops));
        assert!(!linked(Travel, LocalTops));
        assert!(linked(ExposedTops, Acceleration));
        assert!(linked(Transfers, Acceleration));
        assert!(linked(Acceleration, Limits));
        assert!(linked(Landings, Validation));
        assert!(linked(Geometry(Contours), Shells));
        assert!(linked(Shells, Validation));
        assert!(linked(Islands, Validation));
        assert!(linked(Islands, Overhangs));
        assert!(linked(Travel, Overhangs));
        assert!(linked(Overhangs, Speed));
        assert!(linked(Transfers, Speed));
        assert!(linked(Overhangs, CheckFlow));
        assert!(linked(Overhangs, ViewerTags));
        assert!(linked(WallOffsets, Geometry(GapAreas)));
        assert!(linked(Geometry(GapAreas), Geometry(GapAxes)));
        assert!(linked(Geometry(GapAxes), Geometry(GapPaths)));
        assert!(linked(Geometry(GapPaths), Geometry(GapCoverage)));
        assert!(linked(Geometry(GapCoverage), Geometry(GapInterior)));
        assert!(linked(Geometry(GapInterior), ClassicFill));
        assert!(linked(ClassicFill, Geometry(Interior)));
        assert!(linked(ClassicFill, Geometry(VerticalShell)));
        assert!(linked(Geometry(GapPaths), Geometry(GapStarts)));
        assert!(linked(Geometry(BottomArea), Geometry(BottomRows)));
        assert!(linked(Geometry(BottomRows), Geometry(BottomSkin)));
        assert!(linked(Geometry(TopArea), Geometry(TopMaterial)));
        assert!(linked(Geometry(TopMaterial), Geometry(TopSkin)));
        assert!(linked(Geometry(TopSkin), TopSweep));
        assert!(linked(TopSweep, Geometry(TopResidual)));
        assert!(linked(Geometry(TopSkin), Geometry(TopResidual)));
        let _ = super::super::stage_detail(&r, &r.plan.branches[0], TopSweep, LayerId(0), None);
        assert!(linked(Geometry(TopResidual), Geometry(TopGaps)));
        assert!(linked(Geometry(TopGaps), Geometry(GapStarts)));
        assert!(linked(Geometry(Walls), Geometry(GapStarts)));
        assert!(linked(WallStarts, Geometry(GapStarts)));
        assert!(linked(Geometry(GapStarts), Order));
        assert!(linked(Geometry(GapStarts), Islands));
        assert!(!linked(Geometry(GapStarts), Geometry(Interior)));
        assert!(linked(Geometry(Walls), WallBands));
        assert!(linked(WallBands, Islands));
        assert!(linked(WallBands, WallStarts));
        assert!(linked(WallStarts, WallBeads));
        assert!(linked(WallBeads, Islands));
        assert!(linked(WallBeads, Plate));
        assert!(!linked(WallBeads, Order));
        assert!(linked(WallOffsets, SeamContours));
        assert!(linked(Geometry(Regions), WallTransitions));
        assert!(linked(WallOffsets, WallTransitions));
        assert!(linked(WallTransitions, Geometry(Walls)));
        assert!(linked(WallTransitions, SeamContours));
        assert!(linked(Geometry(Walls), SeamContours));
        assert!(!linked(WallBands, WallTransitions));
        assert!(!linked(WallBands, SeamContours));
        assert!(linked(SeamContours, SeamCandidates));
        assert!(linked(BottomRepair, SeamContours));
        assert!(linked(BottomRepair, SeamScores));
        assert!(!linked(Geometry(Regions), SeamScores));
        assert!(linked(SeamVisibility, SeamScores));
        assert!(linked(SeamCandidates, SeamScores));
        assert!(linked(SeamScores, SeamAlignment));
        assert!(linked(SeamAlignment, SeamTargets));
        assert!(linked(SeamCandidates, SeamTargets));
        assert!(linked(SeamContours, SeamTargets));
        assert!(linked(SeamTargets, WallStarts));
        assert!(!linked(WallBands, SeamCandidates));
        assert!(!linked(SeamAlignment, Order));
        for key in [
            SeamVisibility,
            WallTransitions,
            SparseWalks,
            SeamContours,
            SeamCandidates,
            SeamScores,
            SeamAlignment,
            SeamTargets,
            Order,
            RouteCandidates,
            SelectRoutes,
        ] {
            let _ = super::super::stage_detail(&r, &r.plan.branches[0], key, LayerId(0), None);
        }
        assert!(linked(WallStarts, Islands));
        assert!(linked(WallStarts, Order));
        assert!(linked(WallStarts, Overhangs));
        assert!(!linked(WallBands, Overhangs));
        assert!(linked(Geometry(InternalBridge), Islands));
        assert!(!linked(Order, Islands));
        assert!(!linked(Islands, Plate));
        assert!(linked(Split, Geometry(VerticalShell)));
        assert!(linked(Geometry(Interior), Geometry(VerticalShell)));
        assert!(linked(Split, Reinforce));
        assert!(linked(Geometry(VerticalShell), Reinforce));
        assert!(linked(Reinforce, SurfaceTypes));
        assert!(linked(SurfaceTypes, BridgeAreas));
        assert!(!linked(Split, BridgeAreas));
        assert!(linked(BridgeAreas, Geometry(BridgeRim)));
        assert!(linked(Geometry(BridgeRim), Geometry(SparseArea)));
        assert!(linked(Geometry(BridgeRim), Geometry(NarrowArea)));
        assert!(linked(BridgeCandidates, Geometry(NarrowArea)));
        assert!(linked(BridgeAreas, Geometry(NarrowArea)));
        assert!(!linked(AirDraft, Geometry(NarrowArea)));
        assert!(linked(Geometry(NarrowArea), Geometry(BandInterior)));
        assert!(linked(Geometry(GapInterior), Geometry(BandInterior)));
        assert!(linked(Geometry(BandInterior), Geometry(NarrowStrokes)));
        assert!(linked(Geometry(NarrowArea), Geometry(NarrowStrokes)));
        assert!(linked(Geometry(NarrowStrokes), Geometry(Concentric)));
        assert!(!linked(Geometry(ConnectedInfill), Geometry(NarrowStrokes)));
        assert!(linked(Geometry(ConnectedInfill), Geometry(Concentric)));
        assert!(linked(Geometry(Concentric), Geometry(SolidContinuity)));
        assert!(linked(Geometry(NarrowArea), Geometry(SolidContinuity)));
        assert!(!linked(Geometry(Concentric), Order));
        assert!(linked(Geometry(NarrowArea), Geometry(SubTop)));
        assert!(linked(Geometry(SubTop), Geometry(SolidContinuity)));
        assert!(linked(Geometry(Walls), Geometry(SolidContinuity)));
        assert!(linked(Geometry(SolidContinuity), ShellSeams));
        assert!(linked(Geometry(NarrowStrokes), ShellSeams));
        assert!(linked(SparseWalks, ShellSeams));
        assert!(!linked(Geometry(ConnectedInfill), ShellSeams));
        assert!(linked(ShellSeams, Geometry(SolidPaths)));
        assert!(linked(ShellSeams, Order));
        assert!(linked(Geometry(SolidPaths), Plate));
        assert!(linked(Geometry(SolidPaths), Islands));
        assert!(!linked(Geometry(SolidPaths), Order));
        assert!(linked(Geometry(Regions), BridgeCandidates));
        assert!(linked(ClassicFill, BridgeCandidates));
        // Air bridges inspect banks before expansion. Internal bridges
        // and sparse guides still read the post-expansion partition.
        assert!(linked(Reinforce, BridgeCandidates));
        assert!(linked(SurfaceTypes, BridgeCandidates));
        assert!(linked(BridgeCandidates, BridgeGuideLines));
        assert!(linked(BridgeGuideLines, BridgeGuides));
        assert!(linked(BridgeGuideLines, GuideContours));
        assert!(linked(GuideContours, BridgeGuides));
        assert!(linked(GuideContours, DirectionGuides));
        assert!(linked(BridgeGuides, DirectionGuides));
        assert!(linked(DirectionGuides, BridgeAreas));
        assert!(linked(ClassicFill, BridgeAreas));
        assert!(!linked(DirectionGuides, Geometry(ConnectedInfill)));
        assert!(!linked(Geometry(Walls), DirectionGuides));
        assert!(linked(Geometry(Infill), InfillContours));
        assert!(linked(ClassicFill, InfillContours));
        assert!(linked(InfillContours, SparseWalks));
        assert!(!linked(Geometry(Walls), SparseWalks));
        assert!(!linked(Geometry(Walls), BridgeGuides));
        assert!(linked(SparseWalks, Geometry(ConnectedInfill)));
        assert!(linked(Geometry(Walls), Geometry(ConnectedInfill)));
        assert!(linked(Geometry(SparseArea), Geometry(ConnectedInfill)));
        assert!(!linked(SparseWalks, Islands));
        assert!(!linked(SparseWalks, BridgeAreas));
        assert!(linked(BridgeGuides, BridgeAreas));
        assert!(linked(BridgeCandidates, BridgeAreas));
        assert!(!linked(Geometry(ConnectedInfill), BridgeAreas));
        assert!(linked(BridgeAreas, Geometry(InternalSpan)));
        assert!(linked(Geometry(ExternalSpan), AirDraft));
        assert!(linked(BridgeCandidates, AirDraft));
        assert!(linked(AirDraft, Geometry(ExternalBridge)));
        // Fitted dimensions follow the scheduled rows. The independent
        // flow check sees their geometry directly.
        for input in [
            Concentric,
            BottomRows,
            BottomSkin,
            InternalBridge,
            ExternalBridge,
        ] {
            assert!(linked(Geometry(input), Extrusion), "{input:?}");
            assert!(linked(Geometry(input), CheckFlow), "{input:?}");
        }
        assert!(!linked(Extrusion, CheckFlow));
        assert!(linked(ShellSeams, Geometry(InternalBridge)));
        assert!(linked(Geometry(InternalSpan), BridgeDraft));
        assert!(linked(BridgeDraft, Geometry(InternalBridge)));
        assert!(linked(Geometry(Infill), SparseWalks));
        assert!(linked(Geometry(ConnectedInfill), Geometry(InternalBridge)));
        assert!(linked(Geometry(ConnectedInfill), Islands));
        assert!(linked(Geometry(InternalBridge), Order));
        // Studio compensates the closed slices, not their outlines on the object grid.
        assert!(!linked(Geometry(Regions), Geometry(Footprint)));
        assert!(linked(Geometry(SliceClosing), Geometry(Footprint)));
        assert!(linked(Geometry(Footprint), BottomRepair));
        assert!(linked(Geometry(SliceClosing), BottomRepair));
        assert!(linked(BottomRepair, OuterLoops));
        assert!(linked(OuterLoops, WallOffsets));
        assert!(linked(Geometry(Regions), Geometry(BottomMask)));
        assert!(!linked(Geometry(Footprint), Geometry(BottomMask)));
        assert!(linked(WallOffsets, Geometry(Walls)));
        assert!(linked(WallOffsets, Geometry(GapInterior)));
        assert!(linked(WallBands, Order));
        assert!(linked(Geometry(Walls), WallNesting));
        assert!(linked(WallNesting, Order));
        assert!(!linked(WallBands, WallNesting));
        assert!(linked(Order, RouteCandidates));
        assert!(linked(Schedule, SelectRoutes));
        assert!(linked(RouteCandidates, SelectRoutes));
        assert!(linked(Geometry(Regions), Geometry(InternalRegions)));
        assert!(linked(SelectRoutes, InfillCrossings));
        assert!(linked(RouteCandidates, InfillCrossings));
        assert!(!linked(Order, InfillCrossings));
        assert!(linked(Geometry(ConnectedInfill), InfillCrossings));
        for key in [InfillCrossings, InfillLinks] {
            assert!(linked(WallBands, key));
            assert!(linked(Geometry(InternalRegions), key));
        }
        assert!(linked(InfillCrossings, InfillLinks));
        assert!(!linked(SelectRoutes, InfillLinks));
        assert!(linked(InfillLinks, RetractGaps));
        assert!(linked(Deposits, RetractGaps));
        assert!(linked(RetractGaps, WipePaths));
        assert!(linked(WipePaths, Transfers));
        assert!(linked(Geometry(Regions), Geometry(HopAreas)));
        assert!(linked(Geometry(HopAreas), Crossings));
        assert!(linked(Deposits, Crossings));
        assert!(linked(RetractGaps, Crossings));
        assert!(!linked(WipePaths, Crossings));
        assert!(linked(Crossings, Transfers));
        assert!(linked(Retraction, WipeLimits));
        assert!(linked(WipeLimits, Kinematics));
        assert!(linked(Replay, CheckTravel));
        assert!(linked(CheckTravel, CheckMoves));
        assert!(linked(Transfers, Retraction));
        assert!(!linked(Travel, Retraction));
        assert!(!linked(Geometry(Walls), Geometry(Interior)));
    }

    #[test]
    fn shell_without_overlap_reads_the_visible_fill_boundary() {
        use Feature::*;
        let s = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        plate.add("a", mesh::Mesh::cuboid([0.; 3], [6., 6., 2.])).unwrap();
        let opts = slicer::Planning {
            vertical_shell: slicer::VerticalShell::Enabled,
            ..Default::default()
        };
        let plan = s.plan_with(
            &plate,
            Default::default(),
            Default::default(),
            &Default::default(),
            opts,
        );
        let r = s.slice(plan, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        let cards = layout(&r);
        let wires = edges(&r, &r.plan.branches[0], &cards);
        let linked = |a, b| wires.iter().any(|(from, to)| from.key == a && to.key == b);
        assert!(linked(Geometry(Interior), Geometry(VerticalShell)));
        assert!(linked(Geometry(VerticalShell), Reinforce));
        assert!(linked(Reinforce, Geometry(SparseArea)));
        assert!(linked(Reinforce, Geometry(TopArea)));
    }

    #[test]
    fn studio_island_order_is_local_to_slice_contours() {
        let s = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        plate
            .add("a", mesh::Mesh::cuboid([0.; 3], [10., 10., 2.]))
            .unwrap();
        let opts = slicer::Planning {
            routing: slicer::Routing::Studio,
            classic: Some(Default::default()),
            surfaces: Some(Default::default()),
            detect_narrow_internal_solid_infill: true,
            ..Default::default()
        };
        let plan = s.plan_with(
            &plate,
            Default::default(),
            Default::default(),
            &Default::default(),
            opts,
        );
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let cards = layout(&r);
        let b = &r.plan.branches[0];
        let wires = edges(&r, b, &cards);
        let linked = |a, b| wires.iter().any(|(from, to)| from.key == a && to.key == b);
        assert!(linked(Geometry(Feature::Regions), IslandOrder));
        assert!(linked(IslandOrder, Order));
        assert!(linked(Geometry(Feature::GapPaths), Order));
        assert!(linked(Geometry(Feature::GapStarts), Order));
        assert!(linked(Geometry(Feature::Concentric), Order));
        assert!(!linked(WallStarts, IslandOrder));
        assert!(
            !cards
                .iter()
                .any(|c| matches!(c.key, RouteCandidates | SelectRoutes))
        );
        let _ = super::super::stage_detail(&r, b, IslandOrder, LayerId(0), None);
    }

    #[test]
    fn studio_algorithms_stand_between_the_slices_and_the_features() {
        open_all_cards_of_studio(mesh::Mesh::cuboid([0.; 3], [12., 9., 3.]));
    }

    /// Half of the front is missing, so that only the layers from 4.4 mm have contours. Studio's
    /// stages have no runs for those below.
    #[test]
    fn cards_tell_that_studio_deletes_a_layer() {
        let whole = mesh::Mesh::cuboid([0.; 3], [13., 4.3, 5.]);
        let mut torn = mesh::Mesh::new();
        for (i, &[a, b, c]) in whole.positions.as_chunks().0.iter().enumerate() {
            if i != 4 {
                torn.push_triangle(a, b, c);
            }
        }
        let r = open_all_cards_of_studio(torn);
        let b = &r.plan.branches[0];
        let stage = super::super::producer(&r, node(b, Feature::BottomMask));
        for id in (0..r.layers.len()).map(LayerId) {
            assert_eq!(r.run.event(stage, Some(id)).is_none(), id.0 < 21, "{id:?}");
            assert_eq!(super::super::without_run(&r, b, id).contains("Studio deletes"), id.0 < 21, "{id:?}");
        }
        // An edit that empties a layer has a reason there, too.
        let before = open_all_cards_of_studio(whole);
        let previous = super::super::Previous::capture(Some(&before), &r);
        super::super::detail(&r, b, Feature::BottomMask, 0, Some(&previous));
        let (_, reason) = previous.compare(&r, b, Feature::BottomMask, LayerId(0)).unwrap();
        assert_ne!(reason, "None");
    }

    /// Every card tells something about every layer.
    fn open_all_cards_of_studio(part: mesh::Mesh) -> Report {
        use Feature::*;
        let s = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        plate.add("a", part).unwrap();
        let mut o = slicer::Planning {
            slice_closing_radius_um: 49,
            section_xy: slicer::SectionXY::Centered,
            bead_shape: slicer::BeadShape::Rounded,
            classic: Some(Default::default()),
            surfaces: Some(Default::default()),
            vertical_shell: slicer::VerticalShell::Enabled,
            detect_floating_vertical_shell: true,
            seam: slicer::Seam::Aligned,
            routing: slicer::Routing::Studio,
            support_check: Some(Default::default()),
            ..Default::default()
        };
        o.wall_resolution.max_deviation_um = 12;
        o.bridges.enabled = true;
        o.bridges.thick_external = false;
        o.machine.speed.overhang_wall_mm_s = Some(slicer::Speed::new(10));
        o.machine.speed.first_layer_mm_s = Some(slicer::Speed::new(50));
        o.job.slowdown.min_layer_ms = 8_000;
        o.reduce_infill_retraction = true;
        o.elephant_foot_um = 150;
        o.travel = slicer::Travel::Direct;
        o.wipe = slicer::WipeSettings { enabled: true, ..Default::default() };
        o.hop.height_um = 400;
        o.hop.strategy = slicer::HopStrategy::Auto;
        o.acceleration = slicer::AccelerationSettings { default: 10_000, top: 2000, ..Default::default() };
        let strength = slicer::Strength {
            infill_connections: slicer::InfillConnections::Studio,
            ..Default::default()
        };
        let plan = s.plan_with(&plate, Default::default(), strength, &Default::default(), o);
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let b = &r.plan.branches[0];
        assert!(b.is_native());
        let cards = layout(&r);
        let layers = r.layers.len();
        let previous = super::super::Previous::capture(Some(&r), &r);
        for a in &cards {
            let same = cards.iter().filter(|b| (a.row, a.col) == (b.row, b.col));
            assert_eq!(same.map(|c| c.key).collect::<Vec<_>>(), [a.key]);
            a.key.label(&r, b);
            a.key.status(&r, b, LayerId(0));
            match a.key {
                Geometry(f) => (0..layers).for_each(|i| {
                    super::super::detail(&r, b, f, i, Some(&previous));
                }),
                key => (0..layers).for_each(|i| {
                    super::super::stage_detail(&r, b, key, LayerId(i), Some(&previous));
                }),
            }
        }
        let wires = edges(&r, b, &cards);
        let named = |name| {
            Studio(b.studio_stages.iter().position(|s| s.name == name).unwrap())
        };
        let linked = |a, b| wires.iter().any(|(from, to)| from.key == a && to.key == b);
        assert!(linked(named("Classic walls"), named("Inside walls")));
        assert!(linked(named("Inside walls"), named("Fill groups")));
        assert!(linked(named("Fill groups"), named("Fills")));
        assert!(linked(named("Aligned seams"), StudioOrder));
        assert!(linked(StudioBrims, StudioOrder));
        assert!(linked(StudioOrder, Geometry(Walls)));
        assert!(linked(StudioOrder, StudioTravels));
        assert!(linked(StudioTravels, Transfers));
        assert!(linked(named("Overhangs under travels"), StudioTravels));
        assert!(linked(StudioTravels, StudioSpeeds));
        assert!(linked(StudioSpeeds, StudioText));
        assert!(linked(StudioText, StudioFan));
        assert!(linked(StudioText, Speed));
        assert!(linked(StudioFan, Cooling));
        assert!(linked(Speed, Kinematics));
        assert!(cards.iter().all(|c| !matches!(c.key, Slowdown | LocalTops | ExposedTops | Geometry(HopAreas))));
        r
    }

    #[test]
    fn graph_connects_every_visible_port_and_both_print_inputs() {
        use Feature::*;
        let s = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        let id = plate
            .add("a", mesh::Mesh::cuboid([0.; 3], [10., 10., 2.]))
            .unwrap();
        for n in 1..=3 {
            if n > 1 {
                plate.duplicate(id).unwrap();
            }
            let plan = s.plan(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
            );
            let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
            let cards = layout(&r);
            for b in &r.plan.branches {
                let wires = edges(&r, b, &cards);
                let inputs = |key| {
                    wires
                        .iter()
                        .filter(|(_, to)| to.key == key)
                        .map(|(from, _)| from.key)
                        .collect::<Vec<_>>()
                };
                assert_eq!(inputs(Split).len(), 3);
                assert!(inputs(Split).contains(&Geometry(Interior)));
                assert_eq!(inputs(Geometry(Infill)), [Geometry(SparseArea), Direction]);
                assert_eq!(
                    inputs(InfillContours),
                    [Geometry(SparseArea), Geometry(Infill)]
                );
                assert_eq!(
                    inputs(Geometry(ConnectedInfill)),
                    [Geometry(Infill), InfillContours, Geometry(Walls)]
                );
                assert!(inputs(Order).contains(&Geometry(ConnectedInfill)));
                assert!(!inputs(Order).contains(&Geometry(Infill)));
                assert_eq!(inputs(WallNesting), [Geometry(Walls)]);
                assert!(inputs(Order).contains(&WallNesting));
                assert_eq!(inputs(WallStarts), [Geometry(Walls)]);
                assert!(!cards.iter().any(|c| matches!(
                    c.key,
                    SeamVisibility
                        | SeamContours
                        | SeamCandidates
                        | SeamScores
                        | SeamAlignment
                        | SeamTargets
                )));
                assert!(inputs(Order).contains(&WallStarts));
                assert_eq!(inputs(Order).len(), 6);
                assert!(inputs(Order).contains(&Geometry(Walls)));
                assert_eq!(inputs(RouteCandidates), [Order]);
                assert!(inputs(SelectRoutes).contains(&RouteCandidates));
                assert!(inputs(SelectRoutes).contains(&Schedule));
                assert_eq!(inputs(SelectRoutes).contains(&Other), n > 1);
                assert!(inputs(Plate).contains(&SelectRoutes));
                assert!(inputs(Plate).contains(&RouteCandidates));
                assert_eq!(inputs(Plate).len(), if n > 1 { 3 } else { 2 });
                assert_eq!(inputs(Plate).contains(&Other), n > 1);
                assert!(inputs(Schedule).contains(&Order));
                assert_eq!(inputs(Schedule).contains(&Other), n > 1);
                assert!(!inputs(Schedule).contains(&Plate));
                assert_eq!(inputs(Deposits), [Plate, Schedule]);
                assert_eq!(inputs(Transfers), [Deposits]);
                assert_eq!(inputs(Travel), [Deposits, Transfers]);
                assert_eq!(inputs(Extrusion), [Travel]);
                assert_eq!(inputs(Speed), [Extrusion]);
                assert_eq!(inputs(Retraction), [Transfers]);
                assert_eq!(inputs(Limits), [Travel]);
                assert_eq!(inputs(Validation), [Travel]);
                assert_eq!(inputs(Kinematics), [Limits, Speed, Retraction]);
                assert_eq!(inputs(Timing), [Extrusion, Kinematics, Retraction]);
                assert_eq!(inputs(Filament), [Extrusion]);
                assert_eq!(inputs(Estimate), [Timing, Filament]);
                assert_eq!(inputs(Commands), [Travel, Extrusion, Kinematics, Retraction]);
                assert_eq!(inputs(Thermal), [Travel]);
                assert_eq!(inputs(Lifecycle), [Travel]);
                assert_eq!(inputs(LayerTimes), [Travel, Kinematics, Retraction]);
                assert_eq!(inputs(Cooling), [LayerTimes]);
                assert_eq!(inputs(Job), [Commands, Lifecycle, Thermal, Cooling]);
                assert_eq!(inputs(Gcode), [Job, Filament]);
                for c in &cards {
                    if !matches!(c.key, LayerHeights | Other) {
                        assert!(!inputs(c.key).is_empty(), "{:?}", c.key);
                    }
                    if !matches!(c.key, Estimate | Validation | Gcode) {
                        assert!(wires.iter().any(|(from, _)| from.key == c.key), "{:?}", c.key);
                    }
                }
            }
        }
    }

    #[test]
    fn slowdown_adds_one_node_and_routes_final_feeds_to_commands() {
        let s = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        plate.add("a", mesh::Mesh::cuboid([0.; 3], [7., 7., 1.])).unwrap();
        let mut o = slicer::Planning::default();
        o.job.slowdown.min_layer_ms = 30_000;
        let r = s
            .slice(
                s.plan_with(
                    &plate,
                    Default::default(),
                    Default::default(),
                    &Default::default(),
                    o,
                ),
                &AtomicBool::new(false),
            )
            .unwrap();
        let cards = layout(&r);
        let wires = edges(&r, &r.plan.branches[0], &cards);
        let inputs = |key| {
            wires
                .iter()
                .filter(|(_, to)| to.key == key)
                .map(|(from, _)| from.key)
                .collect::<Vec<_>>()
        };
        assert_eq!(inputs(Slowdown), [Travel, Kinematics, Limits, Speed, Retraction]);
        assert_eq!(inputs(LayerTimes), [Travel, Kinematics, Slowdown, Retraction]);
        assert_eq!(inputs(Timing), [Extrusion, Slowdown, Retraction]);
        assert_eq!(inputs(Commands), [Travel, Extrusion, Slowdown, Retraction]);
        assert!(
            cards
                .iter()
                .all(|a| { cards.iter().filter(|b| a.row == b.row && a.col == b.col).count() == 1 })
        );
        let readout = crate::playback::move_readout(&r.machine, 0);
        assert!(readout.contains("(cooling)"));
        assert!(!readout.contains("axis limit"));
    }

    #[test]
    fn schedule_edit_colors_scheduling_travel_and_affected_machine_stages() {
        let s = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        let id = plate
            .add("a", mesh::Mesh::cuboid([0.; 3], [10., 10., 2.]))
            .unwrap();
        plate.duplicate(id).unwrap();
        let run = |sequence| {
            let plan = s.plan_with(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
                slicer::Planning {
                    sequence,
                    ..Default::default()
                },
            );
            s.slice(plan, &AtomicBool::new(false)).unwrap()
        };
        run(slicer::Sequence::ByLayer);
        let r = run(slicer::Sequence::ByObject);
        for c in layout(&r) {
            let (_, color) = c.key.status(&r, &r.plan.branches[0], LayerId(0));
            let expected = match c.key {
                Direction => TEXT_DIM,
                Schedule | SelectRoutes | Plate | Deposits | Transfers | Travel | Extrusion
                | Speed | Retraction | Limits | Kinematics | Validation | Timing | Estimate
                | Commands | Job | LayerTimes | Cooling | Thermal | Gcode => 0xffbd70,
                _ => 0x65d79c,
            };
            assert_eq!(color, expected, "{:?}", c.key);
        }
    }
}
