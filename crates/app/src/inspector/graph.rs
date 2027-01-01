//! The plan as cards with wires between them. The wires follow the inputs of the stages, through
//! the projections between them. Where a card stands follows from its section and its wires.
use super::cards::{counted, label_issues, stage_status};
use super::outputs::{Output, feature, node, producer};
use super::procedures::Step;
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, PathBuilder, Window, canvas, div, point, prelude::*, px, rgb};
use slicer::{Branch, LayerId, Node, Report, StageStats, StageView};
use std::collections::{HashMap, HashSet};
use viewport::{ColorMode, Feature};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Selection {
    LayerHeights,
    /// Outlines, areas or paths that the viewport draws for all layers.
    Geometry(Feature),
    Shells,
    BottomRepair,
    /// One of Bambu Studio's algorithms for the object.
    Studio(usize),
    /// The objects that are not shown.
    Other,
    StudioBrims,
    StudioOrder,
    /// All paths of the object on a layer, in their order.
    Paths,
    Islands,
    Plate,
    Deposits,
    StudioTravels,
    Transfers,
    RetractGaps,
    Travel,
    Landings,
    Extrusion,
    Filament,
    StudioSpeeds,
    StudioText,
    StudioFan,
    Speed,
    Retraction,
    Acceleration,
    Limits,
    Kinematics,
    Validation,
    LayerTimes,
    Cooling,
    Thermal,
    Lifecycle,
    Job,
    Timing,
    Commands,
    PlateLayout,
    Facts,
    Hook(usize, Step),
    HookSchedule,
    PrinterCommands,
    Compose,
    /// The G-code before the times are in it.
    StudioListing,
    PrintTime,
    Progress,
    ViewerTags,
    Gcode,
    Estimate,
    Listing,
    Parse,
    Replay,
    ControlWords,
    HookLines,
    CheckTravel,
    CheckFlow,
    CheckLimits,
    CheckX1c,
    CheckLabels,
    CheckMoves,
    Gate(usize),
    Eligibility,
    ExportFile,
}
use Selection::*;

/// Cards that belong together, in the order of their work.
struct Section {
    title: &'static str,
    cards: Vec<Selection>,
}

