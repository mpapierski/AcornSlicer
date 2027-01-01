//! Compact view of the executed FDM graph. Switching outputs or scrolling
//! through layers only changes the draw selection, never the evaluation.
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, FontWeight, div, prelude::*, rgb};
use slicer::{Action, Branch, Dependency, Direction, Event, Fingerprint, LayerId, Report, StageView};
use std::collections::HashMap;
use viewport::Feature;
mod causes;
mod gcode;
mod graph;
mod procedures;
mod walls;
pub(super) use gcode::CodeInspector;
pub(crate) use graph::Selection;
pub(super) use procedures::ProcedureView;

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
/// The stage that did the work for an output. Projections of an output have no events.
fn producer<'a>(r: &Report, node: &'a slicer::Node) -> &'a slicer::Node {
    let mut at = node;
    while r.run.stats(at).logical == 0 {
        let Some(input) = at.inputs.first() else { return node };
        at = input;
    }
    at
}

/// Whether a solve of its own slows the motion for cooling. In Studio's order the speeds before
/// the only solve are already those after its cooling.
pub(super) fn slows(r: &Report) -> bool {
    let kinematics = r.plan.kinematics.node.id;
    r.plan.nominal.as_ref().is_some_and(|nominal| nominal.node.id != kinematics)
}

fn node(b: &Branch, f: Feature) -> &slicer::Node {
    match f {
        Feature::GapAreas => b
            .gap_fill
            .as_ref()
            .map_or(&b.perimeters.node, |g| &g.areas.node),
        Feature::GapAxes | Feature::GapPaths => {
            f.gap_trace(b).map_or(&b.perimeters.node, |p| &p.node)
        }
        Feature::TopGaps => b
            .top_raster
            .as_ref()
            .map_or(&b.top_skin.node, |t| &t.gaps.node),
        Feature::GapStarts => &b.gap_paths.node,
        Feature::TopMaterial => f.regions(b).map_or(&b.top_skin.node, |p| &p.node),
        Feature::TopResidual => b
            .top_raster
            .as_ref()
            .map_or(&b.top_skin.node, |t| &t.residual.node),
        Feature::GapInterior => b
            .gap_fill
            .as_ref()
            .map_or(&b.raw_interior.node, |g| g.boundary_node()),
        Feature::GapCoverage => b
            .gap_fill
            .as_ref()
            .map_or(&b.perimeters.node, |g| &g.coverage.node),
        Feature::Interior if b.gap_fill.is_some() => &b.interior.node,
        Feature::BridgeRim => b
            .solids
            .rims
            .as_ref()
            .map_or(&b.fill_areas.node, |p| &p.node),
        Feature::SubTop => b
            .solids
            .sub_top
            .as_ref()
            .map_or(&b.solids.paths.node, |p| &p.node),
        Feature::BandInterior => b
            .solids
            .band_boundary
            .as_ref()
            .map_or(&b.raw_interior.node, |p| &p.node),
        Feature::NarrowArea => b
            .solids
            .areas
            .as_ref()
            .map_or(&b.fill_areas.node, |p| &p.node),
        Feature::BottomRows => b
            .bottom_draft
            .as_ref()
            .map_or(&b.bottom_skin.node, |d| &d.node),
        Feature::NarrowStrokes => b
            .solids
            .bands
            .as_ref()
            .map_or(&b.solids.paths.node, |p| &p.node),
        Feature::Concentric => b
            .solids
            .draft
            .as_ref()
            .map_or(&b.solids.paths.node, |p| &p.node),
        Feature::SolidContinuity => &b.solids.paths.node,
        Feature::SolidPaths => &b.solids.marked.node,
        Feature::SparseArea if b.solids.rims.is_some() => &b.solids.rims.as_ref().unwrap().node,
        Feature::TopArea | Feature::BottomArea if b.solids.areas.is_some() => {
            &b.solids.areas.as_ref().unwrap().node
        }
        Feature::Contours => &b.cut.node,
        Feature::SliceClosing => b.slice_closing.as_deref().unwrap_or(&b.regions.node),
        Feature::Regions => &b.regions.node,
        Feature::InternalRegions => b
            .internal_regions
            .as_ref()
            .map_or(&b.regions.node, |p| &p.node),
        Feature::HopAreas => b.hop_areas.as_ref().map_or(&b.regions.node, |p| &p.node),
        Feature::Footprint => &b.footprint_stage,
        Feature::Walls if b.raw_walls.node.id != b.walls.node.id => {
            b.wall_contours.as_ref().map_or(&b.walls.node, |p| &p.node)
        }
        Feature::Interior if b.raw_interior.node.id != b.interior.node.id => &b.interior.node,
        Feature::Walls | Feature::Interior => &b.perimeters.node,
        Feature::TopMask => &b.top_mask.node,
        Feature::BottomMask => &b.bottom_mask.node,
        Feature::VerticalShell => b
            .vertical_shell
            .as_ref()
            .map_or(&b.fill_areas.node, |p| &p.partition.node),
        Feature::InternalBridge | Feature::ExternalBridge => b
            .bridge_node(f == Feature::InternalBridge)
            .unwrap_or(&b.fill_areas.node),
        Feature::SparseArea
        | Feature::TopArea
        | Feature::BottomArea
        | Feature::InternalSpan
        | Feature::ExternalSpan => b.bridges.as_ref().map_or_else(
            || {
                if let Some(faces) = &b.surfaces {
                    return &faces.node;
                }
                b.vertical_shell
                    .as_ref()
                    .map_or(&b.fill_areas.node, |p| &p.areas.node)
            },
            |p| &p.areas.node,
        ),
        Feature::TopSkin => b
            .top_raster
            .as_ref()
            .map_or(&b.top_skin.node, |r| &r.rows.node),
        Feature::BottomSkin => &b.bottom_skin.node,
        Feature::Infill => &b.infill.node,
        Feature::ConnectedInfill => &b.connected_infill.node,
    }
}

