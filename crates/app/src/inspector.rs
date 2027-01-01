//! Compact view of the executed plan. Switching outputs or scrolling through layers only changes
//! the draw selection, never the evaluation.
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, div, prelude::*, rgb};
use slicer::LayerId;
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

impl Slicer {
    pub(super) fn render_slice_stats(&self, cx: &mut Context<Self>) -> Div {
        let mut panel = div().p_3().flex().flex_col().gap_1p5().text_xs();
        let running = self.slices.running.is_some();
        let error = self.slices.error.as_ref();
        panel = panel.child(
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
        if self.slices_current() && !running && r.x1c_viewer_tags().is_some() {
            panel = panel.child(self.export_panel(r, cx));
        }
        for issue in &r.gcode.diagnostics {
            panel = panel.child(hint(format!("G-code blocked · {issue}")).text_color(rgb(WARN)));
        }
        if let Some(checks) = r.checks().filter(|c| c.checked_commands > 0 || c.errors() > 0) {
            panel = panel.child(
                hint(format!(
                    "Replay · {} moves · {} errors · {} unknown",
                    group_thousands(checks.checked_moves),
                    checks.errors(),
                    checks.unknowns()
                ))
                .when(checks.errors() + checks.unknowns() > 0, |d| {
                    d.text_color(rgb(WARN))
                }),
            );
        }
        let warnings = &r.machine.validation.warnings;
        if !warnings.is_empty() && self.inspection != Some(Selection::Validation) {
            panel = panel.child(self.warning_card(r, cx));
        } else if warnings.is_empty()
            && r.plan.planning.sequence == slicer::Sequence::ByObject
            && r.plan.branches.len() > 1
        {
            panel = panel.child(hint("By object · Bambu Studio's rule finds room for the head"));
        }
        if self.playback.count == 0 && !r.machine.print.moves.is_empty() {
            panel = panel.child(
                hint("Move playback and metric colors unavailable for this preview").text_color(rgb(WARN)),
            );
        }
        if r.truncated {
            panel = panel.child(hint("Over the 200,000 layer limit").text_color(rgb(WARN)));
        }
        if r.open_contours > 0 {
            panel = panel
                .child(hint(format!("{} open contours excluded", r.open_contours)).text_color(rgb(WARN)));
        }
        let estimate = &r.run.value;
        panel = panel
            .child(prop_row(
                "Estimated print time",
                // Studio's estimate reads the listing, and a blocked one is empty.
                if r.x1c_time().is_some() && !r.gcode.diagnostics.is_empty() {
                    "No listing".into()
                } else {
                    duration(estimate.seconds())
                },
            ))
            .child(prop_row(
                "Filament",
                format!(
                    "{:.1} mm · {:.2} cm³",
                    estimate.filament_mm,
                    estimate.volume_mm3 / 1000.
                ),
            ))
            .child(div().h_px().bg(rgb(PANEL_BORDER)));
        let run = self
            .playback
            .current
            .and_then(|m| r.cooling.index_at(m))
            .or_else(|| run_of(r, self.graph_object, LayerId(self.top_layer)));
        if let Some(i) = run {
            let target = r.thermal[i];
            let layer = &r.cooling.controls[i];
            panel = panel
                .child(prop_row(
                    "Nozzle / bed",
                    format!("{} / {} °C", target.nozzle_c, target.bed_c),
                ))
                .child(prop_row(
                    "Fan / layer time",
                    format!(
                        "{}% · {:.2} s",
                        layer.fan_percent,
                        r.layer_times[i].duration_ms as f64 / 1000.
                    ),
                ))
                .when_some(layer.auxiliary_percent, |d, pct| {
                    d.child(prop_row("Auxiliary fan", format!("{pct}%")))
                })
                .when(layer.shortfall_ms > 0, |d| {
                    d.child(prop_row(
                        "Below cooling target",
                        format!("{:.3} s", layer.shortfall_ms as f64 / 1000.),
                    ))
                })
                .child(div().h_px().bg(rgb(PANEL_BORDER)));
        }
        if let Some(i) = self.playback.current {
            let m = r.machine.kinematics.moves[i];
            panel = panel
                .child(prop_row(
                    "Entry → peak → exit",
                    format!(
                        "{:.1} → {:.1} → {:.1} mm/s",
                        m.entry_mm_s, m.peak_mm_s, m.exit_mm_s
                    ),
                ))
                .child(prop_row(
                    "Acceleration limit",
                    format!("{:.1} mm/s²", r.machine.limits[i].acceleration_mm_s2),
                ))
                .child(div().h_px().bg(rgb(PANEL_BORDER)));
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
            panel = panel.child(
                div()
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .text_color(rgb(0x50dea4))
                            .child(format!("● {} top lines", group_thousands(l.top_skin))),
                    )
                    .child(
                        div()
                            .text_color(rgb(0xc392ff))
                            .child(format!("● {} bottom lines", group_thousands(l.bottom_skin))),
                    ),
            );
            if l.gap_paths > 0 || l.thin_walls > 0 {
                panel = panel.child(prop_row(
                    "Gap paths / thin walls",
                    format!(
                        "{} / {}",
                        group_thousands(l.gap_paths),
                        group_thousands(l.thin_walls)
                    ),
                ));
            }
            if l.solid_paths > 0 {
                panel = panel.child(prop_row(
                    "Internal solid paths",
                    group_thousands(l.solid_paths),
                ));
            } else if l.walls == 0
                && l.gap_paths == 0
                && l.thin_walls == 0
                && l.infill == 0
                && l.top_skin == 0
                && l.bottom_skin == 0
            {
                panel = panel.child(hint("No paths on this layer").text_color(rgb(WARN)));
            }
        }
        let (mut ran, mut cached, mut joined) = (0, 0, 0);
        for stats in r.run.stage_stats() {
            ran += stats.computed;
            cached += stats.reused;
            joined += stats.joined;
        }
        let counts = div()
            .flex()
            .gap_2()
            .child(div().text_color(rgb(0xffbd70)).child(format!("{ran} ran")))
            .child(div().text_color(rgb(0x65d79c)).child(format!("{cached} cached")))
            .child(div().text_color(rgb(0x91bcff)).child(format!("{joined} joined")));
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
                    .child(counts)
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
                .child(prop_row(
                    "Total gap paths",
                    group_thousands(r.layers.iter().map(|l| l.gap_paths).sum()),
                ))
                .child(prop_row(
                    "Total thin walls",
                    group_thousands(r.layers.iter().map(|l| l.thin_walls).sum()),
                ))
                .child(prop_row(
                    "Total top lines",
                    group_thousands(r.layers.iter().map(|l| l.top_skin).sum()),
                ))
                .child(prop_row(
                    "Total bottom lines",
                    group_thousands(r.layers.iter().map(|l| l.bottom_skin).sum()),
                ))
                .child(prop_row(
                    "Internal solid paths",
                    group_thousands(r.layers.iter().map(|l| l.solid_paths).sum()),
                ))
                .child(prop_row("Total infill lines", group_thousands(infill)));
        }
        let Some((index, b)) = r
            .plan
            .branches
            .iter()
            .enumerate()
            .find(|(_, b)| Some(b.id) == self.graph_object)
        else {
            return panel;
        };
        let count = r.plan.branches.len();
        let objects = div()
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
            });
        panel = panel.child(objects).child(self.graph(r, b, cx));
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
        if key == Selection::Validation && !warnings.is_empty() {
            panel = panel.child(self.warning_card(r, cx));
        }
        let Some((job, profile)) = &self.slices.profiles else { return panel };
        let sources = sources::setting_sources(key, b, layer, job, profile, r);
        panel.children(sources.into_iter().map(hint))
    }
}