/// The cards of a plan, seen from one object. Each has a stage that runs.
fn sections(r: &Report, b: &Branch, hook: usize) -> Vec<Section> {
    use Feature::*;
    let plan = &r.plan;
    let on = |card: Selection, there: bool| there.then_some(card);
    let mut all = Vec::new();
    let mut add = |title, cards: Vec<Option<Selection>>| {
        let cards: Vec<_> = cards.into_iter().flatten().collect();
        if !cards.is_empty() {
            all.push(Section { title, cards });
        }
    };
    add("Outlines", vec![
        Some(LayerHeights),
        Some(Geometry(Contours)),
        Some(Shells),
        Some(Geometry(SliceClosing)),
        on(Geometry(Footprint), plan.planning.elephant_foot_um > 0),
        Some(BottomRepair),
        Some(Geometry(Regions)),
    ]);
    add("Walls, fills and seams", (0..b.studio_stages.len()).map(Studio).map(Some).collect());
    let areas = [Interior, TopMask, BottomMask, SparseArea, TopArea, BottomArea, InternalSpan, ExternalSpan];
    add("Areas in the view", areas.map(Geometry).map(Some).to_vec());
    add("Order of the paths", vec![
        on(Other, plan.branches.len() > 1),
        Some(StudioBrims),
        Some(StudioOrder),
        Some(Paths),
    ]);
    let paths = [Walls, Gaps, SolidPaths, Infill, TopSkin, BottomSkin, InternalBridge, ExternalBridge];
    add("Paths in the view", paths.map(Geometry).map(Some).to_vec());
    add("Moves", vec![
        Some(Plate),
        Some(Deposits),
        Some(StudioTravels),
        Some(Transfers),
        Some(RetractGaps),
        Some(Travel),
        Some(Islands),
        Some(Landings),
        Some(Validation),
    ]);
    add("Material, speed and cooling", vec![
        Some(Extrusion),
        Some(Filament),
        Some(Retraction),
        Some(StudioSpeeds),
        Some(StudioText),
        Some(StudioFan),
        Some(Speed),
        plan.acceleration.as_ref().map(|_| Acceleration),
        Some(Limits),
        Some(Kinematics),
        Some(LayerTimes),
        Some(Cooling),
    ]);
    let scripts = plan.composition.as_ref();
    let times = scripts.is_some_and(|c| c.time.is_some());
    add("Print job", vec![
        Some(Thermal),
        Some(Lifecycle),
        Some(Commands),
        Some(Job),
        // Else the time is that of the listing.
        on(Timing, !times),
    ]);
    let hooks = plan.procedures.is_some();
    add("Scripts of the printer", vec![
        scripts.and_then(|c| c.layout.as_ref()).map(|_| PlateLayout),
        on(Facts, hooks),
        on(Hook(hook, Step::Compile), hooks),
        on(Hook(hook, Step::Bind), hooks),
        on(Hook(hook, Step::Project), hooks),
        on(Hook(hook, Step::Expand), hooks),
        on(HookSchedule, scripts.is_some()),
        on(PrinterCommands, scripts.is_some()),
        on(Compose, scripts.is_some()),
    ]);
    add("G-code", vec![
        on(StudioListing, times),
        on(PrintTime, times),
        on(Progress, times),
        scripts.and_then(|c| c.viewer.as_ref()).map(|_| ViewerTags),
        Some(Gcode),
        Some(Estimate),
    ]);
    if let Some(replay) = &plan.replay {
        add("Checks of the G-code", vec![
            Some(Listing),
            Some(Parse),
            Some(Replay),
            replay.controller.as_ref().map(|_| ControlWords),
            replay.x1c.as_ref().map(|_| HookLines),
            on(CheckTravel, r.transfer_audit().is_some()),
            Some(CheckFlow),
            replay.controller.as_ref().map(|_| CheckLimits),
            replay.x1c.as_ref().map(|_| CheckX1c),
            replay.labels.as_ref().map(|_| CheckLabels),
            Some(CheckMoves),
        ]);
    }
    if let Some(export) = &plan.export {
        let gates = (0..export.gates.len()).map(Gate);
        add("File", gates.chain([Eligibility, ExportFile]).map(Some).collect());
    }
    all
}

fn cards(r: &Report, b: &Branch, hook: usize) -> impl Iterator<Item = Selection> + use<> {
    sections(r, b, hook).into_iter().flat_map(|section| section.cards)
}

/// The stages of an object that have only a digest for other previews.
pub(super) fn stages_of<'a>(r: &'a Report, b: &'a Branch) -> [&'a Node; 3] {
    [Shells, Paths, Islands].map(|card| producer(r, card.port(r, b)))
}

/// Those that run once for the plate. Procedures have a history of their own, and the blocks of
/// the listing have none.
pub(super) fn stages_of_plate(r: &Report) -> Vec<&Node> {
    let Some(b) = r.plan.branches.first() else { return Vec::new() };
    let output = |card: Selection| match card.output(r, b) {
        Some(Output::Whole(node)) => Some(node),
        _ => None,
    };
    cards(r, b, 0).filter_map(output).collect()
}

