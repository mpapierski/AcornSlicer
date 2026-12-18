//! Compact view of the executed FDM graph. Switching outputs or scrolling
//! through layers only changes the draw selection, never the evaluation.
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, div, prelude::*, px, rgb};
use slicer::{Action, Branch, Event, Report};
use viewport::{Feature, Inspection};

fn outcome(event: &Event) -> (&'static str, u32) {
    match event.action {
        Action::Computed => ("Ran", 0xffbd70),
        Action::Joined => ("Joined", 0x91bcff),
        Action::Reused => ("Cached", 0x65d79c),
    }
}
fn timing(event: &Event) -> String {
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
fn event<'a>(r: &'a Report, b: &Branch, f: Feature) -> &'a Event {
    match f {
        Feature::Contours => r.event(&b.contours),
        Feature::Regions => r.event(&b.regions),
        Feature::Walls | Feature::Interior => r.event(&b.perimeters),
        Feature::Infill => r.event(&b.infill),
    }
    .expect("a completed plate includes every object stage")
}
fn detail(r: &Report, b: &Branch, f: Feature, layer: usize) -> Div {
    let e = event(r, b, f);
    let output = match f {
        Feature::Contours => r.run.output(&b.contours).unwrap().fingerprint(),
        Feature::Regions => r.run.output(&b.regions).unwrap().fingerprint(),
        Feature::Walls => r.run.output(&b.walls).unwrap().fingerprint(),
        Feature::Interior => r.run.output(&b.interior).unwrap().fingerprint(),
        Feature::Infill => r.run.output(&b.infill).unwrap().fingerprint(),
    };
    let count = match f {
        Feature::Contours => r.run.output(&b.contours).unwrap().layers.get(layer).map(Vec::len),
        Feature::Regions => r.run.output(&b.regions).unwrap().0.get(layer).map(Vec::len),
        Feature::Walls => r.run.output(&b.walls).unwrap().layers.get(layer).map(Vec::len),
        Feature::Interior => r.run.output(&b.interior).unwrap().0.get(layer).map(Vec::len),
        Feature::Infill => r.run.output(&b.infill).unwrap().layers.get(layer).map(Vec::len),
    }
    .unwrap_or(0);
    let units = match f {
        Feature::Infill => "segments",
        Feature::Contours => "contours",
        _ => "loops",
    };
    let mut info = div()
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(FIELD_BG))
        .child(prop_row("Layer output", format!("{count} {units}")))
        .child(hint(e.node.settings.clone()))
        .child(prop_row(
            "Input",
            format!("{} · {}", e.node.inputs[0].name, e.input.short()),
        ))
        .child(prop_row("Computation", e.key.short()))
        .child(prop_row("Output", output.short()));
    if count == 0 {
        info = info.child(hint("No geometry at this layer").text_color(rgb(WARN)));
    }
    info
}

