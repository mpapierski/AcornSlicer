//! What the inspector says about a stage of the plan, on one layer: what it gave there, by which
//! settings, where that comes from, and why it ran. The cards are lists of lines, so that tests can
//! read them, too.
use super::graph::Selection;
use super::history::Previous;
use super::outputs::{Output, feature, layers_of, node, placed, producer};
use super::visits::Visit;
use crate::widgets::*;
use gpui::{Div, FontWeight, div, prelude::*, px, rgb};
use slicer::{Action, Branch, Event, Fact, LayerId, Node, Report, StageStats};
use std::collections::BTreeMap;
use viewport::Feature;

pub(super) const RAN: u32 = 0xffbd70;
pub(super) const JOINED: u32 = 0x91bcff;
pub(super) const CACHED: u32 = 0x65d79c;

/// What happened to a run, with a colour for it.
pub(super) fn outcome(event: &Event) -> (&'static str, u32) {
    match event.action {
        Action::Computed => ("Ran", RAN),
        Action::Joined => ("Joined", JOINED),
        Action::Reused => ("Cached", CACHED),
    }
}

pub(super) fn timing(event: &Event) -> String {
    let ms = event.elapsed.as_secs_f64() * 1000.;
    let status = outcome(event).0;
    if event.action == Action::Reused {
        status.into()
    } else if ms < 1. {
        format!("{status} · {:.0} µs", ms * 1000.)
    } else {
        format!("{status} · {ms:.1} ms")
    }
}

/// The counts cover all layers of a stage. The run of a layer can be a cache hit even if another
/// layer did the original work.
pub(super) fn stage_status(stats: StageStats) -> (String, u32) {
    if stats.logical == 0 {
        ("Not needed".into(), TEXT_DIM)
    } else if stats.computed > 0 {
        (format!("{}/{} ran", stats.computed, stats.logical), RAN)
    } else if stats.joined > 0 {
        (format!("{} joined", stats.joined), JOINED)
    } else {
        (format!("{} cached", stats.reused), CACHED)
    }
}

/// A count with its noun.
pub(super) fn counted(n: usize, noun: &str) -> String {
    format!("{} {noun}{}", group_thousands(n), if n == 1 { "" } else { "s" })
}

pub(super) fn duration(seconds: f64) -> String {
    let n = seconds.round() as u64;
    match n {
        0..60 => format!("{seconds:.1} s"),
        60..3600 => format!("{} min {:02} s", n / 60, n % 60),
        _ => format!("{} h {:02} min {:02} s", n / 3600, n / 60 % 60, n % 60),
    }
}

enum Row {
    /// With what happened to the run.
    Title(String, Option<(String, u32)>),
    Fact(&'static str, String),
    Hint(String),
    Warning(String),
    Passed(String),
    Plot(Visit),
}

/// The lines of a card.
#[derive(Default)]
pub(super) struct Card(Vec<Row>);

impl Card {
    fn title(&mut self, text: impl Into<String>, event: Option<&Event>) -> &mut Self {
        let run = event.map(|event| (timing(event), outcome(event).1));
        self.0.push(Row::Title(text.into(), run));
        self
    }

    fn fact(&mut self, label: &'static str, value: impl Into<String>) -> &mut Self {
        self.0.push(Row::Fact(label, value.into()));
        self
    }

    fn count(&mut self, label: &'static str, n: usize) -> &mut Self {
        self.fact(label, group_thousands(n))
    }

    fn facts(&mut self, facts: impl IntoIterator<Item = Fact>) -> &mut Self {
        self.0.extend(facts.into_iter().map(|(label, value)| Row::Fact(label, value)));
        self
    }

    fn hint(&mut self, text: impl Into<String>) -> &mut Self {
        self.0.push(Row::Hint(text.into()));
        self
    }

    fn warning(&mut self, text: impl Into<String>) -> &mut Self {
        self.0.push(Row::Warning(text.into()));
        self
    }

    fn millimetres(&mut self, label: &'static str, [x, y]: slicer::Point) -> &mut Self {
        self.fact(label, format!("X {:.3} Y {:.3} mm", x as f64 / 1000., y as f64 / 1000.))
    }

    /// What is wrong, with the lines of the listing, and then what nobody can tell.
    fn issues(&mut self, issues: &[slicer::replay::Issue]) -> &mut Self {
        use slicer::replay::Severity::*;
        let (errors, unknown): (Vec<_>, Vec<_>) = issues.iter().partition(|issue| issue.severity == Error);
        self.count("Errors", errors.iter().map(|issue| issue.count).sum());
        let line = |issue: &slicer::replay::Issue| {
            format!("L{} · {} ×{}", issue.line + 1, issue.message, issue.count)
        };
        self.0.extend(errors.iter().take(3).map(|issue| Row::Warning(line(issue))));
        self.0.extend(unknown.iter().take(3).map(|issue| Row::Hint(line(issue))));
        self
    }