impl Selection {
    /// The stage, if it can tell and draw its result for a layer.
    pub(crate) fn view<'a>(self, r: &'a Report, b: &'a Branch) -> Option<&'a StageView> {
        let plate = r.plan.studio.of(b.id);
        match self {
            Studio(i) => b.studio_stages.get(i),
            LayerHeights => Some(&b.layer_heights),
            BottomRepair => Some(&b.bottom_repair),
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

    /// Whether the card is about the layers of the object.
    fn is_of_object(self) -> bool {
        matches!(
            self,
            LayerHeights
                | Geometry(_)
                | Shells
                | BottomRepair
                | Studio(_)
                | StudioBrims
                | StudioOrder
                | Paths
                | Islands
                | StudioTravels
                | StudioSpeeds
        )
    }

    /// Whether to go from the card to the listing. Such a card leaves the chosen move as it is.
    pub(super) fn is_of_listing(self) -> bool {
        matches!(
            self,
            StudioText
                | StudioFan
                | Commands
                | Job
                | Lifecycle
                | Thermal
                | Cooling
                | HookSchedule
                | PrinterCommands
                | Compose
                | StudioListing
                | PrintTime
                | Progress
                | ViewerTags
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
        )
    }

    /// Nothing reads these. They show what other stages gave.
    fn is_shown_only(self) -> bool {
        match self {
            Geometry(f) => f.is_path() || f.is_area(),
            _ => false,
        }
    }

    /// The stage of the card, or the projection that shows its result.
    pub(super) fn port<'a>(self, r: &'a Report, b: &'a Branch) -> &'a Node {
        let plan = &r.plan;
        let replay = || plan.replay.as_ref().unwrap();
        let scripts = || plan.composition.as_ref().unwrap();
        let export = || plan.export.as_ref().unwrap();
        match self {
            Geometry(f) => node(b, f),
            LayerHeights | BottomRepair | Studio(_) | StudioBrims | StudioOrder | StudioTravels
            | StudioSpeeds | StudioText | StudioFan => self.view(r, b).unwrap(),
            // All that the walls of the plan are taken from.
            Paths => &b.walls.node.inputs[0],
            Shells => &b.support.mesh.node,
            Islands => &b.support.islands.node,
            Plate => &plan.plate.node,
            Deposits => &plan.deposits.node,
            RetractGaps => &plan.transfer_policy.decisions.node,
            Transfers => &plan.transfers.node,
            Travel => &plan.print.node,
            Landings => &plan.landings.node,
            Validation => &plan.validation.node,
            Extrusion => &plan.extrusion.node,
            Filament => &plan.filament.node,
            Speed => &plan.speed.node,
            Retraction => &plan.retraction.node,
            Acceleration => &plan.acceleration.as_ref().unwrap().node,
            Limits => &plan.limits.node,
            Kinematics => &plan.kinematics.node,
            LayerTimes => &plan.layer_times.node,
            Cooling => &plan.cooling.node,
            Thermal => &plan.thermal.node,
            Lifecycle => &plan.lifecycle.node,
            Job => &plan.job.node,
            Timing => &plan.timing.node,
            Estimate => &plan.estimate.node,
            Commands => &plan.commands.node,
            Gcode => &plan.gcode.node,
            Listing => &replay().blocks.node,
            Parse => &replay().parse.node,
            Replay => &replay().replay.node,
            ControlWords => &replay().controller_words.as_ref().unwrap().node,
            HookLines => &replay().hook_lines.as_ref().unwrap().node,
            CheckTravel => &replay().travel.node,
            CheckFlow => &replay().flow.node,
            CheckLimits => &replay().controller.as_ref().unwrap().node,
            CheckX1c => &replay().x1c.as_ref().unwrap().node,
            CheckLabels => &replay().labels.as_ref().unwrap().node,
            CheckMoves => &replay().check.node,
            HookSchedule => &scripts().schedule.node,
            PrinterCommands => &scripts().commands.node,
            Compose => &scripts().compose.node,
            PlateLayout => &scripts().layout.as_ref().unwrap().node,
            ViewerTags => &scripts().viewer.as_ref().unwrap().node,
            StudioListing => &scripts().listing.as_ref().unwrap().node,
            PrintTime => &scripts().time.as_ref().unwrap().node,
            Progress => &scripts().progress.node,
            Facts => &plan.procedures.as_ref().unwrap().facts.node,
            Hook(i, step) => step.node(&plan.procedures.as_ref().unwrap().hooks[i]),
            Gate(i) => &export().gates[i].node,
            Eligibility => &export().checked.node,
            ExportFile => &export().file.node,
            Other => unreachable!("other objects are one card"),
        }
    }

    /// What the card tells about. None for those that do not run for layers or the plate.
    pub(super) fn output<'a>(self, r: &'a Report, b: &'a Branch) -> Option<Output<'a>> {
        Some(match self {
            Geometry(f) => Output::Feature(b, f),
            Shells | Paths | Islands => Output::Layers(producer(r, self.port(r, b))),
            Hook(..) | Other | Parse | Replay => return None,
            _ => match self.view(r, b) {
                Some(view) => Output::View(view),
                None => Output::Whole(producer(r, self.port(r, b))),
            },
        })
    }

    pub(super) fn label(self, r: &Report, b: &Branch) -> String {
        match self {
            Geometry(Feature::Walls) => counted(b.strength.walls.into(), "wall"),
            Geometry(Feature::Infill) => format!("{}% infill", b.strength.density.percent()),
            Geometry(f) => f.label().into(),
            Shells => "Mesh".into(),
            Islands => "Islands".into(),
            Other => format!("+{} more", r.plan.branches.len() - 1),
            HookSchedule => "Hook order".into(),
            PrinterCommands => "Printer lines".into(),
            Studio(i) => match b.studio_stages[i].name {
                // Too long for a card.
                "Overhangs under travels" => "Travel overhangs",
                name => name,
            }
            .into(),
            _ => self.port(r, b).name.into(),
        }
    }

    pub(crate) fn available(self, r: &Report, object: Option<mesh::ObjectId>, hook: usize) -> bool {
        let mut branches = r.plan.branches.iter().filter(|b| Some(b.id) == object);
        branches.any(|b| cards(r, b, hook).any(|card| card == self))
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

    /// What is wrong with the result, if anything is.
    fn alarm(self, r: &Report, b: &Branch, layer: LayerId) -> Option<&'static str> {
        let blocked = !r.gcode.diagnostics.is_empty();
        let mismatch = match self {
            _ if self.failure(r).is_some() => return Some("Blocked"),
            Compose => {
                let scripts = r.run.output(&r.plan.composition.as_ref()?.compose)?;
                return (!scripts.diagnostics.is_empty()).then_some("Blocked");
            }
            Shells => {
                let mesh = &r.run.output(&b.cut)?.mesh;
                let broken = mesh.unbalanced_edges + mesh.invalid_faces + mesh.unsliced_shells;
                return (mesh.shells == 0 || broken > 0).then_some("Check mesh");
            }
            Islands => {
                let audit = r.run.layer_output(&b.support.islands, layer)?;
                let limit = u64::from(slicer::SupportSettings::default().max_cantilever_um);
                let free = !audit.missing.is_empty() || !audit.detached.is_empty() || audit.max_reach_um > limit;
                return if free { Some("Check paths") } else { (!audit.details.is_empty()).then_some("Detail loss") };
            }
            Landings => {
                let ends = r.run.output(&r.plan.landings)?;
                return (!ends.unsupported_moves.is_empty()).then_some("Check ends");
            }
            Validation => return super::warnings::any(r).then_some("Warnings"),
            CheckTravel => r.transfer_audit().is_some_and(|c| !c.issues.is_empty()),
            CheckFlow => r.flow_audit().is_some_and(|c| !c.issues.is_empty()),
            CheckLimits => r.controller_audit().is_some_and(|c| !c.issues.is_empty()),
            CheckX1c => r.x1c_audit().is_some_and(|c| !c.issues.is_empty()),
            CheckLabels => label_issues(r).is_some_and(|issues| !issues.is_empty()),
            CheckMoves => r.checks().is_some_and(|c| c.errors() > 0),
            Gcode | Listing | Parse | Replay => false,
            _ => return None,
        };
        if mismatch { Some("Mismatch") } else { blocked.then_some("Blocked") }
    }

    fn status(self, r: &Report, b: &Branch, layer: LayerId) -> (String, u32) {
        if let Some(alarm) = self.alarm(r, b, layer) {
            return (alarm.into(), WARN);
        }
        match self {
            Geometry(Feature::Footprint) if layer.0 > 0 => ("Bypassed".into(), TEXT_DIM),
            Geometry(f) if self.is_shown_only() => {
                let (_, color) = stage_status(r.run.stats(producer(r, node(b, f))));
                let shown = feature(r, b, f, layer);
                let noun = if f.is_path() { "line" } else { "outline" };
                (shown.map_or("No layer".into(), |(_, n)| counted(n, noun)), color)
            }
            Other => {
                let mut total = StageStats::default();
                for other in r.plan.branches.iter().filter(|other| other.id != b.id) {
                    let stats = r.run.stats(producer(r, &other.walls.node));
                    total.logical += stats.logical;
                    total.computed += stats.computed;
                    total.joined += stats.joined;
                    total.reused += stats.reused;
                }
                stage_status(total)
            }
            _ => stage_status(r.run.stats(producer(r, self.port(r, b)))),
        }
    }
}

const WIDTH: f32 = 100.;
const HEIGHT: f32 = 42.;
const PITCH: f32 = 58.;
/// Above the cards of a section.
const TITLE: f32 = 30.;
const COLUMNS: usize = 3;

#[derive(Clone, Copy)]
struct Card {
    key: Selection,
    col: usize,
    row: usize,
    /// The upper edge.
    y: f32,
}
impl Card {
    /// The middle.
    fn x(self) -> f32 {
        60. + self.col as f32 * 112.
    }
}

type Wire = (Selection, Selection);

/// Where everything stands.
struct Layout {
    cards: Vec<Card>,
    /// Each with the middle of its line.
    titles: Vec<(&'static str, f32)>,
    wires: Vec<Wire>,
    height: f32,
}

impl Layout {
    /// Three cards in a row, in the order of their work. A wire goes down, or to the next card in
    /// the row: one that would go over another card begins a new row.
    fn new(r: &Report, b: &Branch, hook: usize) -> Self {
        let sections = sections(r, b, hook);
        let wires = wires(r, b, &sections);
        let (mut placed, mut titles) = (Vec::<Card>::new(), Vec::new());
        let (mut row, mut y) = (0, 0.);
        for Section { title, cards } in sections {
            titles.push((title, y + TITLE / 2.));
            y += TITLE;
            let mut col = 0;
            for key in cards {
                let over = placed.iter().rev().take(col).skip(1);
                let over: Vec<_> = over.map(|card| (card.key, key)).collect();
                if col == COLUMNS || wires.iter().any(|wire| over.contains(wire)) {
                    (col, row, y) = (0, row + 1, y + PITCH);
                }
                placed.push(Card { key, col, row, y });
                col += 1;
            }
            (row, y) = (row + 1, y + PITCH);
        }
        Self { cards: placed, titles, wires, height: y }
    }

    fn lines(&self) -> Vec<(Card, Card)> {
        let of = |key| *self.cards.iter().find(|card| card.key == key).unwrap();
        self.wires.iter().map(|&(from, to)| (of(from), of(to))).collect()
    }
}

/// Which cards read which others.
fn wires(r: &Report, b: &Branch, sections: &[Section]) -> Vec<Wire> {
    let cards = || sections.iter().flat_map(|section| section.cards.iter().copied());
    let mut visible = HashMap::new();
    // The other procedures end at their expansion. Else their print facts would look like a direct
    // input of Compose.
    for hook in r.plan.procedures.iter().flat_map(|p| &p.hooks) {
        visible.insert(hook.expand.node.id, None);
    }
    for other in r.plan.branches.iter().filter(|other| other.id != b.id) {
        let own = [Geometry(Feature::Regions), Shells, Paths, Islands].map(|card| card.port(r, other).id);
        let cut = other.cut.node.id;
        visible.extend(other.stage_views().map(|view| view.id).chain(own).chain([cut]).map(|id| (id, Some(Other))));
    }
    for card in cards().filter(|card| *card != Other && !card.is_shown_only()) {
        visible.insert(card.port(r, b).id, Some(card));
    }
    let mut all = Vec::new();
    for to in cards().filter(|card| *card != Other) {
        let (mut seen, mut from) = (HashSet::new(), Vec::new());
        let mut open: Vec<&Node> = card_inputs(to.port(r, b));
        while let Some(input) = open.pop() {
            if !seen.insert(input.id) {
                continue;
            }
            match visible.get(&input.id) {
                Some(&card) => from.extend(card),
                None => open.extend(card_inputs(input)),
            }
        }
        // Most stages know the heights of all layers. Paths and areas have the layers, too, that
        // Studio deletes.
        from.retain(|&from| match from {
            LayerHeights => to == Geometry(Feature::Contours),
            Geometry(Feature::Regions) => to != Paths && !to.is_shown_only(),
            _ => true,
        });
        let mut known = HashSet::new();
        from.retain(|&from| known.insert(from));
        all.extend(from.into_iter().map(|from| (from, to)));
    }
    all
}

/// From the last to the first.
fn card_inputs(node: &Node) -> Vec<&Node> {
    node.inputs.iter().rev().map(|input| &**input).collect()
}

fn paint_wire(
    a: Card,
    b: Card,
    origin: gpui::Point<gpui::Pixels>,
    selected: Option<Selection>,
    window: &mut Window,
) {
    let bright = selected.is_some_and(|s| s == a.key || s == b.key);
    let color = rgb(if bright { 0xf0f5ff } else { 0xadb4c1 });
    let p = |x, y| origin + point(px(x), px(y));
    let mut path = PathBuilder::stroke(px(if bright { 2.2 } else { 1.4 }));
    let (x, y, u, v) = (a.x(), a.y + HEIGHT, b.x(), b.y);
    let mut horizontal = 0.;
    let tip = if a.row == b.row {
        horizontal = (u - x).signum();
        path.move_to(p(x + horizontal * WIDTH / 2., v + HEIGHT / 2.));
        p(u - horizontal * WIDTH / 2., v + HEIGHT / 2.)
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
        p(entry, v)
    } else {
        let offset = ((a.col as f32 - b.col as f32) * 17.).clamp(-34., 34.);
        let dest = u + offset;
        let start = x - offset;
        path.move_to(p(start, y));
        path.cubic_bezier_to(p(dest, v - 5.), p(start, y + 10.), p(dest, v - 14.));
        p(dest, v)
    };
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

    /// Opens a card, or closes the one that is open.
    fn choose_card(&mut self, key: Selection, layers: usize, cx: &mut Context<Self>) {
        if key == Other {
            return self.choose_branch(1, cx);
        }
        let opens = self.inspection != Some(key);
        self.inspection = opens.then_some(key);
        if !key.is_of_listing() {
            self.playback.current = None;
        }
        if let Hook(i, step) = key {
            self.procedure_view.select(i, step);
        }
        if opens {
            match key {
                Extrusion | Filament => self.playback.color = ColorMode::Extrusion,
                Speed => self.playback.color = ColorMode::Requested,
                Acceleration | Limits | Kinematics | Cooling | Timing => self.playback.color = ColorMode::Speed,
                _ => {}
            }
            self.summary_scroll.scroll_to_bottom();
            if key.is_of_object() && (1..=self.top_layer).contains(&layers) {
                self.set_top_layer(layers - 1, cx);
            }
        }
        self.changed(cx);
    }

    pub(super) fn graph(&self, r: &Report, b: &Branch, cx: &mut Context<Self>) -> Div {
        let layout = Layout::new(r, b, self.procedure_view.hook);
        let lines = layout.lines();
        let selection = self.inspection;
        let layers = super::outputs::layers_of(r, b);
        let mut graph = div().relative().flex_none().w(px(344.)).h(px(layout.height)).child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    for (a, b) in lines {
                        paint_wire(a, b, bounds.origin, selection, window);
                    }
                },
            )
            .absolute()
            .size_full(),
        );
        for (title, y) in layout.titles {
            graph = graph.child(
                div()
                    .absolute()
                    .left(px(8.))
                    .top(px(y - 9.))
                    .px_1()
                    .bg(rgb(PANEL_BG))
                    .text_color(rgb(TEXT_DIM))
                    .text_size(px(11.))
                    .child(title),
            );
        }
        for (index, card) in layout.cards.into_iter().enumerate() {
            let key = card.key;
            let active = selection == Some(key);
            let (status, color) = key.status(r, b, LayerId(self.top_layer));
            graph = graph.child(
                div()
                    .id(("pipeline-node", index))
                    .absolute()
                    .left(px(card.x() - WIDTH / 2.))
                    .top(px(card.y))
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
                            .when(matches!(key, Studio(_)), |d| d.text_size(px(11.)))
                            .child(key.label(r, b)),
                    )
                    .child(div().text_color(rgb(color)).text_xs().child(status))
                    .on_click(cx.listener(move |s, _, _, cx| s.choose_card(key, layers, cx))),
            );
        }
        graph
    }
}