#[cfg(test)]
mod tests {
    use super::outputs::{Output, feature};
    use super::sources::setting_sources;
    use super::warnings::warning_text;
    use super::*;
    use mesh::{Mesh, Plate, SliceSettings};
    use slicer::{Branch, Density, Fingerprint, Report, Strength};
    use std::{collections::HashMap, sync::atomic::AtomicBool};
    use viewport::Feature;

    /// What a feature was in the preview before, and why it is another one now.
    fn compared(
        history: &Previous,
        r: &Report,
        b: &Branch,
        f: Feature,
        layer: usize,
    ) -> (Option<Fingerprint>, Option<String>) {
        let told = history.compare(r, b, Output::Feature(b, f), LayerId(layer)).unwrap();
        (told.before, told.reason)
    }

    fn digest(r: &Report, b: &Branch, f: Feature, layer: usize) -> Option<Fingerprint> {
        feature(r, b, f, LayerId(layer)).map(|(digest, _)| digest)
    }

    #[test]
    fn footprint_tells_of_changes_that_the_view_is_too_coarse_for() {
        let engine = slicer::Slicer::default();
        let mut options = slicer::Planning {
            slice_closing_radius_um: 49,
            elephant_foot_um: 100,
            ..Default::default()
        };
        options.wall_resolution.max_deviation_um = 12;
        let preview = |left| {
            let mut plate = Plate::default();
            plate
                .add("box", Mesh::cuboid([left, 0., 0.], [20., 20., 2.]))
                .unwrap();
            let plan = engine.plan_with(
                &plate,
                SliceSettings::default(),
                Strength::default(),
                &HashMap::new(),
                options,
            );
            engine.slice(plan, &AtomicBool::new(false)).unwrap()
        };
        let before = preview(0.);
        let after = preview(0.00045);
        let history = Previous::capture(Some(&before), &after);
        let b = &after.plan.branches[0];
        for layer in [0, 1] {
            let (previous, why) = compared(&history, &after, b, Feature::Footprint, layer);
            // No setting is another one, but the mesh, which Contours cuts.
            assert_eq!(why.as_deref(), Some("Contours"));
            assert_ne!(previous, digest(&after, b, Feature::Footprint, layer));
        }
        let shown = |r: &Report| r.run.layer_output(&r.plan.branches[0].footprint, LayerId(1)).unwrap().fingerprint();
        assert_eq!(shown(&before), shown(&after));
        // Only the first layer has a run.
        let ran = |layer| b.footprint_stage.address(Some(LayerId(layer)));
        assert!([0, 1].map(|layer| after.run.events.contains_key(&ran(layer))) == [true, false]);
    }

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
        assert_eq!(warning_text(&r, warning), "first copy · toolhead may hit first");
        for (kind, text) in [
            (slicer::WarningKind::Gantry { obstacle: a }, "first copy · gantry may hit first"),
            (slicer::WarningKind::Nozzle { obstacle: a }, "first copy · nozzle may go through first"),
        ] {
            assert_eq!(warning_text(&r, &slicer::Warning { kind, ..warning.clone() }), text);
        }
    }

    #[test]
    fn inspector_tracks_width_changes_and_object_precedence_with_the_published_job() {
        let engine = slicer::Slicer::default();
        let mut plate = Plate::default();
        let id = plate.add("first", Mesh::cuboid([0.; 3], [10., 10., 2.])).unwrap();
        let registry = profiles::Registry::native();
        let mut job = registry.initial_job();
        let overrides = HashMap::from([(
            id,
            slicer::Overrides {
                walls: Some(3),
                ..Default::default()
            },
        )]);
        let build = |resolved: &profiles::Resolved| {
            let o = resolved.options;
            let plan = engine.plan_with(&plate, o.slice, o.strength, &overrides, o.planning);
            engine.slice(plan, &AtomicBool::new(false)).unwrap()
        };
        let before = registry.resolve(&job).unwrap();
        let prior = build(&before);
        let mut edit = before.options;
        edit.planning.widths.outer_um = 420;
        job.overrides.capture(profiles::OptionKey::OuterWidth, &edit);
        edit.planning.seam_gap_um = 90;
        job.overrides.capture(profiles::OptionKey::SeamGap, &edit);
        let after = registry.resolve(&job).unwrap();
        let report = build(&after);
        let history = Previous::capture(Some(&prior), &report);
        let b = &report.plan.branches[0];
        let (_, why) = compared(&history, &report, b, Feature::Walls, 2);
        assert_eq!(why.as_deref(), Some("Wall seam gap, Outer wall width"));
        let walls = b.studio_stages.iter().position(|stage| stage.name == "Classic walls").unwrap();
        let sources = |card| setting_sources(card, b, LayerId(2), &job, &after, &report);
        let process = &job.process.name;
        let labels = sources(Selection::Studio(walls));
        for line in [
            "Wall loops 3 · Object override".to_owned(),
            "Outer wall width 0.420 mm · Job override".to_owned(),
            format!("Inner wall width 0.450 mm · {process}"),
        ] {
            assert!(labels.contains(&line), "{labels:?}");
        }
        let order = sources(Selection::StudioOrder);
        for line in [
            "Wall seam gap (0 = closed) 0.090 mm · Job override".to_owned(),
            format!("Loop direction counterclockwise · {process}"),
        ] {
            assert!(order.contains(&line), "{order:?}");
        }
    }

    #[test]
    fn inspector_compares_the_same_object_and_layer_across_plans() {
        let engine = slicer::Slicer::default();
        let mut plate = Plate::default();
        let first = plate.add("first", Mesh::cuboid([0.; 3], [40., 20., 2.])).unwrap();
        plate
            .add("second", Mesh::cuboid([0.; 3], [20., 20., 2.]))
            .unwrap();
        let preview = |plate: &Plate, strength| {
            let plan = engine.plan(plate, SliceSettings::default(), strength, &HashMap::new());
            engine.slice(plan, &AtomicBool::new(false)).unwrap()
        };
        let before = preview(&plate, Strength::default());
        plate.set_visible(first, false);
        let after = preview(
            &plate,
            Strength {
                density: Density::new(30).unwrap(),
                ..Strength::default()
            },
        );
        let history = Previous::capture(Some(&before), &after);
        let b = &after.plan.branches[0];
        assert_eq!(b.id, before.plan.branches[1].id);
        for layer in [4, 5] {
            let (prior, reason) = compared(&history, &after, b, Feature::Infill, layer);
            // The other object is gone, and a brim could have been around both.
            assert_eq!(reason.as_deref(), Some("Sparse infill, Brims"));
            assert_eq!(prior, digest(&before, &before.plan.branches[1], Feature::Infill, layer));
            assert_ne!(prior, digest(&after, b, Feature::Infill, layer));
            // The same stage makes the walls. It ran again, and they stayed the same.
            let (prior, reason) = compared(&history, &after, b, Feature::Walls, layer);
            assert_eq!(reason.as_deref(), Some("Sparse infill, Brims"));
            assert_eq!(prior, digest(&after, b, Feature::Walls, layer));
            let (prior, reason) = compared(&history, &after, b, Feature::Regions, layer);
            assert_eq!((prior, reason), (digest(&after, b, Feature::Regions, layer), None));
        }
        assert_eq!(compared(&history, &after, b, Feature::Infill, 10).0, None);
        let before = preview(&plate, Strength::default());
        let deeper = preview(
            &plate,
            Strength {
                top_layers: 4,
                ..Strength::default()
            },
        );
        let history = Previous::capture(Some(&before), &deeper);
        let b = &deeper.plan.branches[0];
        let reasons = |f| -> Vec<_> {
            let changed = |layer| {
                let (prior, reason) = compared(&history, &deeper, b, f, layer);
                (digest(&deeper, b, f, layer) != prior).then_some((layer, reason.unwrap_or_default()))
            };
            (0..10).filter_map(changed).collect()
        };
        for f in [Feature::TopMask, Feature::BottomMask, Feature::TopArea, Feature::TopSkin] {
            assert_eq!(reasons(f), [], "{f:?}");
        }
        // The bridge below the tops and the area of the infill begin one layer deeper.
        for f in [Feature::SparseArea, Feature::Infill] {
            assert_eq!(reasons(f), [5, 6].map(|i| (i, "Top layers".to_owned())), "{f:?}");
        }
    }
}
