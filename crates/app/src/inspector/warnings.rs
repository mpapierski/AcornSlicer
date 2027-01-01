//! Warnings of a plan: what is wrong, and where to see it.
use super::graph::Selection;
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, div, prelude::*, rgb};
use slicer::Report;
use viewport::Feature;

pub(super) fn warning_text(r: &Report, warning: &slicer::Warning) -> String {
    use slicer::WarningKind::*;
    let name = |id| {
        r.plan
            .branches
            .iter()
            .find(|b| b.id == id)
            .map_or("Object", |b| b.name.as_str())
    };
    let part = name(warning.object);
    match warning.kind {
        ObjectOutside(axis) => format!("{part} exceeds the {axis:?} build bounds"),
        ExtrusionOutside(axis) => format!("{part} · bead outside the {axis:?} bounds"),
        TravelOutside(axis) => format!("{part} · travel outside the {axis:?} bounds"),
        OutsidePrintableArea => format!("{part} · path outside printable region"),
        ExcludedArea => format!("{part} · path enters a bed exclusion zone"),
        InvalidSurface => format!("{part} · invalid or empty surface"),
        UnbalancedShell => format!("{part} · unbalanced mesh edges"),
        UnslicedShell => format!("{part} · surface missed by all section planes"),
        MissingIsland => format!("{part} · region without a printable path"),
        DetachedIsland => format!("{part} · detached paths above empty space"),
        Cantilever => format!("{part} · unsupported extension beyond the limit"),
        UnsupportedBridge => format!("{part} · bridge end without projected contact"),
        ParkOutside => format!("{part} · park lift exceeds available height"),
        OutsideToolReach => format!("{part} · path beyond active tool reach"),
        Toolhead { obstacle } => format!("{part} · toolhead may hit {}", name(obstacle)),
        Gantry { obstacle } => format!("{part} · gantry may hit {}", name(obstacle)),
        Nozzle { obstacle } => format!("{part} · nozzle may go through {}", name(obstacle)),
    }
}

impl Slicer {
    pub(super) fn warning_card(&self, r: &Report, cx: &mut Context<Self>) -> Div {
        let warnings = &r.machine.validation.warnings;
        let count = warnings.len();
        let index = self.warning_index.min(count - 1);
        let w = &warnings[index];
        let object = w.object;
        let movement = w.first_move.filter(|&i| i < self.playback.count);
        let layer = w
            .first_move
            .map(|i| r.machine.print.moves[i].layer.0)
            .or_else(|| w.first_layer.map(|l| l.0));
        let inspection = match w.kind {
            slicer::WarningKind::UnslicedShell
            | slicer::WarningKind::UnbalancedShell
            | slicer::WarningKind::InvalidSurface => Selection::Shells,
            _ if w.first_layer.is_some() => Selection::Islands,
            _ => Selection::Geometry(Feature::Contours),
        };
        let target = match (movement, layer) {
            (Some(i), Some(l)) => format!("Layer {} · move {}", l + 1, group_thousands(i + 1)),
            (_, Some(l)) => format!("Layer {}", l + 1),
            _ if inspection == Selection::Shells => "Mesh surface".into(),
            _ => "Object bounds".into(),
        };
        let row = div()
            .flex()
            .gap_1()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .text_color(rgb(WARN))
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("Warning {} / {count}", index + 1)),
            )
            .when(count > 1, |d| {
                d.child(step_button("previous-warning", "‹", true).on_click(cx.listener(
                    move |s, _, _, cx| {
                        s.warning_index = (index + count - 1) % count;
                        cx.notify();
                    },
                )))
                .child(
                    step_button("next-warning", "›", true).on_click(cx.listener(move |s, _, _, cx| {
                        s.warning_index = (index + 1) % count;
                        cx.notify();
                    })),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgba(WARN, 0.1))
            .child(row)
            .child(warning_text(r, w))
            .when(w.occurrences > 1, |d| {
                d.child(hint(format!("{} occurrences", group_thousands(w.occurrences))))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(hint(target))
                    .child(
                        small_button(
                            "show-warning",
                            if movement.is_some() {
                                "Show move"
                            } else {
                                "Show object"
                            },
                        )
                        .text_color(rgb(TEXT))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(i) = movement {
                                s.playback.show_travel = true;
                                s.show_move(i, cx);
                            } else {
                                s.graph_object = Some(object);
                                s.pipeline_open = true;
                                s.inspection = Some(inspection);
                                s.set_top_layer(layer.unwrap_or_default(), cx);
                                s.changed(cx);
                            }
                            s.summary_scroll.set_offset(Default::default());
                        })),
                    ),
            )
    }
}
