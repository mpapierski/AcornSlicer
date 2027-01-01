//! A virtualized view of the published print job. Playback owns the move
//! cursor. A filament line selects its following XYZ move in the viewport.
use crate::{Slicer, widgets::*};
use gpui::{
    Context, FontWeight, ListHorizontalSizingBehavior, ScrollStrategy, UniformListScrollHandle, div,
    prelude::*, px, rgb, uniform_list,
};
use slicer::{
    Gcode, GcodeStyle,
    replay::{Mode, State, Step},
};

#[derive(Default)]
pub(crate) struct CodeInspector {
    pub open: bool,
    scroll: UniformListScrollHandle,
    filament: bool,
    // Source-only lines (including procedures) have no playback cursor.
    raw: Option<usize>,
    issue: Option<usize>,
    // Preserve the exact clicked line when one event emits several commands.
    event: Option<(usize, Option<usize>)>,
}

impl CodeInspector {
    fn line(&self, code: &Gcode, current: Option<usize>) -> Option<usize> {
        if self.raw.is_some() {
            return self.raw;
        }
        if let Some((_, line)) = self.event {
            return line;
        }
        let index = current?;
        let motion = code.line_for_move(index)?;
        // Lines with an acceleration or a speed can follow the one with the filament.
        let mut own = (0..motion).rev().take_while(|&line| code.move_for_line(line) == Some(index));
        let filament = own.find(|&line| code.line(line).is_some_and(|s| s.starts_with("G1 E")));
        filament.filter(|_| self.filament).or(Some(motion))
    }

    pub fn follow(&mut self, code: &Gcode, index: usize, filament: bool) {
        self.clear_event();
        self.filament = filament;
        if self.open
            && let Some(line) = self.line(code, Some(index))
        {
            self.scroll.scroll_to_item(line, ScrollStrategy::Center);
        }
    }

    fn select_event(&mut self, index: usize, line: Option<usize>) {
        self.filament = false;
        self.clear_event();
        self.event = Some((index, line));
        if let Some(line) = line {
            self.scroll.scroll_to_item(line, ScrollStrategy::Center);
        }
    }

    pub fn clear_event(&mut self) {
        self.event = None;
        self.raw = None;
        self.issue = None;
    }

    pub fn refresh(
        &mut self,
        previous: Option<&slicer::Report>,
        report: &slicer::Report,
        current: Option<usize>,
    ) {
        // A dialect switch may change both the header length and the number
        // of lines emitted for one event. Carry the event, never a raw index.
        if self.open
            && current.is_none()
            && let Some((index, line)) = self.event
            && let Some(old) = previous
            && old.job.fingerprint() == report.job.fingerprint()
        {
            let offset = line
                .zip(old.gcode.line_for_event(index))
                .map_or(0, |(at, start)| at.saturating_sub(start));
            let code = &report.gcode;
            let selected = code.line_for_event(index).map(|start| {
                if code.event_for_line(start + offset) == Some(index) {
                    start + offset
                } else {
                    start
                }
            });
            if selected.is_none() && report.plan.composition.is_some() {
                self.publish(code, None);
                return;
            }
            self.select_event(index, selected);
            return;
        }
        self.publish(&report.gcode, current);
    }

    fn publish(&mut self, code: &Gcode, current: Option<usize>) {
        self.clear_event();
        if let Some(i) = current {
            // Derive the new line from the move. A retraction edit may
            // have inserted or removed any number of preceding lines.
            let keep_filament = self.line(code, current) != code.line_for_move(i);
            self.follow(code, i, keep_filament);
        } else {
            self.filament = false;
            self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
        }
    }
}

fn number(v: Option<f64>, decimals: usize) -> String {
    v.map_or_else(|| "?".into(), |v| format!("{v:.decimals$}"))
}

fn state_row(label: &'static str, state: State) -> gpui::Div {
    let [x, y, z] = state.xyz.map(|v| number(v, 3));
    let mode = |m| if m == Mode::Absolute { "abs" } else { "rel" };
    let tool = state.tool.map_or_else(|| "?".into(), |t| t.to_string());
    let fans = state
        .fans
        .map(|v| v.map_or_else(|| "?".into(), |p| p.to_string()))
        .join("/");
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(div().child(format!("{label}  X{x} Y{y} Z{z}  E{}", number(state.e, 6))))
        .child(div().text_color(rgb(TEXT_DIM)).child(format!(
            "XYZ {} · E {} · {} · F{} · T{tool}",
            mode(state.xyz_mode),
            mode(state.extrusion_mode()),
            if state.millimetres { "mm" } else { "in" },
            number(state.feed, 2)
        )))
        .child(div().text_color(rgb(TEXT_DIM)).child(format!(
            "Nozzle {}° · Bed {}° · Fans {fans}",
            number(state.nozzle, 0),
            number(state.bed, 0)
        )))
}

