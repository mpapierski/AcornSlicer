//! Compact view of the executed FDM graph. Switching outputs or scrolling
//! through layers only changes the draw selection, never the evaluation.
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, div, prelude::*, px, rgb};
use slicer::{Action, Branch, Dependency, Direction, Event, Fingerprint, LayerId, Report};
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
/// Stage statistics cover all requested addresses. The selected layer's
/// action can be a cache hit even if another layer did the original work.
fn node(b: &Branch, f: Feature) -> &slicer::Node {
    match f {
        Feature::Contours => &b.cut.node,
        Feature::Regions => &b.regions.node,
        Feature::Walls | Feature::Interior => &b.perimeters.node,
        Feature::TopMask => &b.top_mask.node,
        Feature::BottomMask => &b.bottom_mask.node,
        Feature::TopArea | Feature::BottomArea | Feature::SparseArea => &b.fill_areas.node,
        Feature::TopSkin => &b.top_skin.node,
        Feature::BottomSkin => &b.bottom_skin.node,
        Feature::Infill => &b.infill.node,
    }
}

fn output(r: &Report, b: &Branch, f: Feature, id: LayerId) -> Option<(Fingerprint, usize)> {
    let run = &r.run;
    Some(match f {
        Feature::Contours => {
            let value = run.layer_output(&b.contours, id)?;
            (value.fingerprint(), value.len())
        }
        Feature::Walls => {
            let value = run.layer_output(&b.walls, id)?;
            (value.fingerprint(), value.loops.len())
        }
        Feature::TopSkin | Feature::BottomSkin | Feature::Infill => {
            let lines = match f {
                Feature::TopSkin => &b.top_skin,
                Feature::BottomSkin => &b.bottom_skin,
                _ => &b.infill,
            };
            let value = run.layer_output(lines, id)?;
            (value.fingerprint(), value.segments.len())
        }
        _ => {
            let value = run.layer_output(f.regions(b)?, id)?;
            (value.fingerprint(), value.len())
        }
    })
}

/// Keep only digests for comparison with the previous published preview.
/// Instance ID and layer index survive rebuilding a plan. Runtime node IDs do not.
#[derive(Default)]
pub(super) struct Previous(std::collections::HashMap<mesh::ObjectId, PriorBranch>);
struct PriorBranch {
    strength: slicer::Strength,
    cut_key: Fingerprint,
    layers: Vec<[Fingerprint; Feature::ALL.len()]>,
}
impl Previous {
    pub(super) fn capture(previous: Option<&Report>) -> Self {
        let Some(r) = previous else { return Self::default() };
        Self(
            r.plan
                .branches
                .iter()
                .map(|b| {
                    let n = r.run.output(&b.cut).unwrap().layers.len();
                    let layers = (0..n)
                        .map(|i| Feature::ALL.map(|f| output(r, b, f, LayerId(i)).unwrap().0))
                        .collect();
                    (
                        b.id,
                        PriorBranch {
                            strength: b.strength,
                            cut_key: r.event(&b.cut).unwrap().key,
                            layers,
                        },
                    )
                })
                .collect(),
        )
    }

    fn compare(
        &self,
        r: &Report,
        b: &Branch,
        f: Feature,
        id: LayerId,
    ) -> Option<(Fingerprint, &'static str)> {
        let old = self.0.get(&b.id)?;
        let hashes = old.layers.get(id.0)?;
        let changed = |input| output(r, b, input, id).unwrap().0 != hashes[input as usize];
        let reason = match f {
            Feature::Contours if old.cut_key != r.event(&b.cut)?.key => "Mesh or cut settings",
            Feature::Regions if changed(Feature::Contours) => "Contours",
            Feature::Walls | Feature::Interior
                if old.strength.walls != b.strength.walls && changed(Feature::Regions) =>
            {
                "Regions and walls"
            }
            Feature::Walls | Feature::Interior if old.strength.walls != b.strength.walls => "Wall count",
            Feature::Walls | Feature::Interior if changed(Feature::Regions) => "Regions",
            Feature::TopMask if old.strength.top_layers != b.strength.top_layers => "Top layers",
            Feature::BottomMask if old.strength.bottom_layers != b.strength.bottom_layers => {
                "Bottom layers"
            }
            Feature::TopMask | Feature::BottomMask => {
                let Dependency::Window(spec) = node(b, f).inputs[0].dependency else {
                    unreachable!()
                };
                let now = spec.inputs(id, r.run.output(&b.cut)?.layers.len());
                let prior = spec.inputs(id, old.layers.len());
                if now != prior
                    || now.into_iter().any(|i| {
                        let current = r.run.layer_output(&b.regions, LayerId(i)).unwrap();
                        current.fingerprint() != old.layers[i][Feature::Regions as usize]
                    })
                {
                    "Region window"
                } else {
                    "None"
                }
            }
            Feature::SparseArea | Feature::TopArea | Feature::BottomArea => {
                match (
                    changed(Feature::Interior),
                    changed(Feature::TopMask),
                    changed(Feature::BottomMask),
                ) {
                    (true, false, false) => "Fill area",
                    (true, _, _) => "Area and masks",
                    (false, true, true) => "Both masks",
                    (false, true, false) => "Top mask",
                    (false, false, true) => "Bottom mask",
                    _ => "None",
                }
            }
            Feature::TopSkin if changed(Feature::TopArea) => "Top area",
            Feature::BottomSkin if changed(Feature::BottomArea) => "Bottom area",
            Feature::Infill
                if old.strength.density != b.strength.density && changed(Feature::SparseArea) =>
            {
                "Area and density"
            }
            Feature::Infill if old.strength.density != b.strength.density => "Density",
            Feature::Infill if changed(Feature::SparseArea) => "Sparse area",
            _ => "None",
        };
        Some((hashes[f as usize], reason))
    }
}

