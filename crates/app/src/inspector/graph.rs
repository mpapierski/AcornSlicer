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
    InfillCrossings,
    InfillLinks,
    Plate,
    Schedule,
    Deposits,
    RetractGaps,
    CheckTravel,
    Transfers,
    Travel,
    Extrusion,
    Filament,
    Speed,
    Retraction,
    LocalTops,
    Acceleration,
    Limits,
    Kinematics,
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
        let plate = r.plan.studio.of(b.id);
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
            InfillCrossings => &b.infill_crossings.as_ref().unwrap().node,
            InfillLinks => &b.infill_links.as_ref().unwrap().node,
            Plate => &r.plan.plate.node,
            Schedule => &r.plan.schedule.node,
            Deposits => &r.plan.deposits.node,
            RetractGaps => &r.plan.transfer_policy.decisions.node,
            CheckTravel => &r.plan.replay.as_ref().unwrap().travel.node,
            Transfers => &r.plan.transfers.node,
            Travel => &r.plan.print.node,
            Extrusion => &r.plan.extrusion.node,
            Filament => &r.plan.filament.node,
            Speed => &r.plan.speed.node,
            Retraction => &r.plan.retraction.node,
            LocalTops => &b.exposed_tops.as_ref().unwrap().node,
            Acceleration => &r.plan.acceleration.as_ref().unwrap().node,
            Limits => &r.plan.limits.node,
            Kinematics => &r.plan.kinematics.node,
            LayerTimes => &r.plan.layer_times.node,
            Thermal => &r.plan.thermal.node,
            Cooling => &r.plan.cooling.node,
            Lifecycle => &r.plan.lifecycle.node,
            Job => &r.plan.job.node,
            Shells => &b.support.mesh.node,
            WallBands => &b.wall_bands.as_ref().unwrap().node,
            WallBeads => &b.wall_beads.as_ref().unwrap().node,
            Islands => &b.support.islands.node,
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
                let port = &b.support.islands;
                if let Some(a) = r.run.layer_output(port, layer) {
                    if !a.missing.is_empty()
                        || !a.detached.is_empty()
                        || a.max_reach_um
                            > u64::from(slicer::SupportSettings::default().max_cantilever_um)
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
        (Filament, 0, 9),
        (Timing, 1, 9),
        (Commands, 2, 9),
        (Estimate, 0, 10),
        (LayerTimes, 1, 10),
        (Lifecycle, 2, 10),
        (Thermal, 0, 11),
        (Cooling, 1, 11),
        (Job, 1, 12),
    ];
    for (key, col, row) in &mut cards {
        match *key {
            Geometry(Walls) => *row = 2,
            Geometry(Interior) | Split => *col += 1,
            _ => {}
        }
    }
    cards.push((WallOffsets, 0, 1));
    if r.plan.procedures.is_some() {
        cards.extend([
            (Hook(hook, Step::Compile), 0, 13),
            (Hook(hook, Step::Bind), 1, 13),
            (Facts, 2, 13),
            (Hook(hook, Step::Project), 1, 14),
            (Hook(hook, Step::Expand), 2, 14),
        ]);
    }
    if let Some(c) = &r.plan.composition {
        if c.layout.is_some() {
            cards.push((PlateLayout, 0, 12));
        }
        if c.viewer.is_some() {
            cards.push((ViewerTags, 0, 14));
        }
        cards.extend([
            (PrinterCommands, 2, 12),
            (HookSchedule, 0, 15),
            (Compose, 1, 15),
        ]);
        if c.time.is_some() {
            // Studio reads the finished listing. Its times then go into it.
            cards.retain(|(key, _, _)| !matches!(key, Timing | Estimate));
            cards.iter_mut().filter(|c| c.0 == ViewerTags).for_each(|c| (c.1, c.2) = (2, 16));
            cards.extend([
                (StudioListing, 2, 15),
                (Progress, 0, 16),
                (PrintTime, 1, 16),
                (Estimate, 0, 17),
                (Gcode, 2, 17),
            ]);
        } else {
            cards.push((Gcode, 2, 15));
        }
    } else {
        cards.push((Gcode, 2, 12));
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
    if r.plan.acceleration.is_some() {
        for (_, _, row) in &mut cards {
            if *row >= 7 {
                *row += 1;
            }
        }
        cards.push((Acceleration, 1, 7));
    }
    if r.plan.branches.len() > 1 {
        cards.push((Other, 2, 5));
    }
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
    let start = cards.iter().find(|c| c.0 == Order).unwrap().2;
    for (_, _, row) in &mut cards {
        if *row >= start {
            *row += 1;
        }
    }
    cards.extend([(Shells, 0, start), (Islands, 1, start)]);
    // Visit membership branches off before the orders reach assembly.
    let order = cards.iter().find(|c| c.0 == Order).unwrap().2;
    let plate = order + 1;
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
    for (key, _, row) in &mut cards {
        if *row > travel_row || *key == Transfers {
            *row += 2;
        }
    }
    cards.push((RetractGaps, 0, travel_row + 1));
    if r.plan.branches.first().is_some_and(|b| b.exposed_tops.is_some()) {
        let start = cards.iter().find(|c| c.0 == Order).unwrap().2;
        for (_, _, row) in &mut cards {
            if *row >= start {
                *row += 1;
            }
        }
        cards.push((LocalTops, 1, start));
    }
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
                    | WallBeads
                    | Geometry(Feature::SolidPaths),
                ) => {}
                (Plate, _) => return,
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
                    visible.insert(branch.support.mesh.node.id, Some(card));
                    visible.insert(branch.support.islands.node.id, Some(card));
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
                        if let Hook(i, step) = key {
                            s.procedure_view.select(i, step);
                        }
                        if !active {
                            match key {
                                Extrusion | Filament => s.playback.color = viewport::ColorMode::Extrusion,
                                Speed => s.playback.color = viewport::ColorMode::Requested,
                                Acceleration | Limits | Kinematics | Cooling | Timing => {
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
            let facts = [Travel, StudioOrder, StudioTravels, Deposits, BottomRepair, StudioBrims];
            assert_eq!(inputs(Facts), facts);
            assert_eq!(inputs(Hook(i, Step::Bind)), [Hook(i, Step::Compile)]);
            assert_eq!(inputs(Hook(i, Step::Project)), [Hook(i, Step::Bind), Facts]);
            assert_eq!(inputs(Hook(i, Step::Expand)), [Hook(i, Step::Project)]);
            assert_eq!(inputs(Gcode), [Job, Filament]);
            assert_eq!(inputs(Listing), [Gcode]);
            assert_eq!(inputs(Parse), [Gcode, Listing]);
            assert_eq!(inputs(Replay), [Parse]);
            assert_eq!(inputs(CheckFlow), [Travel, StudioOrder, BottomRepair, Schedule, Gcode, Replay]);
            // The lines of the printer may follow the last way of each layer.
            for input in [Gcode, Replay, Job, Filament, Travel, CheckFlow, CheckTravel] {
                assert!(inputs(CheckMoves).contains(&input), "{input:?}");
            }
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
            assert_eq!(inputs(HookSchedule), [Travel, StudioOrder, StudioTravels, Deposits]);
            assert_eq!(inputs(PrinterCommands), [Travel, StudioOrder, StudioTravels, Deposits]);
            let mut compose = vec![Job, HookSchedule, PrinterCommands];
            if i == 0 {
                compose.push(Hook(i, Step::Expand));
            }
            assert_eq!(inputs(Compose), compose);
            // Without the limits of the printer there is no time to show.
            assert!(cards.iter().all(|card| !matches!(card.key, Progress | PrintTime)));
            let listing = [Job, Compose, StudioOrder, StudioTravels, Deposits, StudioText, StudioFan];
            assert_eq!(inputs(Gcode), listing);
            assert!(inputs(CheckMoves).contains(&PrinterCommands));
            assert_eq!(inputs(HookLines), [Gcode]);
            assert_eq!(inputs(CheckX1c), [HookLines, Facts]);
            assert!(inputs(CheckMoves).contains(&CheckX1c));
            assert_eq!(Compose.status(&r, b, LayerId(0)).0, "Blocked");
            assert_eq!(Gcode.status(&r, b, LayerId(0)).0, "Blocked");
        }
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
        let mut o = slicer::Planning::default();
        o.machine.speed.overhang_wall_mm_s = Some(slicer::Speed::new(10));
        o.machine.speed.first_layer_mm_s = Some(slicer::Speed::new(50));
        o.job.slowdown.min_layer_ms = 8_000;
        o.reduce_infill_retraction = true;
        o.elephant_foot_um = 150;
        o.wipe = slicer::WipeSettings { enabled: true, ..Default::default() };
        o.hop.height_um = 400;
        o.hop.strategy = slicer::HopStrategy::Auto;
        o.acceleration = slicer::AccelerationSettings { default: 10_000, top: 2000, ..Default::default() };
        let plan = s.plan_with(&plate, Default::default(), Default::default(), &Default::default(), o);
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let b = &r.plan.branches[0];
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
        assert!(linked(LayerHeights, Geometry(Contours)));
        assert!(linked(Geometry(Contours), Geometry(SliceClosing)));
        assert!(linked(Geometry(SliceClosing), Geometry(Footprint)));
        assert!(linked(Geometry(Footprint), BottomRepair));
        assert!(linked(BottomRepair, Geometry(Regions)));
        assert!(linked(Acceleration, Limits));
        assert!(linked(Travel, Landings));
        assert!(linked(Geometry(Contours), Shells));
        for check in [Landings, Shells, Islands] {
            assert!(linked(check, Validation), "{check:?}");
        }
        r
    }

    #[test]
    fn graph_connects_every_visible_port_and_both_print_inputs() {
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
                let others = (n > 1).then_some(Other);
                assert_eq!(inputs(Geometry(Feature::Contours)), [LayerHeights]);
                for input in [Geometry(Feature::SolidPaths), Order, WallBeads].into_iter().chain(others) {
                    assert!(inputs(Plate).contains(&input), "{input:?}");
                }
                assert_eq!(inputs(Deposits), [Plate, Schedule]);
                assert_eq!(inputs(Travel), [Deposits, Transfers]);
                assert_eq!(inputs(Limits), [Travel]);
                assert_eq!(inputs(Landings), [Travel]);
                for input in [Travel, Landings, Shells, Islands].into_iter().chain(others) {
                    assert!(inputs(Validation).contains(&input), "{input:?}");
                }
                assert_eq!(inputs(Timing), [Extrusion, Kinematics, Retraction]);
                assert_eq!(inputs(Filament), [Extrusion]);
                assert_eq!(inputs(Estimate), [Timing, Filament]);
                assert_eq!(inputs(Lifecycle), [Travel]);
                assert_eq!(inputs(Gcode), [Job, Filament]);
                for c in &cards {
                    // The mesh has no card.
                    let of_mesh = matches!(c.key, Studio(i) if b.studio_stages[i].name == "Surface visibility");
                    if !matches!(c.key, LayerHeights | Other) && !of_mesh {
                        assert!(!inputs(c.key).is_empty(), "{:?}", c.key);
                    }
                    // Results that are there to be looked at, and the last ones.
                    let shown = matches!(
                        c.key,
                        Geometry(_) | Split | WallOffsets | ShellSeams | WallStarts | RetractGaps | Estimate | Validation | Gcode
                    );
                    assert!(shown || wires.iter().any(|(from, _)| from.key == c.key), "{:?}", c.key);
                }
            }
        }
    }

    #[test]
    fn a_move_tells_that_it_is_slower_for_cooling() {
        let s = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        plate.add("a", mesh::Mesh::cuboid([0.; 3], [7., 7., 1.])).unwrap();
        let mut o = slicer::Planning::default();
        let mut readout = |min_layer_ms| {
            o.job.slowdown.min_layer_ms = min_layer_ms;
            let plan = s.plan_with(&plate, Default::default(), Default::default(), &Default::default(), o);
            let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
            let printed = |m: &slicer::Move| m.layer.0 == 2 && m.kind != slicer::MoveKind::Travel;
            crate::playback::move_readout(&r.machine, r.machine.print.moves.iter().position(printed).unwrap())
        };
        let [quick, slow] = [0, 30_000].map(&mut readout);
        assert!(quick.contains("45 mm/s  ·") && !quick.contains("cooling"), "{quick}");
        assert!(slow.contains("45 mm/s → 10.00 mm/s (cooling)"), "{slow}");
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
                // The objects, their shells and the cards of others do no work of their own.
                Shells | Other => TEXT_DIM,
                StudioOrder | StudioTravels | StudioSpeeds | StudioText | StudioFan | Schedule | Deposits
                | Transfers | RetractGaps | Travel | Landings | Extrusion | Speed | Retraction | Limits | Kinematics
                | Validation | Timing | Estimate | Commands | Job | LayerTimes | Lifecycle | Cooling | Thermal
                | Gcode => 0xffbd70,
                _ => 0x65d79c,
            };
            assert_eq!(color, expected, "{:?}", c.key);
        }
    }
}
