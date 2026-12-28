//! Navigation is entirely local to a published preview generation.
use crate::{Slicer, widgets::*};
use gpui::{Bounds, Context, Div, MouseButton, Pixels, canvas, div, prelude::*, px, relative, rgb};
use slicer::{BeadShape, Fill, MoveKind, Planning, Routing, Seam, Sequence, Travel};
use viewport::ColorMode;

pub(super) struct Playback {
    pub current: Option<usize>,
    pub color: ColorMode,
    pub show_travel: bool,
    pub dragging: bool,
    pub count: usize,
    bounds: Bounds<Pixels>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            current: None,
            color: ColorMode::Feature,
            count: 0,
            show_travel: true,
            dragging: false,
            bounds: Bounds::default(),
        }
    }
}

impl Playback {
    /// Machine-only edits keep the selected move. New geometry, or a
    /// preview that no longer fits, must release the old scrub position.
    pub fn publish(&mut self, count: usize, same_moves: bool) {
        self.count = count;
        self.current = self.current.filter(|&i| same_moves && i < count);
        self.dragging &= self.current.is_some();
    }
}

impl Slicer {
    pub(super) fn render_planning(&self, cx: &mut Context<Self>) -> Div {
        let options = self.options.planning;
        let option = |id, title, value: Planning| {
            scope_pill(id, title, value == options).on_click(cx.listener(move |s, _, _, cx| {
                if s.options.planning != value {
                    if value.hop.strategy != s.options.planning.hop.strategy {
                        let mut job = s.profiles.job.clone();
                        job.overrides.hop_strategy = (value.hop.strategy
                            != s.profiles.resolved.inherited.planning.hop.strategy)
                            .then_some(value.hop.strategy);
                        s.set_job(Ok(job), cx);
                    } else if value.wipe.enabled != s.options.planning.wipe.enabled {
                        let mut job = s.profiles.job.clone();
                        job.overrides.wipe = (value.wipe.enabled
                            != s.profiles.resolved.inherited.planning.wipe.enabled)
                            .then_some(value.wipe.enabled);
                        s.set_job(Ok(job), cx);
                    } else if value.reduce_infill_retraction != s.options.planning.reduce_infill_retraction
                    {
                        let mut job = s.profiles.job.clone();
                        job.overrides.reduce_infill_retraction = (value.reduce_infill_retraction
                            != s.profiles.resolved.inherited.planning.reduce_infill_retraction)
                            .then_some(value.reduce_infill_retraction);
                        s.set_job(Ok(job), cx);
                    } else if value.machine.retraction.on_layer_change
                        != s.options.planning.machine.retraction.on_layer_change
                    {
                        let mut job = s.profiles.job.clone();
                        let enabled = value.machine.retraction.on_layer_change;
                        job.overrides.retract_on_layer_change = (enabled
                            != s.profiles
                                .resolved
                                .inherited
                                .planning
                                .machine
                                .retraction
                                .on_layer_change)
                            .then_some(enabled);
                        s.set_job(Ok(job), cx);
                    } else if value.bridges.enabled != s.options.planning.bridges.enabled {
                        let mut job = s.profiles.job.clone();
                        job.overrides.bridges = (value.bridges.enabled
                            != s.profiles.resolved.inherited.planning.bridges.enabled)
                            .then_some(value.bridges.enabled);
                        s.set_job(Ok(job), cx);
                    } else if value.bead_shape != s.options.planning.bead_shape {
                        let mut job = s.profiles.job.clone();
                        job.overrides.bead_shape = (value.bead_shape
                            != s.profiles.resolved.inherited.planning.bead_shape)
                            .then_some(value.bead_shape);
                        s.set_job(Ok(job), cx);
                    } else if value.seam_placement_away_from_overhangs
                        != s.options.planning.seam_placement_away_from_overhangs
                    {
                        let mut job = s.profiles.job.clone();
                        let enabled = value.seam_placement_away_from_overhangs;
                        let inherited = s.profiles.resolved.inherited.planning;
                        job.overrides.seam_placement_away_from_overhangs =
                            (enabled != inherited.seam_placement_away_from_overhangs).then_some(enabled);
                        s.set_job(Ok(job), cx);
                    } else if value.seam != s.options.planning.seam {
                        let mut job = s.profiles.job.clone();
                        job.overrides.seam = (value.seam != s.profiles.resolved.inherited.planning.seam)
                            .then_some(value.seam);
                        s.set_job(Ok(job), cx);
                    } else if value.routing != s.options.planning.routing {
                        let mut job = s.profiles.job.clone();
                        job.overrides.routing = (value.routing
                            != s.profiles.resolved.inherited.planning.routing)
                            .then_some(value.routing);
                        s.set_job(Ok(job), cx);
                    } else {
                        s.options.planning = value;
                        s.plate_changed(cx);
                    }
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
                d.child(
                    hint("Preview checks approximate toolhead and gantry clearance.").text_color(rgb(WARN)),
                )
            })
            .child(div().mt_2().child("Bead shape"))
            .child(
                row()
                    .child(option(
                        "rounded-bead",
                        "Rounded",
                        Planning {
                            bead_shape: BeadShape::Rounded,
                            ..options
                        },
                    ))
                    .child(option(
                        "rectangular-bead",
                        "Rectangular",
                        Planning {
                            bead_shape: BeadShape::Rectangular,
                            ..options
                        },
                    )),
            )
            .child(div().mt_2().child("Reduce infill retraction"))
            .child(
                row().children([("reduce-on", "On", true), ("reduce-off", "Off", false)].map(
                    |(id, label, reduce_infill_retraction)| {
                        option(
                            id,
                            label,
                            Planning {
                                reduce_infill_retraction,
                                ..options
                            },
                        )
                    },
                )),
            )
            .child(div().mt_2().child("Retract on layer change"))
            .child(row().children(
                [("layer-retract", "On", true), ("layer-threshold", "Off", false)].map(
                    |(id, label, enabled)| {
                        let mut value = options;
                        value.machine.retraction.on_layer_change = enabled;
                        option(id, label, value)
                    },
                ),
            ))
            .child(div().mt_2().child("Bridge detection"))
            .child(
                row().children([("bridge-on", "On", true), ("bridge-off", "Off", false)].map(
                    |(id, label, enabled)| {
                        let mut value = options;
                        value.bridges.enabled = enabled;
                        option(id, label, value)
                    },
                )),
            )
            .child(div().mt_2().child("Wall seam"))
            .child(
                row()
                    .child(option(
                        "aligned",
                        "Aligned",
                        Planning {
                            seam: Seam::Aligned,
                            ..options
                        },
                    ))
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
            .when(options.seam == Seam::Aligned, |panel| {
                panel
                    .child(div().mt_2().child("Avoid seams near overhangs"))
                    .child(row().children(
                        [("local-seam", "Off", false), ("avoid-overhangs", "On", true)]
                            .map(|(id, title, enabled)| {
                                option(id, title, Planning {
                                    seam_placement_away_from_overhangs: enabled,
                                    ..options
                                })
                            }),
                    ))
            })
            .child(div().mt_2().child("Path order"))
            .child(
                row()
                    .child(option(
                        "scanlines",
                        "Scanlines",
                        Planning {
                            routing: Routing::Scanlines,
                            ..options
                        },
                    ))
                    .child(option(
                        "shorter",
                        "Shorter travel",
                        Planning {
                            routing: Routing::Shorter,
                            ..options
                        },
                    ))
                    .child(option(
                        "studio-order",
                        "Studio",
                        Planning {
                            routing: Routing::Studio,
                            ..options
                        },
                    )),
            )
            .child(div().mt_2().child("Travel"))
            .child(
                row()
                    .child(option(
                        "direct",
                        "Profile",
                        Planning {
                            travel: Travel::Direct,
                            ..options
                        },
                    ))
                    .child(option(
                        "lift",
                        "Always lift 0.4 mm",
                        Planning {
                            travel: Travel::Lift,
                            ..options
                        },
                    )),
            )
            .when(options.travel == Travel::Direct, |panel| {
                use slicer::HopStrategy::*;
                let strategies = [
                    ("auto-hop", "Auto", Auto),
                    ("slope-hop", "Slope", Slope),
                    ("spiral-hop", "Spiral", Spiral),
                    ("normal-hop", "Normal", Normal),
                ];
                let modes = strategies.map(|(id, label, strategy)| {
                    let mut value = options;
                    value.hop.strategy = strategy;
                    option(id, label, value).px_1p5()
                });
                let wipe = [("wipe-on", "On", true), ("wipe-off", "Off", false)];
                let help = if options.hop.height_um == 0 {
                    "Set a positive Z-hop height to enable lifts."
                } else {
                    "Auto uses a spiral near overhangs and at layer changes."
                };
                panel
                    .child(div().mt_2().child("Lift on retraction"))
                    .child(row().flex_wrap().children(modes))
                    .child(hint(help))
                    .child(div().mt_2().child("Wipe while retracting"))
                    .child(row().children(wipe.map(|(id, label, enabled)| {
                        let mut value = options;
                        value.wipe.enabled = enabled;
                        option(id, label, value)
                    })))
            })
            .when(options.travel == Travel::Lift, |panel| {
                panel.child(hint("Fixed lift overrides profile lifts and disables wiping."))
            })
            .child(hint("Step through the result with Moves in Preview."))
    }

    pub(super) fn show_move(&mut self, requested: usize, cx: &mut Context<Self>) {
        self.select_step(requested, false, cx);
    }

    pub(super) fn select_step(&mut self, requested: usize, filament: bool, cx: &mut Context<Self>) {
        let Some(last) = self.playback.count.checked_sub(1) else {
            return;
        };
        let index = requested.min(last);
        let Some(report) = self.slices.result.as_ref() else {
            return;
        };
        let m = &report.machine.print.moves[index];
        self.top_layer = m.layer.0;
        self.graph_object = Some(m.object);
        self.playback.current = Some(index);
        self.code_inspector.follow(&report.gcode, index, filament);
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

    pub(super) fn render_colors(&self, cx: &mut Context<Self>) -> Div {
        use ColorMode::*;
        let report = self.slices.result.as_ref().unwrap();
        let estimate = &report.run.value;
        let inspecting = matches!(self.inspection, Some(crate::inspector::Selection::Geometry(_)))
            || self.wanted_picture().is_some();
        let mode = if inspecting { Feature } else { self.playback.color };
        let maximum = match mode {
            Feature => None,
            Speed | Requested => Some(speed_text(report.machine.kinematics.totals.requested_mm_s)),
            Flow => Some(format!("{:.2} mm³/s", estimate.peaks.flow_mm3_s)),
            Extrusion => Some(format!("{:.3} mm filament", estimate.peak_filament_mm)),
        };
        let mut pills = div().flex().p(px(2.)).rounded_full().bg(rgb(FIELD_BG));
        for (color, id, label) in [
            (Feature, "color-feature", "Feature"),
            (Requested, "color-requested", "Req. speed"),
            (Speed, "color-speed", "Avg. speed"),
            (Flow, "color-flow", "Avg. flow"),
            (Extrusion, "color-extrusion", "Extrusion"),
        ] {
            pills = pills.child(scope_pill(id, label, mode == color).px_2().on_click(cx.listener(
                move |s, _, _, cx| {
                    s.playback.color = color;
                    if inspecting {
                        s.inspection = None;
                    }
                    s.changed(cx);
                },
            )));
        }
        let compact = f32::from(self.viewport_bounds.size.width) < 990.;
        div()
            .absolute()
            .top_3()
            .right_3()
            .rounded_lg()
            .border_1()
            .border_color(rgb(PANEL_BORDER))
            .bg(rgba(PANEL_BG, 0.96))
            .flex()
            .items_center()
            .gap_2()
            .p_2()
            .text_xs()
            .when(compact, |d| d.flex_col().gap_1().py_1())
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(pills)
            .when_some(maximum, |d, maximum| {
                let ramp = [0x465ef0, 0x1dc5ee, 0x45de94, 0xffd94d, 0xff5942]
                    .into_iter()
                    .fold(div().flex().rounded_sm().overflow_hidden(), |bar, color| {
                        bar.child(div().bg(rgb(color)).w(px(14.)).h(px(9.)))
                    });
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child("0")
                        .child(ramp)
                        .child(maximum),
                )
            })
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
        let m = &report.machine.print.moves[index];
        let kind = match m.kind {
            MoveKind::Travel => "Travel",
            MoveKind::Line(Fill::InternalBridge) => "Internal bridge",
            MoveKind::Line(Fill::Bridge) => "External bridge",
            MoveKind::Line(Fill::Bottom) => "Bottom skin",
            MoveKind::Line(Fill::Top) => "Top skin",
            MoveKind::Line(Fill::Solid) => "Internal solid infill",
            MoveKind::Line(Fill::VerticalShell) => "Vertical shell",
            MoveKind::Line(Fill::FloatingShell) => "Floating shell · bridge speed",
            MoveKind::Line(Fill::Brim) => "Brim",
            MoveKind::Line(Fill::Gap) => "Gap infill",
            MoveKind::Line(Fill::ThinWall) => "Outer wall",
            MoveKind::Line(Fill::Sparse) => "Infill",
            MoveKind::OverhangWall { .. } => "Overhang wall",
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
                    group_thousands(report.machine.print.travels)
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
                        .text_color(rgb(if travel && self.playback.color == ColorMode::Feature {
                            0xff83bc
                        } else if travel {
                            TEXT
                        } else {
                            TEXT_DIM
                        }))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.playback.show_travel = !s.playback.show_travel;
                            s.changed(cx);
                        })),
                )
            })
    }
}