    /// The first value with a label.
    #[cfg(test)]
    pub fn value(&self, wanted: &str) -> Option<&str> {
        self.0.iter().find_map(|row| match row {
            Row::Fact(label, value) if *label == wanted => Some(value.as_str()),
            _ => None,
        })
    }

    /// All of its text.
    #[cfg(test)]
    pub fn text(&self) -> String {
        let line = |row: &Row| match row {
            Row::Title(text, run) => format!("{text} · {run:?}\n"),
            Row::Fact(label, value) => format!("{label}: {value}\n"),
            Row::Hint(text) | Row::Warning(text) | Row::Passed(text) => format!("{text}\n"),
            Row::Plot(_) => "(plot)\n".into(),
        };
        self.0.iter().map(line).collect()
    }

    pub fn render(self) -> Div {
        let all = div().flex().flex_col().gap_1().px_2().py_1().rounded_md().bg(rgb(FIELD_BG));
        all.children(self.0.into_iter().map(|row| match row {
            Row::Title(text, run) => div()
                .flex()
                .justify_between()
                .gap_2()
                .child(div().font_weight(FontWeight::MEDIUM).child(text))
                .children(run.map(|(text, color)| div().flex_none().text_color(rgb(color)).child(text))),
            Row::Fact(label, value) => prop_row(label, value),
            Row::Hint(text) => hint(text),
            Row::Warning(text) => hint(text).text_color(rgb(WARN)),
            Row::Passed(text) => hint(text).text_color(rgb(ACCENT_HOVER)),
            Row::Plot(visit) => div().h(px(154.)).flex_none().child(visit.plot()),
        }))
    }
}

/// Labels are unique only among settings of one group.
pub(super) fn setting_name(key: profiles::OptionKey) -> String {
    use crate::options::{OptionEditor, OptionGroup::*};
    let label = key.spec().label;
    let label = label.split(" (").next().unwrap_or(label);
    match key.group() {
        Strength | Quality | Outlines => label.to_owned(),
        group => format!("{}: {label}", group.title()),
    }
}

/// Which of the runs prints a layer, for this object if each is printed by itself. It has no moves
/// if the layer has no paths.
pub(super) fn run_of(r: &Report, object: Option<mesh::ObjectId>, layer: LayerId) -> Option<usize> {
    let prints = |run: &slicer::LayerRun| run.layer == layer && run.object.is_none_or(|own| Some(own) == object);
    r.cooling.controls.iter().position(|control| prints(&control.run))
}

/// What is wrong with the labels of objects.
pub(super) fn label_issues(r: &Report) -> Option<&Vec<slicer::replay::Issue>> {
    r.run.output(r.plan.replay.as_ref()?.labels.as_ref()?).map(|issues| &**issues)
}

/// The card of a stage for a layer of an object. Procedures have cards of their own, and the other
/// objects have none.
pub(super) fn card(r: &Report, b: &Branch, key: Selection, layer: LayerId, previous: Option<&Previous>) -> Card {
    let mut card = Card::default();
    let Some(output) = key.output(r, b) else {
        if matches!(key, Selection::Parse | Selection::Replay) {
            of_blocks(&mut card, r, b, key);
        }
        return card;
    };
    // The plate goes on above an object that is lower than others.
    let of_object = match output {
        Output::Feature(..) | Output::Layers(_) => true,
        Output::View(view) => view.object().is_some() || b.stage_views().any(|own| own.id == view.id),
        Output::Whole(_) => false,
    };
    if of_object && layer.0 >= layers_of(r, b) {
        card.title(key.label(r, b), None).warning("No object at this layer");
        return card;
    }
    let event = output.address(r, layer).map(|at| &r.run.events[&at]);
    let port = key.port(r, b);
    let stage = producer(port);
    let title = match (output, key) {
        (_, Selection::Shells) => key.label(r, b),
        (Output::Feature(_, Feature::Contours), _) => format!("Contours · {}", counted(layers_of(r, b), "layer")),
        (Output::Feature(_, f), _) => format!("{} · Layer {}", f.label(), layer.0 + 1),
        (Output::View(view), _) => view.name.into(),
        _ => key.label(r, b),
    };
    card.title(title, event);
    let of_stage = match output {
        Output::Feature(b, f) => producer(node(b, f)),
        _ => stage,
    };
    if of_stage.name != port.name {
        card.fact("Result of", of_stage.name);
    }
    card.hint(of_stage.settings.clone());
    match output {
        Output::Feature(b, f) => of_feature(&mut card, r, b, f, layer),
        Output::View(view) => {
            card.facts(view.facts(&r.run, layer));
            match key {
                Selection::LayerHeights => card.hint("The mesh gets cut in the middle of each layer."),
                Selection::StudioFan => card.hint("The fan follows the layer time after the slowdown."),
                Selection::StudioOrder => of_visits(&mut card, r, b, layer),
                _ => &mut card,
            };
        }
        Output::Layers(_) | Output::Whole(_) => of_stage_by_key(&mut card, r, b, key, layer),
    }
    if event.is_none() && !matches!(output, Output::Feature(_, Feature::Footprint)) {
        card.hint(without_run(r, b, of_stage, layer));
    }
    origin(&mut card, r, b, output, layer, event, previous);
    card
}

/// Where an output comes from, what it was in the preview before, and why it ran.
fn origin(
    card: &mut Card,
    r: &Report,
    b: &Branch,
    output: Output,
    layer: LayerId,
    event: Option<&Event>,
    previous: Option<&Previous>,
) {
    if let Some(event) = event {
        card.fact("Input", event.input.short())
            .fact("Computation", event.key.short())
            .fact("Output", event.output.short());
    }
    let digest = output.digest(r, layer);
    if matches!(output, Output::Feature(..) | Output::View(_)) {
        card.fact("Layer output", digest.short());
    }
    let Some(previous) = previous else { return };
    let Some(told) = previous.compare(r, b, output, layer) else {
        card.fact("Previous output", "None, the object is new");
        return;
    };
    card.fact("Previous output", match told.before {
        Some(before) if before == digest => format!("Same · {}", before.short()),
        Some(before) => format!("Changed · {}", before.short()),
        None => "None".into(),
    });
    let ran = event.is_some_and(|event| event.action == Action::Computed);
    let known = told.reason.is_some();
    card.fact("Changed inputs", told.reason.unwrap_or_else(|| "None".into()));
    if ran && !known {
        card.hint("It ran again because the cache had no more room for its result.");
    }
}

/// Why no stage ran for a layer. Studio's algorithms do not get the empty layers at the ends of
/// an object, which the rest of the plan has, too. Some work only on what a part of the objects has,
/// like bridges over infill.
pub(super) fn without_run(r: &Report, b: &Branch, stage: &Node, id: LayerId) -> &'static str {
    match r.run.layer_output(&b.regions, id) {
        _ if stage.is_stage && r.run.stats(stage).logical == 0 => "Nothing in the object needs this stage.",
        Some(regions) if regions.is_empty() => "The object is empty at this layer, so Studio deletes it.",
        _ => "The stage did not run for this layer.",
    }
}