#[cfg(test)]
pub(super) mod combinations;
#[cfg(test)]
mod tests {
    use super::super::cards::{card, without_run};
    use super::super::history::Previous;
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn layout(r: &Report) -> Layout {
        Layout::new(r, &r.plan.branches[0], 0)
    }

    impl Layout {
        fn inputs(&self, key: Selection) -> Vec<Selection> {
            self.wires.iter().filter(|(_, to)| *to == key).map(|(from, _)| *from).collect()
        }

        /// The wires go down, or to the next card in a row, so that a reader can follow them.
        pub(super) fn check(&self) {
            for (i, a) in self.cards.iter().enumerate() {
                let same = self.cards[..i].iter().find(|b| (a.row, a.col) == (b.row, b.col) || a.key == b.key);
                assert!(same.is_none(), "{:?} is where {:?} is", a.key, same.map(|card| card.key));
            }
            for (from, to) in self.lines() {
                let next = from.row == to.row && from.col + 1 == to.col;
                assert!(from.row < to.row || next, "from {:?} to {:?}", from.key, to.key);
            }
            assert!(self.cards.iter().all(|card| card.y + HEIGHT <= self.height));
        }
    }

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
        let layout = layout(r);
        layout.check();
        let connected = |a, b| layout.wires.contains(&(a, b));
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
        for shown in layout.cards.iter().filter(|shown| !matches!(shown.key, Hook(..))) {
            assert!(!card(r, &r.plan.branches[0], shown.key, LayerId(0), None).text().is_empty());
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
            let layout = Layout::new(&r, b, i);
            layout.check();
            let inputs = |key| layout.inputs(key);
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
            assert_eq!(inputs(CheckFlow), [Travel, Paths, StudioOrder, Gcode, Replay]);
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
            policy: FirmwarePolicy::X1Carbon,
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
            let layout = Layout::new(&r, b, i);
            layout.check();
            let inputs = |key| layout.inputs(key);
            assert_eq!(inputs(HookSchedule), [Travel, StudioOrder, StudioTravels, Deposits]);
            assert_eq!(inputs(PrinterCommands), [Travel, StudioOrder, StudioTravels, Deposits]);
            let mut compose = vec![Job, HookSchedule, PrinterCommands];
            if i == 0 {
                compose.push(Hook(i, Step::Expand));
            }
            assert_eq!(inputs(Compose), compose);
            // Without the limits of the printer there is no time to show.
            assert!(layout.cards.iter().all(|card| !matches!(card.key, Progress | PrintTime)));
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
        let stage = producer(&r, node(b, Feature::BottomMask));
        for id in (0..r.layers.len()).map(LayerId) {
            assert_eq!(r.run.event(stage, Some(id)).is_none(), id.0 < 21, "{id:?}");
            assert_eq!(without_run(&r, b, id).contains("Studio deletes"), id.0 < 21, "{id:?}");
        }
        // An edit that empties a layer has a reason there, too.
        let before = open_all_cards_of_studio(whole);
        let previous = Previous::capture(Some(&before), &r);
        let told = card(&r, b, Geometry(Feature::BottomMask), LayerId(0), Some(&previous));
        assert!(told.text().contains("Studio deletes"), "{}", told.text());
        assert!(told.value("Previous output").unwrap().starts_with("Changed"));
        assert_ne!(told.value("Changed inputs"), Some("None"));
    }