/// Whole speeds have no decimals.
pub(super) fn speed_text(mm_s: f64) -> String {
    format!("{} mm/s", (mm_s * 100.).round() / 100.)
}

pub(super) fn move_readout(machine: &slicer::MachinePlan, index: usize) -> String {
    let rate = machine.speed[index];
    let deposit = machine.extrusion.deposits[index];
    let motion = machine.kinematics.moves[index];
    let speed = if rate.actual_mm_s < rate.requested_mm_s {
        format!(
            "{} → {:.2} mm/s ({} limit)",
            (rate.requested_mm_s * 100.).round() / 100.,
            rate.actual_mm_s,
            if machine.retraction.wipe_at(index).is_some() {
                "wipe"
            } else {
                "flow"
            }
        )
    } else {
        speed_text(rate.requested_mm_s)
    };
    let nominal = rate.actual_mm_s.min(machine.limits[index].velocity_mm_s);
    let mut axis = String::new();
    if nominal < rate.actual_mm_s {
        axis = format!(" → {nominal:.2} mm/s (axis limit)");
    }
    if motion.feed_mm_s < nominal {
        axis.push_str(&format!(" → {:.2} mm/s (cooling)", motion.feed_mm_s));
    }
    let mut text = format!(
        "{speed}{axis}  ·  avg {:.2} mm/s  ·  {:.2} mm³/s  ·  {:.3} mm filament  ·  {:.3} mm³  ·  {:.1} ms",
        deposit.length_mm / motion.seconds,
        deposit.volume_mm3 / motion.seconds,
        machine.filament_mm(index),
        deposit.volume_mm3,
        motion.seconds * 1000.
    );
    if machine.retraction.wipe_at(index).is_some() {
        text = format!("Wipe · {text}");
    }
    if let Ok(i) = machine.retraction.binary_search_by_key(&index, |e| e.before_move) {
        let e = machine.retraction[i];
        let action = if e.delta_nm < 0 { "Retract" } else { "Prime" };
        text = format!(
            "{action} {:.2} mm first  ·  {text}",
            e.delta_nm.unsigned_abs() as f64 / 1e6
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn cursor_survives_machine_edits_but_never_refers_to_missing_moves() {
        let mut state = Playback {
            current: Some(5),
            color: ColorMode::Flow,
            dragging: true,
            ..Default::default()
        };
        state.publish(10, true);
        assert_eq!(state.current, Some(5));
        assert!(state.dragging);
        state.publish(0, true);
        assert_eq!(state.current, None);
        assert!(!state.dragging);
        state.current = Some(5);
        state.publish(10, false);
        assert_eq!(state.current, None);
        assert_eq!(state.color, ColorMode::Flow);
    }

    #[test]
    fn selected_move_shows_flow_caps_and_the_correct_filament_command() {
        let s = slicer::Slicer::default();
        let mut plate = mesh::Plate::default();
        plate
            .add("part", mesh::Mesh::cuboid([0.; 3], [15., 15., 2.]))
            .unwrap();
        let mut settings = Planning::default();
        settings.machine.speed.max_flow_milli = 3000;
        let plan = s.plan_with(
            &plate,
            Default::default(),
            Default::default(),
            &Default::default(),
            settings,
        );
        let report = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let m = &report.machine;
        let wall = move_readout(m, 0);
        assert!(wall.contains("45 → 33.33 mm/s (flow limit)"));
        assert!(wall.contains("avg "));
        assert!(wall.contains(&format!(
            "{:.2} mm³/s",
            m.extrusion.deposits[0].volume_mm3 / m.kinematics.moves[0].seconds
        )));
        let travel = move_readout(m, m.retraction[0].before_move);
        assert!(travel.starts_with("Retract 0.80 mm first"));
        assert!(travel.contains("0.000 mm filament"));
        let resume = move_readout(m, m.retraction[1].before_move);
        assert!(resume.starts_with("Prime 0.80 mm first"));
        settings.machine.extrusion.filament_diameter_nm *= 2;
        let plan = s.plan_with(
            &plate,
            Default::default(),
            Default::default(),
            &Default::default(),
            settings,
        );
        let wider = s.slice(plan, &AtomicBool::new(false)).unwrap();
        let adjusted = move_readout(&wider.machine, 0);
        assert!(adjusted.contains(&format!("{:.3} mm filament", m.filament_mm(0) / 4.)));
        assert_eq!(travel, move_readout(&wider.machine, m.retraction[0].before_move));
    }
}