/// Of paths that can differ in their widths.
fn width(card: &mut Card, widths: impl Iterator<Item = i64> + Clone) {
    if let (Some(min), Some(max)) = (widths.clone().min(), widths.max()) {
        let mm = |um: i64| um as f64 / 1000.;
        card.fact("Line width", if min == max {
            format!("{:.3} mm", mm(min))
        } else {
            format!("{:.3}–{:.3} mm", mm(min), mm(max))
        });
    }
}

/// The cards with the settings that lines are made by. The stage that puts all of them on the plate
/// reads none.
fn made_by(f: Feature) -> &'static [&'static str] {
    match f {
        Feature::Walls => &["Classic walls", "Print order"],
        Feature::Gaps => &["Classic walls", "Fills", "Brims"],
        _ if f.is_path() => &["Fill groups", "Fills", "Print order"],
        _ => &[],
    }
}

fn of_feature(card: &mut Card, r: &Report, b: &Branch, f: Feature, layer: LayerId) {
    use slicer::Fill;
    let part = placed(r, b);
    if let [all @ .., last] = made_by(f) {
        card.hint(format!("Its settings are those of {} and {last}.", all.join(", ")));
    }
    match f {
        Feature::Walls => {
            let Some(walls) = part.walls.at(layer) else { return };
            card.count("Loops", walls.loops.len())
                .count("Lines", walls.loops.iter().map(|wall| wall.points.len()).sum())
                .hint("They start where Print order puts the seams.");
        }
        Feature::Gaps => {
            let Some(gaps) = part.gap_paths.at(layer) else { return };
            let of = |fill| gaps.paths.iter().filter(|path| path.fill == fill).count();
            card.count("Gap fill", of(Fill::Gap)).count("Thin walls", of(Fill::ThinWall)).count("Brims", of(Fill::Brim));
            width(card, gaps.paths.iter().flat_map(|path| path.widths_um.iter().copied()));
        }
        Feature::TopSkin | Feature::BottomSkin => {
            let lines = if f == Feature::TopSkin { &part.top_skin } else { &part.bottom_skin };
            let Some(lines) = lines.at(layer) else { return };
            card.count("Lines", lines.segments.len()).count("Runs without a break", lines.runs.len());
            width(card, lines.runs.iter().map(|run| run.width_um));
        }
        Feature::SolidPaths => {
            let Some(solids) = part.solid_paths.at(layer) else { return };
            let floating = solids.paths.iter().flat_map(|path| &path.floating).filter(|floats| **floats).count();
            card.count("Lines without a break", solids.paths.len())
                .count("Of vertical shells", solids.paths.iter().filter(|path| path.vertical).count())
                .count("Parts at bridge speed", floating);
            width(card, solids.paths.iter().flat_map(|path| path.widths_um.iter().copied()));
            card.hint("Orange lines are vertical shells. Pink parts have nothing below them.");
        }
        Feature::Infill => {
            let Some(sparse) = part.infill.at(layer) else { return };
            card.count("Lines without a break", sparse.chains.len()).count("Lines", sparse.segments().count());
            width(card, sparse.chains.first().map(|_| sparse.width_um).into_iter());
        }
        Feature::InternalBridge | Feature::ExternalBridge => {
            let internal = f == Feature::InternalBridge;
            let bridges = if internal { &part.internal_bridges } else { &part.external_bridges };
            let Some(bridges) = bridges.at(layer) else { return };
            card.count("Lines without a break", bridges.paths.len()).count("Lines", bridges.segments().count());
            width(card, bridges.paths.iter().map(|path| path.width_um));
        }
        _ => {
            let outlines = feature(r, b, f, layer).map_or(0, |(_, outlines)| outlines);
            card.count("Outlines", outlines);
            // The stage before the one that puts Studio's areas on the grid of the views.
            if let Some(before) = producer(node(b, f)).inputs.first().filter(|_| f.is_area()) {
                let before = producer(before);
                card.fact("Areas of", before.name).hint(before.settings.clone());
            }
            card.hint(match f {
                Feature::Contours => "The mesh, cut in the middle of each layer.",
                Feature::SliceClosing => "The cut without small gaps. Shown are the outlines after Footprint and Bottom repair.",
                Feature::Footprint if layer.0 > 0 => "Only the first layer changes, where the plastic spreads on the bed.",
                Feature::Footprint => "Narrower, because the plastic spreads on the bed.",
                Feature::Regions => "The outlines that walls and fills are made for.",
                Feature::Interior => "What the walls leave, with the overlap of the infill.",
                Feature::TopMask => "What the layer above leaves open.",
                Feature::BottomMask => "What has no layer below.",
                Feature::TopArea => "What gets the pattern of top surfaces.",
                Feature::BottomArea => "What gets the pattern of bottom surfaces.",
                Feature::SparseArea => "What gets sparse infill.",
                Feature::InternalSpan => "Solid fill that crosses sparse infill.",
                _ => "Solid fill that crosses air.",
            });
        }
    }
}

