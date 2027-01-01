//! Compact view of the executed plan. Switching outputs or scrolling through layers only changes
//! the draw selection, never the evaluation.
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, Stateful, div, prelude::*, rgb};
use slicer::{LayerId, Report};
mod cards;
mod causes;
mod gcode;
mod graph;
mod history;
mod outputs;
mod procedures;
mod sources;
mod visits;
mod warnings;
use cards::{duration, run_of};
pub(super) use gcode::CodeInspector;
pub(crate) use graph::Selection;
pub(crate) use history::Previous;
pub(super) use procedures::ProcedureView;

/// A part of the panel.
fn part() -> Div {
    div().flex().flex_col().gap_1p5()
}

fn rule() -> Div {
    div().h_px().bg(rgb(PANEL_BORDER))
}

fn alarm(text: impl Into<String>) -> Div {
    hint(text.into()).text_color(rgb(WARN))
}

impl Slicer {
    pub(super) fn render_slice_stats(&self, cx: &mut Context<Self>) -> Div {
        let running = self.slices.running.is_some();
        let error = self.slices.error.clone();
        let panel = part().p_3().text_xs().child(self.panel_head(cx)).children(error.map(alarm));
        let Some(r) = &self.slices.result else {
            return panel.child(hint(if running { "Slicing…" } else { "No preview available." }));
        };
        let panel = panel
            .when(!self.slices_current(), |d| {
                d.child(alarm(if running { "Updating · previous result" } else { "Out of date" }))
            })
            .child(self.messages(r, cx))
            .child(self.print_figures(r))
            .child(self.layer_figures(r))
            .child(prop_row(
                "Slice time",
                format!("{:.2} ms", self.slices.elapsed.as_secs_f64() * 1000.),
            ))
            .child(rule())
            .child(self.pipeline_toggle(r, cx));
        panel.child(if self.pipeline_open { self.pipeline(r, cx) } else { totals(r) })
    }