fn replay_state(step: Step) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .py_1()
        .bg(rgb(FIELD_BG))
        .rounded_md()
        .font_family("Menlo")
        .text_size(px(11.))
        .line_height(px(14.))
        .child(state_row("Before", step.before))
        .child(state_row("After ", step.after))
        .child(div().text_color(rgb(0x8bcaff)).child(format!(
            "Distance {} mm · ΔE {} mm",
            number(step.distance, 3),
            number(step.delta_e, 6)
        )))
        .when_some(step.after.controller.print, |row, a| {
            row.child(div().child(format!("Print acceleration {a} mm/s²")))
        })
        .when_some(step.after.controller.travel, |row, a| {
            row.child(div().child(format!("Travel acceleration {a} mm/s²")))
        })
}

impl Slicer {
    fn inspect_line(&mut self, line: usize, issue: Option<usize>, cx: &mut Context<Self>) {
        self.playback.current = None;
        self.code_inspector.clear_event();
        self.code_inspector.raw = Some(line);
        self.code_inspector.issue = issue;
        self.code_inspector
            .scroll
            .scroll_to_item(line, ScrollStrategy::Center);
        self.changed(cx);
    }

    pub(super) fn open_gcode(&mut self, cx: &mut Context<Self>) {
        let Some(r) = &self.slices.result else { return };
        self.code_inspector.open = true;
        self.code_inspector.publish(&r.gcode, self.playback.current);
        self.inspection = None;
        self.changed(cx);
    }

    fn inspect_event(&mut self, index: usize, line: Option<usize>, cx: &mut Context<Self>) {
        let Some(r) = &self.slices.result else {
            return;
        };
        let Some(event) = r.job.events.get(index) else {
            return;
        };
        self.code_inspector
            .select_event(index, line.or_else(|| r.gcode.line_for_event(index)));
        self.playback.current = None;
        let at = if event.phase == slicer::JobPhase::Shutdown {
            event.before_move.saturating_sub(1)
        } else {
            event.before_move
        };
        if let Some(m) = r
            .machine
            .print
            .moves
            .get(at)
            .filter(|m| m.layer.0 < self.layer_count())
        {
            self.top_layer = m.layer.0;
            self.graph_object = Some(m.object);
        }
        self.changed(cx);
    }

