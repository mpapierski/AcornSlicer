//! Procedure data always comes from the published report. Moving the layer
//! slider, paging through text and changing hooks never request another slice.
use super::Selection;
use super::cards::{outcome, timing};
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, div, prelude::*, px, rgb};
use slicer::{
    Branch, Fingerprint, LayerId, Node, Report,
    procedures::{Expansion, Inputs, Invocation, ProcedurePorts, template::Span},
};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Step {
    Compile,
    Bind,
    Project,
    Expand,
}
impl Step {
    pub(super) fn node(self, h: &ProcedurePorts) -> &Node {
        match self {
            Self::Compile => &h.compile.node,
            Self::Bind => &h.bind.node,
            Self::Project => &h.project.node,
            Self::Expand => &h.expand.node,
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Source,
    Inputs,
    #[default]
    Output,
    Trace,
    Issues,
}
#[derive(Default)]
pub(crate) struct ProcedureView {
    /// Browsing a different graph node should keep the selected procedure.
    pub(super) hook: usize,
    tab: Tab,
    page: usize,
    highlight: Option<usize>,
}
impl ProcedureView {
    fn show_line(&mut self, line: usize) {
        self.tab = Tab::Source;
        self.page = line / PAGE;
        self.highlight = Some(line);
    }

    fn tab_for(&self, rendered: bool, has_errors: bool) -> Tab {
        match self.tab {
            Tab::Output | Tab::Trace if has_errors => Tab::Issues,
            Tab::Issues if !has_errors => Tab::Source,
            Tab::Trace | Tab::Output if !rendered => Tab::Source,
            selected => selected,
        }
    }

    fn show_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.page = 0;
        self.highlight = None;
    }

    pub(super) fn select(&mut self, hook: usize, step: Step) {
        self.hook = hook;
        self.show_tab(match step {
            Step::Compile => Tab::Source,
            Step::Bind | Step::Project => Tab::Inputs,
            Step::Expand => Tab::Output,
        });
    }
}

#[derive(Default)]
pub(super) struct History(Vec<PriorHook>);
struct PriorHook {
    name: Arc<str>,
    source: Fingerprint,
    schema: Fingerprint,
    calls: Vec<PriorCall>,
}
struct PriorCall {
    values: BTreeMap<Arc<str>, Fingerprint>,
    state: Fingerprint,
    projection: Fingerprint,
}
impl History {
    pub(super) fn capture(r: &Report) -> Self {
        let Some(p) = &r.plan.procedures else {
            return Self::default();
        };
        Self(
            p.hooks
                .iter()
                .map(|h| {
                    let inputs = r.run.output(&h.inputs).unwrap();
                    let projections = r.run.output(&h.project).unwrap();
                    PriorHook {
                        name: h.hook.name.clone(),
                        source: r.event(&h.compile).unwrap().key,
                        schema: r.event(&h.bind).unwrap().key,
                        calls: inputs
                            .iter()
                            .zip(projections.iter())
                            .map(|(input, projected)| PriorCall {
                                values: input
                                    .values
                                    .iter()
                                    .map(|(k, v)| (k.clone(), Fingerprint::of(v)))
                                    .collect(),
                                state: Fingerprint::of(&input.state),
                                projection: projected.fingerprint(),
                            })
                            .collect(),
                    }
                })
                .collect(),
        )
    }

    fn reason(&self, r: &Report, h: &ProcedurePorts, hook: usize, call: usize, input: &Inputs) -> String {
        let Some(old) = self
            .0
            .get(hook)
            .filter(|p| p.name == h.hook.name)
            .or_else(|| self.0.iter().find(|p| p.name == h.hook.name))
        else {
            return "First preview of this procedure".into();
        };
        if r.event(&h.compile).unwrap().key != old.source {
            return "Template source changed".into();
        }
        if r.event(&h.bind).unwrap().key != old.schema {
            return "Referenced types changed".into();
        }
        let Some(prior) = old.calls.get(call) else {
            return "New print occurrence".into();
        };
        let mut changed = input
            .values
            .iter()
            .filter(|(k, v)| prior.values.get(*k) != Some(&Fingerprint::of(*v)))
            .map(|(k, _)| k.as_ref())
            .collect::<Vec<_>>();
        if Fingerprint::of(&input.state) != prior.state {
            changed.push("template state");
        }
        if changed.is_empty() {
            return "Same inputs as previous preview".into();
        }
        let reused = prior.projection == r.run.output(&h.project).unwrap()[call].fingerprint();
        format!(
            "Changed · {}{}",
            changed.join(", "),
            if reused {
                " · expansion input unchanged"
            } else {
                ""
            }
        )
    }
}

fn location(span: Span, source: &str) -> String {
    let (line, col) = span.line_column(source).unwrap_or_default();
    format!("L{line}·{col}")
}

fn listing_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split_inclusive('\n').scan(0, |offset, raw| {
        let start = *offset;
        *offset += raw.len();
        Some((start, raw.trim_end_matches(['\r', '\n'])))
    })
}