impl Slicer {
    pub(super) fn render_slice_stats(&self, cx: &mut Context<Self>) -> Div {
        let mut panel = div().p_3().flex().flex_col().gap_2().text_xs();
        let running = self.slices.running.is_some();
        let error = self.slices.error.as_ref();
        panel = panel.child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Slices"))
                .when(self.inspection.is_some(), |d| {
                    d.child(
                        small_button("all-paths", "Show plate")
                            .text_color(rgb(ACCENT_HOVER))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.inspection = None;
                                s.changed(cx);
                            })),
                    )
                }),
        );
        if let Some(message) = error {
            panel = panel.child(hint(message.clone()).text_color(rgb(WARN)));
        }
        let Some(r) = &self.slices.result else {
            return panel.child(hint(if running {
                "Slicing…"
            } else {
                "No preview available."
            }));
        };
        if !self.slices_current() {
            panel = panel.child(
                hint(if running {
                    "Updating · previous result"
                } else {
                    "Out of date"
                })
                .text_color(rgb(WARN)),
            );
        }
        if r.truncated {
            panel = panel.child(hint("Over the 200,000 layer limit").text_color(rgb(WARN)));
        }
        if r.open_contours > 0 {
            panel = panel
                .child(hint(format!("{} open contours excluded", r.open_contours)).text_color(rgb(WARN)));
        }
        let n = self.layer_count();
        if n < r.layers.len() {
            panel = panel.child(
                hint(format!("{} layers above preview budget", r.layers.len() - n)).text_color(rgb(WARN)),
            );
        }
        if let Some(l) = r.layers[..n].get(self.top_layer) {
            panel = panel
                .child(prop_row(
                    "Plate layer",
                    format!("{} / {}  ·  {:.2} mm", l.index + 1, n, l.span.top),
                ))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(
                            div()
                                .text_color(rgb(0xffac55))
                                .child(format!("● {} wall loops", group_thousands(l.walls))),
                        )
                        .child(
                            div()
                                .text_color(rgb(0x67caff))
                                .child(format!("● {} infill lines", group_thousands(l.infill))),
                        ),
                );
            if l.walls == 0 && l.infill == 0 {
                panel = panel.child(hint("No paths on this layer").text_color(rgb(WARN)));
            }
        }
        let actions = |a| r.run.events.values().filter(|e| e.action == a).count();
        let mut counts = format!(
            "{} ran · {} cached",
            actions(Action::Computed),
            actions(Action::Reused)
        );
        if actions(Action::Joined) > 0 {
            counts.push_str(&format!(" · {} joined", actions(Action::Joined)));
        }
        panel = panel
            .child(prop_row(
                "Slice time",
                format!("{:.2} ms", self.slices.elapsed.as_secs_f64() * 1000.),
            ))
            .child(div().h_px().bg(rgb(PANEL_BORDER)))
            .child(
                div()
                    .id("toggle-graph")
                    .cursor_pointer()
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if self.pipeline_open {
                                "▾ Pipeline"
                            } else {
                                "▸ Pipeline"
                            }),
                    )
                    .child(hint(counts))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.pipeline_open = !s.pipeline_open;
                        if !s.pipeline_open {
                            s.inspection = None;
                        }
                        s.changed(cx);
                    })),
            );
        if !self.pipeline_open {
            let contours = r.layers.iter().map(|l| l.contours).sum();
            let walls = r.layers.iter().map(|l| l.walls).sum();
            let infill = r.layers.iter().map(|l| l.infill).sum();
            return panel
                .child(prop_row("Total layers", group_thousands(r.layers.len())))
                .child(prop_row("Total contours", group_thousands(contours)))
                .child(prop_row("Total wall loops", group_thousands(walls)))
                .child(prop_row("Total infill lines", group_thousands(infill)));
        }
        if !r.plan.branches.is_empty() {
            panel = panel.child(hint("Select a node to inspect one layer."));
        }
        for b in &r.plan.branches {
            let id = b.id;
            let height = r.run.output(&b.contours).unwrap().layers.len();
            let current = self.inspection.filter(|i| i.id == id);
            let tile = |feature: Feature| {
                let e = event(r, b, feature);
                let inspect = Inspection { id, feature };
                let active = self.inspection == Some(inspect);
                let title = match feature {
                    Feature::Walls if b.strength.walls == 1 => "1 wall".into(),
                    Feature::Walls => format!("{} walls", b.strength.walls),
                    Feature::Infill => format!("{}% infill", b.strength.density.percent()),
                    Feature::Interior => b.interior.node.name.into(),
                    _ => e.node.name.into(),
                };
                let (sub, color) = if feature == Feature::Interior {
                    ("Wall output".into(), TEXT_DIM)
                } else {
                    (timing(e), outcome(e).1)
                };
                div()
                    .id(("pipeline-node", id.0 * 8 + feature as u64))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .py_1()
                    .bg(rgb(if active { 0x204834 } else { FIELD_BG }))
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if active { ACCENT } else { PANEL_BORDER }))
                    .cursor_pointer()
                    .hover(|s| s.border_color(rgb(ACCENT_HOVER)))
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(div().text_color(rgb(color)).child(sub))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.inspection = (!active).then_some(inspect);
                        if !active && height > 0 && s.top_layer >= height {
                            s.set_top_layer(height - 1, cx)
                        }
                        s.changed(cx);
                    }))
            };
            let pair = |left: Feature, arrow: &'static str, right: Feature| {
                div()
                    .flex()
                    .items_center()
                    .child(tile(left))
                    .child(
                        div()
                            .w(px(23.))
                            .text_center()
                            .text_color(rgb(TEXT_DIM))
                            .child(arrow),
                    )
                    .child(tile(right))
            };
            let connector = |left: &'static str, right: &'static str| {
                div()
                    .flex()
                    .h(px(17.))
                    .text_color(rgb(TEXT_DIM))
                    .child(div().flex_1().text_center().child(left))
                    .child(div().w(px(23.)))
                    .child(div().flex_1().text_center().child(right))
            };
            let local = b.overrides != Default::default();
            let mut group = div()
                .flex()
                .flex_col()
                .flex_none()
                .child(
                    div()
                        .flex()
                        .mb_1()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(b.name.clone()),
                        )
                        .when(local, |d| d.child(hint("Override").text_color(rgb(ACCENT_HOVER)))),
                )
                .child(pair(Feature::Contours, "→", Feature::Regions))
                .child(connector("", "↓"))
                .child(pair(Feature::Interior, "←", Feature::Walls))
                .child(connector("↓", "│"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(tile(Feature::Infill))
                        .child(div().w(px(23.)))
                        .child(
                            div()
                                .flex_1()
                                .text_center()
                                .text_color(rgb(TEXT_DIM))
                                .child("Wall paths"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .justify_center()
                        .text_color(rgb(TEXT_DIM))
                        .child("↘   Plate   ↙"),
                );
            if let Some(inspect) = current {
                group = group.child(detail(r, b, inspect.feature, self.top_layer));
            }
            panel = panel.child(group);
        }
        let assembly = r
            .event(&r.plan.plate)
            .expect("a completed plate includes assembly");
        panel
            .child(
                div()
                    .id("assembly")
                    .rounded_md()
                    .bg(rgb(FIELD_BG))
                    .px_2()
                    .py_1()
                    .flex()
                    .justify_between()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HEADER_BG)))
                    .child(format!("Plate · {}", assembly.node.settings))
                    .child(div().text_color(rgb(outcome(assembly).1)).child(timing(assembly)))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.inspection = None;
                        s.changed(cx);
                    })),
            )
            .child(prop_row("Plate output", assembly.output.short()))
    }
}
