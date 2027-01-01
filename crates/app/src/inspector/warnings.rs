//! Warnings of a plan: what is wrong, and where to see it.
use super::graph::Selection;
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, div, prelude::*, rgb};
use slicer::{Report, Warning, WarningKind};
use viewport::Feature;

/// Whether there is more than notes.
pub(super) fn any(r: &Report) -> bool {
    r.machine.validation.warnings.iter().any(|warning| !warning.kind.permits_export())
}

/// Whether objects that are printed one after another are far enough from each other.
pub(super) fn has_room(r: &Report) -> bool {
    use WarningKind::{Gantry, Toolhead};
    let hit = |warning: &Warning| matches!(warning.kind, Toolhead { .. } | Gantry { .. });
    r.plan.planning.sequence == slicer::Sequence::ByObject
        && r.plan.branches.len() > 1
        && !r.machine.validation.warnings.iter().any(hit)
}

impl Slicer {
    pub(super) fn warning_card(&self, r: &Report, cx: &mut Context<Self>) -> Div {
        let warnings = r.machine.validation.ranked();
        let count = warnings.len();
        let index = self.warning_index.min(count - 1);
        let w = warnings[index];
        let note = w.kind.permits_export();
        let (text, meaning) = r.words(w);
        let object = w.object;
        let movement = w.first_move.filter(|&i| i < self.playback.count);
        let layer = w
            .first_move
            .map(|i| r.machine.print.moves[i].layer.0)
            .or_else(|| w.first_layer.map(|l| l.0));
        let inspection = match w.kind {
            WarningKind::UnslicedShell | WarningKind::UnbalancedShell | WarningKind::InvalidSurface => {
                Selection::Shells
            }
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
                    .when(!note, |d| d.text_color(rgb(WARN)))
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("{} {} / {count}", if note { "Note" } else { "Warning" }, index + 1)),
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
            .bg(if note { rgba(FIELD_BG, 1.) } else { rgba(WARN, 0.1) })
            .child(row)
            .child(text)
            .child(hint(meaning))
            .when(!note && r.plan.export.is_some(), |d| d.child(hint("There is no file with this.")))
            .when(w.occurrences > 1, |d| {
                d.child(hint(format!("{} times", group_thousands(w.occurrences))))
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

#[cfg(test)]
mod tests {
    use super::*;
    use mesh::{Mesh, Plate};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn warnings_identify_both_objects() {
        let engine = slicer::Slicer::default();
        let mut plate = Plate::default();
        // Less than the nozzle needs between objects that are lower than it is long.
        plate.spacing = 3.;
        let a = plate.add("first", Mesh::cuboid([0.; 3], [10., 10., 2.])).unwrap();
        let b = plate.duplicate(a).unwrap();
        let options = slicer::Planning {
            sequence: slicer::Sequence::ByObject,
            ..Default::default()
        };
        let plan = engine.plan_with(
            &plate,
            Default::default(),
            Default::default(),
            &Default::default(),
            options,
        );
        let r = engine.slice(plan, &AtomicBool::new(false)).unwrap();
        let [warning] = &r.machine.validation.warnings[..] else {
            panic!("{:?}", r.machine.validation.warnings);
        };
        // The places of the objects are the reason, and not a move.
        assert_eq!((warning.object, warning.first_move), (b, None));
        let (text, meaning) = r.words(warning);
        assert_eq!(text, "first copy · the head or the nozzle would hit first");
        assert!(meaning.contains("Bambu Studio refuses such a plate"), "{meaning}");
        assert!(any(&r) && !has_room(&r));
        for (kind, text, hint) in [
            (WarningKind::Gantry { obstacle: a }, "first copy · first is in the way of the rods or the lid", "refuses"),
            (WarningKind::Nozzle { obstacle: a }, "first copy · the nozzle goes through first", "does not look"),
        ] {
            let told = r.words(&slicer::Warning { kind, ..warning.clone() });
            assert_eq!(told.0, text);
            assert!(told.1.contains(hint), "{}", told.1);
        }
    }
}
