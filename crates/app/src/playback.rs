//! Navigation is entirely local to a published preview generation.
use crate::{Slicer, widgets::*};
use gpui::{Bounds, Context, Div, MouseButton, Pixels, canvas, div, prelude::*, px, relative, rgb};
use slicer::{Fill, MoveKind, Planning, Seam, Sequence, Travel};

pub(super) struct Playback {
    pub current: Option<usize>,
    pub show_travel: bool,
    pub dragging: bool,
    pub count: usize,
    bounds: Bounds<Pixels>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            current: None,
            count: 0,
            show_travel: true,
            dragging: false,
            bounds: Bounds::default(),
        }
    }
}

impl Playback {
    pub fn reset(&mut self, count: usize) {
        self.count = count;
        self.current = None;
        self.dragging = false;
    }
}

impl Slicer {
    pub(super) fn render_planning(&self, cx: &mut Context<Self>) -> Div {
        let options = self.options.planning;
        let option = |id, title, value: Planning| {
            scope_pill(id, title, value == options).on_click(cx.listener(move |s, _, _, cx| {
                if s.options.planning != value {
                    s.options.planning = value;
                    s.plate_changed(cx);
                }
            }))
        };
        let row = || {
            div()
                .flex()
                .gap_1()
                .text_xs()
                .rounded_full()
                .bg(rgb(FIELD_BG))
                .p(px(3.))
        };
        settings_group("Print planning")
            .child("Print sequence")
            .child(
                row()
                    .child(option(
                        "by-layer",
                        "By layer",
                        Planning {
                            sequence: Sequence::ByLayer,
                            ..options
                        },
                    ))
                    .child(option(
                        "by-object",
                        "By object",
                        Planning {
                            sequence: Sequence::ByObject,
                            ..options
                        },
                    )),
            )
            .when(options.sequence == Sequence::ByObject, |d| {
                d.child(hint("Preview only. Toolhead clearance is unchecked.").text_color(rgb(WARN)))
            })
            .child(div().mt_2().child("Wall seam"))
            .child(
                row()
                    .child(option(
                        "rear",
                        "Rear",
                        Planning {
                            seam: Seam::Rear,
                            ..options
                        },
                    ))
                    .child(option(
                        "front",
                        "Front",
                        Planning {
                            seam: Seam::Front,
                            ..options
                        },
                    )),
            )
            .child(div().mt_2().child("Travel"))
            .child(
                row()
                    .child(option(
                        "direct",
                        "Direct",
                        Planning {
                            travel: Travel::Direct,
                            ..options
                        },
                    ))
                    .child(option(
                        "lift",
                        "Lift 0.4 mm",
                        Planning {
                            travel: Travel::Lift,
                            ..options
                        },
                    )),
            )
            .child(hint("Step through the result with Moves in Preview."))
    }

    pub(super) fn show_move(&mut self, requested: usize, cx: &mut Context<Self>) {
        let Some(last) = self.playback.count.checked_sub(1) else {
            return;
        };
        let index = requested.min(last);
        let Some(report) = self.slices.result.as_ref() else {
            return;
        };
        let m = &report.run.value.moves[index];
        self.top_layer = m.layer.0;
        self.graph_object = Some(m.object);
        self.playback.current = Some(index);
        self.inspection = None;
        self.changed(cx);
    }

    pub(super) fn step_move(&mut self, steps: isize, cx: &mut Context<Self>) {
        let index = self
            .playback
            .current
            .unwrap_or_default()
            .saturating_add_signed(steps);
        self.show_move(index, cx);
    }

    pub(super) fn scrub(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let b = self.playback.bounds;
        let t = (f32::from(x - b.origin.x) / f32::from(b.size.width).max(1.)).clamp(0., 1.);
        self.show_move(
            (t * self.playback.count.saturating_sub(1) as f32).round() as usize,
            cx,
        );
    }

    pub(super) fn render_playback(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let report = self.slices.result.as_ref().unwrap();
        let count = self.playback.count;
        let active = self.playback.current.is_some();
        let index = self.playback.current.unwrap_or(0);
        let travel = self.playback.show_travel;
        let progress = index as f32 / count.saturating_sub(1).max(1) as f32;
        let weak = cx.weak_entity();
        let track = div()
            .id("move-track")
            .flex_1()
            .min_w(px(48.))
            .h(px(26.))
            .flex()
            .items_center()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &gpui::MouseDownEvent, _, cx| {
                    s.playback.dragging = true;
                    s.scrub(e.position.x, cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(rgb(0x53535d))
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                let _ = weak.update(cx, |s, _| s.playback.bounds = bounds);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(div().w(relative(progress)).h_full().bg(rgb(ACCENT)))
                    .child(
                        div()
                            .absolute()
                            .left(relative(progress))
                            .ml(px(-6.))
                            .top(px(-4.))
                            .size(px(12.))
                            .rounded_full()
                            .bg(rgb(0xffffff))
                            .border_2()
                            .border_color(rgb(ACCENT)),
                    ),
            );
        let m = &report.run.value.moves[index];
        let kind = match m.kind {
            MoveKind::Travel => "Travel",
            MoveKind::Line(Fill::Bottom) => "Bottom skin",
            MoveKind::Line(Fill::Top) => "Top skin",
            MoveKind::Line(Fill::Sparse) => "Infill",
            MoveKind::Wall { depth: 0 } => "Outer wall",
            MoveKind::Wall { .. } => "Inner wall",
        };
        let name = &report
            .plan
            .branches
            .iter()
            .find(|b| b.id == m.object)
            .unwrap()
            .name;
        div()
            .absolute()
            .left_3()
            .right_3()
            .bottom(px(32.))
            .rounded_lg()
            .border_1()
            .border_color(rgb(PANEL_BORDER))
            .bg(rgba(PANEL_BG, 0.96))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .text_xs()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .p(px(2.))
                    .bg(rgb(FIELD_BG))
                    .rounded_full()
                    .child(
                        scope_pill("show-layers", "Layers", !active)
                            .on_click(cx.listener(|s, _, _, cx| s.set_top_layer(s.top_layer, cx))),
                    )
                    .child(scope_pill("show-moves", "Moves", active).on_click(cx.listener(
                        |s, _, _, cx| {
                            if s.playback.current.is_none() {
                                s.show_move(0, cx);
                            }
                        },
                    ))),
            )
            .when(!active, |d| {
                d.child(hint(format!(
                    "{} moves · {} travels",
                    group_thousands(count),
                    group_thousands(report.run.value.travels)
                )))
            })
            .when(active, |d| {
                d.child(
                    step_button("prev-move", "−", index > 0)
                        .on_click(cx.listener(|s, _, _, cx| s.step_move(-1, cx))),
                )
                .child(track)
                .child(
                    step_button("next-move", "+", index + 1 < count)
                        .on_click(cx.listener(|s, _, _, cx| s.step_move(1, cx))),
                )
                .child(format!(
                    "{} / {}",
                    group_thousands(index + 1),
                    group_thousands(count)
                ))
                .child(div().text_color(rgb(0xffed63)).child(kind))
                .when(f32::from(self.viewport_bounds.size.width) > 760., |d| {
                    d.child(
                        div()
                            .max_w(px(160.))
                            .text_ellipsis()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(name.clone()),
                    )
                })
                .child(
                    small_button("show-travel", if travel { "● Travel on" } else { "○ Travel off" })
                        .text_color(rgb(if travel { 0xff83bc } else { TEXT_DIM }))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.playback.show_travel = !s.playback.show_travel;
                            s.changed(cx);
                        })),
                )
            })
    }
}