    /// A card that only draws paths names cards that the plan has.
    #[test]
    fn cards_of_paths_say_where_their_settings_are() {
        let r = combinations::sliced();
        let b = &r.plan.branches[0];
        let titles: Vec<_> = cards(&r, b, 0).filter_map(|key| Some(key.view(&r, b)?.name)).collect();
        for f in Feature::ALL.into_iter().filter(|f| f.is_path()) {
            let told = card(&r, b, Geometry(f), LayerId(1), None).text();
            let line = told.lines().find_map(|line| line.strip_prefix("Its settings are those of ")).unwrap();
            let names = line.trim_end_matches('.').replace(" and ", ", ");
            assert!(names.split(", ").count() > 1, "{line}");
            assert!(names.split(", ").all(|name| titles.contains(&name)), "{line}");
        }
    }

    /// A label has a single line of a card.
    #[test]
    fn labels_are_short() {
        let r = combinations::sliced();
        for b in &r.plan.branches {
            for key in cards(&r, b, 0) {
                let (label, most) = (key.label(&r, b), if matches!(key, Studio(_)) { 20 } else { 16 });
                assert!(label.chars().count() <= most, "{label}");
            }
        }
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
        let layout = layout(&r);
        layout.check();
        let previous = Previous::capture(Some(&r), &r);
        for shown in &layout.cards {
            shown.key.label(&r, b);
            shown.key.status(&r, b, LayerId(0));
            for id in (0..r.layers.len()).map(LayerId) {
                let told = card(&r, b, shown.key, id, Some(&previous));
                assert!(!told.text().is_empty(), "{:?}", shown.key);
                // Nothing is new in the same preview.
                let why = told.value("Changed inputs");
                assert!(why.is_none_or(|why| why == "None"), "{:?}: {}", shown.key, told.text());
            }
        }
        let named = |name| {
            Studio(b.studio_stages.iter().position(|s| s.name == name).unwrap())
        };
        let linked = |a, b| layout.wires.contains(&(a, b));
        assert!(linked(named("Classic walls"), named("Inside walls")));
        assert!(linked(named("Inside walls"), named("Fill groups")));
        assert!(linked(named("Fill groups"), named("Fills")));
        assert!(linked(named("Aligned seams"), StudioOrder));
        assert!(linked(StudioBrims, StudioOrder));
        assert!(linked(StudioOrder, Paths));
        assert!(linked(Paths, Geometry(Walls)));
        assert!(linked(Paths, Islands));
        assert!(linked(named("Inside walls"), Geometry(Interior)));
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
            for b in &r.plan.branches {
                let layout = Layout::new(&r, b, 0);
                layout.check();
                let inputs = |key| layout.inputs(key);
                let others = (n > 1).then_some(Other);
                assert_eq!(inputs(Geometry(Feature::Contours)), [LayerHeights]);
                for input in [Paths].into_iter().chain(others) {
                    assert!(inputs(Plate).contains(&input), "{input:?}");
                }
                for reader in [StudioBrims, StudioOrder] {
                    assert_eq!(inputs(reader).contains(&Other), n > 1, "{reader:?}");
                }
                // The objects come in the order of the plate, so the one shown here may be after the others.
                for input in [Plate, Paths, StudioOrder].into_iter().chain(others) {
                    assert!(inputs(Deposits).contains(&input), "{input:?}");
                }
                assert_eq!(inputs(Deposits).len(), 3 + usize::from(n > 1));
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
                for card in &layout.cards {
                    // The mesh has no wires.
                    let of_mesh = matches!(card.key, Studio(i) if b.studio_stages[i].name == "Surface visibility");
                    if !matches!(card.key, LayerHeights | Other) && !of_mesh {
                        assert!(!inputs(card.key).is_empty(), "{:?}", card.key);
                    }
                    // Results that are there to be looked at, and the last ones.
                    let last = card.key.is_shown_only() || matches!(card.key, RetractGaps | Estimate | Validation | Gcode);
                    let read = layout.wires.iter().any(|(from, _)| *from == card.key);
                    assert!(last != read, "{:?}", card.key);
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
        for c in layout(&r).cards {
            let (_, color) = c.key.status(&r, &r.plan.branches[0], LayerId(0));
            let expected = match c.key {
                StudioOrder | StudioTravels | StudioSpeeds | StudioText | StudioFan | Deposits | Transfers
                | RetractGaps | Travel | Landings | Extrusion | Speed | Retraction | Limits | Kinematics
                | Validation | Timing | Estimate | Commands | Job | LayerTimes | Lifecycle | Cooling | Thermal
                | Gcode => 0xffbd70,
                _ => 0x65d79c,
            };
            assert_eq!(color, expected, "{:?}", c.key);
        }
    }
}