/// Parsing and replay run for blocks of the listing, and not for layers.
fn of_blocks(card: &mut Card, r: &Report, b: &Branch, key: Selection) {
    let port = key.port(r, b);
    let stats = r.run.stats(port);
    card.title(port.name, None)
        .hint(port.settings.clone())
        .count("Blocks", stats.logical)
        .count("Ran", stats.computed)
        .count("Cached", stats.reused)
        .count("Joined", stats.joined)
        .hint("A block runs again only if its lines changed, or what comes before it.");
}

/// What stages without a view of their own gave.
fn of_stage_by_key(card: &mut Card, r: &Report, b: &Branch, key: Selection, layer: LayerId) {
    let run = &r.run;
    match key {
        Selection::Shells => {
            let audit = &run.output(&b.cut).unwrap().mesh;
            card.count("Connected surfaces", audit.shells)
                .count("Surfaces between two cuts", audit.unsliced_shells)
                .count("Unbalanced edges", audit.unbalanced_edges)
                .count("Invalid faces", audit.invalid_faces)
                .hint("Counted while the mesh was cut, after its points were joined.");
        }
        Selection::Paths => {
            if let Some(visit) = Visit::new(&r.machine.print, b.id, layer) {
                card.count("Lines", visit.lines)
                    .fact("Length", format!("{:.1} mm", visit.line_mm))
                    .count("Starts of walls", visit.wall_starts());
                if visit.has_walls() {
                    card.fact("From wall to wall", format!("{:.1} mm", visit.between_walls_mm()))
                        .0
                        .push(Row::Plot(visit));
                    card.hint("Green marks are the starts of walls. Orange lines join the end of one to the start of the next, without wipes and lifts.");
                }
            } else {
                card.warning("No paths on this layer");
            }
        }
        Selection::Plate => {
            let slot = r.plate.objects.iter().position(|o| o.id == b.id).unwrap();
            let [u, v] = run.output(&r.plan.placements).unwrap()[slot].source_offset();
            let [x, y] = r.plate.objects[slot].offset();
            card.fact("Mesh XY", format!("{u:.5}, {v:.5} mm")).fact("Path XY", format!("{x:.3}, {y:.3} mm"));
        }
        Selection::Deposits => {
            let plan = run.output(&r.plan.deposits).unwrap();
            card.count("Deposits", plan.deposits.len())
                .count("Gaps between them", plan.gaps.len())
                .count("Gaps inside a top surface", plan.gaps.iter().filter(|gap| gap.top_link).count());
        }
        Selection::RetractGaps => {
            use slicer::RetractionDecision::*;
            let choices = run.output(&r.plan.transfer_policy.decisions).unwrap();
            for (name, decision) in
                [("Retract", Retract), ("Within infill", Infill), ("Inside a top surface", TopLink), ("Direct", Direct)]
            {
                card.count(name, choices.iter().filter(|&&choice| choice == decision).count());
            }
            card.hint("What the nozzle does with the filament on the way to the next path.");
        }
        Selection::Transfers => {
            use slicer::LiftKind::*;
            let transfers = run.output(&r.plan.transfers).unwrap();
            for (name, kind) in [("Normal", Normal), ("Sloped", Slope), ("Spiral", Spiral)] {
                card.count(name, transfers.iter().filter(|transfer| transfer.kind == kind).count());
            }
            card.count("Transfers", transfers.len())
                .count("Lifted", transfers.iter().filter(|transfer| transfer.lift_um > 0).count())
                .count("XYZ moves", r.machine.print.travels);
        }
        Selection::Travel => {
            let plan = &r.machine.print;
            card.count("Extrusions", plan.moves.len() - plan.travels).count("Travel moves", plan.travels);
        }
        Selection::Extrusion => {
            let volumes = &r.machine.extrusion.volumes;
            card.fact("Material", format!("{:.2} mm³", volumes.total_mm3))
                .fact("Largest deposit", format!("{:.3} mm³", volumes.peak_mm3))
                .hint("Each line has the volume that Studio gives to its path.");
        }
        Selection::Filament => {
            let usage = &r.machine.filament.usage;
            card.fact("Filament", format!("{:.2} mm", usage.filament_mm))
                .fact("Most filament in one move", format!("{:.3} mm", usage.peak_filament_mm))
                .hint("The volume divided by the area of the filament. Retractions do not depend on it.");
        }
        Selection::Speed => {
            let motion = &r.machine.kinematics;
            card.fact("Highest request", crate::playback::speed_text(motion.totals.requested_mm_s))
                .count("Flow-limited moves", motion.flow_limited)
                .hint("The speeds before layers slow down for cooling.");
        }
        Selection::Retraction => {
            let plan = &r.machine.retraction;
            card.count("Retract and prime pairs", plan.pairs())
                .count("Moves with a wipe", plan.wipes.len())
                .count("Pairs saved within infill", plan.skipped.len())
                .fact("Time", duration(plan.seconds()));
        }
        Selection::Acceleration => {
            let plan = run.output(r.plan.acceleration.as_ref().unwrap()).unwrap();
            card.fact("Approach", format!("{} mm/s²", plan.approach_mm_s2)).count("XYZ moves", plan.mm_s2.len());
            let mut moves = BTreeMap::new();
            let own = run_of(r, Some(b.id), layer).map_or(0..0, |i| r.layer_times[i].run.moves.clone());
            for &rate in &plan.mm_s2[own] {
                *moves.entry(rate).or_insert(0) += 1;
            }
            card.hint("On this layer, before the limits of the axes:");
            for (rate, count) in moves {
                card.hint(format!("{rate} mm/s² · {}", counted(count, "move")));
            }
        }
        Selection::Limits => {
            card.count("Moves", r.machine.limits.len())
                .hint("The speed and acceleration that the axes allow in the direction of each move.");
        }
        Selection::Kinematics => {
            let motion = &r.machine.kinematics;
            let peaks = &r.run.value.peaks;
            card.fact("XYZ time", duration(motion.totals.seconds))
                .fact("Peak speed", format!("{:.2} mm/s", motion.totals.peak_mm_s))
                .count("Moves slowed by an axis", motion.axis_limited)
                .count("Moves that do not reach their speed", motion.acceleration_limited)
                .count("Moves slowed for cooling", motion.slowed_moves)
                .fact("Highest average of a move", format!("{:.2} mm/s", peaks.average_mm_s))
                .fact("Peak flow", format!("{:.2} mm³/s", peaks.flow_mm3_s))
                .hint("Req. speed and Avg. speed have the same scale in the view.");
        }
        Selection::Thermal => {
            card.count("Layers", r.thermal.len())
                .hint("The printer waits for the first temperatures. It goes on while the later ones change.");
        }
        Selection::LayerTimes => {
            card.count("Layers", r.layer_times.len());
            if let Some(time) = run_of(r, Some(b.id), layer).map(|i| &r.layer_times[i]) {
                card.fact("This layer, cooled", format!("{:.3} s", time.duration_ms as f64 / 1000.));
            }
        }
        Selection::Cooling => {
            card.count("Layers", r.cooling.controls.len()).hint("Part fan says why a layer has its fan speed.");
        }
        Selection::Lifecycle => {
            let life = run.output(&r.plan.lifecycle).unwrap();
            if r.plan.composition.is_some() {
                card.hint("The X1 Carbon's own scripts take the place of these actions. Only the first position stays.");
            }
            life.startup.iter().chain(&life.shutdown).for_each(|action| {
                card.hint(action.description());
            });
        }
        Selection::Job => {
            card.count("Motion commands", r.job.body.steps.len()).count("Machine events", r.job.events.len());
            if r.plan.composition.is_some() {
                card.hint("Compose takes some of these events for the listing of the X1 Carbon.");
            }
        }
        Selection::Islands => of_islands(card, r, b, layer),
        Selection::Landings => {
            let audit = run.output(&r.plan.landings).unwrap();
            card.count("Bridge lines", audit.checked)
                .count("Starts without contact", audit.unsupported_starts)
                .count("Ends without contact", audit.unsupported_ends)
                .hint("A line has contact if it lies over one of the layer below. That says nothing about how well it sticks.");
        }
        Selection::Validation => {
            let warnings = &r.machine.validation.warnings;
            let notes = warnings.iter().filter(|warning| warning.kind.permits_export()).count();
            card.count("Warnings", warnings.len() - notes).count("Notes", notes);
            if r.plan.planning.sequence == slicer::Sequence::ByObject && r.plan.branches.len() > 1 {
                card.hint("Objects printed one by one need room for the head and the rods, by the rule of Bambu Studio. It looks at their outlines and heights, and not at paths. A way through a finished object is only a note, because Bambu Studio does not look for one.");
            }
        }
        Selection::Timing => {
            let time = run.output(&r.plan.timing).unwrap();
            card.fact("Motion", duration(time.motion_seconds))
                .fact("Retract and prime", duration(time.retraction_seconds))
                .fact("Total", duration(time.seconds()))
                .hint("With accelerations, but without heating, homing and what the printer does by itself.");
        }
        Selection::Estimate => {
            card.fact("Print time", duration(run.value.seconds()))
                .fact("Material", format!("{:.2} mm³", run.value.volume_mm3))
                .fact("Filament", format!("{:.2} mm", run.value.filament_mm));
        }
        Selection::Commands => {
            card.count("Commands", r.commands.steps.len())
                .count("XYZ moves", r.machine.print.moves.len())
                .count("Filament only", r.machine.retraction.len())
                .hint("Each extrusion has a volume and a speed limit, whatever the filament.");
        }
        _ => of_listing(card, r, key),
    }
}