    pub(crate) fn render_gcode(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let r = self.slices.result.as_ref().unwrap();
        let code = &r.gcode;
        let active = self.code_inspector.line(code, self.playback.current);
        let style_button = |id, label, style| {
            scope_pill(id, label, self.options.planning.gcode == style)
                .px_2()
                .on_click(cx.listener(move |s, _, _, cx| {
                    if s.options.planning.gcode != style {
                        s.options.planning.gcode = style;
                        s.plate_changed(cx);
                    }
                }))
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                small_button("back-to-slices", "‹ Slices")
                    .text_color(rgb(ACCENT_HOVER))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.code_inspector.open = false;
                        s.changed(cx);
                    })),
            )
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("G-code"))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .rounded_full()
                    .p(px(2.))
                    .bg(rgb(FIELD_BG))
                    .child(style_button("plain-gcode", "Plain", GcodeStyle::Plain))
                    .child(style_button(
                        "annotated-gcode",
                        "Annotated",
                        GcodeStyle::Annotated,
                    )),
            );
        let top = if f32::from(self.viewport_bounds.size.width) < 1090. {
            78.
        } else {
            12.
        };
        let mut panel = div()
            .id("gcode-panel")
            .absolute()
            .top(px(top))
            .left_3()
            .w(px(width))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .text_xs()
            .rounded_lg()
            .border_1()
            .border_color(rgb(PANEL_BORDER))
            .bg(rgba(PANEL_BG, 0.97))
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(header)
            .child(
                hint(if r.plan.composition.is_some() {
                    "Inspection only · X1 Carbon · select a line to inspect it".into()
                } else {
                    format!(
                        "Inspection only · {:?} · generic startup and shutdown",
                        r.plan.planning.job.firmware.dialect
                    )
                })
                .text_color(rgb(WARN)),
            );
        if r.truncated || r.open_contours > 0 || !r.machine.validation.warnings.is_empty() {
            panel =
                panel.child(hint("Check Slices for geometry or machine warnings.").text_color(rgb(WARN)));
        }
        if !self.slices_current() {
            panel = panel.child(
                hint(if self.slices.running.is_some() {
                    "Updating · showing previous G-code"
                } else {
                    "Out of date · see Slices for details"
                })
                .text_color(rgb(WARN)),
            );
        }
        let events = &r.job.events;
        let kept = r
            .plan
            .composition
            .as_ref()
            .map(|plan| &r.run.output(&plan.compose).unwrap().retained_events);
        let count = kept.map_or(events.len(), Vec::len);
        let event_id = |ordinal: usize| kept.map_or(ordinal, |ids| ids[ordinal]);
        let selected = self.code_inspector.event.and_then(|(i, _)| match kept {
            Some(ids) => ids.binary_search(&i).ok(),
            None => Some(i),
        });
        if count > 0 {
            let boundary = self.playback.current.map_or(0, |m| match kept {
                Some(ids) => ids.partition_point(|&i| events[i].before_move <= m),
                None => events.partition_point(|e| e.before_move <= m),
            });
            let previous = event_id((selected.unwrap_or(boundary) + count - 1) % count);
            let next = event_id(selected.map_or(boundary, |i| i + 1) % count);
            let label = selected.map_or_else(
                || format!("{count} machine events"),
                |i| {
                    let event = events[event_id(i)];
                    format!("{} / {count} · {:?}", i + 1, event.phase)
                },
            );
            panel = panel.child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        small_button("prior-event", "‹ Event")
                            .on_click(cx.listener(move |s, _, _, cx| s.inspect_event(previous, None, cx))),
                    )
                    .child(label)
                    .child(
                        small_button("next-event", "Event ›")
                            .on_click(cx.listener(move |s, _, _, cx| s.inspect_event(next, None, cx))),
                    ),
            );
            if let Some(i) = selected {
                panel = panel.child(
                    div()
                        .text_color(rgb(0x8bcaff))
                        .child(events[event_id(i)].action.description()),
                );
            } else if let Some(i) = self.playback.current.and_then(|m| r.cooling.index_at(m)) {
                let t = r.thermal[i];
                panel = panel.child(hint(format!(
                    "Nozzle {} °C · bed {} °C · fan {}%",
                    t.nozzle_c, t.bed_c, r.cooling.controls[i].fan_percent
                )));
            }
        }
        if !code.diagnostics.is_empty() {
            return panel.children(
                code.diagnostics
                    .iter()
                    .map(|message| hint(format!("G-code blocked · {message}")).text_color(rgb(WARN))),
            );
        }
        if code.line_count() == 0 {
            return panel.child(hint("No path commands on this plate."));
        }
        let mut extra = 0.;
        if let Some(checks) = r.checks() {
            let count = checks.issues.len();
            let current = self.code_inspector.issue.filter(|&i| i < count);
            let mut controls = div().flex().items_center().justify_between().child(format!(
                "{} errors · {} unknown effects",
                checks.errors(),
                checks.unknowns()
            ));
            if count > 0 {
                let prev = current.map_or(count - 1, |i| (i + count - 1) % count);
                let next = current.map_or(0, |i| (i + 1) % count);
                let jump = |id, label, index: usize| {
                    let line = checks.issues[index].line;
                    small_button(id, label)
                        .on_click(cx.listener(move |s, _, _, cx| s.inspect_line(line, Some(index), cx)))
                };
                controls =
                    controls.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(jump("prev-check", "‹", prev))
                            .child(current.map_or_else(
                                || format!("{count} issues"),
                                |i| format!("{} / {count}", i + 1),
                            ))
                            .child(jump("next-check", "›", next)),
                    );
            }
            panel = panel.child(controls);
            extra += 32.;
            let issue = current
                .map(|i| &checks.issues[i])
                .or_else(|| checks.issues.iter().find(|i| Some(i.line) == active));
            if let Some(issue) = issue {
                panel = panel.child(
                    hint(format!(
                        "{} ×{} · first at L{}",
                        issue.message,
                        issue.count,
                        issue.line + 1
                    ))
                    .text_color(rgb(WARN)),
                );
                extra += 36.;
            }
            if issue.is_none()
                && let Some(instruction) = active.and_then(|i| r.instruction(i))
            {
                let message = match instruction {
                    slicer::replay::Instruction::Unknown(_) => {
                        Some("Firmware effects unknown · state carried forward")
                    }
                    slicer::replay::Instruction::Invalid(_) => {
                        Some("Malformed instruction · state carried forward")
                    }
                    _ => None,
                };
                if let Some(message) = message {
                    panel = panel.child(hint(message).text_color(rgb(WARN)));
                    extra += 26.;
                }
            }
            if let Some(update) = active
                .and_then(|line| code.progress_for_line(line))
                .and_then(|i| r.x1c_progress()?.get(i))
            {
                panel = panel.child(hint(format!(
                    "Model progress · {}% · {} min remaining",
                    update.percent, update.remaining_minutes
                )));
                extra += 26.;
            }
            if let Some(step) = active.and_then(|i| r.line_state(i)) {
                panel = panel.child(replay_state(step));
                extra += if step.after.controller.print.is_some() {
                    150.
                } else {
                    132.
                };
            } else {
                panel = panel.child(hint(
                    "Select a line for before and after state. Firmware branches are unverified.",
                ));
                extra += 36.;
            }
        }
        let status = match (active, self.playback.current) {
            (Some(line), Some(i)) => format!(
                "Line {} · move {} · layer {}",
                group_thousands(line + 1),
                group_thousands(i + 1),
                self.top_layer + 1
            ),
            (Some(line), None) if self.code_inspector.raw.is_some() => {
                format!("Line {}", group_thousands(line + 1))
            }
            (Some(line), None) => format!("Line {} · machine event", group_thousands(line + 1)),
            _ if self.playback.count == 0 => "Move playback unavailable".into(),
            _ => "Select a command to show its move".into(),
        };
        let range = format!("{} lines", group_thousands(code.line_count()));
        let rows = uniform_list(
            "gcode-lines",
            code.line_count(),
            cx.processor(move |s, visible: std::ops::Range<usize>, _, cx| {
                let report = s.slices.result.as_ref().unwrap();
                let code = &report.gcode;
                visible
                    .map(|line| {
                        let text = code.line(line).unwrap();
                        let selected = active == Some(line);
                        let movement = code.move_for_line(line).filter(|_| !text.starts_with("M204 "));
                        let procedure = code.procedure_for_line(line).is_some();
                        let filament = movement.is_some_and(|i| code.line_for_move(i) != Some(line));
                        let color = if selected {
                            0xffed63
                        } else if procedure {
                            0x89ecb4
                        } else if text.starts_with(';') {
                            TEXT_DIM
                        } else if filament {
                            0xff98c3
                        } else if movement.is_none() {
                            0x8bcaff
                        } else {
                            TEXT
                        };
                        let row = div()
                            .id(("gcode-row", line))
                            .h(px(21.))
                            .px_2()
                            .flex()
                            .items_center()
                            .font_family("Menlo")
                            .text_size(px(11.))
                            .whitespace_nowrap()
                            .text_color(rgb(color))
                            .when(selected, |d| d.bg(rgba(0xffed63, 0.13)))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(60.))
                                    .text_right()
                                    .pr_2()
                                    .text_color(rgb(TEXT_DIM))
                                    .child((line + 1).to_string()),
                            )
                            .child(div().flex_none().child(text.to_owned()));
                        row.when(
                            code.event_for_line(line).is_none()
                                && movement.is_none_or(|i| i >= s.playback.count),
                            |d| {
                                d.cursor_pointer().hover(|d| d.bg(rgb(0x30443e))).on_click(
                                    cx.listener(move |s, _, _, cx| s.inspect_line(line, None, cx)),
                                )
                            },
                        )
                        .when_some(code.event_for_line(line), |d, i| {
                            d.cursor_pointer()
                                .when(!selected, |d| d.hover(|d| d.bg(rgb(0x343a42))))
                                .on_click(
                                    cx.listener(move |s, _, _, cx| s.inspect_event(i, Some(line), cx)),
                                )
                        })
                        .when_some(
                            movement.filter(|&i| i < s.playback.count),
                            |d, i| {
                                let travel = report.machine.print.moves[i].kind == slicer::MoveKind::Travel;
                                d.cursor_pointer()
                                    .when(!selected, |d| d.hover(|d| d.bg(rgb(0x343a42))))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.playback.show_travel |= travel;
                                        s.select_step(i, filament, cx);
                                    }))
                            },
                        )
                    })
                    .collect()
            }),
        )
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .with_width_from_item(code.widest_line())
        .track_scroll(&self.code_inspector.scroll)
        .size_full();
        let height = (f32::from(self.viewport_bounds.size.height) - top - 294. - extra).clamp(96., 512.);
        panel
            .child(
                div()
                    .overflow_hidden()
                    .bg(rgb(FIELD_BG))
                    .rounded_md()
                    .h(px(height))
                    .child(rows),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(status)
                    .when_some(
                        active.filter(|&i| code.procedure_for_line(i).is_some()),
                        |d, line| {
                            d.child(
                                small_button("gcode-source", "Template source ›")
                                    .text_color(rgb(ACCENT_HOVER))
                                    .on_click(
                                        cx.listener(move |s, _, _, cx| s.inspect_procedure_line(line, cx)),
                                    ),
                            )
                        },
                    )
                    .child(hint(range)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn cursor_tracks_filament_lines_and_falls_back_to_the_same_move_after_edits() {
        let engine = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        plate
            .add("sample", mesh::Mesh::cuboid([0.; 3], [12., 12., 2.]))
            .unwrap();
        let run = |options| {
            let plan = engine.plan_with(
                &plate,
                Default::default(),
                Default::default(),
                &Default::default(),
                options,
            );
            engine.slice(plan, &AtomicBool::new(false)).unwrap()
        };
        let mut options = slicer::Planning::default();
        // A wipe would pull the filament back while it moves.
        options.wipe.enabled = false;
        let initial = run(options);
        let mut inspector = CodeInspector {
            open: true,
            ..Default::default()
        };
        let off = initial
            .job
            .events
            .iter()
            .position(|event| event.action == slicer::JobAction::HeatersOff)
            .unwrap();
        let second = initial.gcode.line_for_event(off).unwrap() + 1;
        inspector.select_event(off, Some(second));
        assert_eq!(inspector.line(&initial.gcode, None), Some(second));
        assert_eq!(initial.gcode.event_for_line(second), Some(off));
        assert_eq!(initial.gcode.move_for_line(second), None);
        let mut dialect = options;
        dialect.job.firmware.dialect = slicer::Dialect::Klipper;
        let klipper = run(dialect);
        inspector.refresh(Some(&initial), &klipper, None);
        let selected = inspector.line(&klipper.gcode, None).unwrap();
        assert_eq!(klipper.gcode.line(selected), Some("TURN_OFF_HEATERS"));
        dialect.job.firmware.dialect = slicer::Dialect::Unsupported;
        let blocked = run(dialect);
        inspector.refresh(Some(&klipper), &blocked, None);
        assert_eq!(inspector.event, Some((off, None)));
        inspector.refresh(Some(&blocked), &initial, None);
        assert_eq!(inspector.line(&initial.gcode, None), Some(second - 1));
        dialect.job.lifecycle.park_lift_um = 0;
        inspector.refresh(Some(&initial), &run(dialect), None);
        assert!(inspector.event.is_none());
        for event in initial.machine.retraction.iter().take(2) {
            let i = event.before_move;
            let xyz = initial.gcode.line_for_move(i).unwrap();
            inspector.follow(&initial.gcode, i, true);
            let line = inspector.line(&initial.gcode, Some(i)).unwrap();
            let text = if event.delta_nm < 0 { "G1 E-.8 F1800" } else { "G1 E.8 F1800" };
            assert_eq!(initial.gcode.line(line), Some(text));
            assert!(line < xyz);
            inspector.follow(&initial.gcode, i, false);
            assert_eq!(inspector.line(&initial.gcode, Some(i)), Some(xyz));
            assert_eq!(inspector.line(&initial.gcode, None), None);
        }
        let current = initial.machine.retraction[1].before_move;
        inspector.follow(&initial.gcode, current, true);
        options.gcode = GcodeStyle::Annotated;
        let annotated = run(options);
        inspector.publish(&annotated.gcode, Some(current));
        let active = inspector.line(&annotated.gcode, Some(current)).unwrap();
        assert!(annotated.gcode.line(active).unwrap().ends_with("; prime"));
        options.machine.retraction.distance_um = 0;
        let disabled = run(options);
        inspector.publish(&disabled.gcode, Some(current));
        assert_eq!(
            inspector.line(&disabled.gcode, Some(current)),
            disabled.gcode.line_for_move(current)
        );
        assert!(!inspector.filament);
        inspector.publish(&initial.gcode, None);
        assert_eq!(inspector.line(&initial.gcode, None), None);
    }
}
