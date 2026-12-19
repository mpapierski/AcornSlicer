//! A semantic projection of the typed pipeline. Coordinates are presentation
//! data only. Trace the actual ports through zip, window and stack adapters.
use super::procedures::Step;
use super::{node, stage_status};
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, PathBuilder, Window, canvas, div, point, prelude::*, px, rgb};
use slicer::{Branch, LayerId, Node, Report, StageStats};
use std::collections::HashMap;
use viewport::Feature;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Selection {
    Geometry(Feature),
    Direction,
    Split,
    Order,
    Plate,
    Schedule,
    Travel,
    Extrusion,
    Filament,
    Speed,
    Retraction,
    Limits,
    Kinematics,
    Slowdown,
    LayerTimes,
    Thermal,
    Cooling,
    Lifecycle,
    Job,
    Validation,
    Timing,
    Estimate,
    Commands,
    Gcode,
    Listing,
    Parse,
    Replay,
    CheckMoves,
    HookSchedule,
    Compose,
    Facts,
    Hook(usize, Step),
    Other,
}
use Selection::*;

impl Selection {
    pub(super) fn port<'a>(self, r: &'a Report, b: &'a Branch) -> &'a Node {
        match self {
            Geometry(f) => f.regions(b).map_or_else(|| node(b, f), |p| &p.node),
            Direction => &b.direction.node,
            Split => &b.fill_areas.node,
            Order => &b.order.node,
            Plate => &r.plan.plate.node,
            Schedule => &r.plan.schedule.node,
            Travel => &r.plan.print.node,
            Extrusion => &r.plan.extrusion.node,
            Filament => &r.plan.filament.node,
            Speed => &r.plan.speed.node,
            Retraction => &r.plan.retraction.node,
            Limits => &r.plan.limits.node,
            Kinematics => &r.plan.nominal.node,
            Slowdown => &r.plan.kinematics.node,
            LayerTimes => &r.plan.layer_times.node,
            Thermal => &r.plan.thermal.node,
            Cooling => &r.plan.cooling.node,
            Lifecycle => &r.plan.lifecycle.node,
            Job => &r.plan.job.node,
            Validation => &r.plan.validation.node,
            Timing => &r.plan.timing.node,
            Estimate => &r.plan.estimate.node,
            Commands => &r.plan.commands.node,
            Gcode => &r.plan.gcode.node,
            Listing => &r.plan.replay.as_ref().unwrap().blocks.node,
            Parse => &r.plan.replay.as_ref().unwrap().parse.node,
            Replay => &r.plan.replay.as_ref().unwrap().replay.node,
            CheckMoves => &r.plan.replay.as_ref().unwrap().check.node,
            HookSchedule => &r.plan.composition.as_ref().unwrap().schedule.node,
            Compose => &r.plan.composition.as_ref().unwrap().compose.node,
            Facts => &r.plan.procedures.as_ref().unwrap().facts.node,
            Hook(i, step) => step.node(&r.plan.procedures.as_ref().unwrap().hooks[i]),
            Other => unreachable!("other branches are grouped"),
        }
    }

    fn label(self, r: &Report, b: &Branch) -> String {
        match self {
            Geometry(Feature::Walls) if b.strength.walls == 1 => "1 wall".into(),
            Geometry(Feature::Walls) => format!("{} walls", b.strength.walls),
            Geometry(Feature::Infill) => format!("{}% infill", b.strength.density.percent()),
            Geometry(Feature::TopMask) => format!("Top mask · {}", b.strength.top_layers),
            Geometry(Feature::BottomMask) => format!("Bottom mask · {}", b.strength.bottom_layers),
            Geometry(f) => f.label().into(),
            Other => format!("+{} more", r.plan.branches.len() - 1),
            HookSchedule => "Hook order".into(),
            _ => self.port(r, b).name.into(),
        }
    }