    fn panel_head(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .justify_between()
            .items_center()
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Slices"))
            .when(self.slices.result.is_some(), |d| {
                d.child(
                    small_button("open-gcode", "G-code ›")
                        .text_color(rgb(ACCENT_HOVER))
                        .on_click(cx.listener(|s, _, _, cx| s.open_gcode(cx))),
                )
            })
            .when(self.inspection.is_some(), |d| {
                d.child(
                    small_button("all-paths", "Show plate")
                        .text_color(rgb(ACCENT_HOVER))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.inspection = None;
                            s.changed(cx);
                        })),
                )
            })
    }

    /// What to know before the print: the file, its checks, and what is wrong.
    fn messages(&self, r: &Report, cx: &mut Context<Self>) -> Div {
        let mut panel = part();
        if r.plan.export.is_none() {
            panel = panel.child(hint("There is no file for this printer. The listing is only to look at."));
        } else if self.slices_current() && self.slices.running.is_none() && r.x1c_viewer_tags().is_some() {
            panel = panel.child(self.export_panel(r, cx));
        }
        for issue in &r.gcode.diagnostics {
            panel = panel.child(alarm(format!("G-code blocked · {issue}")));
        }
        if let Some(checks) = r.checks().filter(|c| c.checked_commands > 0 || c.errors() > 0) {
            let text = format!(
                "Replay · {} moves · {} errors · {} unknown",
                group_thousands(checks.checked_moves),
                checks.errors(),
                checks.unknowns()
            );
            panel = panel.child(if checks.errors() > 0 { alarm(text) } else { hint(text) });
        }
        if !r.machine.validation.warnings.is_empty() && self.inspection != Some(Selection::Validation) {
            panel = panel.child(self.warning_card(r, cx));
        }
        if warnings::has_room(r) {
            panel = panel.child(hint("By object · There is room for the head, by the rule of Bambu Studio"));
        }
        if self.playback.count == 0 && !r.machine.print.moves.is_empty() {
            panel = panel.child(alarm("Move playback and metric colors unavailable for this preview"));
        }
        if r.truncated {
            panel = panel.child(alarm("Over the 200,000 layer limit"));
        }
        if r.open_contours > 0 {
            panel = panel.child(alarm(format!("{} open contours excluded", r.open_contours)));
        }
        panel
    }

    /// Time and material, and what the printer does on the shown layer and move.
    fn print_figures(&self, r: &Report) -> Div {
        let estimate = &r.run.value;
        // Studio's estimate reads the listing, and a blocked one is empty.
        let blocked = r.x1c_time().is_some() && !r.gcode.diagnostics.is_empty();
        let mut panel = part()
            .child(prop_row(
                "Estimated print time",
                if blocked { "No listing".into() } else { duration(estimate.seconds()) },
            ))
            .child(prop_row(
                "Filament",
                format!("{:.1} mm · {:.2} cm³", estimate.filament_mm, estimate.volume_mm3 / 1000.),
            ))
            .child(rule());
        let of_move = self.playback.current.and_then(|m| r.cooling.index_at(m));
        if let Some(i) = of_move.or_else(|| run_of(r, self.graph_object, LayerId(self.top_layer))) {
            let target = r.thermal[i];
            let layer = &r.cooling.controls[i];
            let seconds = |ms: u32| f64::from(ms) / 1000.;
            panel = panel
                .child(prop_row(
                    "Nozzle / bed",
                    format!("{} / {} °C", target.nozzle_c, target.bed_c),
                ))
                .child(prop_row(
                    "Fan / layer time",
                    format!("{}% · {:.2} s", layer.fan_percent, r.layer_times[i].duration_ms as f64 / 1000.),
                ))
                .when_some(layer.auxiliary_percent, |d, pct| {
                    d.child(prop_row("Auxiliary fan", format!("{pct}%")))
                })
                .when(layer.shortfall_ms > 0, |d| {
                    d.child(prop_row("Below cooling target", format!("{:.3} s", seconds(layer.shortfall_ms))))
                })
                .child(rule());
        }
        if let Some(i) = self.playback.current {
            let m = r.machine.kinematics.moves[i];
            panel = panel
                .child(prop_row(
                    "Entry → peak → exit",
                    format!("{:.1} → {:.1} → {:.1} mm/s", m.entry_mm_s, m.peak_mm_s, m.exit_mm_s),
                ))
                .child(prop_row(
                    "Acceleration limit",
                    format!("{:.1} mm/s²", r.machine.limits[i].acceleration_mm_s2),
                ))
                .child(rule());
        }
        panel
    }

    /// How much there is of each kind of path on the shown layer of the plate.
    fn layer_figures(&self, r: &Report) -> Div {
        let mut panel = part();
        let n = self.layer_count();
        if n < r.layers.len() {
            panel = panel.child(alarm(format!("{} layers above preview budget", r.layers.len() - n)));
        }
        let Some(l) = r.layers[..n].get(self.top_layer) else { return panel };
        let pair = |kinds: [(u32, usize, &str); 2]| {
            let one = |(color, count, name): (u32, usize, &str)| {
                div().text_color(rgb(color)).child(format!("● {} {name}", group_thousands(count)))
            };
            div().flex().justify_between().children(kinds.map(one))
        };
        panel = panel
            .child(prop_row("Plate layer", format!("{} / {}  ·  {:.2} mm", l.index + 1, n, l.span.top)))
            .child(pair([(0xffac55, l.walls, "wall loops"), (0x67caff, l.infill, "infill lines")]))
            .child(pair([(0x50dea4, l.top_skin, "top lines"), (0xc392ff, l.bottom_skin, "bottom lines")]));
        let gaps = [l.gap_paths, l.thin_walls];
        if gaps.iter().sum::<usize>() > 0 {
            let [gaps, thin] = gaps.map(group_thousands);
            panel = panel.child(prop_row("Gaps and brims / thin walls", format!("{gaps} / {thin}")));
        }
        if l.solid_paths > 0 {
            panel = panel.child(prop_row("Internal solid paths", group_thousands(l.solid_paths)));
        }
        if l.bridges > 0 {
            panel = panel.child(prop_row("Bridges", group_thousands(l.bridges)));
        }
        if l.paths() == 0 {
            panel = panel.child(alarm("No paths on this layer"));
        }
        panel
    }

    fn pipeline_toggle(&self, r: &Report, cx: &mut Context<Self>) -> Stateful<Div> {
        let (mut ran, mut cached, mut joined) = (0, 0, 0);
        for stats in r.run.stage_stats() {
            ran += stats.computed;
            cached += stats.reused;
            joined += stats.joined;
        }
        let counts = [(ran, "ran", cards::RAN), (cached, "cached", cards::CACHED), (joined, "joined", cards::JOINED)];
        let counts = counts.map(|(n, name, color)| div().text_color(rgb(color)).child(format!("{n} {name}")));
        let title = if self.pipeline_open { "▾ Pipeline" } else { "▸ Pipeline" };
        div()
            .id("toggle-graph")
            .cursor_pointer()
            .flex()
            .justify_between()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().flex().gap_2().children(counts))
            .on_click(cx.listener(|s, _, _, cx| {
                s.pipeline_open = !s.pipeline_open;
                if !s.pipeline_open {
                    s.inspection = None;
                }
                s.changed(cx);
            }))
    }

    /// The stages of an object, and the card of the chosen one with its settings.
    fn pipeline(&self, r: &Report, cx: &mut Context<Self>) -> Div {
        let mut all = r.plan.branches.iter().enumerate();
        let Some((index, b)) = all.find(|(_, b)| Some(b.id) == self.graph_object) else { return part() };
        let mut panel = part().child(self.object_picker(r, index, cx)).child(self.graph(r, b, cx));
        if r.plan.procedures.is_some() {
            panel = panel.child(self.procedure_picker(r, b, cx));
        }
        let Some(key) = self.inspection else {
            return panel.child(hint("Select a card for its result, its settings and why it ran."));
        };
        let layer = LayerId(self.top_layer);
        panel = match key {
            Selection::Hook(i, step) => panel.child(self.procedure_detail(r, b, i, step, cx)),
            _ => panel.child(cards::card(r, b, key, layer, self.slices.previous.as_ref()).render()),
        };
        if key.is_of_listing() {
            panel = panel.child(
                small_button("inspect-gcode", "Inspect G-code ›")
                    .text_color(rgb(ACCENT_HOVER))
                    .on_click(cx.listener(|s, _, _, cx| s.open_gcode(cx))),
            );
        }
        if key == Selection::Validation && !r.machine.validation.warnings.is_empty() {
            panel = panel.child(self.warning_card(r, cx));
        }
        let Some((job, profile)) = &self.slices.profiles else { return panel };
        let sources = sources::setting_sources(key, b, layer, job, profile, r);
        panel.children(sources.into_iter().map(hint))
    }

    fn object_picker(&self, r: &Report, index: usize, cx: &mut Context<Self>) -> Div {
        let (b, count) = (&r.plan.branches[index], r.plan.branches.len());
        div()
            .flex()
            .items_center()
            .gap_2()
            .when(count > 1, |d| {
                d.child(
                    step_button("previous-branch", "‹", true)
                        .on_click(cx.listener(|s, _, _, cx| s.choose_branch(-1, cx))),
                )
                .child(hint(format!("{} / {count}", index + 1)))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::MEDIUM)
                    .child(b.name.clone()),
            )
            .when(b.overrides != Default::default(), |d| {
                d.child(hint("Override").text_color(rgb(ACCENT_HOVER)))
            })
            .when(count > 1, |d| {
                d.child(
                    step_button("next-branch", "›", true)
                        .on_click(cx.listener(|s, _, _, cx| s.choose_branch(1, cx))),
                )
            })
    }
}

/// How much there is of each kind of path on the plate.
fn totals(r: &Report) -> Div {
    let all = |count: fn(&slicer::Summary) -> usize| group_thousands(r.layers.iter().map(count).sum::<usize>());
    part()
        .child(prop_row("Total layers", group_thousands(r.layers.len())))
        .child(prop_row("Total contours", all(|l| l.contours)))
        .child(prop_row("Total wall loops", all(|l| l.walls)))
        .child(prop_row("Total gaps and brims", all(|l| l.gap_paths)))
        .child(prop_row("Total thin walls", all(|l| l.thin_walls)))
        .child(prop_row("Total top lines", all(|l| l.top_skin)))
        .child(prop_row("Total bottom lines", all(|l| l.bottom_skin)))
        .child(prop_row("Total internal solid paths", all(|l| l.solid_paths)))
        .child(prop_row("Total bridges", all(|l| l.bridges)))
        .child(prop_row("Total infill lines", all(|l| l.infill)))
}