fn tile_status(r: &Report, b: &Branch, f: Feature) -> (String, u32) {
    if f == Feature::Contours {
        let event = r.event(&b.cut).unwrap();
        return (timing(event), outcome(event).1);
    }
    if f == Feature::Interior {
        return ("Wall output".into(), TEXT_DIM);
    }
    if matches!(f, Feature::TopArea | Feature::BottomArea | Feature::SparseArea) {
        return ("Split output".into(), TEXT_DIM);
    }
    stage_status(r.run.stats(node(b, f)))
}

fn stage_status(stats: slicer::StageStats) -> (String, u32) {
    if stats.logical == 0 {
        return ("No layers".into(), TEXT_DIM);
    }
    if stats.computed > 0 {
        (format!("{}/{} ran", stats.computed, stats.logical), 0xffbd70)
    } else if stats.joined > 0 {
        (format!("{} joined", stats.joined), 0x91bcff)
    } else {
        (format!("{} cached", stats.reused), 0x65d79c)
    }
}

fn layer_range(inputs: std::ops::Range<usize>) -> String {
    match inputs.len() {
        0 => "Outside object".into(),
        1 => format!("Layer {}", inputs.end),
        _ => format!("Layers {}–{}", inputs.start + 1, inputs.end),
    }
}

fn detail(r: &Report, b: &Branch, f: Feature, layer: usize, previous: &Previous) -> Div {
    let id = LayerId(layer);
    let mut info = div()
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(FIELD_BG));
    let stage = node(b, f);
    let stats = r.run.stats(stage);
    let batch = f == Feature::Contours;
    let Some((hash, count)) = output(r, b, f, id) else {
        return info.child(hint("No object at this layer").text_color(rgb(WARN)));
    };
    let e = r
        .run
        .event(stage, (!batch).then_some(id))
        .expect("an evaluated layer has a producer");
    let units = match f {
        Feature::Infill | Feature::TopSkin | Feature::BottomSkin => "segment",
        Feature::Contours => "contour",
        _ => "loop",
    };
    let plural = if count == 1 { "" } else { "s" };
    let layer_count = r.run.output(&b.cut).unwrap().layers.len();
    let heading = if batch {
        format!("Batch · {layer_count} layers")
    } else {
        format!("{} · Layer {}", f.label(), layer + 1)
    };
    info = info
        .child(
            div()
                .flex()
                .justify_between()
                .child(div().font_weight(FontWeight::MEDIUM).child(heading))
                .child(div().text_color(rgb(outcome(e).1)).child(timing(e))),
        )
        .child(hint(e.node.settings.clone()))
        .child(prop_row("Geometry", format!("{count} {units}{plural}")));
    if !batch {
        info = info
            .child(prop_row(
                "Layers / unique keys",
                format!("{} / {}", stats.logical, stats.unique_keys),
            ))
            .child(hint(format!(
                "{} ran · {} cached · {} joined",
                stats.computed, stats.reused, stats.joined
            )));
    }
    info = info.child(div().h_px().bg(rgb(PANEL_BORDER)));
    match f {
        Feature::TopSkin | Feature::BottomSkin | Feature::Infill => {
            let source = match f {
                Feature::TopSkin => Feature::TopArea,
                Feature::BottomSkin => Feature::BottomArea,
                _ => Feature::SparseArea,
            };
            let area = output(r, b, source, id).unwrap().0;
            let direction = r.run.layer_output(&b.direction, id).unwrap();
            let angle = match **direction {
                Direction::Horizontal => "0° · X",
                Direction::Vertical => "90° · Y",
            };
            info = info
                .child(prop_row(source.label(), area.short()))
                .child(prop_row("Direction", angle));
        }
        Feature::TopMask | Feature::BottomMask => {
            let Dependency::Window(spec) = stage.inputs[0].dependency else {
                unreachable!()
            };
            let inputs = spec.inputs(id, layer_count);
            let missing = spec.offsets().count() - inputs.len();
            info = info
                .child(prop_row("Regions", layer_range(inputs)))
                .child(prop_row("Window input", e.input.short()));
            if missing > 0 {
                info = info.child(prop_row("Beyond object", format!("{missing} empty")));
            }
        }
        Feature::TopArea | Feature::BottomArea | Feature::SparseArea => {
            for source in [Feature::Interior, Feature::TopMask, Feature::BottomMask] {
                info = info.child(prop_row(
                    source.label(),
                    output(r, b, source, id).unwrap().0.short(),
                ));
            }
        }
        _ => {
            info = info.child(prop_row(
                "Input",
                format!("{} · {}", e.node.inputs[0].name, e.input.short()),
            ));
        }
    }
    let feeds = match f {
        Feature::Contours => "Regions",
        Feature::Regions => "Walls and skin masks",
        Feature::Interior | Feature::TopMask | Feature::BottomMask => "Split fill",
        Feature::TopArea => "Top skin",
        Feature::BottomArea => "Bottom skin",
        Feature::SparseArea => "Infill",
        Feature::Walls | Feature::Infill | Feature::TopSkin | Feature::BottomSkin => "Plate",
    };
    info = info
        .child(prop_row("Feeds", feeds))
        .child(prop_row(
            if batch { "Batch key" } else { "Computation" },
            e.key.short(),
        ))
        .child(prop_row("Layer output", hash.short()));
    if let Some((prior, reason)) = previous.compare(r, b, f, id) {
        let diff = if prior == hash { "Same" } else { "Changed" };
        info = info
            .child(prop_row("Previous output", format!("{diff} · {}", prior.short())))
            .child(prop_row("Changed inputs", reason));
    }
    if count == 0 {
        info = info.child(hint("No geometry at this layer").text_color(rgb(WARN)))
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
            if l.walls == 0 && l.infill == 0 && l.top_skin == 0 && l.bottom_skin == 0 {
                panel = panel.child(hint("No paths on this layer").text_color(rgb(WARN)));
            }
        }
        let (mut ran, mut cached, mut joined) = (0, 0, 0);
        for stats in r.run.stage_stats() {
            ran += stats.computed;
            cached += stats.reused;
            joined += stats.joined;
        }
        let counts = format!("{ran} ran · {cached} cached");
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
        if joined > 0 {
            panel = panel.child(prop_row("Joined in progress", joined.to_string()));
        }
        if !self.pipeline_open {
            let contours = r.layers.iter().map(|l| l.contours).sum();
            let walls = r.layers.iter().map(|l| l.walls).sum();
            let infill = r.layers.iter().map(|l| l.infill).sum();
            return panel
                .child(prop_row("Total layers", group_thousands(r.layers.len())))
                .child(prop_row("Total contours", group_thousands(contours)))
                .child(prop_row("Total wall loops", group_thousands(walls)))
                .child(prop_row(
                    "Total top lines",
                    group_thousands(r.layers.iter().map(|l| l.top_skin).sum()),
                ))
                .child(prop_row(
                    "Total bottom lines",
                    group_thousands(r.layers.iter().map(|l| l.bottom_skin).sum()),
                ))
                .child(prop_row("Total infill lines", group_thousands(infill)));
        }
        if !r.plan.branches.is_empty() {
            panel = panel.child(hint("Select a node to inspect one layer."));
        }
        for b in &r.plan.branches {
            let id = b.id;
            let height = r.run.output(&b.cut).unwrap().layers.len();
            let current = self.inspection.filter(|i| i.id == id);
            let tile = |feature: Feature| {
                let inspect = Inspection { id, feature };
                let active = self.inspection == Some(inspect);
                let title = match feature {
                    Feature::Walls if b.strength.walls == 1 => "1 wall".into(),
                    Feature::Walls => format!("{} walls", b.strength.walls),
                    Feature::Infill => format!("{}% infill", b.strength.density.percent()),
                    _ => feature.label().into(),
                };
                let (sub, color) = tile_status(r, b, feature);
                div()
                    .id(("pipeline-node", id.0 * Feature::ALL.len() as u64 + feature as u64))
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
                    .child(div().text_color(rgb(color)).text_xs().child(sub))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.inspection = (!active).then_some(inspect);
                        if !active && height > 0 && s.top_layer >= height {
                            s.set_top_layer(height - 1, cx)
                        }
                        s.changed(cx);
                    }))
            };
            let arrows = |left: &'static str, middle: &'static str, right: &'static str| {
                div()
                    .flex()
                    .h(px(15.))
                    .gap_1()
                    .text_color(rgb(TEXT_DIM))
                    .children([left, middle, right].map(|text| div().flex_1().text_center().child(text)))
            };
            let row = || div().flex().gap_1().items_center();
            let window = |feature, depth, side: &'static str| {
                let Dependency::Window(spec) = node(b, feature).inputs[0].dependency else {
                    unreachable!()
                };
                let layers = spec.inputs(LayerId(self.top_layer), height);
                div()
                    .flex_1()
                    .text_center()
                    .child(hint(format!("{depth} {side}")))
                    .child(hint(layer_range(layers)))
            };
            let (split, split_color) = stage_status(r.run.stats(&b.fill_areas.node));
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
                .child(
                    row()
                        .child(tile(Feature::Contours))
                        .child(hint("→"))
                        .child(tile(Feature::Regions)),
                )
                .child(arrows("↙", "↙", "↓"))
                .child(
                    row()
                        .child(tile(Feature::Walls))
                        .child(tile(Feature::TopMask))
                        .child(tile(Feature::BottomMask)),
                )
                .child(arrows("↓", "", ""))
                .child(
                    row()
                        .child(tile(Feature::Interior))
                        .child(window(Feature::TopMask, b.strength.top_layers, "above"))
                        .child(window(Feature::BottomMask, b.strength.bottom_layers, "below")),
                )
                .child(arrows("↘", "↓", "↙"))
                .child(
                    div()
                        .flex()
                        .justify_center()
                        .gap_2()
                        .rounded_md()
                        .bg(rgb(FIELD_BG))
                        .py_0p5()
                        .child("Split fill")
                        .child(div().text_color(rgb(split_color)).child(split)),
                )
                .child(arrows("↙", "↓", "↘"))
                .child(
                    row()
                        .child(tile(Feature::SparseArea))
                        .child(tile(Feature::TopArea))
                        .child(tile(Feature::BottomArea)),
                )
                .child(arrows("↓", "↓", "↓"))
                .child(
                    row()
                        .child(tile(Feature::Infill))
                        .child(tile(Feature::TopSkin))
                        .child(tile(Feature::BottomSkin)),
                )
                .child(
                    div()
                        .text_center()
                        .text_color(rgb(TEXT_DIM))
                        .child("↘   Plate + wall paths   ↙"),
                );
            if let Some(inspect) = current {
                group = group.child(detail(
                    r,
                    b,
                    inspect.feature,
                    self.top_layer,
                    &self.slices.previous,
                ));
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

#[cfg(test)]
mod tests {
    use super::*;
    use mesh::{Mesh, Plate, SliceSettings};
    use slicer::{Density, Strength};
    use std::{collections::HashMap, sync::atomic::AtomicBool};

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
        let history = Previous::capture(Some(&before));
        plate.set_visible(first, false);
        let after = preview(
            &plate,
            Strength {
                density: Density::new(30).unwrap(),
                ..Strength::default()
            },
        );
        let b = &after.plan.branches[0];
        assert_eq!(b.id, before.plan.branches[1].id);
        for id in [LayerId(4), LayerId(5)] {
            let (prior, reason) = history.compare(&after, b, Feature::Infill, id).unwrap();
            assert_eq!(reason, "Density");
            assert_eq!(prior, before.run.value.objects[1].infill[id.0].fingerprint());
            assert_ne!(prior, after.run.value.objects[0].infill[id.0].fingerprint());
            let (prior, reason) = history.compare(&after, b, Feature::Walls, id).unwrap();
            assert_eq!(reason, "None");
            assert_eq!(prior, after.run.value.objects[0].walls[id.0].fingerprint());
        }
        assert!(history.compare(&after, b, Feature::Infill, LayerId(10)).is_none());
        let deeper = preview(
            &plate,
            Strength {
                top_layers: 4,
                ..Strength::default()
            },
        );
        let b = &deeper.plan.branches[0];
        for (f, expected) in [
            (Feature::TopMask, "Top layers"),
            (Feature::BottomMask, "None"),
            (Feature::TopArea, "Top mask"),
            (Feature::TopSkin, "Top area"),
            (Feature::Infill, "Sparse area"),
        ] {
            assert_eq!(history.compare(&deeper, b, f, LayerId(6)).unwrap().1, expected);
        }
    }
}