    fn status(self, r: &Report, b: &Branch, layer: LayerId) -> (String, u32) {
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
            CheckMoves if r.checks().is_some_and(|c| c.errors() > 0) => return ("Mismatch".into(), WARN),
            Gcode | Listing | Parse | Replay | CheckMoves if !r.gcode.diagnostics.is_empty() => {
                return ("Blocked".into(), WARN);
            }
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
        let (text, color) = stage_status(r.run.stats(stage));
        if matches!(
            self,
            Geometry(Feature::Interior | Feature::TopArea | Feature::BottomArea | Feature::SparseArea)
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
    layout_for(r, 0)
}

fn layout_for(r: &Report, hook: usize) -> Vec<Card> {
    use Feature::*;
    let shift = usize::from(r.plan.kinematics.node.id != r.plan.nominal.node.id);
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
    if r.plan.composition.is_some() {
        cards.extend([
            (HookSchedule, 0, 15 + shift),
            (Compose, 1, 15 + shift),
            (Gcode, 2, 15 + shift),
        ]);
    } else {
        cards.push((Gcode, 2, 12 + shift));
    }
    if r.plan.replay.is_some() {
        let row = cards.iter().map(|c| c.2).max().unwrap() + 1;
        cards.extend([
            (Listing, 2, row),
            (Parse, 1, row),
            (Replay, 0, row),
            (CheckMoves, 1, row + 1),
        ]);
    }
    if r.plan.branches.len() > 1 {
        cards.push((Other, 2, 5));
    }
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
            // Assembly retains the same geometry referenced by local order.
            // Bundle those parallel wires into the object branch's exit.
            if into.key != Plate || matches!(from.key, Order | Other) {
                edges.push((from, into));
            }
        } else {
            for parent in &input.inputs {
                nearest(parent, visible, into, edges);
            }
        }
    }
    let mut visible = HashMap::new();
    // Hide the other hook subgraphs at their expansion outputs. Otherwise
    // their print facts would look like a direct input of Compose.
    for h in r.plan.procedures.iter().flat_map(|p| &p.hooks) {
        visible.insert(h.expand.node.id, None);
    }
    for &card in cards {
        if card.key == Other {
            // One collapsed input per remaining object at the gather boundary.
            for (branch, input) in r.plan.branches.iter().zip(&r.plan.plate.node.inputs[0].inputs) {
                if branch.id != b.id {
                    visible.insert(input.id, Some(card));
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
        path.line_to(p(x, 5.));
        path.line_to(p(u, 5.));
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
        let cards = layout_for(r, self.procedure_view.hook);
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
                            .when(key == Geometry(Feature::BottomMask), |d| d.text_size(px(11.)))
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
                                | HookSchedule
                                | Compose
                                | Gcode
                                | Listing
                                | Parse
                                | Replay
                                | CheckMoves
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
                                Limits | Kinematics | Slowdown | Cooling | Timing => {
                                    s.playback.color = viewport::ColorMode::Speed
                                }
                                _ => {}
                            }
                            s.summary_scroll.scroll_to_bottom();
                        }
                        if !active
                            && matches!(key, Geometry(_) | Direction | Split | Order | Schedule)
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
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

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
            let cards = layout_for(&r, i);
            let wires = edges(&r, b, &cards);
            let inputs = |key| {
                wires
                    .iter()
                    .filter(|(_, end)| end.key == key)
                    .map(|(start, _)| start.key)
                    .collect::<Vec<_>>()
            };
            assert_eq!(inputs(Facts), [Travel]);
            assert_eq!(inputs(Hook(i, Step::Bind)), [Hook(i, Step::Compile)]);
            assert_eq!(inputs(Hook(i, Step::Project)), [Hook(i, Step::Bind), Facts]);
            assert_eq!(inputs(Hook(i, Step::Expand)), [Hook(i, Step::Project)]);
            assert_eq!(inputs(Gcode), [Job, Filament]);
            assert_eq!(inputs(Listing), [Gcode]);
            assert_eq!(inputs(Parse), [Gcode, Listing]);
            assert_eq!(inputs(Replay), [Parse]);
            assert_eq!(inputs(CheckMoves), [Gcode, Replay, Job, Filament]);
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
            .with_procedures(spec);
        let r = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let b = &r.plan.branches[0];
        for i in 0..3 {
            let cards = layout_for(&r, i);
            let wires = edges(&r, b, &cards);
            let inputs = |key| {
                wires
                    .iter()
                    .filter(|(_, end)| end.key == key)
                    .map(|(start, _)| start.key)
                    .collect::<Vec<_>>()
            };
            assert_eq!(inputs(HookSchedule), [Travel]);
            let mut compose = vec![Job, HookSchedule];
            if i == 0 {
                compose.push(Hook(i, Step::Expand));
            }
            assert_eq!(inputs(Compose), compose);
            assert_eq!(inputs(Gcode), [Job, Compose, Filament]);
            assert_eq!(Compose.status(&r, b, LayerId(0)).0, "Blocked");
            assert_eq!(Gcode.status(&r, b, LayerId(0)).0, "Blocked");
        }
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
                assert_eq!(inputs(Order).len(), 4);
                assert!(inputs(Order).contains(&Geometry(Walls)));
                assert_eq!(inputs(Plate).len(), if n > 1 { 2 } else { 1 });
                assert_eq!(inputs(Plate).contains(&Other), n > 1);
                assert_eq!(inputs(Schedule), [Plate]);
                assert_eq!(inputs(Travel), [Plate, Schedule]);
                assert_eq!(inputs(Extrusion), [Travel]);
                assert_eq!(inputs(Speed), [Extrusion]);
                assert_eq!(inputs(Retraction), [Travel]);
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
                    if !matches!(c.key, Geometry(Contours) | Other) {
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
                .all(|a| cards.iter().filter(|b| a.row == b.row && a.col == b.col).count() == 1)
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
                Schedule | Travel | Extrusion | Speed | Retraction | Limits | Kinematics | Validation
                | Timing | Estimate | Commands | Job | LayerTimes | Cooling | Thermal | Gcode => 0xffbd70,
                _ => 0x65d79c,
            };
            assert_eq!(color, expected, "{:?}", c.key);
        }
    }
}