/// When the layer of the object gets printed.
fn of_visits<'a>(card: &'a mut Card, r: &Report, b: &Branch, layer: LayerId) -> &'a mut Card {
    let visits = r.run.output(&r.plan.schedule).unwrap();
    card.count("Layers with paths", visits.len());
    let slot = r.plate.objects.iter().position(|o| o.id == b.id).unwrap();
    let Some(i) = r.plan.planning.sequence.index_of(visits, slicer::Visit { slot, layer }) else {
        return card.warning("This object has no paths on this layer");
    };
    let name = |i: Option<usize>| {
        let visit = i.and_then(|i| Some((i + 1, visits.get(i)?)));
        visit.map_or("—".into(), |(n, v)| format!("#{n} · Object {} · Layer {}", v.slot + 1, v.layer.0 + 1))
    };
    card.fact("Before", name(i.checked_sub(1))).fact("This one", name(Some(i))).fact("After", name(Some(i + 1)))
}

fn of_islands(card: &mut Card, r: &Report, b: &Branch, layer: LayerId) {
    let Some(audit) = r.run.layer_output(&b.support.islands, layer) else { return };
    let mm = |um: u64| um as f64 / 1000.;
    let limit = f64::from(slicer::SupportSettings::default().max_cantilever_um) / 1000.;
    card.count("Material regions", audit.regions)
        .count("Regions without a path", audit.missing.len())
        .count("Small details without a path", audit.details.len())
        .count("Deposits", audit.deposits)
        .count("Connected groups", audit.groups)
        .count("Wall lines over air", audit.overhangs.len())
        .count("Groups over air", audit.detached.len())
        .fact("Longest free wall / fill", format!("{:.3} / {:.3} mm", mm(audit.free_wall_um), mm(audit.free_line_um)))
        .fact("Reach / limit", format!("{:.3} / {limit:.2} mm", mm(audit.max_reach_um)));
    for (name, point) in [
        ("First region", audit.missing.first()),
        ("First detail", audit.details.first()),
        ("First group", audit.detached.first()),
        ("Farthest", audit.farthest.as_ref()),
    ] {
        if let Some(&point) = point {
            card.millimetres(name, point);
        }
    }
    card.hint("Coordinates are those of the object. Reach is how far lines go beyond all that holds them from below. Only an object of a single surface can leave out small details.");
}

