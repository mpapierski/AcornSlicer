//! Warnings of a plan: what is wrong, and where to see it.
use super::graph::Selection;
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, div, prelude::*, rgb};
use slicer::{Report, Warning, WarningKind};
use viewport::Feature;

/// The first ones are those with which the print would fail. Notes come after them.
fn sorted(r: &Report) -> Vec<&Warning> {
    sort(&r.machine.validation.warnings)
}

fn sort(warnings: &[Warning]) -> Vec<&Warning> {
    let mut all: Vec<_> = warnings.iter().collect();
    all.sort_by_key(|warning| warning.kind.permits_export());
    all
}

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

/// What is wrong, and what that means.
pub(super) fn explain(r: &Report, warning: &Warning) -> (String, String) {
    use WarningKind::*;
    let name = |id| {
        let object = r.plan.branches.iter().find(|b| b.id == id);
        object.map_or("Object", |b| b.name.as_str())
    };
    let refused = |why: &str| {
        format!(
            "{why} Bambu Studio refuses such a plate. Move the objects apart, or print them by layer."
        )
    };
    let (what, meaning) = match warning.kind {
        ObjectOutside(axis) => (
            format!("larger than the printer in {axis:?}, or outside of it"),
            "Move it, or make it smaller.".into(),
        ),
        ExtrusionOutside(axis) => (format!("lines beyond the range of the printer in {axis:?}"), String::new()),
        TravelOutside(axis) => (
            format!("a way between lines goes beyond the range of the printer in {axis:?}"),
            String::new(),
        ),
        OutsidePrintableArea => ("lines outside of the printable area".into(), String::new()),
        ExcludedArea => (
            "on an area of the bed that has to stay free".into(),
            "The view shows such areas in red.".into(),
        ),
        OutsideToolReach => (
            "lines where the active tool cannot go".into(),
            "The view shows its reach in amber.".into(),
        ),
        ParkOutside => (
            "too high for the lift at the end".into(),
            "The nozzle has to go up after the print. Make the object or Park lift lower.".into(),
        ),
        InvalidSurface => (
            "the mesh has no surface, or broken faces".into(),
            "Parts of it can be missing in the print. Repair the model.".into(),
        ),
        UnbalancedShell => (
            "the mesh is not closed".into(),
            "Parts of it can be missing in the print. Repair the model.".into(),
        ),
        UnslicedShell => (
            "a part of the mesh lies between two layers".into(),
            "It is too thin for the layer height, and is not printed.".into(),
        ),
        MissingIsland => (
            "a region without a path".into(),
            "It is not printed. Most often it is too narrow for a line.".into(),
        ),
        DetachedIsland => (
            "paths begin in the air".into(),
            "Nothing is below them, and there are no supports yet.".into(),
        ),
        Cantilever => {
            let limit = f64::from(slicer::SupportSettings::default().max_cantilever_um) / 1000.;
            (
                "lines go too far over air".into(),
                format!("More than {limit} mm from what holds them, and there are no supports yet."),
            )
        }
        UnsupportedBridge => (
            "the end of a bridge has nothing below it".into(),
            "Bambu Studio prints such lines, too. Look whether they can hold.".into(),
        ),
        Toolhead { obstacle } => (
            format!("the head or the nozzle would hit {}", name(obstacle)),
            refused("The head needs room around a finished object."),
        ),
        Gantry { obstacle } => (
            format!("{} is in the way of the rods or the lid", name(obstacle)),
            refused("It is finished, and too high for them."),
        ),
        Nozzle { obstacle } => (
            format!("the nozzle goes through {}", name(obstacle)),
            "Its way may cross the finished object. Bambu Studio does not look at such ways.".into(),
        ),
    };
    (format!("{} · {what}", name(warning.object)), meaning)
}

/// The reason of a check against a file, if it is a warning, in the words of its card.
pub(crate) fn in_words(r: &Report, reason: &str) -> String {
    let first = sorted(r).into_iter().find(|warning| !warning.kind.permits_export());
    match first.filter(|_| reason.starts_with("Geometry warning")) {
        Some(warning) => explain(r, warning).0,
        None => reason.to_owned(),
    }
}

impl Slicer {
    pub(super) fn warning_card(&self, r: &Report, cx: &mut Context<Self>) -> Div {
        let warnings = sorted(r);
        let count = warnings.len();
        let index = self.warning_index.min(count - 1);
        let w = warnings[index];
        let note = w.kind.permits_export();
        let (text, meaning) = explain(r, w);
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
            .when(!meaning.is_empty(), |d| d.child(hint(meaning)))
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
        let (text, meaning) = explain(&r, warning);
        assert_eq!(text, "first copy · the head or the nozzle would hit first");
        assert!(meaning.contains("Bambu Studio refuses such a plate"), "{meaning}");
        assert!(any(&r) && !has_room(&r));
        let refused = format!("Geometry warning {:?} (count 1)", warning.kind);
        assert_eq!(in_words(&r, &refused), text);
        assert_eq!(in_words(&r, "Incomplete contours"), "Incomplete contours");
        for (kind, text, hint) in [
            (WarningKind::Gantry { obstacle: a }, "first copy · first is in the way of the rods or the lid", "refuses"),
            (WarningKind::Nozzle { obstacle: a }, "first copy · the nozzle goes through first", "does not look"),
        ] {
            let told = explain(&r, &Warning { kind, ..warning.clone() });
            assert_eq!(told.0, text);
            assert!(told.1.contains(hint), "{}", told.1);
        }
    }

    /// Notes do not hide a warning that is later on the list.
    #[test]
    fn warnings_come_before_notes() {
        let object = Plate::default().add("plate", Mesh::cuboid([0.; 3], [10., 10., 2.])).unwrap();
        let kinds = [WarningKind::UnsupportedBridge, WarningKind::Cantilever, WarningKind::DetachedIsland];
        let all = kinds.map(|kind| Warning { kind, object, first_move: None, first_layer: None, occurrences: 1 });
        let sorted: Vec<_> = sort(&all).iter().map(|warning| warning.kind).collect();
        assert_eq!(sorted, [1, 2, 0].map(|i| kinds[i]));
    }
}