fn output(r: &Report, b: &Branch, f: Feature, id: LayerId) -> Option<(Fingerprint, usize)> {
    let run = &r.run;
    if !f.enabled(b) {
        return Some((Fingerprint::of(&()), 0));
    }
    Some(match f {
        Feature::GapInterior => {
            let value = r.raw_interior(b, id)?;
            (value.fingerprint(), value.len())
        }
        Feature::TopResidual => {
            let p = run.layer_output(&b.top_raster.as_ref()?.residual, id)?;
            (p.fingerprint(), p.regions.len())
        }
        Feature::GapAreas => {
            let g = run.layer_output(&b.gap_fill.as_ref()?.areas, id)?;
            (g.fingerprint(), g.gaps.len() + g.thin.len())
        }
        Feature::GapAxes | Feature::GapPaths => {
            let trace = run.layer_output(f.gap_trace(b)?, id)?;
            (trace.fingerprint(), trace.geometry.paths.len())
        }
        Feature::TopGaps | Feature::GapStarts => {
            let (paths, hash) = f.gap_paths(r, b, id)?;
            (hash, paths.paths.len())
        }
        Feature::BottomRows
        | Feature::SolidPaths
        | Feature::SolidContinuity
        | Feature::NarrowStrokes
        | Feature::Concentric => {
            let (paths, hash) = f.shell_paths(r, b, id)?;
            (hash, paths.paths.len())
        }
        Feature::InternalBridge | Feature::ExternalBridge => {
            let lines = r.bridge_lines(b, f == Feature::InternalBridge, id)?;
            (lines.fingerprint(), lines.segments().count())
        }
        Feature::ConnectedInfill => {
            let paths = run.layer_output(&b.connected_infill, id)?;
            (paths.fingerprint(), paths.chains.len())
        }
        Feature::SliceClosing => {
            let event = run.event(b.slice_closing.as_deref()?, Some(id))?;
            (event.output, run.layer_output(&b.regions, id)?.len())
        }
        Feature::Footprint => {
            let rings = run.layer_output(&b.footprint, id)?;
            // The samples can change while the µm projection stays fixed.
            // Bypassed layers have no compensation event.
            let hash = run
                .event(&b.footprint_stage, Some(id))
                .map_or_else(|| rings.fingerprint(), |e| e.output);
            (hash, rings.len())
        }
        Feature::Contours => {
            let value = run.layer_output(&b.contours, id)?;
            (value.fingerprint(), value.len())
        }
        Feature::Walls => {
            let value = run.layer_output(&b.walls, id)?;
            (value.fingerprint(), value.loops.len())
        }
        Feature::TopSkin if b.top_raster.is_some() => {
            let rows = run.layer_output(&b.top_raster.as_ref()?.rows, id)?;
            (rows.fingerprint(), rows.lines.segments.len())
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

/// An output that nobody evaluated has the digest of one that is off.
fn digest(r: &Report, b: &Branch, f: Feature, id: LayerId) -> Fingerprint {
    output(r, b, f, id).map_or_else(|| Fingerprint::of(&()), |(hash, _)| hash)
}

/// The stages of an object, or of the plate, that tell their result for a layer.
fn views(r: &Report, object: Option<mesh::ObjectId>) -> Vec<(causes::Place, &StageView)> {
    let views: Vec<_> = match object {
        Some(id) => {
            r.plan.branches.iter().filter(|b| b.id == id).flat_map(Branch::stage_views).collect()
        }
        None => r.plan.studio.iter().flat_map(slicer::StudioStages::all).collect(),
    };
    let mut seen = HashMap::new();
    let place = |view: &StageView| {
        let nth = seen.entry((view.name, view.object())).or_insert(0);
        *nth += 1;
        match object {
            Some(id) => causes::Place::Stage(id, view.name, *nth),
            None => causes::Place::Plate(view.object(), view.name, *nth),
        }
    };
    views.iter().copied().map(place).zip(views.iter().copied()).collect()
}

/// A stage that has nothing to do with a layer has the digest of one that is off, as above.
fn result_digest(r: &Report, view: &StageView, id: LayerId) -> Fingerprint {
    view.digest(&r.run, id).unwrap_or_else(|| Fingerprint::of(&()))
}

/// Which of the runs prints a layer, for this object if each is printed by itself. It has no moves
/// if the layer has no paths.
fn run_of(r: &Report, object: Option<mesh::ObjectId>, layer: LayerId) -> Option<usize> {
    let prints = |run: &slicer::LayerRun| run.layer == layer && run.object.is_none_or(|own| Some(own) == object);
    r.cooling.controls.iter().position(|control| prints(&control.run))
}

/// What is wrong with the labels of objects.
fn label_issues(r: &Report) -> Option<&Vec<slicer::replay::Issue>> {
    r.run.output(r.plan.replay.as_ref()?.labels.as_ref()?).map(|issues| &**issues)
}

/// Labels are unique only among settings of one group.
fn setting_name(key: profiles::OptionKey) -> String {
    use crate::options::{OptionEditor, OptionGroup::*};
    let label = key.spec().label;
    let label = label.split(" (").next().unwrap_or(label);
    match key.group() {
        Strength | Quality => label.to_owned(),
        group => format!("{}: {label}", group.title()),
    }
}

/// Keep only digests for comparison with the previous published preview.
/// Instance ID and layer index survive rebuilding a plan. Runtime node IDs do not.
#[derive(Default)]
pub(super) struct Previous {
    branches: HashMap<mesh::ObjectId, PriorBranch>,
    /// Digests of what the stages gave for each layer.
    results: HashMap<causes::Place, Vec<Fingerprint>>,
    procedures: procedures::History,
    causes: causes::Causes,
}
struct PriorBranch {
    options: profiles::PrintOptions,
    cut_key: Fingerprint,
    layers: Vec<[Fingerprint; Feature::ALL.len()]>,
}
impl Previous {
    /// What the inspector of the next preview tells about the one before it.
    pub(super) fn capture(previous: Option<&Report>, next: &Report) -> Self {
        let Some(r) = previous else {
            return Self::default();
        };
        let mut out = Self {
            procedures: procedures::History::capture(r),
            causes: causes::Causes::new(r, next),
            ..Self::default()
        };
        for b in &r.plan.branches {
            let n = r.run.output(&b.cut).unwrap().layers.len();
            let layers = (0..n).map(|i| Feature::ALL.map(|f| digest(r, b, f, LayerId(i))));
            let prior = PriorBranch {
                options: r.options(b),
                cut_key: r.event(&b.cut).unwrap().key,
                layers: layers.collect(),
            };
            out.branches.insert(b.id, prior);
            out.keep_results(r, Some(b.id));
        }
        out.keep_results(r, None);
        out
    }

    fn keep_results(&mut self, r: &Report, object: Option<mesh::ObjectId>) {
        for (place, view) in views(r, object) {
            // Others can be higher.
            let own = object.or(view.object());
            let own = own.and_then(|id| r.plan.branches.iter().find(|b| b.id == id));
            let layers = own.map_or(r.layers.len(), |b| r.run.output(&b.cut).unwrap().layers.len());
            let digests = (0..layers).map(|i| result_digest(r, view, LayerId(i))).collect();
            self.results.insert(place, digests);
        }
    }

    /// The digest of the stage's result in the previous preview, and why it differs now.
    fn compare_result(&self, r: &Report, b: &Branch, view: &StageView, id: LayerId) -> Option<(Fingerprint, String)> {
        let mut all = [Some(b.id), None].into_iter().flat_map(|object| views(r, object));
        let (place, _) = all.find(|(_, other)| other.is(view))?;
        // Else only one of the two previews printed each object by itself.
        let object = view.object().unwrap_or(b.id);
        let turned = [Some(object), None].map(|layers| place.for_layers_of(layers));
        let turned = turned.into_iter().filter(|_| self.branches.contains_key(&object));
        let (&old, digests) = [place].into_iter().chain(turned).find_map(|place| self.results.get_key_value(&place))?;
        let place = place.compared(old)?;
        let hash = *digests.get(id.0)?;
        if result_digest(r, view, id) == hash {
            return Some((hash, "None".into()));
        }
        let causes::Names { settings, other, .. } = self.causes.names(place, id);
        let names: Vec<_> = settings.into_iter().chain(other).collect();
        Some((hash, if names.is_empty() { "None".into() } else { names.join(", ") }))
    }

    /// The digest of the output in the previous preview, and why it differs now.
    fn compare(&self, r: &Report, b: &Branch, f: Feature, id: LayerId) -> Option<(Fingerprint, String)> {
        let hash = self.branches.get(&b.id)?.layers.get(id.0)?[f as usize];
        let input = || self.input(r, b, f, id).map(str::to_owned);
        if digest(r, b, f, id) == hash {
            return Some((hash, input().unwrap_or_else(|| "None".into())));
        }
        let causes::Names { settings, other, of_order } = self.causes.names(causes::Place::Feature(b.id, f as usize), id);
        let reason = match (settings, other) {
            _ if !b.is_native() && !of_order && input().is_some() => input(),
            (Some(settings), Some(other)) => Some(format!("{settings}, {other}")),
            (None, other) if !of_order => input().or(other),
            (settings, other) => settings.or(other),
        };
        Some((hash, reason.unwrap_or_else(|| "None".into())))
    }

    /// Which direct input of an output changed.
    fn input(&self, r: &Report, b: &Branch, f: Feature, id: LayerId) -> Option<&'static str> {
        let old = self.branches.get(&b.id)?;
        let hashes = old.layers.get(id.0)?;
        let changed = |input| digest(r, b, input, id) != hashes[input as usize];
        let width = |w: slicer::LineWidths, value| {
            if id.0 == 0 {
                w.first_um.unwrap_or(value)
            } else {
                value
            }
        };
        let planning = &r.plan.planning;
        let before = &old.options.planning;
        let strength = old.options.strength;
        let current = planning.widths;
        let prior = before.widths;
        let reason = match f {
            Feature::Contours if old.cut_key != r.event(&b.cut)?.key => "Mesh or cut settings",
            Feature::SliceClosing if old.cut_key != r.event(&b.cut)?.key => "Mesh or cut settings",
            Feature::SliceClosing if changed(f) => "XY frame, closing radius or wall resolution",
            Feature::Regions if changed(Feature::SliceClosing) => "Slice closing",
            Feature::Regions if changed(Feature::Contours) => "Contours",
            Feature::GapAreas if changed(f) => "Remaining space between walls",
            Feature::GapAxes if changed(f) => "Medial axes or extrusion widths",
            Feature::GapPaths if changed(f) => "Gap axes or minimum length",
            Feature::GapCoverage if changed(f) => "Accepted paths",
            Feature::GapStarts if changed(f) => "Gap paths, wall containment, exits or resolution",
            Feature::GapInterior | Feature::Interior if changed(Feature::GapCoverage) => {
                "Gap coverage"
            }
            Feature::InternalRegions if changed(f) => {
                "Adjacent regions, exposed faces or wall width"
            }
            Feature::HopAreas if changed(f) && current.base_um != prior.base_um => {
                "Base line width"
            }
            Feature::HopAreas if changed(f) => "Adjacent regions or lift strategy",
            Feature::Footprint if changed(Feature::Regions) => "Regions",
            Feature::Footprint if id.0 == 0 && changed(Feature::SliceClosing) && changed(f) => {
                "Slice closing"
            }
            Feature::Footprint if before.elephant_foot_um != planning.elephant_foot_um => {
                "Elephant foot"
            }
            Feature::Footprint if changed(Feature::Footprint) => "First-layer line width",
            Feature::Walls | Feature::Interior
                if strength.walls != b.strength.walls && changed(Feature::Regions) =>
            {
                "Regions and walls"
            }
            Feature::Walls | Feature::Interior if strength.walls != b.strength.walls => "Wall count",
            Feature::Walls | Feature::Interior if changed(Feature::Regions) => "Regions",
            Feature::Walls | Feature::Interior if changed(Feature::Footprint) => "Footprint",
            Feature::Walls | Feature::Interior
                if (b.strength.walls > 0
                    && width(prior, prior.outer_um) != width(current, current.outer_um))
                    || (b.strength.walls > 1
                        && width(prior, prior.inner_um) != width(current, current.inner_um)) =>
            {
                "Wall width"
            }
            Feature::Interior if before.infill_overlap_percent != planning.infill_overlap_percent => {
                "Infill overlap"
            }
            Feature::Walls
            | Feature::Interior
            | Feature::TopSkin
            | Feature::BottomSkin
            | Feature::Infill
                if before.bead_shape != planning.bead_shape =>
            {
                "Bead shape"
            }
            Feature::Walls if before.wall_resolution != planning.wall_resolution => {
                "Wall resolution"
            }
            Feature::SubTop if changed(f) => "Covered islands, solid pitch or next layer's top",
            Feature::BandInterior if changed(f) => "Narrow solids, wall opening or overlap",
            Feature::NarrowArea if changed(f) => "Internal solids or bridge rims",
            Feature::BridgeRim if changed(f) => "Upper bridge or interior",
            Feature::SolidPaths if changed(f) => "Shell geometry or lower support",
            Feature::NarrowStrokes if changed(f) => "Narrow material, wall boundary or bead width",
            Feature::Concentric if changed(f) => "Covered rows, narrow strokes or lower support",
            Feature::SolidContinuity if changed(f) => "Solid passes or wall clearance",
            Feature::VerticalShell if changed(f) => "Wall insets or skin depth",
            Feature::TopArea | Feature::SparseArea if changed(Feature::VerticalShell) => "Vertical shell",
            // Studio types the slices by the layers right above and below.
            Feature::TopMask | Feature::BottomMask if b.is_native() => {
                if !changed(f) {
                    return None;
                }
                "Adjacent regions"
            }
            Feature::TopMask if strength.top_layers != b.strength.top_layers => "Top layers",
            Feature::BottomMask if strength.bottom_layers != b.strength.bottom_layers => {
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
                    return None;
                }
            }
            Feature::InternalBridge | Feature::ExternalBridge if before.bridges != planning.bridges => {
                "Bridge settings"
            }
            Feature::InternalBridge if changed(Feature::InternalSpan) => "Internal span",
            Feature::ExternalBridge if changed(Feature::ExternalSpan) => "Air span",
            Feature::ExternalBridge if before.wall_resolution != planning.wall_resolution => {
                "Wall resolution"
            }
            Feature::InternalBridge | Feature::ExternalBridge if changed(f) => "Bridge landings",
            Feature::InternalSpan | Feature::ExternalSpan if changed(f) => "Solid fill or previous support",
            Feature::SparseArea | Feature::TopArea | Feature::BottomArea
                if changed(Feature::InternalSpan) || changed(Feature::ExternalSpan) =>
            {
                "Bridge areas"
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
                    _ => return None,
                }
            }
            Feature::TopSkin if changed(Feature::TopArea) => "Top area",
            Feature::BottomSkin if changed(Feature::BottomArea) => "Bottom area",
            Feature::Infill
                if strength.density != b.strength.density && changed(Feature::SparseArea) =>
            {
                "Area and density"
            }
            Feature::ConnectedInfill if strength.infill_connections != b.strength.infill_connections => {
                "Turn length limit"
            }
            Feature::ConnectedInfill if changed(Feature::Infill) => "Clipped strokes",
            Feature::ConnectedInfill if changed(Feature::SparseArea) => "Sparse area",
            Feature::ConnectedInfill if changed(Feature::Walls) => "Wall paths",
            Feature::ConnectedInfill if changed(f) => "Bead clearance",
            Feature::Infill if strength.density != b.strength.density => "Density",
            Feature::Infill if changed(Feature::SparseArea) => "Sparse area",
            Feature::Infill if width(prior, prior.sparse_um) != width(current, current.sparse_um) => {
                "Sparse width"
            }
            Feature::TopSkin | Feature::BottomSkin
                if width(prior, prior.solid_um) != width(current, current.solid_um) =>
            {
                "Solid width"
            }
            _ => return None,
        };
        Some(reason)
    }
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

fn flow_range(values: impl Iterator<Item = i64> + Clone) -> String {
    match (values.clone().min(), values.max()) {
        (Some(lo), Some(hi)) if lo == hi => format!("{:.2} µm", lo as f64 / 1000.),
        (Some(lo), Some(hi)) => format!("{:.2}–{:.2} µm", lo as f64 / 1000., hi as f64 / 1000.),
        _ => "—".into(),
    }
}

/// Why no stage ran for a layer. Studio's algorithms do not get the empty layers at the ends of
/// an object, which the rest of the plan has, too.
fn without_run(r: &Report, b: &Branch, id: LayerId) -> &'static str {
    match r.run.layer_output(&b.regions, id) {
        Some(regions) if b.is_native() && regions.is_empty() => {
            "The object is empty at this layer, so Studio deletes it."
        }
        _ => "No stage ran for this layer.",
    }
}

fn detail(r: &Report, b: &Branch, f: Feature, layer: usize, previous: Option<&Previous>) -> Div {
    let id = LayerId(layer);
    let mut info = div()
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(FIELD_BG));
    let stage = producer(r, node(b, f));
    let stats = r.run.stats(stage);
    if f == Feature::BottomRows && b.bottom_draft.is_none() {
        return info.child(hint("Monotonic bottom fill is off."));
    }
    if matches!(
        f,
        Feature::TopGaps | Feature::TopMaterial | Feature::TopResidual
    ) && b.top_raster.is_none()
    {
        return info.child(hint("Monotonic top lines are off."));
    }
    let batch = f == Feature::Contours;
    if !f.enabled(b)
        && matches!(
            f,
            Feature::BridgeRim
                | Feature::NarrowArea
                | Feature::BandInterior
                | Feature::SubTop
                | Feature::NarrowStrokes
                | Feature::SolidPaths
                | Feature::Concentric
                | Feature::SolidContinuity
        )
    {
        return info.child(hint("This branch has no internal shell paths."));
    }
    if matches!(
        f,
        Feature::GapAreas
            | Feature::GapAxes
            | Feature::GapPaths
            | Feature::GapCoverage
            | Feature::GapInterior
            | Feature::GapStarts
    ) && !f.enabled(b)
    {
        return info.child(hint("Classic perimeter gap handling is off."));
    }
    if f == Feature::SliceClosing && b.slice_closing.is_none() {
        return info.child(hint("These regions use the object grid directly."));
    }
    if f == Feature::InternalRegions && b.internal_regions.is_none() {
        return info.child(hint(
            "Enable infill retraction reduction for direct travel.",
        ));
    }
    if f == Feature::HopAreas && b.hop_areas.is_none() {
        return info.child(hint("Hop areas are used by Auto lift."));
    }
    if f == Feature::VerticalShell && b.vertical_shell.is_none() {
        return info.child(hint("Vertical shell reinforcement is off."));
    }
    if f.is_bridge() && !f.enabled(b) {
        return info.child(hint("Bridge detection is off."));
    }
    if f == Feature::Footprint && (layer > 0 || b.footprint.node.id == b.regions.node.id) {
        return info.child(hint(
            "Compensation only runs on layer one when enabled. Other layers use Regions unchanged.",
        ));
    }
    let Some((hash, count)) = output(r, b, f, id) else {
        return info.child(hint("No object at this layer").text_color(rgb(WARN)));
    };
    let compared = |info: Div| match previous.and_then(|p| p.compare(r, b, f, id)) {
        Some((prior, reason)) => {
            let diff = if prior == hash { "Same" } else { "Changed" };
            info.child(prop_row("Previous output", format!("{diff} · {}", prior.short())))
                .child(prop_row("Changed inputs", reason))
        }
        None => info,
    };
    let Some(e) = r.run.event(stage, (!batch).then_some(id)) else {
        return compared(info.child(hint(without_run(r, b, id)).text_color(rgb(WARN))));
    };
    let units = match f {
        Feature::Infill
        | Feature::TopSkin
        | Feature::BottomRows
        | Feature::BottomSkin
        | Feature::InternalBridge
        | Feature::ExternalBridge => "segment",
        Feature::SolidPaths
        | Feature::NarrowStrokes
        | Feature::Concentric
        | Feature::SolidContinuity
        | Feature::GapAxes
        | Feature::GapPaths
        | Feature::GapStarts
        | Feature::ConnectedInfill => "chain",
        Feature::Contours => "contour",
        _ => "loop",
    };
    let plural = if count == 1 { "" } else { "s" };
    let layer_count = r.run.output(&b.cut).unwrap().layers.len();
    let heading = if batch {
        format!("Batch · {layer_count} layers")
    } else if f == Feature::ConnectedInfill && b.sparse_walks.is_some() {
        format!("Fit sparse paths · Layer {}", layer + 1)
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
    let draft = match f {
        Feature::BottomRows => b.bottom_draft.as_ref(),
        Feature::Concentric => b.solids.draft.as_ref(),
        _ => None,
    };
    if let Some(rows) = draft.and_then(|port| r.run.layer_output(port, id)) {
        let pitches = rows.fitted_spacings_nm();
        let passes = pitches.clone().count();
        if passes > 0 {
            info = info
                .child(prop_row("Fitted passes", passes.to_string()))
                .child(prop_row("Flow pitch", flow_range(pitches)));
        }
    }
    match f {
        Feature::GapAxes | Feature::GapPaths | Feature::TopGaps | Feature::GapStarts => {
            let (p, _) = f.gap_paths(r, b, id).unwrap();
            if let Some(trace) = f.gap_trace(b).and_then(|port| r.run.layer_output(port, id)) {
                info = info
                    .child(prop_row("Open gap runs", trace.open_run_count().to_string()))
                    .child(hint("Studio ordering compares the original 10 nm gap endpoints. The preview shows deposited paths in µm."));
            }
            let thin = p.paths.iter().filter(|p| p.fill == slicer::Fill::ThinWall).count();
            let widths = p.paths.iter().flat_map(|p| p.widths_um.iter());
            info = info.child(prop_row(
                "Gap fill / thin walls",
                format!("{} / {}", count - thin, thin),
            ));
            if let (Some(a), Some(b)) = (widths.clone().min(), widths.max()) {
                info = info.child(prop_row("Bead widths", format!("{a}–{b} µm")));
            }
            if f == Feature::GapStarts {
                let segments = p.paths.iter().map(|p| p.widths_um.len()).sum::<usize>();
                let fit = if r.plan.planning.wall_resolution.max_deviation_um == 0 {
                    "Open gap fitting is off at zero resolution."
                } else {
                    "Open gaps fit one width at a time and keep the endpoints. Fitted curves use straight segments, independent of printer arc support."
                };
                info = info
                    .child(prop_row("Final segments", segments.to_string()))
                    .child(hint("Closed perimeter gaps start near the enclosing island’s outer wall exit in all routing modes. Ambiguous rings use the nearest wall exit."))
                    .child(hint(fit));
            }
        }
        Feature::SliceClosing => {
            let regions = r.run.layer_output(&b.regions, id).unwrap();
            let frame = match r.plan.planning.section_xy {
                slicer::SectionXY::Direct => "Mesh origin",
                slicer::SectionXY::Centered => "Mesh center",
            };
            info = info
                .child(prop_row("XY origin", frame))
                .child(prop_row("Cut inputs", e.input.short()))
                .child(prop_row("Regions", regions.fingerprint().short()))
                .child(hint("Closing and simplification retain cut detail on a 10 nm grid. The viewport shows the projection to 1 µm."));
        }
        Feature::Interior if b.raw_interior.node.id != b.interior.node.id => {
            let raw = r.raw_interior(b, id).unwrap();
            info = info
                .child(prop_row("Before overlap", raw.fingerprint().short()))
                .child(hint(
                    "The expanded interior feeds all three fill roles. Wall paths stay unchanged.",
                ));
        }
        Feature::Walls if b.raw_walls.node.id != b.walls.node.id => {
            let raw = r.run.layer_output(&b.raw_walls, id).unwrap();
            let paths = r.run.layer_output(&b.walls, id).unwrap();
            let count = |p: &slicer::WallPaths| p.loops.iter().map(|w| w.points.len()).sum::<usize>();
            info = info
                .child(prop_row("Original walls", raw.fingerprint().short()))
                .child(prop_row(
                    "Segments",
                    format!(
                        "{} → {}",
                        group_thousands(count(raw)),
                        group_thousands(count(paths))
                    ),
                ));
            if let Some(port) = &b.wall_contours {
                let contours = r.run.layer_output(port, id).unwrap();
                info = info
                    .child(prop_row("Printable walls", paths.fingerprint().short()))
                    .child(prop_row(
                        "Retained vertices",
                        group_thousands(count(&contours.retained)),
                    ))
                    .child(prop_row(
                        "Base contours",
                        contours.seams.fingerprint().short(),
                    ))
                    .child(prop_row(
                        "Base segments",
                        group_thousands(count(&contours.seams)),
                    ))
                    .child(hint(if b.seam_contours.is_some() {
                        "Select Seam contours to see the openings at overhang transitions."
                    } else {
                        "Seam selection uses the original simplified contours."
                    }));
                info = walls::curves(info, contours);
            }
        }
        Feature::ConnectedInfill => {
            let clips = r.run.layer_output(&b.infill, id).unwrap();
            let chains = r.run.layer_output(&b.connected_infill, id).unwrap();
            let walk = b
                .sparse_walks
                .as_ref()
                .and_then(|p| r.run.layer_output(p, id));
            if let Some(original) = walk {
                info = info.child(prop_row("Original walk", original.fingerprint().short()));
                info = info.child(prop_row(
                    "Vetoed turns",
                    (original.paths.turns - chains.turns).to_string(),
                ));
                info = walls::sparse_paths(info, chains, Some(&original.paths));
            }
            info = info.child(prop_row(
                "Clipped strokes",
                format!("{} · {}", clips.segments.len(), clips.fingerprint().short()),
            ));
            if b.strength.infill_connections != slicer::InfillConnections::Separate
                && !clips.segments.is_empty()
                && walk.is_none_or(|raw| raw.paths.turns > 0)
            {
                for source in [Feature::SparseArea, Feature::Walls] {
                    info = info.child(prop_row(
                        source.label(),
                        digest(r, b, source, id).short(),
                    ));
                }
            }
            info = info
                .child(prop_row("Extruded turns", chains.turns.to_string()))
                .child(prop_row("Extrusion segments", chains.segments().count().to_string()))
                .child(hint(
                    "Turns follow the inset contour, including around holes. Ordering may reverse each whole chain.",
                ));
        }
        Feature::TopSkin | Feature::BottomSkin | Feature::Infill => {
            if f == Feature::TopSkin
                && r.plan.planning.routing == slicer::Routing::Studio
                && let Some(top) = &b.top_raster
            {
                let rows = r.run.layer_output(&top.rows, id).unwrap();
                info = info
                    .child(prop_row("Monotonic passes", group_thousands(rows.island_ends.len())))
                    .child(prop_row("Inner spans", group_thousands(rows.crossings.len())))
                    .child(prop_row("Splits at narrow necks", rows.pinch_splits.to_string()))
                    .child(hint("The Studio route uses the inner crossings to order rows around holes. The pieces of a split row cover its full length."));
            }
            if f == Feature::BottomSkin && b.bottom_draft.is_some() {
                let lines = r.run.layer_output(&b.bottom_skin, id).unwrap();
                info = info.child(prop_row("Continuous runs", lines.runs.len().to_string()));
            }
            let source = match f {
                Feature::BottomSkin if b.bottom_draft.is_some() => Feature::BottomRows,
                Feature::TopSkin if b.top_raster.is_some() => Feature::TopMaterial,
                Feature::TopSkin => Feature::TopArea,
                Feature::BottomSkin => Feature::BottomArea,
                _ => Feature::SparseArea,
            };
            let area = digest(r, b, source, id);
            info = info.child(prop_row(source.label(), area.short()));
            // Studio turns each pattern on its own.
            if let Some(direction) = r.run.layer_output(&b.direction, id) {
                let angle = match **direction {
                    Direction::Horizontal => "0° · X",
                    Direction::Vertical => "90° · Y",
                };
                info = info.child(prop_row("Direction", angle));
            }
        }
        Feature::InternalRegions | Feature::HopAreas => {
            let Dependency::Window(spec) = stage.inputs[0].dependency else {
                unreachable!()
            };
            let note = if f == Feature::InternalRegions {
                "Exclude exposed top and bottom faces where those skins are enabled. Buried solid fill can still qualify."
            } else {
                "Auto expands the previous outline by 30% of the base line width. It removes narrow slivers by shrinking and growing the remaining overhangs by 10% of that width."
            };
            info = info
                .child(prop_row("Regions", layer_range(spec.inputs(id, layer_count))))
                .child(hint(note));
        }
        Feature::BridgeRim => {
            if let Some(rim) = b
                .solids
                .rims
                .as_ref()
                .and_then(|port| r.run.layer_output(port, id))
            {
                info = info.child(prop_row("Sparse mask", rim.sparse.fingerprint().short()));
                if !rim.rim.is_empty() {
                    info = info.child(prop_row(
                        "Rim · 10 nm",
                        rim.native_rim.fingerprint().short(),
                    ));
                }
                if let Some(contact) = &rim.sparse_contact {
                    info = info
                        .child(prop_row("Contact · 10 nm", contact.fingerprint().short()))
                        .child(hint("The next layer checks narrow shell contact before rounding. Sparse paths use the 1 µm mask."));
                }
            }
        }
        Feature::BandInterior => {
            if let Some(limit) = b
                .solids
                .band_boundary
                .as_ref()
                .and_then(|p| r.run.layer_output(p, id))
            {
                info = info.child(prop_row(
                    "Limit · 10 nm",
                    limit.native.fingerprint().short(),
                ));
            }
            info = info.child(hint("Classic clips narrow bands before rounding. The visible mask limits printable paths. Empty layers skip this calculation."));
        }
        Feature::NarrowArea => {
            if let Some(areas) = b
                .solids
                .areas
                .as_ref()
                .and_then(|p| r.run.layer_output(p, id))
            {
                if areas.grouped_bridges {
                    info = info
                        .child(prop_row("Bridge cut", "10 nm grid · 0.1 µm margin"))
                        .child(hint(
                            "Bridge masks take priority before narrow solid islands are identified.",
                        ));
                }
                if areas.native_band_islands() > 0 {
                    info = info.child(prop_row(
                        "Band contours · 10 nm",
                        areas.native_band_islands().to_string(),
                    ));
                }
                if areas.native_row_islands() > 0 {
                    info = info.child(prop_row(
                        "Row islands · 10 nm",
                        areas.native_row_islands().to_string(),
                    ));
                }
            }
        }
        Feature::NarrowStrokes => {
            let bands = r
                .run
                .layer_output(b.solids.bands.as_ref().unwrap(), id)
                .unwrap();
            let widths = bands.raw.paths.iter().flat_map(|p| {
                (0..p.points.len().saturating_sub(1)).map(move |i| p.edge_width_um(i))
            });
            if let Some((lo, hi)) = widths
                .map(|w| (w, w))
                .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
            {
                info = info.child(prop_row("Bead widths", format!("{lo}–{hi} µm")));
            }
            info = info
                .child(prop_row("Variable-width islands", bands.variable_islands.to_string()))
                .child(prop_row("Original loops", bands.fitted_loops().to_string()))
                .child(prop_row("Offset islands", bands.offset_islands.to_string()))
                .child(prop_row("Below threshold", bands.filtered_islands.to_string()))
                .child(hint("The band shape sets the bead count. Changes can merge across a fork only when every arm allows it. Solid strokes checks support on the layer below."));
        }
        Feature::SolidPaths | Feature::SolidContinuity | Feature::Concentric => {
            let (paths, _) = f.shell_paths(r, b, id).unwrap();
            if f == Feature::Concentric
                && r.plan.planning.routing == slicer::Routing::Studio
                && let Some(draft) = b
                    .solids
                    .draft
                    .as_ref()
                    .and_then(|d| r.run.layer_output(d, id))
            {
                info = info
                    .child(prop_row("Split surfaces", draft.split_surfaces().to_string()))
                    .child(hint("Studio routing keeps variable-width parts of the same surface together within each slice island."));
            }
            if f == Feature::SolidContinuity {
                let (raw, _) = Feature::Concentric.shell_paths(r, b, id).unwrap();
                info = info
                    .child(prop_row("Solid chains", format!("{} → {}", raw.paths.len(), paths.paths.len())))
                    .child(hint("Trace one-bead strips and turn between adjacent rows within a pass. Uncertain passes keep their original strokes."));
            }
            let free = paths
                .paths
                .iter()
                .flat_map(|p| &p.floating)
                .filter(|v| **v)
                .count();
            info = info
                .child(prop_row(
                    "Vertical chains",
                    paths
                        .paths
                        .iter()
                        .filter(|p| p.vertical)
                        .count()
                        .to_string(),
                ))
                .child(prop_row(
                    "Transverse fill islands",
                    paths.transverse_islands.to_string(),
                ))
                .child(prop_row("Bridge speed edges", free.to_string()))
                .child(hint(
                    "Orange follows the vertical shell. Pink marks spans at bridge speed.",
                ));
        }
        Feature::VerticalShell => {
            let shell = b.vertical_shell.as_ref().unwrap();
            let split = r.run.layer_output(&b.fill_areas, id).unwrap();
            let cut = r.run.layer_output(&shell.partition, id).unwrap();
            info = info
                .child(prop_row("Wall insets", layer_range(shell.wall_window.inputs(id, layer_count))))
                .child(prop_row("Face layers", layer_range(shell.face_window.inputs(id, layer_count))))
                .child(prop_row("Wall source", if cut.fine_walls { "Classic fill · 10 nm" } else { "Interior · 1 µm" }))
                .child(prop_row("Sparse input", split.sparse.fingerprint().short()))
                .child(prop_row("Added solid", format!("{:.3} mm²", slicer::area_mm2(&cut.added))))
                .child(prop_row("Remaining sparse", format!("{:.3} mm²", slicer::area_mm2(&cut.sparse))))
                .child(hint("Highlighted regions become solid to support adjacent walls. Bridge detection runs on the reinforced fill."));
        }
        Feature::TopMask | Feature::BottomMask => {
            if let Dependency::Window(spec) = stage.inputs[0].dependency {
                let inputs = spec.inputs(id, layer_count);
                let missing = spec.offsets().count() - inputs.len();
                info = info
                    .child(prop_row("Regions", layer_range(inputs)))
                    .child(prop_row("Window input", e.input.short()));
                if missing > 0 {
                    info = info.child(prop_row("Beyond object", format!("{missing} empty")));
                }
            }
        }
        Feature::InternalBridge | Feature::ExternalBridge => {
            let internal = f == Feature::InternalBridge;
            let lines = r.bridge_lines(b, internal, id).unwrap();
            let widths = lines.paths.iter().map(|p| p.width_um);
            if let (Some(min), Some(max)) = (widths.clone().min(), widths.max()) {
                let width = if min == max {
                    format!("{min} µm")
                } else {
                    format!("{min}–{max} µm")
                };
                info = info
                    .child(prop_row("Chains", lines.paths.len().to_string()))
                    .child(prop_row("Fitted width", width));
            }
            let port = b.bridges.as_ref().map(|b| if internal { &b.internal } else { &b.external });
            if let Some(paths) = port.and_then(|port| r.run.layer_output(port, id))
                && !lines.paths.is_empty()
            {
                let directions = paths
                    .directions
                    .iter()
                    .map(|d| format!("{}°", d.0 as f64 / 1000.))
                    .collect::<Vec<_>>()
                    .join(", ");
                info = info
                    .child(prop_row("Direction", directions))
                    .child(
                        if f == Feature::InternalBridge || r.plan.planning.bridges.thick_external {
                            prop_row(
                                "Flow diameter",
                                flow_range(paths.fits.iter().map(|fit| fit.width_nm)),
                            )
                        } else {
                            prop_row(
                                "Flow pitch",
                                flow_range(paths.fits.iter().map(|fit| fit.spacing_nm())),
                            )
                        },
                    )
                    .child(prop_row(
                        "Turns split for support",
                        paths.split_turns.to_string(),
                    ))
                    .when(f == Feature::ExternalBridge, |d| {
                        let um = r.plan.planning.wall_resolution.max_deviation_um;
                        d.child(prop_row("Turn tolerance", format!("{um} µm")))
                    })
                    .when(f == Feature::InternalBridge, |d| {
                        d.child(prop_row("Ends on sparse lines", paths.adjusted_ends.to_string()))
                            .child(prop_row(
                                "Loose extensions omitted",
                                paths.omitted_extensions.to_string(),
                            ))
                    })
                    .child(prop_row(
                        "Draft without solid ends",
                        paths.without_two_landings.to_string(),
                    ))
                    .child(hint(
                        "This estimate excludes sparse strands. Check the layer below for support.",
                    ));
            }
        }
        Feature::InternalSpan | Feature::ExternalSpan => {
            let prev = if layer == 0 {
                "Build plate".into()
            } else {
                format!("Layer {layer}")
            };
            info = info.child(prop_row("Support", prev));
        }
        Feature::TopArea | Feature::BottomArea | Feature::SparseArea => {
            let shell = b.vertical_shell.as_ref().map(|_| Feature::VerticalShell);
            for source in [Feature::Interior, Feature::TopMask, Feature::BottomMask]
                .into_iter()
                .chain(shell)
            {
                info = info.child(prop_row(
                    source.label(),
                    digest(r, b, source, id).short(),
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
        Feature::Contours if b.slice_closing.is_some() => "Slice closing",
        Feature::Contours => "Regions",
        Feature::SliceClosing if b.gap_fill.is_some() => "Regions and Classic walls",
        Feature::SliceClosing => "Regions",
        Feature::Regions if b.footprint.node.id != b.regions.node.id => "Footprint and skin masks",
        Feature::Regions => "Walls and skin masks",
        Feature::Footprint => "Walls and fill boundary",
        Feature::InternalRegions => "Infill crossings and infill links",
        Feature::HopAreas => "Crossings for Auto lift",
        Feature::TopMaterial => "Monotonic rows and residual coverage",
        Feature::TopResidual => "Top gap axes",
        Feature::TopGaps => "Gap starts and path ordering",
        Feature::GapAreas => "Variable width paths",
        Feature::GapAxes => "Gap length filter",
        Feature::GapPaths if r.plan.planning.routing == slicer::Routing::Studio => {
            "Coverage, wall contact, loop starts and Studio routing anchors"
        }
        Feature::GapPaths => "Gap coverage, wall contact and loop starts",
        Feature::GapCoverage => "After gaps",
        Feature::GapInterior => "Infill overlap and shell geometry",
        Feature::GapStarts => "Ordering and contact checks",
        Feature::Interior | Feature::TopMask | Feature::BottomMask => "Split fill",
        Feature::VerticalShell => "Reinforce fill",
        Feature::BridgeRim => "Sparse area and solid fill",
        Feature::SubTop => "Monotonic turns in solid continuity",
        Feature::BandInterior => "Narrow strokes",
        Feature::NarrowArea => "Narrow strokes and remaining skins",
        Feature::NarrowStrokes => "Solid strokes",
        Feature::BottomRows => "Monotonic bottom turns",
        Feature::Concentric if r.plan.planning.routing == slicer::Routing::Studio => {
            "Solid continuity and path order"
        }
        Feature::Concentric => "Solid continuity",
        Feature::SolidContinuity => "Shell seams",
        Feature::SolidPaths if b.solids.detect_floating => "Plate and segment speeds",
        Feature::SolidPaths => "Order paths and support checks",
        Feature::TopArea => "Top skin",
        Feature::BottomArea => "Bottom skin",
        Feature::SparseArea if b.strength.infill_connections == slicer::InfillConnections::Separate => "Clipped infill",
        Feature::SparseArea => "Clipping and connections",
        Feature::Infill => "Connect infill",
        Feature::InternalSpan => "Internal bridge lines",
        Feature::ExternalSpan => "External bridge lines",
        Feature::ExternalBridge | Feature::InternalBridge => "Order paths",
        Feature::Walls if b.strength.infill_connections == slicer::InfillConnections::Separate => "Wall starts and ordering",
        Feature::Walls => "Wall starts, connections and ordering",
        Feature::ConnectedInfill if b.bridges.is_some() => "Land bridges and order paths",
        Feature::TopSkin if b.top_raster.is_some() => "Top spacing links, residual coverage and path order",
        Feature::ConnectedInfill | Feature::TopSkin | Feature::BottomSkin => "Order paths",
    };
    info = info
        .child(prop_row("Feeds", feeds))
        .child(prop_row(
            if batch { "Batch key" } else { "Computation" },
            e.key.short(),
        ))
        .child(prop_row("Layer output", hash.short()));
    info = compared(info);
    if count == 0 {
        info = info.child(hint("No geometry at this layer").text_color(rgb(WARN)))
    }
    info
}

fn duration(seconds: f64) -> String {
    let n = seconds.round() as u64;
    match n {
        0..60 => format!("{seconds:.1} s"),
        60..3600 => format!("{} min {:02} s", n / 60, n % 60),
        _ => format!("{} h {:02} min {:02} s", n / 3600, n / 60 % 60, n % 60),
    }
}

fn warning_text(r: &Report, warning: &slicer::Warning) -> String {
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

/// Why Studio's algorithms do not make the paths, with the object if there are others.
pub(super) fn obstacle_text(o: slicer::Obstacle, plate: &mesh::Plate) -> String {
    let others = plate.objects().iter().filter(|other| other.visible).count() > 1;
    match plate.get(o.object).filter(|_| others) {
        Some(object) => format!("{} ({})", o.reason, object.name),
        None => o.reason.to_owned(),
    }
}

/// The settings that ask for what only Studio's algorithms do.
fn need_studio(r: &Report) -> Vec<String> {
    let options: Vec<_> = r.plan.branches.iter().map(|b| r.options(b)).collect();
    let keys = profiles::OptionKey::ALL.into_iter();
    let keys = keys.filter(|key| options.iter().any(|o| key.needs_studio(o))).map(setting_name);
    keys.chain(r.plan.planning.needs_studio()).collect()
}

impl Slicer {
    fn warning_card(&self, r: &Report, cx: &mut Context<Self>) -> Div {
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
        if let Some(obstacle) = r.plan.obstacle {
            let why = obstacle_text(obstacle, &self.plate);
            panel = panel.child(hint(format!("Not planned with Studio's algorithms · {why}")));
            let ignored = need_studio(r);
            if !ignored.is_empty() {
                let ignored = format!("No effect without them · {}", ignored.join(" · "));
                panel = panel.child(hint(ignored).text_color(rgb(WARN)));
            }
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
                .when(layer.dwell_ms > 0, |d| {
                    d.child(prop_row(
                        "Cooling wait",
                        format!("{:.3} s", layer.dwell_ms as f64 / 1000.),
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
        let panel = match self.inspection {
            Some(Selection::Hook(i, step)) => panel.child(self.procedure_detail(r, b, i, step, cx)),
            Some(Selection::Geometry(f)) => {
                panel.child(detail(r, b, f, self.top_layer, self.slices.previous.as_ref()))
            }
            Some(key) => panel
                .child(stage_detail(r, b, key, LayerId(self.top_layer), self.slices.previous.as_ref()))
                .when(key == Selection::RouteCandidates, |panel| {
                    panel.child(self.route_picker(r, b, cx))
                })
                .when(
                    matches!(
                        key,
                        Selection::Commands
                            | Selection::Job
                            | Selection::Lifecycle
                            | Selection::Thermal
                            | Selection::Cooling
                            | Selection::ViewerTags
                            | Selection::Progress
                            | Selection::HookSchedule
                            | Selection::PrinterCommands
                            | Selection::Compose
                            | Selection::Gcode
                            | Selection::Listing
                            | Selection::Parse
                            | Selection::Replay
                            | Selection::CheckTravel
                            | Selection::CheckFlow
                            | Selection::CheckX1c
                            | Selection::ControlWords
                            | Selection::HookLines
                            | Selection::CheckLimits
                            | Selection::CheckLabels
                            | Selection::CheckMoves
                            | Selection::StudioListing
                            | Selection::PrintTime
                    ),
                    |d| {
                        d.child(
                            small_button("inspect-gcode", "Inspect G-code ›")
                                .text_color(rgb(ACCENT_HOVER))
                                .on_click(cx.listener(|s, _, _, cx| s.open_gcode(cx))),
                        )
                    },
                )
                .when(key == Selection::Validation && !warnings.is_empty(), |d| {
                    d.child(self.warning_card(r, cx))
                }),
            None => panel.child(hint("Select a node for settings and layer details.")),
        };
        match (&self.slices.profiles, self.inspection) {
            (Some((job, profile)), Some(key)) => panel.children(
                setting_sources(key, b, self.top_layer, job, profile, r)
                    .into_iter()
                    .map(hint),
            ),
            _ => panel,
        }
    }

    fn route_picker(&self, r: &Report, b: &Branch, cx: &mut Context<Self>) -> Div {
        let layer = LayerId(self.top_layer);
        let visits = r.run.output(&r.plan.schedule).unwrap();
        let slot = r.plan.branches.iter().position(|o| o.id == b.id).unwrap();
        let Some(i) = r
            .plan
            .planning
            .sequence
            .index_of(visits, slicer::Visit { slot, layer })
        else {
            return hint("No visit on this layer.");
        };
        let routes = r
            .run
            .layer_output(b.route_candidates.as_ref().unwrap(), layer)
            .unwrap();
        let selected = r
            .run
            .output(r.plan.route_selection.as_ref().unwrap())
            .unwrap();
        let winner = selected.decisions[i].candidate;
        let n = routes.costs.len();
        let index = self.route_index.filter(|&j| j < n).unwrap_or(winner);
        let cost = routes.costs[index];
        let xy =
            |[x, y]: slicer::Point| format!("{:.3}, {:.3} mm", x as f64 / 1000., y as f64 / 1000.);
        let label = if index == winner { " · selected" } else { "" };
        let info = div()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(step_button("prev-route", "‹", n > 1).on_click(cx.listener(
                        move |s, _, _, cx| {
                            s.route_index = Some((index + n - 1) % n);
                            cx.notify();
                        },
                    )))
                    .child(format!("Route {} / {n}{label}", index + 1))
                    .child(step_button("next-route", "›", n > 1).on_click(cx.listener(
                        move |s, _, _, cx| {
                            s.route_index = Some((index + 1) % n);
                            cx.notify();
                        },
                    ))),
            )
            .child(prop_row("Order", route_kind(routes.kinds[index])))
            .child(prop_row("Local entry", xy(cost.entry)))
            .child(prop_row("Local exit", xy(cost.exit)))
            .child(prop_row(
                "Internal XY",
                format!("{:.3} mm", cost.internal_nm as f64 / 1e6),
            ));
        walls::local_order(info, &r.plate.objects[slot], layer, &routes.orders[index])
    }
}

fn route_kind(kind: slicer::RouteKind) -> &'static str {
    match kind {
        slicer::RouteKind::Baseline => "Original",
        slicer::RouteKind::Endpoints => "Alternate endpoints",
        slicer::RouteKind::Islands => "Whole islands",
    }
}

/// Where the value of a setting without a number is from.
fn switch_source<'a>(switch: slicer::Switch, b: &Branch, job: &'a profiles::Job) -> &'a str {
    use slicer::Switch::*;
    let process = job.process.name.as_ref();
    let own = &job.overrides;
    let of_object = match switch {
        VerticalShells => b.overrides.vertical_shell.is_some(),
        FloatingShells => b.overrides.detect_floating_vertical_shell.is_some(),
        NarrowFill => b.overrides.detect_narrow_internal_solid_infill.is_some(),
        _ => false,
    };
    if of_object {
        return "Object override";
    }
    let (of_job, else_from) = match switch {
        VerticalShells => (own.vertical_shell.is_some(), process),
        FloatingShells => (own.detect_floating_vertical_shell.is_some(), process),
        NarrowFill => (own.detect_narrow_internal_solid_infill.is_some(), process),
        PrintSequence => (own.sequence.is_some(), process),
        ArcFitting | LoopDirection | SmoothSpeeds => (false, process),
        LayerRetraction => (own.retract_on_layer_change.is_some(), "Tool and filament"),
        InfillRetraction => (own.reduce_infill_retraction.is_some(), "Process and filament"),
        LiftStrategy => (own.hop_strategy.is_some(), "Tool and filament"),
        Wipe => (own.wipe.is_some(), "Tool and filament"),
        FirstLayerScan => (false, job.printer.name.as_ref()),
        OverhangFan | FullFanLayer | SlowLayerFan => {
            (false, job.materials[job.active_tool].name.as_ref())
        }
    };
    if of_job { "Job override" } else { else_from }
}

/// Read the settings bound to the displayed report. A newly selected
/// profile may still be evaluating while that report remains on screen.
fn setting_sources(
    key: Selection,
    b: &Branch,
    layer: usize,
    job: &profiles::Job,
    profile: &profiles::Resolved,
    report: &Report,
) -> Vec<String> {
    use crate::options::OptionEditor;
    use Feature::*;
    use Selection::*;
    use profiles::OptionKey::{BottomLayers, BridgeAngle, BridgeFlow, ThickBridges, TopLayers};
    match key {
        Gcode => {
            let fw = profile.options.planning.job.firmware;
            let source = if job.overrides.dialect.is_some() {
                "Job override"
            } else {
                &job.printer.name
            };
            return vec![
                format!("Dialect · {:?} · {source}", fw.dialect),
                format!(
                    "Machine origin · {:.2}, {:.2} mm",
                    fw.origin_um[0] as f64 / 1000.,
                    fw.origin_um[1] as f64 / 1000.
                ),
                format!(
                    "Tool offset · {:.3}, {:.3} mm",
                    fw.tool_offset_um[0] as f64 / 1000.,
                    fw.tool_offset_um[1] as f64 / 1000.
                ),
            ];
        }
        Order | RouteCandidates => {
            return vec![format!("Routing · {:?}", report.plan.planning.routing)];
        }
        SelectRoutes => return vec![format!("Sequence · {:?}", report.plan.planning.sequence)],
        Other => return vec![],
        _ => {}
    }
    let producer = match key {
        Geometry(f) => node(b, f),
        Shells => &b.cut.node,
        _ => key.port(report, b),
    };
    let inputs = report.setting_inputs(producer, LayerId(layer));
    let options = report.options(b);
    // These stages name all that they read.
    let mut lines: Vec<_> = inputs
        .switches
        .iter()
        .map(|switch| {
            let source = switch_source(*switch, b, job);
            format!("{} {} · {source}", switch.label(), switch.value(&options.planning))
        })
        .collect();
    if key == Transfers && report.plan.transfer_policy.is_some() && report.plan.planning.hop.height_um > 0 {
        let source = if job.overrides.hop_strategy.is_some() {
            "Job override"
        } else {
            "Tool and filament"
        };
        lines.push(format!("Lift strategy · {source}"));
    }
    if key == WipePaths {
        let source = if job.overrides.wipe.is_some() {
            "Job override"
        } else {
            "Tool and filament"
        };
        lines.push(format!("Wipe enabled · {source}"));
    }
    if matches!(key, InfillCrossings | InfillLinks | RetractGaps)
        || (key == Retraction && report.plan.transfer_policy.is_none())
    {
        let source = if job.overrides.reduce_infill_retraction.is_some() {
            "Job override"
        } else {
            "Process and filament"
        };
        lines.push(format!("Reduce infill retraction · {source}"));
        if matches!(key, Retraction | RetractGaps) {
            let source = if job.overrides.retract_on_layer_change.is_some() {
                "Job override"
            } else {
                "Tool and filament"
            };
            lines.push(format!("Layer retraction · {source}"));
        }
    }
    if matches!(key, Geometry(VerticalShell) | Reinforce) {
        let source = if b.overrides.vertical_shell.is_some() {
            "Object override"
        } else if job.overrides.vertical_shell.is_some() {
            "Job override"
        } else {
            &job.process.name
        };
        lines.push(format!("Vertical shell · {source}"));
    }
    if matches!(
        key,
        Geometry(
            NarrowArea
                | BandInterior
                | NarrowStrokes
                | SubTop
                | Concentric
                | SolidContinuity
                | SolidPaths
        )
    ) {
        let origin = |local: Option<bool>, global: Option<bool>| {
            if local.is_some() {
                "Object override"
            } else if global.is_some() {
                "Job override"
            } else {
                job.process.name.as_ref()
            }
        };
        lines.push(format!(
            "Narrow fill · {}",
            origin(
                b.overrides.detect_narrow_internal_solid_infill,
                job.overrides.detect_narrow_internal_solid_infill
            )
        ));
        if key == Geometry(SolidPaths) && b.solids.areas.is_some() {
            lines.push(format!(
                "Floating detection · {}",
                origin(
                    b.overrides.detect_floating_vertical_shell,
                    job.overrides.detect_floating_vertical_shell
                )
            ));
        }
    }
    if key == Validation {
        lines.push(format!("{} · Tool {}", job.printer.name, job.active_tool + 1));
        lines.extend(profile.warnings.iter().cloned());
    }
    let mut bead_source = None;
    if inputs.bead {
        let source = if job.overrides.bead_shape.is_some() {
            "Job override"
        } else {
            "Process default"
        };
        bead_source = Some(format!("{:?} bead · {source}", options.planning.bead_shape));
    }
    for field in inputs.numeric {
        let local = match field {
            profiles::OptionKey::Walls => b.overrides.walls.is_some(),
            profiles::OptionKey::Infill => b.overrides.density.is_some(),
            profiles::OptionKey::SingleTopWall => b.overrides.top_one_wall.is_some(),
            profiles::OptionKey::SingleFirstWall => b.overrides.only_one_wall_first_layer.is_some(),
            profiles::OptionKey::MonotonicSubTop => b.overrides.monotonic_sub_top.is_some(),
            profiles::OptionKey::MonotonicBottom => b.overrides.monotonic_bottom.is_some(),
            profiles::OptionKey::MonotonicTop => b.overrides.top_pattern.is_some(),
            profiles::OptionKey::MinimumSparseArea => {
                b.overrides.minimum_sparse_area_milli_mm2.is_some()
            }
            profiles::OptionKey::TopAreaThreshold => {
                b.overrides.top_area_threshold_percent.is_some()
            }
            profiles::OptionKey::ThinWalls => b.overrides.detect_thin_wall.is_some(),
            profiles::OptionKey::OverhangWalls => b.overrides.detect_overhang_wall.is_some(),
            profiles::OptionKey::GapFilter => b.overrides.filter_out_gap_fill_um.is_some(),
            profiles::OptionKey::SparsePattern => b.overrides.sparse_pattern.is_some(),
            profiles::OptionKey::InfillDirection => b.overrides.infill_degrees.is_some(),
            profiles::OptionKey::InfillConnectionLength => b.overrides.infill_connections.is_some(),
            profiles::OptionKey::WallSeam => b.overrides.seam.is_some(),
            profiles::OptionKey::SliceClosingRadius => b.overrides.slice_closing_radius_um.is_some(),
            profiles::OptionKey::SeamsAvoidOverhangs => {
                b.overrides.seam_placement_away_from_overhangs.is_some()
            }
            TopLayers => b.overrides.top_layers.is_some(),
            BottomLayers => b.overrides.bottom_layers.is_some(),
            BridgeAngle => b.is_native() && b.overrides.bridge_angle_degrees.is_some(),
            BridgeFlow => b.is_native() && b.overrides.bridge_flow_permille.is_some(),
            ThickBridges => b.is_native() && b.overrides.thick_bridges.is_some(),
            _ => false,
        };
        let source = if local {
            "Object override"
        } else {
            &profile.origins[&field]
        };
        let spec = field.spec();
        lines.push(format!("{} {} · {source}", spec.label, field.format(&options)));
    }
    if matches!(key, WallStarts | Geometry(Feature::GapStarts)) {
        let direction = match report.plan.planning.loop_direction {
            slicer::LoopDirection::Source => "Original winding",
            slicer::LoopDirection::Clockwise => "Clockwise",
            slicer::LoopDirection::CounterClockwise => "Counterclockwise",
        };
        lines.push(format!("Closed loops · {direction} · {}", job.process.name));
    }
    lines.extend(bead_source);
    lines
}

// Compare the local gaps between solid chains. Travel moves also include
// the approach, wipe and lift, which belong to later stages.
fn solid_gaps_mm(solids: &slicer::SolidPaths, order: &[slicer::LocalPath]) -> (f64, f64) {
    let length = |a: slicer::Point, b: slicer::Point| {
        ((a[0] - b[0]) as f64).hypot((a[1] - b[1]) as f64) / 1000.
    };
    let generated = solids
        .paths
        .array_windows()
        .map(|[a, b]| length(*a.points.last().unwrap(), b.points[0]))
        .sum();
    let mut routed = 0.;
    let mut last = None;
    for &path in order {
        if let slicer::LocalPath::Line {
            fill: slicer::Fill::Solid,
            index,
            reverse,
        } = path
        {
            let points = &solids.paths[index].points;
            let (a, b) = (points[0], *points.last().unwrap());
            let (start, end) = if reverse { (b, a) } else { (a, b) };
            if let Some(from) = last {
                routed += length(from, start);
            }
            last = Some(end);
        }
    }
    (generated, routed)
}

/// What the card of a stage tells about a layer: its result, then where it comes from and whether
/// it is new. A layer without one can have had one before an edit. None for a layer that the
/// object does not have.
fn result_rows(
    r: &Report,
    b: &Branch,
    key: Selection,
    layer: LayerId,
    previous: Option<&Previous>,
) -> Option<[Vec<slicer::Fact>; 2]> {
    let view = key.view(r, b)?;
    let of_object = view.object().is_some() || b.stage_views().any(|own| own.id == view.id);
    if of_object && b.layer_heights.result(&r.run, layer).is_none() {
        return None;
    }
    let mut origin = Vec::new();
    if let Some(event) = view.event(&r.run, layer) {
        origin.extend([
            ("Input", event.input.short()),
            ("Computation", event.key.short()),
            ("Output", event.output.short()),
        ]);
    }
    let hash = result_digest(r, view, layer);
    origin.push(("Layer output", hash.short()));
    if let Some((prior, reason)) = previous.and_then(|p| p.compare_result(r, b, view, layer)) {
        let diff = if prior == hash { "Same" } else { "Changed" };
        origin.push(("Previous output", format!("{diff} · {}", prior.short())));
        origin.push(("Changed inputs", reason));
    }
    Some([view.facts(&r.run, layer), origin])
}

fn stage_detail(
    r: &Report,
    b: &Branch,
    key: Selection,
    layer: LayerId,
    previous: Option<&Previous>,
) -> Div {
    let port = producer(r, key.port(r, b));
    let mut info = div()
        .flex()
        .flex_col()
        .gap_1()
        .rounded_md()
        .bg(rgb(FIELD_BG))
        .px_2()
        .py_1();
    if key == Selection::Shells {
        let audit = &r.run.output(&b.cut).unwrap().mesh;
        return info
            .child("Shells")
            .child(hint(
                "Measured during sectioning after mesh welding and orientation.",
            ))
            .child(prop_row("Connected surfaces", audit.shells.to_string()))
            .child(prop_row("Unsliced surfaces", audit.unsliced_shells.to_string()))
            .child(prop_row("Unbalanced edges", audit.unbalanced_edges.to_string()))
            .child(prop_row("Invalid faces", audit.invalid_faces.to_string()));
    }
    if key == Selection::Direction {
        return info
            .child("Scan direction")
            .child(hint("Even layer indices use X, odd indices use Y."))
            .child(prop_row("Feeds", "Top skin, bottom skin and infill"));
    }
    if matches!(key, Selection::Parse | Selection::Replay) {
        let stats = r.run.stats(port);
        return info
            .child(port.name)
            .child(hint(port.settings.clone()))
            .child(prop_row("Blocks", group_thousands(stats.logical)))
            .child(prop_row("Computed", group_thousands(stats.computed)))
            .child(prop_row("Reused", group_thousands(stats.reused)))
            .child(prop_row("Shared", group_thousands(stats.joined)));
    }
    let local = matches!(
        key,
        Selection::Split
            | Selection::Reinforce
            | Selection::SurfaceTypes
            | Selection::ShellSeams
            | Selection::BridgeCandidates
            | Selection::BridgeGuideLines
            | Selection::GuideContours
            | Selection::InfillContours
            | Selection::SparseWalks
            | Selection::BridgeGuides
            | Selection::DirectionGuides
            | Selection::AirDraft
            | Selection::BridgeAreas
            | Selection::BridgeDraft
            | Selection::Order
            | Selection::RouteCandidates
            | Selection::LocalTops
            | Selection::InfillCrossings
            | Selection::InfillLinks
            | Selection::WallBands
            | Selection::WallBeads
            | Selection::Islands
            | Selection::OuterLoops
            | Selection::TopWallLimits
            | Selection::WallOffsets
            | Selection::WallTransitions
            | Selection::ClassicFill
            | Selection::WallNesting
            | Selection::IslandOrder
            | Selection::TopSweep
            | Selection::SeamContours
            | Selection::SeamCandidates
            | Selection::SeamScores
            | Selection::SeamTargets
            | Selection::WallStarts
    );
    let header = |event: Option<&Event>| {
        let time = event.map(|event| div().text_color(rgb(outcome(event).1)).child(timing(event)));
        div()
            .flex()
            .justify_between()
            .child(div().font_weight(FontWeight::MEDIUM).child(port.name))
            .children(time)
    };
    let no_object = || hint("No object at this layer").text_color(rgb(WARN));
    if let Some(view) = key.view(r, b) {
        let Some([result, origin]) = result_rows(r, b, key, layer, previous) else {
            return info.child(no_object());
        };
        let rows = |rows: Vec<slicer::Fact>| rows.into_iter().map(|(label, value)| prop_row(label, value));
        return info
            .child(header(view.event(&r.run, layer)))
            .child(hint(port.settings.clone()))
            .children(rows(result))
            .child(hint(match key {
                Selection::LayerHeights => "The mesh gets cut in the middle of each layer.",
                Selection::StudioFan => "Studio's fan follows the layer time after the slowdown.",
                _ => "An algorithm of Bambu Studio, on its own integer grid.",
            }))
            .children(rows(origin));
    }
    let Some(event) = r.run.event(port, local.then_some(layer)) else {
        return info.child(no_object());
    };
    info = info.child(header(Some(event))).child(hint(port.settings.clone()));
    let visits = r.run.output(&r.plan.schedule).unwrap();
    match key {
        Selection::OuterLoops => {
            let outer = r
                .run
                .layer_output(&b.top_walls.as_ref().unwrap().outer, layer)
                .unwrap();
            info = info
                .child(prop_row("Outer loops", outer.walls.loops.len().to_string()))
                .child(hint(
                    "The outer centre lines are independent of exposed top areas.",
                ));
        }
        Selection::TopWallLimits => {
            let zones = r
                .run
                .layer_output(&b.top_walls.as_ref().unwrap().zones, layer)
                .unwrap();
            info = info
                .child(prop_row(
                    "Whole layer",
                    if zones.single { "One wall" } else { "Normal" },
                ))
                .child(prop_row("Top fill loops", zones.fill.len().to_string()))
                .child(prop_row(
                    "Inner boundary",
                    zones.inner.fingerprint().short(),
                ))
                .child(hint(
                    "Reserve exposed top fill while keeping bridge banks and narrow gaps.",
                ));
        }
        Selection::ClassicFill => {
            let fill = r
                .run
                .layer_output(b.classic_fill.as_ref().unwrap(), layer)
                .unwrap();
            let projected = r.run.layer_output(&b.interior, layer).unwrap();
            info = info
                .child(prop_row("10 nm boundary", fill.fingerprint().short()))
                .child(prop_row("1 µm projection", projected.fingerprint().short()))
                .child(hint("Classic walls retain the overlap boundary for vertical shell projection. Select Project fill to inspect the shared skin and infill outline."));
        }
        Selection::WallOffsets => {
            let raw = r.run.layer_output(&b.raw_walls, layer).unwrap();
            info = info
                .child(prop_row("Loops", group_thousands(raw.loops.len())))
                .child(prop_row(
                    "Segments",
                    group_thousands(raw.loops.iter().map(|w| w.points.len()).sum()),
                ))
                .child(prop_row("Unmodified walls", raw.fingerprint().short()))
                .child(hint(
                    "The full offsets also define the interior for skins and infill.",
                ));
        }
        Selection::WallTransitions => {
            let cuts = r
                .run
                .layer_output(b.wall_transitions.as_ref().unwrap(), layer)
                .unwrap();
            let raw = r.run.layer_output(&b.raw_walls, layer).unwrap();
            info = walls::transitions(info, raw, cuts);
        }
        Selection::SeamContours => {
            let contours = r
                .run
                .layer_output(b.seam_contours.as_ref().unwrap(), layer)
                .unwrap();
            info = walls::seam_contours(info, contours);
        }
        Selection::SeamVisibility
        | Selection::SeamCandidates
        | Selection::SeamScores
        | Selection::SeamAlignment => {
            info = walls::seams(info, r, b.seams.as_ref().unwrap(), key, layer);
        }
        Selection::SeamTargets => {
            let targets = r.run.layer_output(&b.seams.as_ref().unwrap().targets, layer).unwrap();
            info = walls::targets(info, r.run.layer_output(&b.walls, layer).unwrap(), targets);
        }
        Selection::WallStarts => {
            let starts = r.run.layer_output(&b.wall_starts, layer).unwrap();
            let walls = if let Some(port) = &b.wall_bands {
                &r.run.layer_output(port, layer).unwrap().walls
            } else {
                r.run.layer_output(&b.walls, layer).unwrap()
            };
            info = walls::starts(info, walls, starts);
        }
        Selection::TopSweep => {
            let raster = b.top_raster.as_ref().unwrap();
            let rows = r.run.layer_output(&raster.rows, layer).unwrap();
            let sweep = r.run.layer_output(&raster.sweep, layer).unwrap();
            info = info
                .child(prop_row("Top rows", sweep.order.len().to_string()))
                .child(prop_row("Contour dependencies", rows.contour_links().to_string()))
                .child(prop_row("Spacing links", sweep.links.len().to_string()))
                .child(hint("Spacing links affect gap detection only. Select Unfilled top to see the remaining pockets."));
            if rows.interval_passes() != 0 {
                info = info
                    .child(prop_row(
                        "Passes using row overlap",
                        rows.interval_passes().to_string(),
                    ))
                    .child(hint(
                        "An ambiguous crossing count prevented contour ordering on these passes.",
                    ));
            }
        }
        Selection::IslandOrder => {
            let islands = r
                .run
                .layer_output(b.island_order.as_ref().unwrap(), layer)
                .unwrap();
            info = walls::island_order(info, islands);
        }
        Selection::WallNesting => {
            let tree = r
                .run
                .layer_output(b.wall_nesting.as_ref().unwrap(), layer)
                .unwrap();
            if tree.roots.is_empty() {
                info = info.child(hint("No usable wall groups. Keep depth ordering."));
            } else {
                info = info
                    .child(prop_row("Wall islands", group_thousands(tree.roots.len())))
                    .child(prop_row("Hole loops", group_thousands(tree.holes())))
                    .child(hint("Nest inner and outer walls before assigning fill. Seam and infill edits reuse this hierarchy."));
            }
        }
        Selection::ShellSeams => {
            let paths = r.run.layer_output(&b.solids.seamed, layer).unwrap();
            info=info.child(prop_row("Chains",paths.paths.len().to_string()))
                .child(hint("Choose starts on supported stretches before trimming the seam. Rate changes keep the same path order."));
        }
        Selection::BridgeCandidates => {
            if let Some(b) = &b.bridges
                && let Some(p) = r.run.layer_output(&b.candidates, layer)
            {
                // The graph folds the per-layer Bridge inputs projection
                // into Bridge seeds. Show its configured air settings here.
                info = info
                    .child(hint(port.inputs[0].settings.clone()))
                    .child(prop_row("Over sparse", p.internal.len().to_string()))
                    .child(prop_row("Over air", p.external.len().to_string()))
                    .child(hint(
                        "Air bridges use the banks before top expansion and sparse pocket promotion. Internal bridges use the resulting fill areas.",
                    ));
            }
        }
        Selection::SparseWalks => {
            if let Some(paths) = b
                .sparse_walks
                .as_ref()
                .and_then(|p| r.run.layer_output(p, layer))
            {
                info = info
                    .child(prop_row("Turn selection", if paths.on_lattice { "10 nm grid" } else { "1 µm grid" }))
                    .child(prop_row("Contour turns", paths.paths.turns.to_string()))
                    .child(prop_row("Original segments", paths.paths.segments().count().to_string()))
                    .child(hint("Fit sparse paths uses the original crossings when available. It checks the printed chords against the walls and restores both free ends if a turn fails."));
                info = walls::sparse_paths(info, &paths.paths, None);
            }
        }
        Selection::GuideContours | Selection::InfillContours => {
            let contours = if key == Selection::GuideContours {
                b.bridges.as_ref().and_then(|b| b.guide_contours.as_ref())
            } else {
                b.sparse_contours.as_ref()
            };
            if let Some(p) = contours.and_then(|port| r.run.layer_output(port, layer)) {
                let (ends, turns) = p.rings();
                info = info
                    .child(prop_row("Boundary", if p.solid_first == Some(true) { "Classic · solid first · 10 nm" } else if p.solid_first.is_some() { "Classic minus shell · 10 nm" } else if p.classic_boundary { "Classic fill · 10 nm" } else { "Sparse mask · 1 µm" }))
                    .child(prop_row("Free end contours", ends.to_string()))
                    .child(prop_row("Turn contours", turns.to_string()))
                    .child(prop_row("Turns · 10 nm", p.turns_fingerprint().short()))
                    .child(hint(if key == Selection::GuideContours {
                        "Automatic bridge direction uses the turn contours from the layer below. The support checks still use deposited strands."
                    } else if b.sparse_walks.is_some() {
                        "Sparse walk selects turns on these contours. Fit sparse paths checks them against the printed walls."
                    } else {
                        "Select Connect infill to see the chosen turns on these contours."
                    }));
                info = walls::sparse_contours(info, p);
            }
        }
        Selection::BridgeGuideLines => {
            if let Some(b) = &b.bridges
                && let Some(p) = r.run.layer_output(&b.guide_lines, layer)
            {
                info = info
                    .child(prop_row("Clipped lines", p.segments.len().to_string()))
                    .child(hint("The next layer requests these lines before bridge expansion changes the sparse area."));
            }
        }
        Selection::BridgeGuides => {
            if let Some(b) = &b.bridges
                && let Some(p) = r.run.layer_output(&b.guides, layer)
            {
                info = info
                    .child(prop_row("Guide chains", p.chains.len().to_string()))
                    .child(prop_row("Turns", p.turns.to_string()))
                    .child(hint("These provisional strands guide bridges one layer above. Final infill follows bridge and rim placement."));
            }
        }
        Selection::DirectionGuides => {
            if let Some(port) = b.bridges.as_ref().and_then(|b| b.direction_guides.as_ref())
                && let Some(guides) = r.run.layer_output(port, layer)
            {
                let segments = guides.segments();
                info = info.child(prop_row("Guide segments", segments.to_string()));
                if segments > 0 {
                    let (source, message) = if guides.on_lattice {
                        (
                            "10 nm intersections",
                            "The next layer uses this walk to locate anchors even with a fixed angle. Contact checks use deposited paths.",
                        )
                    } else {
                        (
                            "Original walk with inset corners",
                            "Only the automatic angle vote uses recovered corners. The original walk supplies the bridge anchors.",
                        )
                    };
                    info = info
                        .child(prop_row(
                            "Row pitch",
                            format!("{:.2} µm", guides.pitch_nm as f64 / 1000.),
                        ))
                        .child(prop_row("Coordinates", source))
                        .child(hint(message));
                }
            }
        }
        Selection::BridgeDraft | Selection::AirDraft => {
            if let Some(b) = &b.bridges {
                let (port, message) = if key == Selection::AirDraft {
                    (
                        &b.air_draft,
                        "Fit each span on its expanded bank. Check support before simplifying turns and keep the path inside its mask.",
                    )
                } else {
                    (
                        &b.proposed,
                        "Fit rows to the clipped span. Check turns and extensions against the sparse strands and solid paths below.",
                    )
                };
                if let Some(p) = r.run.layer_output(port, layer) {
                    info = info
                        .child(prop_row("Proposed lines", p.lines().to_string()))
                        .child(prop_row("Bridge islands", p.islands().to_string()));
                    if p.fine_islands() > 0 {
                        info = info.child(prop_row(
                            "Islands on 10 nm grid",
                            p.fine_islands().to_string(),
                        ));
                    }
                    if p.islands() > 0 {
                        let mut sweeps = p
                            .sweep_degrees()
                            .take(3)
                            .map(|deg| format!("{deg}°"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        if p.islands() > 3 {
                            sweeps.push_str(" …");
                        }
                        info = info.child(prop_row("Scan angles", sweeps));
                    }
                    info = info.child(hint(message));
                }
            }
        }
        Selection::BridgeAreas => {
            info = info.child(hint("Separate supported skin, solid fill over sparse infill and open-air spans. Each area is printed once."));
            if let Some(b) = &b.bridges
                && let Some(a) = r.run.layer_output(&b.areas, layer)
            {
                info = info
                    .child(prop_row(
                        "Spans for rims below",
                        a.rim_spans.len().to_string(),
                    ))
                    .child(prop_row("Internal loops", a.internal.len().to_string()))
                    .child(prop_row("Over air", a.external.len().to_string()))
                    .child(prop_row("Landing mask", a.landings.fingerprint().short()));
                if a.guide_segments > 0 || !a.internal_surfaces.is_empty() {
                    let directions = a
                        .internal_surfaces
                        .iter()
                        .map(|s| format!("{}°", s.direction.0 as f64 / 1000.))
                        .collect::<Vec<_>>()
                        .join(", ");
                    info = info
                        .child(prop_row("Clipped guides", a.guide_segments.to_string()))
                        .child(prop_row(
                            "Direction samples",
                            a.direction_samples.to_string(),
                        ));
                    if a.direction_samples > 0 {
                        info = info.child(prop_row(
                            "Samples with 10 nm Classic boundary",
                            a.fine_direction_samples.to_string(),
                        ));
                    }
                    if !directions.is_empty() {
                        info = info.child(prop_row("Internal angles", directions));
                    }
                }
            }
        }
        Selection::Split | Selection::Reinforce | Selection::SurfaceTypes => {
            let port = if key == Selection::SurfaceTypes {
                b.surfaces.as_ref().unwrap()
            } else if key == Selection::Reinforce {
                &b.vertical_shell.as_ref().unwrap().areas
            } else {
                &b.fill_areas
            };
            let split = r.run.layer_output(port, layer).unwrap();
            if let Some(area) = &split.internal {
                info = info.child(prop_row(
                    "Internal solid",
                    format!("{} loops · {}", area.len(), area.fingerprint().short()),
                ));
            }
            for (f, area) in [
                (Feature::SparseArea, &split.sparse),
                (Feature::TopArea, &split.top),
                (Feature::BottomArea, &split.bottom),
            ] {
                info = info.child(prop_row(
                    f.label(),
                    format!("{} loops · {}", area.len(), area.fingerprint().short()),
                ));
            }
        }
        Selection::InfillCrossings => {
            let checks = r
                .run
                .layer_output(b.infill_crossings.as_ref().unwrap(), layer)
                .unwrap();
            info = info
                .child(prop_row("Fill transfers", group_thousands(checks.candidates)))
                .child(prop_row("Start outside", group_thousands(checks.outside)))
                .child(prop_row("Boundary or wall contact", group_thousands(checks.crossed)))
                .child(prop_row("Clear", group_thousands(checks.clear.len())))
                .child(hint("Check the direct move before wiping against the internal region and all perimeter lines on this layer."));
        }
        Selection::InfillLinks => {
            let links = r
                .run
                .layer_output(b.infill_links.as_ref().unwrap(), layer)
                .unwrap();
            info = info
                .child(prop_row("Below travel threshold", group_thousands(links.short)))
                .child(prop_row("Sustained wall proximity", group_thousands(links.near_wall)))
                .child(prop_row("Eligible", group_thousands(links.eligible.len())))
                .child(hint("Only matching same-object, same-layer fill moves skip retraction after placement. Short moves use the ordinary travel threshold."));
        }
        Selection::RouteCandidates => {
            let routes = r
                .run
                .layer_output(b.route_candidates.as_ref().unwrap(), layer)
                .unwrap();
            info = info.child(prop_row("Local routes", routes.costs.len().to_string()));
            if let Some(tree) = b
                .wall_nesting
                .as_ref()
                .and_then(|p| r.run.layer_output(p, layer))
            {
                info = info
                    .child(prop_row("Wall islands", tree.roots.len().to_string()))
                    .child(prop_row("Hole loops", tree.holes().to_string()));
            }
            info = info.child(hint("Route 1 keeps the original endpoints. Browsing alternatives leaves the print unchanged."));
        }
        Selection::SelectRoutes => {
            let selected = r
                .run
                .output(r.plan.route_selection.as_ref().unwrap())
                .unwrap();
            let mm = |n: u128| format!("{:.3} mm", n as f64 / 1e6);
            info = info
                .child(prop_row("Baseline XY", mm(selected.baseline_nm)))
                .child(prop_row("Selected XY", mm(selected.total_nm())))
                .child(prop_row(
                    "Plate saving",
                    mm(selected.baseline_nm - selected.total_nm()),
                ));
            let slot = r.plan.branches.iter().position(|o| o.id == b.id).unwrap();
            let Some(i) = r
                .plan
                .planning
                .sequence
                .index_of(visits, slicer::Visit { slot, layer })
            else {
                return info.child(hint("No visit on this layer."));
            };
            let decision = selected.decisions[i];
            let routes = r
                .run
                .layer_output(b.route_candidates.as_ref().unwrap(), layer)
                .unwrap();
            let cost = routes.costs[decision.candidate];
            let minimum = routes.costs.iter().map(|c| c.internal_nm).min().unwrap();
            let outgoing = selected.decisions.get(i + 1).map_or(0, |d| d.incoming_nm);
            info = info
                .child(prop_row("Visit", format!("{} / {}", i + 1, visits.len())))
                .child(prop_row(
                    "Selected route",
                    format!("{} / {}", decision.candidate + 1, routes.costs.len()),
                ))
                .child(prop_row("Order", route_kind(routes.kinds[decision.candidate])))
                .child(prop_row(
                    "Incoming XY",
                    mm(u128::from(decision.incoming_nm)),
                ))
                .child(prop_row("Within visit", mm(u128::from(cost.internal_nm))))
                .child(prop_row("Outgoing XY", mm(u128::from(outgoing))))
                .child(prop_row("Through this visit", mm(decision.cumulative_nm)));
            info = info.child(hint(if cost.internal_nm > minimum {
                format!("This route spends {} more inside the visit to shorten links to neighbouring visits.", mm(u128::from(cost.internal_nm - minimum)))
            } else {
                "This route also has the shortest internal gaps among the candidates.".into()
            }));
            info = walls::order(info, &r.machine.print, b.id, layer);
        }
        Selection::Order => {
            let paths = r.run.layer_output(&b.order, layer).unwrap();
            info = info.child(prop_row("Ordered paths", group_thousands(paths.len())));
            if b.route_candidates.is_some() {
                info = info.child(hint("This is the baseline. Open Local routes to inspect alternative entries and exits."));
                let part = r.plate.objects.iter().find(|o| o.id == b.id).unwrap();
                info = walls::local_order(info, part, layer, paths);
            } else {
                info = walls::order(info, &r.machine.print, b.id, layer);
            }
            let solids = r.run.layer_output(&b.solids.seamed, layer).unwrap();
            if solids.paths.len() > 1 {
                let (before, after) = solid_gaps_mm(solids, paths);
                info = info
                    .child(prop_row("Solid XY gaps", format!("{before:.1} → {after:.1} mm")))
                    .child(hint("Direct XY gaps in the solid path sequence. Excludes intervening features, approach, wipe and lift."));
            }
            if let Some(slicer::LocalPath::Wall { index, .. }) = paths.first() {
                let [x, y] = r.run.layer_output(&b.wall_starts, layer).unwrap().loops[*index].entry;
                info = info.child(prop_row(
                    "First local seam",
                    format!("{:.3}, {:.3} mm", x as f64 / 1000., y as f64 / 1000.),
                ));
            }
        }
        Selection::Plate => {
            let slot = r.plate.objects.iter().position(|o| o.id == b.id).unwrap();
            let placements = r.run.output(&r.plan.placements).unwrap();
            let [u, v] = placements[slot].source_offset();
            let [x, y] = r.plate.objects[slot].offset();
            info = info
                .child(prop_row("Mesh XY", format!("{u:.5}, {v:.5} mm")))
                .child(prop_row("Path XY", format!("{x:.3}, {y:.3} mm")));
        }
        Selection::Schedule => {
            info = info.child(prop_row("Nonempty visits", group_thousands(visits.len())));
            let slot = r.plate.objects.iter().position(|o| o.id == b.id).unwrap();
            let visit = r
                .plan
                .planning
                .sequence
                .index_of(visits, slicer::Visit { slot, layer });
            if let Some(i) = visit {
                for (label, index) in [
                    ("Previous", i.checked_sub(1)),
                    ("Current", Some(i)),
                    ("Next", Some(i + 1)),
                ] {
                    let value = match index {
                        Some(j) if j < visits.len() => {
                            let v = visits[j];
                            format!("#{} · Object {} · Layer {}", j + 1, v.slot + 1, v.layer.0 + 1)
                        }
                        _ => "—".into(),
                    };
                    info = info.child(prop_row(label, value));
                }
            } else {
                info = info.child(hint("No visit for this object and layer"));
            }
        }
        Selection::Deposits => {
            let plan = r.run.output(&r.plan.deposits).unwrap();
            info = info
                .child(prop_row("Deposits", group_thousands(plan.deposits.len())))
                .child(prop_row("Gaps", group_thousands(plan.gaps.len())))
                .child(prop_row(
                    "Top row links",
                    group_thousands(plan.gaps.iter().filter(|g| g.top_link).count()),
                ));
        }
        Selection::RetractGaps => {
            let choices = r
                .run
                .output(&r.plan.transfer_policy.as_ref().unwrap().decisions)
                .unwrap();
            for (name, decision) in [
                ("Retract", slicer::RetractionDecision::Retract),
                ("Within internal fill", slicer::RetractionDecision::Infill),
                ("Within top pass", slicer::RetractionDecision::TopLink),
                ("Direct", slicer::RetractionDecision::Direct),
            ] {
                info = info.child(prop_row(
                    name,
                    group_thousands(choices.iter().filter(|&&d| d == decision).count()),
                ));
            }
            info = info.child(hint("Uses the original gap before wiping or lifting."));
        }
        Selection::Crossings => {
            let policy = r.plan.transfer_policy.as_ref().unwrap();
            let crossings = r.run.output(policy.crossings.as_ref().unwrap()).unwrap();
            for (name, choice) in [
                ("Clear", slicer::Crossing::Clear),
                ("Overhang", slicer::Crossing::Overhang),
                ("Skipped", slicer::Crossing::Skipped),
            ] {
                info = info.child(prop_row(
                    name,
                    group_thousands(crossings.iter().filter(|&&c| c == choice).count()),
                ));
            }
            info = info.child(hint(
                "For same-layer retractions, Auto checks the original gap up to the 3° climb distance and 0.4 mm below departure. The lift starts after wiping.",
            ));
        }
        Selection::WipePaths => {
            let paths = r
                .run
                .output(r.plan.transfer_policy.as_ref().unwrap().wipes.as_ref().unwrap())
                .unwrap();
            info = info
                .child(prop_row(
                    "Wiped gaps",
                    group_thousands(paths.iter().filter(|p| !p.is_empty()).count()),
                ))
                .child(hint(
                    "Follows the wall from its seam when the first bead supports the departure. Other strokes wipe backward.",
                ));
        }
        Selection::WipeLimits => {
            let rates = r.run.output(&r.plan.feature_speed).unwrap();
            let capped = r
                .machine
                .retraction
                .wipes
                .iter()
                .filter(|w| r.machine.speed[w.index].actual_mm_s < rates[w.index].actual_mm_s)
                .count();
            info = info
                .child(prop_row("Capped wipe moves", group_thousands(capped)))
                .child(hint(
                    "Wipe speed respects the retraction and extruder speed limits.",
                ));
        }
        Selection::CheckTravel => {
            let audit = r.transfer_audit().unwrap();
            info = info
                .child(prop_row("Checked gaps", group_thousands(audit.gaps)))
                .child(prop_row("Pairs", group_thousands(audit.pairs)))
                .child(prop_row("Wipes", group_thousands(audit.wipes)))
                .child(prop_row(
                    "Forward wall wipes",
                    group_thousands(audit.loop_wipes),
                ))
                .child(prop_row("Issues", group_thousands(audit.issues.len())));
            for issue in &audit.issues {
                info = info.child(hint(issue.message.clone()).text_color(rgb(WARN)));
            }
        }
        Selection::Transfers => {
            let transfers = r.run.output(&r.plan.transfers).unwrap();
            for (name, kind) in [
                ("Normal", slicer::LiftKind::Normal),
                ("Sloped", slicer::LiftKind::Slope),
                ("Spiral", slicer::LiftKind::Spiral),
            ] {
                info = info.child(prop_row(
                    name,
                    group_thousands(transfers.iter().filter(|t| t.kind == kind).count()),
                ));
            }
            info = info
                .child(prop_row("Transfers", group_thousands(transfers.len())))
                .child(prop_row(
                    "Lifted",
                    group_thousands(transfers.iter().filter(|t| t.lift_um > 0).count()),
                ))
                .child(prop_row("XYZ moves", group_thousands(r.machine.print.travels)))
                .child(hint(
                    "Retraction, acceleration and motion share each transfer’s move range.",
                ));
        }
        Selection::Travel => {
            let plan = &r.machine.print;
            info = info
                .child(prop_row(
                    "Extrusions",
                    group_thousands(plan.moves.len() - plan.travels),
                ))
                .child(prop_row("Travel moves", group_thousands(plan.travels)));
        }
        Selection::Extrusion => {
            let volumes = &r.machine.extrusion.volumes;
            info = info
                .child(hint("Nominal rectangular bead · width × height × length"))
                .child(prop_row("Material", format!("{:.2} mm³", volumes.total_mm3)))
                .child(prop_row(
                    "Largest deposit",
                    format!("{:.3} mm³", volumes.peak_mm3),
                ))
                .child(prop_row("Volumes for Filament", volumes.fingerprint().short()))
                .child(prop_row(
                    "Flow demand for Speed",
                    r.machine.extrusion.demand.fingerprint().short(),
                ));
        }
        Selection::Filament => {
            let filament = &r.machine.filament;
            info = info
                .child(hint(
                    "Divide volume by filament area. Retract and prime distances stay fixed.",
                ))
                .child(prop_row(
                    "Filament",
                    format!("{:.2} mm", filament.usage.filament_mm),
                ))
                .child(prop_row(
                    "Most filament in one move",
                    format!("{:.3} mm", filament.usage.peak_filament_mm),
                ))
                .child(prop_row(
                    "Mapping for G-code",
                    filament.mapping.fingerprint().short(),
                ))
                .child(prop_row(
                    "Consumption for Estimate",
                    filament.usage.fingerprint().short(),
                ));
        }
        Selection::Overhangs => {
            let ids = r.run.output(&r.plan.overhangs).unwrap();
            let mm: f64 = ids
                .iter()
                .map(|w| r.machine.extrusion.deposits[w.index].length_mm)
                .sum();
            let count = |band| group_thousands(ids.iter().filter(|w| w.band == band).count());
            let partial = ids
                .iter()
                .filter(|w| matches!(w.band, slicer::WallBand::Partial(_)))
                .count();
            info = info
                .child(prop_row("Partial wall moves",group_thousands(partial)))
                .child(prop_row("Straight spans",count(slicer::WallBand::Span)))
                .child(prop_row("Unsupported wall moves",count(slicer::WallBand::Unsupported)))
                .child(prop_row("Path length",format!("{mm:.2} mm")))
                .child(hint("Speed uses the local support class in print order. Only straight gaps with two landings may use the bridge speed."));
        }
        Selection::Speed => {
            info = info
                .child(hint("Flow demand uses line area and feature type. Filament diameter only affects feed length."))
                .child(prop_row("Highest request", crate::playback::speed_text(r.machine.kinematics.totals.requested_mm_s)))
                .child(prop_row(
                    "Flow-limited moves",
                    group_thousands(r.machine.kinematics.flow_limited),
                ));
        }
        Selection::Retraction => {
            info = info
                .child(prop_row(
                    "Retract and prime pairs",
                    group_thousands(r.machine.retraction.pairs()),
                ))
                .child(prop_row(
                    "Coordinated wipe moves",
                    group_thousands(r.machine.retraction.wipes.len()),
                ))
                .child(prop_row(
                    "Infill pairs saved",
                    group_thousands(r.machine.retraction.skipped.len()),
                ))
                .child(prop_row("Time", duration(r.machine.retraction.seconds())))
                .child(hint("One pair per qualifying travel, including any lift."));
        }
        Selection::LocalTops => {
            let lines = r
                .run
                .layer_output(b.exposed_tops.as_ref().unwrap(), layer)
                .unwrap();
            info = info
                .child(prop_row("Exposed strokes on layer", group_thousands(lines.len())))
                .child(hint(
                    "Coverage uses this object's next section, before placement or routing.",
                ));
        }
        Selection::Gate(_) | Selection::Eligibility | Selection::ExportFile => {
            if let Some(issue) = key.failure(r) {
                info = info.child(hint(issue.to_owned()).text_color(rgb(WARN)));
            } else {
                info = info.child(hint("Passed for this listing").text_color(rgb(ACCENT_HOVER)));
            }
        }
        Selection::ControlWords => {
            let words = r.controller_words().unwrap();
            info = info
                .child(prop_row("Setup commands", group_thousands(words.setup_count())))
                .child(prop_row(
                    "Model rate changes",
                    group_thousands(words.change_count()),
                ))
                .child(prop_row(
                    "Unexpected commands",
                    group_thousands(words.unexpected_count()),
                ));
        }
        Selection::HookLines => {
            let lines = r.hook_lines().unwrap();
            info = info
                .child(prop_row("Executable lines", group_thousands(lines.line_count())))
                .child(prop_row(
                    "Layer change lines",
                    group_thousands(lines.line_count() - lines.fixed.len()),
                ))
                .child(prop_row(
                    "Vendor policy lines",
                    group_thousands(lines.fixed.len()),
                ));
        }
        Selection::ExposedTops => {
            let surface = r
                .run
                .output(r.plan.acceleration.as_ref().unwrap().exposed.as_ref().unwrap())
                .unwrap();
            info=info.child(prop_row("Exposed strokes",group_thousands(surface.len())))
                .child(hint("A top-fill stroke uses surface acceleration if any of its centerline is exposed to air on the next layer."));
        }
        Selection::Acceleration => {
            let a = r.run.output(&r.plan.acceleration.as_ref().unwrap().plan).unwrap();
            info = info
                .child(prop_row("Approach", format!("{} mm/s²", a.approach_mm_s2)))
                .child(prop_row("XYZ moves", group_thousands(a.mm_s2.len())))
                .child(hint(
                    "Selected layer · moves by requested acceleration before axis limits",
                ));
            let mut bins = std::collections::BTreeMap::new();
            for (&rate, m) in a.mm_s2.iter().zip(&r.machine.print.moves) {
                if m.layer == layer {
                    *bins.entry(rate).or_insert(0usize) += 1;
                }
            }
            for (rate, count) in bins {
                info = info.child(hint(format!("{rate} mm/s² · {} moves", group_thousands(count))));
            }
        }
        Selection::Limits => {
            info = info
                .child(hint(
                    "Axis speed and acceleration limits are projected onto each move direction.",
                ))
                .child(prop_row("Moves", group_thousands(r.machine.limits.len())));
        }
        Selection::Kinematics | Selection::Slowdown => {
            let nominal = r.plan.nominal.as_ref().and_then(|port| r.run.output(port));
            let motion = nominal
                .filter(|_| key == Selection::Kinematics)
                .unwrap_or(&r.machine.kinematics);
            info = info
                .child(prop_row("XYZ time", duration(motion.totals.seconds)))
                .child(prop_row(
                    "Peak speed",
                    format!("{:.2} mm/s", motion.totals.peak_mm_s),
                ))
                .child(prop_row(
                    "Axis-limited feeds",
                    group_thousands(motion.axis_limited),
                ))
                .child(prop_row(
                    "Moves below feed ceiling",
                    group_thousands(motion.acceleration_limited),
                ));
            if let Some(nominal) = nominal.filter(|_| key == Selection::Slowdown) {
                info = info
                    .child(prop_row("Nominal XYZ time", duration(nominal.totals.seconds)))
                    .child(prop_row(
                        "Slowed extrusions",
                        group_thousands(motion.slowed_moves),
                    ))
                    .child(prop_row("Layer waits", group_thousands(motion.waits.len())))
                    .child(prop_row(
                        "Below cooling target",
                        group_thousands(r.cooling.controls.iter().filter(|c| c.shortfall_ms > 0).count()),
                    ));
            }
            if motion.fingerprint() == r.machine.kinematics.fingerprint() {
                info = info
                    .child(prop_row(
                        "Highest move average",
                        format!("{:.2} mm/s", r.run.value.peaks.average_mm_s),
                    ))
                    .child(prop_row(
                        "Peak flow",
                        format!("{:.2} mm³/s", r.run.value.peaks.flow_mm3_s),
                    ))
                    .child(hint("Compare Req. speed and Avg. speed on the same scale."));
            } else {
                info = info.child(hint("Before cooling · viewport shows final motion."));
            }
        }
        Selection::Thermal => {
            info = info
                .child(prop_row("Layer visits", group_thousands(r.thermal.len())))
                .child(hint(
                    "Initial targets wait at startup. Later target changes are non-blocking.",
                ));
        }
        Selection::LayerTimes => {
            info = info.child(prop_row("Layer visits", group_thousands(r.layer_times.len())));
            if let Some(t) = run_of(r, Some(b.id), layer).map(|i| &r.layer_times[i]) {
                let done = t.duration_ms as f64 / 1000.;
                info = info.child(match t.nominal_ms {
                    Some(ms) => prop_row(
                        "Nominal → final",
                        format!("{:.3} → {done:.3} s", ms as f64 / 1000.),
                    ),
                    None => prop_row("After Studio’s cooling", format!("{done:.3} s")),
                });
            }
        }
        Selection::Cooling => {
            info = info
                .child(prop_row(
                    "Layer visits",
                    group_thousands(r.cooling.controls.len()),
                ))
                .child(prop_row(
                    "Cooling waits",
                    format!("{:.3} s", r.machine.kinematics.waiting_seconds()),
                ))
                .child(hint(if r.plan.studio.is_some() {
                    "Fan speed follows Studio's layer time after the slowdown. Select Part fan for each layer."
                } else {
                    "Fan speed follows layer time before slowdown and waits."
                }));
        }
        Selection::Lifecycle => {
            let life = r.run.output(&r.plan.lifecycle).unwrap();
            if r.plan.composition.is_some() {
                info = info.child(hint("The X1 Carbon listing keeps the first path position and replaces the other lifecycle actions."));
            }
            for action in life.startup.iter().chain(&life.shutdown) {
                info = info.child(hint(action.description()));
            }
        }
        Selection::Job => {
            info = info
                .child(prop_row(
                    "Motion commands",
                    group_thousands(r.job.body.steps.len()),
                ))
                .child(prop_row("Machine events", group_thousands(r.job.events.len())))
                .child(hint(if r.plan.composition.is_some() {
                    "Compose selects events from this generic job for the X1 Carbon listing."
                } else {
                    "Browse startup, layer changes and shutdown in the G-code inspector."
                }));
        }
        Selection::WallBeads => {
            let beads = r
                .run
                .layer_output(b.wall_beads.as_ref().unwrap(), layer)
                .unwrap();
            let walls = match &b.wall_bands {
                Some(bands) => &r.run.layer_output(bands, layer).unwrap().walls,
                None => r.run.layer_output(&b.walls, layer).unwrap(),
            };
            let starts = r.run.layer_output(&b.wall_starts, layer).unwrap();
            info = walls::beads(info, walls, starts, beads);
        }
        Selection::WallBands => {
            let a = r.run.layer_output(b.wall_bands.as_ref().unwrap(), layer).unwrap();
            let total: usize = a.walls.loops.iter().map(|w| w.points.len()).sum();
            info=info.child(prop_row("Original segments",group_thousands(total-a.splits)))
                .child(prop_row("New split points",group_thousands(a.splits)))
                .child(prop_row("Classified segments",group_thousands(a.limits.len())))
                .child(hint("The previous outline sets the nozzle reach and partial support estimate. Bead contact identifies additional gaps. Rates apply after ordering."));
        }
        Selection::Islands => {
            let a = r
                .run
                .layer_output(&b.support.as_ref().unwrap().islands, layer)
                .unwrap();
            let limit = r.plan.planning.support_check.unwrap().max_cantilever_um;
            info = info
                .child(prop_row("Material regions", a.regions.to_string()))
                .child(prop_row("Missing regions", a.missing.len().to_string()))
                .child(prop_row("Omitted details", a.details.len().to_string()))
                .child(prop_row("Deposits", group_thousands(a.deposits)))
                .child(prop_row("Connected groups", a.groups.to_string()))
                .child(prop_row("Unsupported wall moves", a.overhangs.len().to_string()))
                .child(prop_row("Detached groups", a.detached.len().to_string()))
                .child(prop_row(
                    "Free wall / fill",
                    format!(
                        "{:.3} / {:.3} mm",
                        a.free_wall_um as f64 / 1000.,
                        a.free_line_um as f64 / 1000.
                    ),
                ))
                .child(prop_row(
                    "Reach / limit",
                    format!(
                        "{:.3} / {:.2} mm",
                        a.max_reach_um as f64 / 1000.,
                        limit as f64 / 1000.
                    ),
                ));
            for (name, point) in [
                ("First missing", a.missing.first()),
                ("First detail", a.details.first()),
                ("First detached", a.detached.first()),
                ("Farthest", a.farthest.as_ref()),
            ] {
                if let Some([x, y]) = point {
                    info = info.child(prop_row(
                        name,
                        format!("X {:.3} Y {:.3} mm", *x as f64 / 1000., *y as f64 / 1000.),
                    ));
                }
            }
            info = info.child(hint("Coordinates are local to the model. Reach uses the hull of contacted paths below. Only single-shell parts can omit small details."));
        }
        Selection::Landings => {
            if let Some(a) = r.run.output(&r.plan.landings) {
                info=info.child(prop_row("Bridge lines",a.checked.to_string()))
                    .child(prop_row("Missing start contact",a.unsupported_starts.to_string()))
                    .child(prop_row("Missing end contact",a.unsupported_ends.to_string()))
                    .child(hint("Projected bead overlap cannot verify adhesion, cooling or unsupported span length."));
            }
        }
        Selection::Validation => {
            info = info
                .child(prop_row("Warnings", group_thousands(r.machine.validation.warnings.len())))
                .child(hint(if r.plan.planning.sequence == slicer::Sequence::ByObject {
                    "Bambu Studio's rule for objects printed one by one: how far their outlines are from each other, and how high they are. It does not look at paths. One that goes through a finished object only warns."
                } else {
                    "Toolhead and gantry checks apply only to sequential printing."
                }));
        }
        Selection::Timing => {
            let time = r.run.output(&r.plan.timing).unwrap();
            info = info
                .child(prop_row("Motion", duration(time.motion_seconds)))
                .child(prop_row("Retract and prime", duration(time.retraction_seconds)))
                .child(prop_row("Cooling waits", format!("{:.3} s", time.cooling_seconds)))
                .child(prop_row("Total", duration(time.seconds())))
                .child(hint(
                    "Includes XYZ acceleration. Excludes heating, homing and machine overhead.",
                ));
        }
        Selection::Estimate => {
            let time = r.x1c_time().map_or_else(
                || r.run.output(&r.plan.timing).unwrap().fingerprint(),
                |time| time.fingerprint(),
            );
            info = info
                .child(prop_row("Print time", duration(r.run.value.seconds())))
                .child(prop_row("Material", format!("{:.2} mm³", r.run.value.volume_mm3)))
                .child(prop_row("Filament", format!("{:.2} mm", r.run.value.filament_mm)))
                .child(prop_row("Timing", time.short()))
                .child(prop_row(
                    "Consumption",
                    r.machine.filament.usage.fingerprint().short(),
                ));
        }
        Selection::Commands => {
            info = info
                .child(prop_row("Commands", group_thousands(r.commands.steps.len())))
                .child(prop_row("XYZ moves", group_thousands(r.machine.print.moves.len())))
                .child(prop_row("Filament only", group_thousands(r.machine.retraction.len())))
                .child(hint("Each extrusion carries volume and a feed ceiling. Diameter edits reuse these commands."));
        }
        Selection::Facts => {
            let facts = r.run.output(&r.plan.procedures.as_ref().unwrap().facts).unwrap();
            info = info.child(prop_row("Printed layers", facts.runs.len().to_string()));
            if let Some(z) = facts.max_z_um {
                info = info.child(prop_row(
                    "Highest deposition",
                    format!("{:.3} mm", z as f64 / 1000.),
                ));
            }
            if let Some([min, max]) = facts.first_bounds_um {
                for (label, xy) in [("First layer min", min), ("First layer max", max)] {
                    info = info.child(prop_row(
                        label,
                        format!("{:.3} × {:.3} mm", xy[0] as f64 / 1000., xy[1] as f64 / 1000.),
                    ));
                }
            }
            if r.plan.composition.is_some()
                && let Some(area) = facts.probe_area
            {
                for (label, xy) in [("Leveling min", area.min), ("Leveling max", area.max)] {
                    info = info.child(prop_row(
                        label,
                        format!("{:.4} × {:.4} mm", xy[0], xy[1]),
                    ));
                }
            }
        }
        Selection::PlateLayout => {
            let layout = r.plate_layout().unwrap();
            info = info.child(hint("First-layer material before compensation · machine XY"));
            for c in &layout.contacts {
                let [x, y] = c.min.map(|v| v as f64 / 1000.);
                let [u, v] = c.max.map(|v| v as f64 / 1000.);
                info = info
                    .child(prop_row(
                        "Object contact",
                        format!("#{} · {:.2} mm²", c.id.0, c.twice_area as f64 / 2e6),
                    ))
                    .child(hint(format!("({x:.3}, {y:.3}) – ({u:.3}, {v:.3}) mm")));
            }
            for id in &layout.missing {
                info =
                    info.child(hint(format!("Object {} has no bed contact", id.0)).text_color(rgb(WARN)));
            }
        }
        Selection::Progress => {
            let updates = r.x1c_progress().unwrap();
            info = info.child(prop_row("Display updates", group_thousands(updates.len())));
            if let Some(first) = updates.first() {
                info = info.child(prop_row(
                    "Initial estimate",
                    format!("{} min", first.remaining_minutes),
                ));
            }
            let whole = r.plan.composition.as_ref().is_some_and(|plan| plan.time.is_some());
            info = info.child(hint(if whole {
                "Studio's estimate of the whole listing, with heating, leveling and printer scripts."
            } else {
                "Includes model motion, retractions and cooling waits. Heating, leveling and printer scripts are untimed."
            }));
        }
        Selection::ViewerTags => {
            let tags = r.x1c_viewer_tags().unwrap();
            info = info
                .child(prop_row("Layer markers", group_thousands(tags.layers)))
                .child(prop_row(
                    "Highest plane",
                    format!("{:.3} mm", tags.max_z_um as f64 / 1000.),
                ))
                .child(prop_row("Feature labels", group_thousands(tags.features)))
                .child(prop_row("Line widths", group_thousands(tags.widths)));
            info = if r.plan.studio.is_some() {
                info.child(prop_row("Arcs", group_thousands(tags.arcs))).child(hint(
                    "Counted in the written listing, without the commands of the printer’s own scripts.",
                ))
            } else {
                info.child(hint(
                    "Reader comments use the first deposit on each layer, excluding travel lifts.",
                ))
            };
        }
        Selection::HookSchedule => {
            let plan = r.plan.composition.as_ref().unwrap();
            let calls = r.run.output(&plan.schedule).unwrap();
            info = info.child(prop_row("Scheduled calls", group_thousands(calls.len())));
            let mut counts = std::collections::BTreeMap::new();
            for call in calls.iter() {
                *counts.entry(call.kind).or_insert(0) += 1;
            }
            for (kind, count) in counts {
                info = info.child(prop_row(kind.name(), group_thousands(count)));
            }
            info = info.child(hint(if plan.time.is_some() {
                "Layer changes precede travel. Time-lapse comes before the paths of a layer."
            } else {
                "Layer changes precede travel. Time-lapse follows each completed layer."
            }));
        }
        Selection::PrinterCommands => {
            let plan = r.plan.composition.as_ref().unwrap();
            let lines = r.run.output(&plan.commands).unwrap();
            info = info
                .child(hint("The printer needs these around the layers, whatever the path order."))
                .child(hint(lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n")));
        }
        Selection::Compose => {
            let plan = r.plan.composition.as_ref().unwrap();
            let composed = r.run.output(&plan.compose).unwrap();
            info = info
                .child(prop_row("Kept job events", composed.retained_events.len().to_string()))
                .child(prop_row("Vendor lines", group_thousands(r.gcode.procedure_lines().count())))
                .child(hint(if plan.time.is_some() {
                    "The printer scripts handle heating, homing, purge and shutdown. The way to the first path is Studio's, with the Z hop of the profile."
                } else {
                    "The printer scripts handle heating, homing, purge and shutdown. Positioning lifts above the first path before XY travel, then lowers and restores any retraction."
                }));
            for issue in &composed.diagnostics {
                info = info.child(hint(issue.clone()).text_color(rgb(WARN)));
            }
        }
        Selection::Listing => {
            let blocks = r.run.output(&r.plan.replay.as_ref().unwrap().blocks).unwrap();
            info = info
                .child(prop_row("Blocks", group_thousands(blocks.len())))
                .child(hint("Each procedure and machine event begins a new block."));
        }
        Selection::CheckFlow => {
            let flow = r.flow_audit().unwrap();
            info = info
                .child(prop_row("XYZ moves", group_thousands(flow.moves)))
                .child(prop_row("Deposits", group_thousands(flow.deposits)))
                .child(prop_row("Checked overhang moves",group_thousands(flow.overhang_walls)))
                .child(prop_row("Peak encoded flow", format!("{:.4} mm³/s",flow.peak_encoded_flow_micros as f64/1e6)))
                .child(prop_row("Peak cumulative E error", format!("{:.3} nm",flow.max_error_pm as f64/1000.)))
                .child(prop_row("Errors",group_thousands(flow.issues.iter().map(|e|e.count).sum())))
                .child(hint("Recomputes bead volume, filament and axis speeds from geometric paths and replayed moves. Excludes vendor procedures."));
        }
        Selection::CheckLimits => {
            let audit = r.controller_audit().unwrap();
            info=info.child(prop_row("XYZE setup commands",audit.setup_commands.to_string()))
              .child(prop_row("Acceleration changes",group_thousands(audit.transitions)))
              .child(prop_row("XYZ moves",group_thousands(audit.moves)))
              .child(prop_row("Errors",group_thousands(audit.issues.iter().map(|e|e.count).sum())))
              .child(hint("Checks M201, M203, M204 and M205 against the X1C profile and the acceleration schedule."));
            for issue in audit.issues.iter().take(3) {
                info = info
                    .child(hint(format!("L{} · {}", issue.line + 1, issue.message)).text_color(rgb(WARN)));
            }
        }
        Selection::CheckX1c => {
            let audit = r.x1c_audit().unwrap();
            info = info
                .child(prop_row("Startup cases", audit.startup_cases.to_string()))
                .child(prop_row("Layer notifications", group_thousands(audit.layers)))
                .child(prop_row("Shutdown cases", audit.shutdown_cases.to_string()))
                .child(prop_row("Errors",group_thousands(audit.issues.iter().map(|e|e.count).sum())))
                .child(hint("Static checks of X1C leveling, trim, temperature waits, purge and parking across flag choices. Firmware and physical effects remain unverified."));
            for issue in audit.issues.iter().take(3) {
                info = info
                    .child(hint(format!("L{} · {}", issue.line + 1, issue.message)).text_color(rgb(WARN)));
            }
        }
        Selection::CheckMoves => {
            let checks = r.checks().unwrap();
            info = info
                .child(prop_row("XYZ moves", group_thousands(checks.checked_moves)))
                .child(prop_row(
                    "Body commands",
                    group_thousands(checks.checked_commands),
                ))
                .child(prop_row("Errors", group_thousands(checks.errors())))
                .child(prop_row(
                    "Unknown effects",
                    group_thousands(checks.unknowns()),
                ));
            if r.plan.composition.is_some() {
                info = info.child(prop_row(
                    "Progress updates",
                    group_thousands(checks.checked_progress),
                ));
            }
            if checks.blocked {
                info = info.child(hint("Blocked by emission diagnostics.").text_color(rgb(WARN)));
            } else if checks.checked_commands == 0 {
                info = info.child(hint("No body to verify."));
            }
            for issue in checks.issues.iter().take(3) {
                info = info.child(
                    hint(format!(
                        "L{} · {} ×{}",
                        issue.line + 1,
                        issue.message,
                        issue.count
                    ))
                    .text_color(rgb(WARN)),
                );
            }
            info = info.child(hint(
                "Linear replay only. Firmware branches and physical effects are unverified.",
            ));
        }
        Selection::Gcode => {
            info = info
                .child(prop_row("Lines", group_thousands(r.gcode.line_count())))
                .child(prop_row("Bytes", group_thousands(r.gcode.as_str().len())))
                .child(prop_row("Print job", r.job.fingerprint().short()))
                .child(prop_row(
                    "Linear E mapping",
                    r.machine.filament.mapping.fingerprint().short(),
                ))
                .child(
                    hint(if r.plan.composition.is_some() {
                        "Inspection only · X1 Carbon procedures."
                    } else {
                        "Inspection only · generic machine procedures."
                    })
                    .text_color(rgb(WARN)),
                );
        }
        Selection::StudioListing => {
            let listing = r.plan.composition.as_ref().unwrap().listing.as_ref().unwrap();
            let code = r.run.output(listing).unwrap();
            info = info
                .child(prop_row("Lines", group_thousands(code.line_count())))
                .child(prop_row("Bytes", group_thousands(code.as_str().len())))
                .child(hint("All lines of the print but those with the time that is left."));
        }
        Selection::PrintTime => {
            let time = r.plan.composition.as_ref().unwrap().time.as_ref().unwrap();
            let [prepare, total] = r.run.output(time).unwrap().seconds();
            info = info
                .child(prop_row("Before the print", duration(prepare)))
                .child(prop_row("Print", duration(total - prepare)))
                .child(prop_row("Total", duration(total)))
                .child(hint("Studio reads the finished listing for its estimate, with the procedures of the printer."));
        }
        Selection::CheckLabels => {
            let issues = label_issues(r).unwrap();
            let count = issues.iter().map(|e| e.count).sum();
            info = info
                .child(prop_row("Errors", group_thousands(count)))
                .child(hint("The printer skips an object by its labels. Each path has to be inside those of its object."));
            for issue in issues.iter().take(3) {
                info = info
                    .child(hint(format!("L{} · {}", issue.line + 1, issue.message)).text_color(rgb(WARN)));
            }
        }
        _ => unreachable!(),
    }
    let input = match key {
        Selection::Speed if r.plan.planning.machine.speed.overhang_wall_mm_s.is_some() => {
            "Flow and overhangs"
        }
        Selection::Speed => "Flow demand",
        Selection::Filament => "Volumes",
        _ => "Input",
    };
    info.child(prop_row(input, event.input.short()))
        .child(prop_row("Computation", event.key.short()))
        .child(prop_row("Output", event.output.short()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh::{Mesh, Plate, SliceSettings};
    use slicer::{Density, Strength};
    use std::{collections::HashMap, sync::atomic::AtomicBool};

    #[test]
    fn footprint_inspection_tracks_submicrometre_changes_only_at_contact() {
        let engine = slicer::Slicer::default();
        let mut options = slicer::Planning {
            classic: Some(Default::default()),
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
        for (i, reason) in [(0, "Slice closing"), (1, "None")] {
            let layer = LayerId(i);
            let (previous, why) = history
                .compare(&after, b, Feature::Footprint, layer)
                .unwrap();
            let (current, _) = output(&after, b, Feature::Footprint, layer).unwrap();
            assert_eq!(why, reason);
            assert_eq!(previous != current, i == 0);
        }
    }

    #[test]
    fn solid_gap_measurement_follows_whole_path_reversals() {
        let solids = slicer::SolidPaths {
            paths: [0, 4000, 2000]
                .map(|x| slicer::SolidPath {
                    component: None,
                    widths_um: Vec::new(),
                    points: vec![[x, 0], [x + 1000, 0], [x + 2000, 0]],
                    width_um: 420,
                    pass: 0,
                    vertical: true,
                    monotonic: false,
                    from_loop: false,
                    floating: vec![false, true],
                })
                .into(),
            ..Default::default()
        };
        let order = [1, 2, 0].map(|index| slicer::LocalPath::Line {
            fill: slicer::Fill::Solid,
            index,
            reverse: true,
        });
        assert_eq!(solid_gaps_mm(&solids, &order), (6., 0.));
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
        let mut registry = profiles::Registry::native();
        let mut job = registry.initial_job();
        // These cards are those of our older algorithms, with the settings that they had by default.
        let ours = slicer::Planning::default();
        let process = &mut registry.processes.get_mut(&job.process).unwrap().data;
        *process = profiles::ProcessProfile {
            slice_closing_radius_um: ours.slice_closing_radius_um,
            bridges: ours.bridges,
            vertical_shell: ours.vertical_shell,
            classic: ours.classic,
            surfaces: ours.surfaces,
            bead_shape: ours.bead_shape,
            wall_resolution: ours.wall_resolution,
            seam: ours.seam,
            routing: ours.routing,
            loop_direction: ours.loop_direction,
            seam_gap: profiles::SeamGap::None,
            ..Default::default()
        };
        let overrides = HashMap::from([(
            id,
            slicer::Overrides {
                walls: Some(3),
                infill_connections: Some(slicer::InfillConnections::Separate),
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
        edit.planning.seam_gap_um = 60;
        job.overrides.capture(profiles::OptionKey::SeamGap, &edit);
        let after = registry.resolve(&job).unwrap();
        let report = build(&after);
        let history = Previous::capture(Some(&prior), &report);
        let b = &report.plan.branches[0];
        assert_eq!(
            history.compare(&report, b, Feature::Walls, LayerId(2)).unwrap().1,
            "Wall width"
        );
        let labels = setting_sources(Selection::Geometry(Feature::Walls), b, 2, &job, &after, &report);
        assert!(labels[0].contains("Object override"));
        assert!(labels[1].contains("Job override"));
        assert!(labels[2].contains("Standard"));
        assert!(labels.last().unwrap().contains("Rectangular bead"));
        let starts = setting_sources(Selection::WallStarts, b, 2, &job, &after, &report);
        assert!(starts[0].starts_with("Wall seam Rear · "));
        assert!(starts[1].contains("Wall seam gap") && starts[1].contains("Job override"));
        assert_eq!(
            starts[2],
            format!("Closed loops · Original winding · {}", job.process.name)
        );
        let order = setting_sources(Selection::Order, b, 2, &job, &after, &report);
        assert_eq!(order, ["Routing · Shorter"]);
        let labels = setting_sources(
            Selection::Geometry(Feature::ConnectedInfill), b, 2, &job, &after, &report,
        );
        assert_eq!(labels.len(), 1);
        assert!(labels[0].contains("Object override"));
        let inputs = &b.connected_infill.node.inputs;
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].id, b.infill.node.id);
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
        for id in [LayerId(4), LayerId(5)] {
            let (prior, reason) = history.compare(&after, b, Feature::Infill, id).unwrap();
            assert_eq!(reason, "Density");
            assert_eq!(prior, before.plate.objects[1].infill[id.0].fingerprint());
            assert_ne!(prior, after.plate.objects[0].infill[id.0].fingerprint());
            let (prior, reason) = history.compare(&after, b, Feature::Walls, id).unwrap();
            assert_eq!(reason, "None");
            assert_eq!(prior, after.plate.objects[0].walls[id.0].fingerprint());
        }
        assert!(history.compare(&after, b, Feature::Infill, LayerId(10)).is_none());
        let deeper = preview(
            &plate,
            Strength {
                top_layers: 4,
                ..Strength::default()
            },
        );
        let history = Previous::capture(Some(&before), &deeper);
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