/// Procedures, the listing, its checks and the file.
fn of_listing(card: &mut Card, r: &Report, key: Selection) {
    let run = &r.run;
    let scripts = r.plan.composition.as_ref();
    match key {
        Selection::Facts => {
            let facts = run.output(&r.plan.procedures.as_ref().unwrap().facts).unwrap();
            card.count("Printed layers", facts.runs.len());
            if let Some(z) = facts.max_z_um {
                card.fact("Highest deposit", format!("{:.3} mm", z as f64 / 1000.));
            }
            for (label, [x, y]) in facts.first_bounds_um.into_iter().flat_map(|[min, max]| {
                [("First layer from", min), ("First layer to", max)]
            }) {
                card.fact(label, format!("{:.3}, {:.3} mm", x as f64 / 1000., y as f64 / 1000.));
            }
            if let Some(area) = facts.probe_area.filter(|_| scripts.is_some()) {
                for (label, [x, y]) in [("Leveling from", area.min), ("Leveling to", area.max)] {
                    card.fact(label, format!("{x:.4}, {y:.4} mm"));
                }
            }
        }
        Selection::PlateLayout => {
            let layout = r.plate_layout().unwrap();
            for contact in &layout.contacts {
                let [x, y] = contact.min.map(|v| v as f64 / 1000.);
                let [u, v] = contact.max.map(|v| v as f64 / 1000.);
                card.fact("Object contact", format!("#{} · {:.2} mm²", contact.id.0, contact.twice_area as f64 / 2e6))
                    .hint(format!("({x:.3}, {y:.3}) – ({u:.3}, {v:.3}) mm"));
            }
            for id in &layout.missing {
                card.warning(format!("Object {} has no bed contact", id.0));
            }
            card.hint("What lies on the bed, before Footprint makes it narrower.");
        }
        Selection::Progress => {
            let updates = r.x1c_progress().unwrap();
            card.count("Display updates", updates.len());
            if let Some(first) = updates.first() {
                card.fact("At the start", format!("{} min", first.remaining_minutes));
            }
            card.hint("The time that is left, with heating, leveling and the scripts of the printer.");
        }
        Selection::ViewerTags => {
            let tags = r.x1c_viewer_tags().unwrap();
            card.count("Layer markers", tags.layers)
                .fact("Highest layer", format!("{:.3} mm", tags.max_z_um as f64 / 1000.))
                .count("Feature labels", tags.features)
                .count("Line widths", tags.widths)
                .count("Arcs", tags.arcs)
                .hint("Counted in the written listing, without the commands of the printer’s own scripts.");
        }
        Selection::HookSchedule => {
            let calls = run.output(&scripts.unwrap().schedule).unwrap();
            card.count("Scheduled calls", calls.len());
            let mut counts = BTreeMap::new();
            calls.iter().for_each(|call| *counts.entry(call.kind).or_insert(0) += 1);
            for (kind, count) in counts {
                card.count(kind.name(), count);
            }
            card.hint("The script of a layer change comes before the way to the layer, and a time-lapse picture before its paths.");
        }
        Selection::PrinterCommands => {
            let lines = run.output(&scripts.unwrap().commands).unwrap();
            let lines: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
            card.hint("What the printer needs around the layers, besides its scripts.").hint(lines.join("\n"));
        }
        Selection::Compose => {
            let composed = run.output(&scripts.unwrap().compose).unwrap();
            card.count("Kept job events", composed.retained_events.len())
                .count("Lines of the printer", r.gcode.procedure_lines().count())
                .hint("The scripts of the printer heat, home, purge and shut down.");
            for issue in &composed.diagnostics {
                card.warning(issue.clone());
            }
        }
        Selection::StudioListing => {
            let code = run.output(scripts.unwrap().listing.as_ref().unwrap()).unwrap();
            card.count("Lines", code.line_count())
                .count("Bytes", code.as_str().len())
                .hint("All lines of the print but those with the time that is left.");
        }
        Selection::PrintTime => {
            let [prepare, total] = run.output(scripts.unwrap().time.as_ref().unwrap()).unwrap().seconds();
            card.fact("Before the print", duration(prepare))
                .fact("Print", duration(total - prepare))
                .fact("Total", duration(total))
                .hint("Counted on the finished listing, with the scripts of the printer.");
        }
        Selection::Gcode => {
            card.count("Lines", r.gcode.line_count()).count("Bytes", r.gcode.as_str().len());
            for issue in &r.gcode.diagnostics {
                card.warning(issue.clone());
            }
            if r.x1c_viewer_tags().is_none() {
                card.warning("There is no file for this printer. The listing is only to look at.");
            }
        }
        Selection::Listing => {
            let blocks = run.output(&r.plan.replay.as_ref().unwrap().blocks).unwrap();
            card.count("Blocks", blocks.len()).hint("Each script and machine event begins a new block.");
        }
        Selection::ControlWords => {
            let words = r.controller_words().unwrap();
            card.count("Setup commands", words.setup_count())
                .count("Changes by the paths", words.change_count())
                .count("Unexpected commands", words.unexpected_count());
        }
        Selection::HookLines => {
            let lines = r.hook_lines().unwrap();
            card.count("Lines that do something", lines.line_count())
                .count("Of layer changes", lines.line_count() - lines.fixed.len())
                .count("Of the printer's rules", lines.fixed.len());
        }
        Selection::CheckTravel => {
            let audit = r.transfer_audit().unwrap();
            card.count("Checked gaps", audit.gaps)
                .count("Retract and prime pairs", audit.pairs)
                .count("Wipes", audit.wipes)
                .issues(&audit.issues);
        }
        Selection::CheckFlow => {
            let flow = r.flow_audit().unwrap();
            card.count("XYZ moves", flow.moves)
                .count("Deposits", flow.deposits)
                .count("Checked overhang moves", flow.overhang_walls)
                .fact("Peak flow", format!("{:.4} mm³/s", flow.peak_encoded_flow_micros as f64 / 1e6))
                .fact("Largest sum of errors in E", format!("{:.3} nm", flow.max_error_pm as f64 / 1000.))
                .issues(&flow.issues)
                .hint("Volumes, filament and speeds, computed again from the paths and compared with the moves in the listing. Scripts of the printer are not part of it.");
        }
        Selection::CheckLimits => {
            let audit = r.controller_audit().unwrap();
            card.count("Setup commands", audit.setup_commands)
                .count("Acceleration changes", audit.transitions)
                .count("XYZ moves", audit.moves)
                .issues(&audit.issues)
                .hint("M201, M203, M204 and M205 against the profile of the printer and the accelerations of the plan.");
        }
        Selection::CheckX1c => {
            let audit = r.x1c_audit().unwrap();
            card.count("Startup cases", audit.startup_cases)
                .count("Layer notifications", audit.layers)
                .count("Shutdown cases", audit.shutdown_cases)
                .issues(&audit.issues)
                .hint("Leveling, trim, waits for temperatures, purge and parking of the X1 Carbon, for each way through its scripts. What the firmware makes of them is not checked.");
        }
        Selection::CheckLabels => {
            card.issues(label_issues(r).unwrap())
                .hint("The printer skips an object by its labels. Each path has to be inside those of its object.");
        }
        Selection::CheckMoves => {
            let checks = r.checks().unwrap();
            card.count("XYZ moves", checks.checked_moves)
                .count("Commands", checks.checked_commands)
                .count("Unknown effects", checks.unknowns());
            if scripts.is_some() {
                card.count("Progress updates", checks.checked_progress);
            }
            if checks.blocked {
                card.warning("The listing is blocked, so there is nothing to check.");
            } else if checks.checked_commands == 0 {
                card.hint("There are no paths to check.");
            }
            card.issues(&checks.issues)
                .hint("The listing, followed line by line. What the firmware makes of it is not checked.");
        }
        Selection::Gate(_) | Selection::Eligibility | Selection::ExportFile => match key.failure(r) {
            Some(issue) => {
                card.warning(super::warnings::in_words(r, issue));
            }
            None => card.0.push(Row::Passed("Passed for this listing".into())),
        },
        _ => unreachable!("{key:?} has a card of its own"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicer::replay::{Issue, Severity};

    /// What the firmware makes of a command is unknown, which is no error.
    #[test]
    fn unknown_effects_do_not_count_as_errors() {
        let issue = |severity, count| Issue { severity, line: 4, message: "M400".into(), count };
        let mut card = Card::default();
        card.issues(&[issue(Severity::Unknown, 7)]);
        assert_eq!(card.value("Errors"), Some("0"));
        assert!(matches!(&card.0[..], [_, Row::Hint(line)] if line == "L5 · M400 ×7"));
        let mut card = Card::default();
        card.issues(&[issue(Severity::Unknown, 7), issue(Severity::Error, 2)]);
        assert_eq!(card.value("Errors"), Some("2"));
        assert!(matches!(&card.0[..], [_, Row::Warning(_), Row::Hint(_)]));
    }
}