const PAGE: usize = 12;
impl Slicer {
    pub(super) fn inspect_procedure_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let Some(r) = self.slices.result.as_ref() else {
            return;
        };
        let Some(source) = r.procedure_source(line) else {
            return;
        };
        if let Some((layer, object)) = r.place_of(source.call) {
            self.top_layer = layer.0.min(self.layer_count().saturating_sub(1));
            self.graph_object = object.or(self.graph_object);
        }
        self.playback.current = None;
        self.code_inspector.open = false;
        self.pipeline_open = true;
        self.inspection = Some(Selection::Hook(source.hook, Step::Expand));
        self.procedure_view.select(source.hook, Step::Expand);
        self.procedure_view.show_line(source.line);
        self.summary_scroll.scroll_to_bottom();
        self.changed(cx);
    }

    pub(crate) fn refresh_procedure_selection(&mut self, r: &Report) {
        let name = self
            .slices
            .result
            .as_ref()
            .and_then(|r| r.plan.procedures.as_ref())
            .and_then(|p| p.hooks.get(self.procedure_view.hook))
            .map(|h| &h.hook.name);
        let index = r
            .plan
            .procedures
            .as_ref()
            .and_then(|p| p.hooks.iter().position(|h| Some(&h.hook.name) == name));
        self.procedure_view.hook = index.unwrap_or_default();
        match self.inspection {
            Some(Selection::Hook(_, step)) => {
                self.inspection = index.map(|i| Selection::Hook(i, step));
                self.procedure_view.page = 0;
                self.procedure_view.highlight = None;
            }
            Some(Selection::Facts) if r.plan.procedures.is_none() => self.inspection = None,
            Some(
                Selection::HookSchedule
                | Selection::PrinterCommands
                | Selection::Compose
                | Selection::Progress,
            )
                if r.plan.composition.is_none() =>
            {
                self.inspection = None
            }
            _ => {}
        }
        if self
            .inspection
            .is_some_and(|key| !key.available(r, self.graph_object, self.procedure_view.hook))
        {
            self.inspection = None;
        }
    }
    pub(super) fn procedure_picker(&self, r: &Report, b: &Branch, cx: &mut Context<Self>) -> Div {
        let hooks = &r.plan.procedures.as_ref().unwrap().hooks;
        let i = self.procedure_view.hook;
        let h = &hooks[i];
        let count = hooks.len();
        let preview = match h.hook.invocation {
            Invocation::SampleReload(_) => "reload sample",
            _ if r.plan.composition.as_ref().is_some_and(|p| {
                r.run
                    .output(&p.schedule)
                    .unwrap()
                    .iter()
                    .any(|c| c.kind.name() == h.hook.name.as_ref())
            }) =>
            {
                "scheduled"
            }
            _ => "preview only",
        };
        let occurrence = h.occurrence(r, LayerId(self.top_layer), b.id);
        let result = occurrence.and_then(|idx| h.expansion(r, idx));
        let (status, color) = match result {
            Some(Expansion::Rendered(e)) => (format!("{} B expanded", e.output.len()), 0x65d79c),
            Some(e) => (format!("{} issues", e.errors().len()), WARN),
            None => ("No layer here".into(), TEXT_DIM),
        };
        let open = |s: &mut Self, index: usize, cx: &mut Context<Self>| {
            s.inspection = Some(Selection::Hook(index, Step::Expand));
            s.procedure_view.select(index, Step::Expand);
            s.playback.current = None;
            s.changed(cx);
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .mt_1()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(hint(format!("Template {} / {count} · {preview}", i + 1)))
                    .child(hint(status).text_color(rgb(color))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        step_button("prior-procedure", "‹", count > 1)
                            .on_click(cx.listener(move |s, _, _, cx| open(s, (i + count - 1) % count, cx))),
                    )
                    .child(
                        div()
                            .id("inspect-procedure")
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .text_color(rgb(ACCENT_HOVER))
                            .font_weight(FontWeight::MEDIUM)
                            .child(h.hook.name.to_string())
                            .on_click(cx.listener(move |s, _, _, cx| open(s, i, cx))),
                    )
                    .child(
                        step_button("next-procedure", "›", count > 1)
                            .on_click(cx.listener(move |s, _, _, cx| open(s, (i + 1) % count, cx))),
                    ),
            )
    }

    pub(super) fn procedure_detail(
        &self,
        r: &Report,
        b: &Branch,
        i: usize,
        step: Step,
        cx: &mut Context<Self>,
    ) -> Div {
        let plan = r.plan.procedures.as_ref().unwrap();
        let h = &plan.hooks[i];
        let node = step.node(h);
        let binding = r.run.output(&h.bind).unwrap();
        let source = &h.hook.source;
        let call = h.occurrence(r, LayerId(self.top_layer), b.id);
        let slot = if matches!(step, Step::Expand | Step::Project) {
            call.map(LayerId)
        } else {
            None
        };
        let result = call.and_then(|n| h.expansion(r, n));
        let errors = result.map_or(binding.errors.as_slice(), Expansion::errors);
        let input = call.and_then(|n| r.run.output(&h.inputs)?.get(n));
        let mut info = div()
            .flex()
            .flex_col()
            .gap_1()
            .rounded_md()
            .bg(rgb(FIELD_BG))
            .p_2()
            .child(hint(h.hook.origin.to_string()));
        if matches!(h.hook.invocation, Invocation::SampleReload(_)) {
            info = info.child(hint(
                "Sample only · reload the same filament after the first printed layer. No change is scheduled."
            ).text_color(rgb(WARN)));
        }
        if let Some(event) = r.run.event(node, slot) {
            info = info
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(format!("{} · {}", node.name, event.key.short()))
                        .child(hint(timing(event)).text_color(rgb(outcome(event).1))),
                )
                .child(hint(node.settings.clone()));
        }
        if let (Some(call), Some(input)) = (call, input) {
            if matches!(h.hook.invocation, Invocation::EachLayer) {
                let facts = r.run.output(&plan.facts).unwrap();
                info = info.child(prop_row(
                    "Print order",
                    format!(
                        "{} / {} · Z {:.3} mm",
                        call + 1,
                        facts.runs.len(),
                        facts.runs[call].z_um as f64 / 1000.
                    ),
                ));
            }
            let previous = self.slices.previous.as_ref();
            let reason = previous.map(|p| p.procedures.reason(r, h, i, call, input));
            info = info.children(reason.map(hint));
        } else {
            info = info.child(hint("No printed layer at this selection").text_color(rgb(WARN)));
        }
        let tab = self
            .procedure_view
            .tab_for(matches!(result, Some(Expansion::Rendered(_))), !errors.is_empty());
        let mut tabs = div().flex().justify_between();
        for (n, (kind, label)) in [
            (Tab::Source, "Source"),
            (Tab::Inputs, "Inputs"),
            (Tab::Output, "Output"),
            (Tab::Trace, "Trace"),
            (Tab::Issues, "Issues"),
        ]
        .into_iter()
        .enumerate()
        {
            if kind == Tab::Issues && errors.is_empty() {
                continue;
            }
            if matches!(kind, Tab::Output | Tab::Trace) && !matches!(result, Some(Expansion::Rendered(_))) {
                continue;
            }
            tabs = tabs.child(sub_tab(("template-tab", n), label, kind == tab).px_1().on_click(
                cx.listener(move |s, _, _, cx| {
                    s.procedure_view.show_tab(kind);
                    s.changed(cx);
                }),
            ));
        }
        info = info.child(tabs);
        let rendered = match result {
            Some(Expansion::Rendered(e)) => Some(e),
            _ => None,
        };
        let trace = rendered.and_then(|e| e.trace.as_ref());
        let code = match tab {
            Tab::Source => Some(source.as_ref()),
            Tab::Output => rendered.map(|e| e.output.as_str()),
            _ => None,
        };
        let count = match tab {
            Tab::Source | Tab::Output => code.map_or(0, |s| s.lines().count()),
            Tab::Inputs => binding.requirements.len() + binding.errors.len(),
            Tab::Trace => trace.map_or(0, |t| t.decisions.len() + t.reads.len()),
            Tab::Issues => errors.len(),
        };
        let pages = count.div_ceil(PAGE).max(1);
        let page = self.procedure_view.page.min(pages - 1);
        let start = page * PAGE;
        let mut rows = Vec::new();
        let mut has_state = false;
        match tab {
            Tab::Source | Tab::Output => {}
            Tab::Inputs => {
                if let (Some(bound), Some(input)) = (&binding.bound, input) {
                    let effects = bound.effects();
                    has_state = effects.reads_state || effects.uses_randomness;
                    if effects.reads_state {
                        info = info.child(prop_row(
                            "Active filament index",
                            input.state.active_filament.to_string(),
                        ));
                    }
                    if effects.uses_randomness {
                        let seed = input
                            .state
                            .seed
                            .map_or_else(|| "Missing".into(), |v| v.to_string());
                        info = info.child(prop_row("Random seed", seed));
                    }
                }
                for req in binding.requirements.iter().skip(start).take(PAGE) {
                    let var = h.variables.get(&req.name).unwrap();
                    let value = input
                        .and_then(|v| v.values.get(&req.name))
                        .map(|v| v.display())
                        .unwrap_or_default();
                    rows.push((
                        req.span,
                        format!("{} · {:?} · {:?}", req.name, req.ty, req.access),
                        format!("{value}  ·  {}", var.origin),
                        TEXT,
                    ));
                }
                for e in binding
                    .errors
                    .iter()
                    .skip(start.saturating_sub(binding.requirements.len()))
                    .take(PAGE - rows.len())
                {
                    rows.push((e.span, location(e.span, source), e.message.clone(), WARN));
                }
            }
            Tab::Trace => {
                if let Some(t) = trace {
                    for d in t.decisions.iter().skip(start).take(PAGE) {
                        let condition = d.condition.map_or("else".to_owned(), |v| v.to_string());
                        let label = if d.selected { "selected" } else { "inactive" };
                        rows.push((
                            d.span,
                            format!("{} · {condition} · {label}", location(d.span, source)),
                            source[d.span.range()].to_owned(),
                            if d.selected { 0x65d79c } else { TEXT_DIM },
                        ));
                    }
                    for read in t
                        .reads
                        .iter()
                        .skip(start.saturating_sub(t.decisions.len()))
                        .take(PAGE - rows.len())
                    {
                        let index = match (read.requested_index, read.actual_index) {
                            (Some(n), Some(a)) if usize::try_from(n) != Ok(a) => {
                                format!("[{n} → {a}]")
                            }
                            (_, Some(a)) => format!("[{a}]"),
                            _ => String::new(),
                        };
                        rows.push((
                            read.span,
                            location(read.span, source),
                            format!("{}{index} = {}", read.name, read.value),
                            TEXT,
                        ));
                    }
                }
            }
            Tab::Issues => {
                for e in errors.iter().skip(start).take(PAGE) {
                    rows.push((
                        e.span,
                        format!("{} · {:?}", location(e.span, source), e.code),
                        e.message.clone(),
                        WARN,
                    ));
                }
            }
        }
        if pages > 1 {
            info =
                info.child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(step_button("template-back", "‹", page > 0).on_click(cx.listener(
                            move |s, _, _, cx| {
                                s.procedure_view.page = page.saturating_sub(1);
                                s.changed(cx);
                            },
                        )))
                        .child(hint(format!(
                            "{}–{} of {count}",
                            page * PAGE + 1,
                            ((page + 1) * PAGE).min(count)
                        )))
                        .child(step_button("template-forward", "›", page + 1 < pages).on_click(
                            cx.listener(move |s, _, _, cx| {
                                s.procedure_view.page = (page + 1).min(pages - 1);
                                s.changed(cx);
                            }),
                        )),
                );
        }
        if let Some(text) = code {
            if tab == Tab::Output && !text.is_empty() {
                info = info.child(hint("Select an output line to show its source."));
            }
            let listing =
                div().font_family("Menlo").text_size(px(11.)).children(
                    listing_lines(text).enumerate().skip(page * PAGE).take(PAGE).map(
                        |(n, (offset, line))| {
                            let target = rendered
                                .filter(|_| tab == Tab::Output)
                                .and_then(|e| e.source_line(source, offset));
                            div()
                                .id(("procedure-line", n))
                                .flex()
                                .gap_2()
                                .when(
                                    tab == Tab::Source && self.procedure_view.highlight == Some(n),
                                    |d| d.bg(rgb(0x30443e)).text_color(rgb(0x89ecb4)),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(rgb(TEXT_DIM))
                                        .child(format!("{:>4}", n + 1)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .child(line.to_owned()),
                                )
                                .when_some(target, |d, line| {
                                    d.cursor_pointer().hover(|d| d.bg(rgb(HEADER_BG))).on_click(
                                        cx.listener(move |s, _, _, cx| {
                                            s.procedure_view.show_line(line);
                                            s.changed(cx);
                                        }),
                                    )
                                })
                        },
                    ),
                );
            info = info.child(listing);
        } else {
            if !rows.is_empty() {
                info = info.child(hint("Select a row to show its source line."));
            }
            for (n, (span, title, value, color)) in rows.into_iter().enumerate() {
                let line = span.line_column(source).unwrap_or((1, 1)).0 - 1;
                info = info.child(
                    div()
                        .id(("template-row", n))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(HEADER_BG)))
                        .border_t_1()
                        .border_color(rgb(PANEL_BORDER))
                        .pt_1()
                        .child(div().text_color(rgb(color)).child(title))
                        .child(hint(value))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.procedure_view.show_line(line);
                            s.changed(cx);
                        })),
                );
            }
        }
        if count == 0 && !has_state {
            info = info.child(hint("No entries for this selection"));
        }
        info
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicer::procedures::{Procedure, Procedures};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn output_links_preserve_literal_offsets_and_multiline_directives() {
        use slicer::procedures::template::{Context, Dialect, EvalOptions, Template};
        let source = format!("{}G28\r\n{{code}}\r\nM400\n", "; µ\r\n".repeat(PAGE));
        let mut ctx = Context::default();
        ctx.set("code", "G1 X1\nG1 X2");
        let rendered = Template::compile(source.as_str(), Dialect::BambuStudio)
            .unwrap()
            .bind(&ctx.schema())
            .unwrap()
            .project(&ctx)
            .unwrap()
            .evaluate_with(EvalOptions {
                trace: true,
                ..Default::default()
            })
            .unwrap();
        let lines = listing_lines(&rendered.output)
            .skip(PAGE)
            .map(|(byte, text)| (text, rendered.source_line(&source, byte).unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(
            lines,
            [
                ("G28", PAGE),
                ("G1 X1", PAGE + 1),
                ("G1 X2", PAGE + 1),
                ("M400", PAGE + 2)
            ]
        );
    }

    #[test]
    fn selected_stage_opens_an_available_view() {
        let mut view = ProcedureView::default();
        for (stage, tab) in [
            (Step::Compile, Tab::Source),
            (Step::Bind, Tab::Inputs),
            (Step::Project, Tab::Inputs),
            (Step::Expand, Tab::Output),
        ] {
            view.select(3, stage);
            assert!(view.tab_for(true, false) == tab);
        }
        assert!(view.tab_for(false, true) == Tab::Issues);
        assert!(view.tab_for(false, false) == Tab::Source);
        view.show_tab(Tab::Trace);
        assert_eq!(view.hook, 3);
        assert!(view.tab_for(false, true) == Tab::Issues);
        view.tab = Tab::Issues;
        assert!(view.tab_for(true, false) == Tab::Source);
    }

    #[test]
    fn explain_input_changes_even_when_the_selected_entry_was_reused() {
        let engine = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        plate
            .add("test", mesh::Mesh::cuboid([0.; 3], [8., 8., 1.]))
            .unwrap();
        let preview = |source: &str, values: [i32; 2], origin: &str| {
            let mut spec = Procedures::default();
            spec.hooks
                .push(Procedure::new("machine_start_gcode", origin, source));
            spec.variables.array("temp", values, origin).unwrap();
            let plan = engine
                .plan(
                    &plate,
                    Default::default(),
                    Default::default(),
                    &Default::default(),
                )
                .with_procedures(spec);
            engine.slice(plan, &AtomicBool::new(false)).unwrap()
        };
        let original = preview("{temp[1]}", [200, 225], "first");
        let previous = History::capture(&original);
        let reason = |r: &Report| {
            let h = &r.plan.procedures.as_ref().unwrap().hooks[0];
            previous.reason(r, h, 0, 0, &r.run.output(&h.inputs).unwrap()[0])
        };
        let same = preview("{temp[1]}", [200, 225], "alias");
        assert!(reason(&same).contains("Same inputs"));
        assert!(
            same.run
                .events
                .values()
                .all(|e| e.action == slicer::Action::Reused)
        );
        assert!(reason(&preview("{temp[1]}", [211, 225], "first")).contains("expansion input unchanged"));
        assert_eq!(
            reason(&preview("{temp[1]}", [200, 226], "first")),
            "Changed · temp"
        );
        assert!(reason(&preview("{temp[0]}", [200, 225], "first")).contains("source changed"));
    }
}
