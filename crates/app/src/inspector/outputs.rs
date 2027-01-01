//! What the stages of a preview gave, each with a place that another preview has, too.
use super::graph;
use slicer::{Address, Branch, Fingerprint, LayerId, LayerStack, Node, PlacedPaths, Report, StageView};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use viewport::Feature;

/// The stage that did the work for an output. Projections of an output have no runs. A stage that
/// had no layer to work on has none either, but its settings are still those of the output.
pub(super) fn producer(node: &Node) -> &Node {
    let mut at = node;
    while !at.is_stage {
        let Some(input) = at.inputs.first() else { return node };
        at = input;
    }
    at
}

/// The stage of a feature, or its projection.
pub(super) fn node(b: &Branch, f: Feature) -> &Node {
    match f {
        Feature::Contours => &b.cut.node,
        Feature::SliceClosing => &b.slice_closing,
        Feature::Footprint => &b.footprint_stage,
        // One stage gives all paths.
        _ => f.regions(b).map_or(&b.walls.node, |areas| &areas.node),
    }
}

/// How many layers an object has.
pub(super) fn layers_of(r: &Report, b: &Branch) -> usize {
    r.run.output(&b.cut).unwrap().layers.len()
}

/// The paths of an object on the plate.
pub(super) fn placed<'a>(r: &'a Report, b: &Branch) -> &'a PlacedPaths {
    r.plate.objects.iter().find(|part| part.id == b.id).expect("every object is on the plate")
}

/// The digest of a feature, and how many outlines or lines it has.
pub(super) fn feature(r: &Report, b: &Branch, f: Feature, id: LayerId) -> Option<(Fingerprint, usize)> {
    fn of<T: Hash>(layers: &LayerStack<T>, id: LayerId, count: impl Fn(&T) -> usize) -> Option<(Fingerprint, usize)> {
        layers.at(id).map(|layer| (layer.fingerprint(), count(layer)))
    }
    let (run, part) = (&r.run, placed(r, b));
    match f {
        Feature::Contours => {
            let contours = run.layer_output(&b.contours, id)?;
            Some((contours.fingerprint(), contours.len()))
        }
        // These work on a finer grid than that of the views.
        Feature::SliceClosing | Feature::Footprint => {
            let shown = run.layer_output(f.regions(b)?, id)?;
            // Footprint leaves the layers above the first as they are.
            let stage = node(b, f);
            let of_layer = |node: &Node| run.event(node, Some(id)).map(|event| event.output);
            Some((of_layer(stage).or_else(|| of_layer(stage.inputs.first()?))?, shown.len()))
        }
        Feature::Walls => of(&part.walls, id, |walls| walls.loops.len()),
        Feature::Gaps => of(&part.gap_paths, id, |gaps| gaps.paths.len()),
        Feature::TopSkin => of(&part.top_skin, id, |lines| lines.segments.len()),
        Feature::BottomSkin => of(&part.bottom_skin, id, |lines| lines.segments.len()),
        Feature::SolidPaths => of(&part.solid_paths, id, |solids| solids.paths.len()),
        Feature::Infill => of(&part.infill, id, |lines| lines.chains.len()),
        Feature::InternalBridge => of(&part.internal_bridges, id, |lines| lines.paths.len()),
        Feature::ExternalBridge => of(&part.external_bridges, id, |lines| lines.paths.len()),
        _ => {
            let areas = run.layer_output(f.regions(b)?, id)?;
            Some((areas.fingerprint(), areas.len()))
        }
    }
}

/// What a card tells about.
#[derive(Clone, Copy)]
pub(super) enum Output<'a> {
    /// What the viewport draws from the plan.
    Feature(&'a Branch, Feature),
    /// A stage that can tell its result for a layer.
    View(&'a StageView),
    /// A stage with a digest only, for each layer of an object.
    Layers(&'a Node),
    /// One that runs once for the plate.
    Whole(&'a Node),
}

impl Output<'_> {
    /// The run that gave it for a layer. Not every layer has one.
    pub fn address(self, r: &Report, id: LayerId) -> Option<Address> {
        let node = match self {
            Self::View(view) => return view.address(&r.run, id),
            Self::Feature(b, f) => producer(node(b, f)),
            Self::Layers(node) => node,
            Self::Whole(node) => return Some(node.address(None)).filter(|at| r.run.events.contains_key(at)),
        };
        [Some(id), None].map(|id| node.address(id)).into_iter().find(|at| r.run.events.contains_key(at))
    }

    /// Of an output that nobody evaluated: that of nothing.
    pub fn digest(self, r: &Report, id: LayerId) -> Fingerprint {
        let own = match self {
            Self::Feature(b, f) => feature(r, b, f, id).map(|(digest, _)| digest),
            Self::View(view) => view.digest(&r.run, id),
            Self::Layers(_) | Self::Whole(_) => self.address(r, id).map(|at| r.run.events[&at].output),
        };
        own.unwrap_or_else(|| Fingerprint::of(&()))
    }
}

/// Where an output belongs. Numbers of stages differ between two previews.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Place {
    Feature(mesh::ObjectId, usize),
    /// A stage for an object. Another stage before it can have its name.
    Stage(mesh::ObjectId, &'static str, usize),
    /// A stage for the plate, for the layers of this object if each is printed by itself.
    Plate(Option<mesh::ObjectId>, &'static str, usize),
    /// One that runs once for all layers.
    Whole(&'static str, usize),
}

impl Place {
    /// The same stage of the plate, for the layers of an object or for those of the plate.
    pub fn for_layers_of(self, object: Option<mesh::ObjectId>) -> Self {
        match self {
            Self::Plate(_, name, nth) => Self::Plate(object, name, nth),
            other => other,
        }
    }

    /// Where the difference from the output of another preview belongs, if it is the same one.
    /// Only one of the two previews can print each object by itself.
    pub fn compared(self, other: Self) -> Option<Self> {
        match (self, other) {
            (Self::Plate(None, ..), Self::Plate(Some(_), ..)) => (self == other.for_layers_of(None)).then_some(other),
            (Self::Plate(Some(_), ..), Self::Plate(None, ..)) => (other == self.for_layers_of(None)).then_some(self),
            _ => (self == other).then_some(self),
        }
    }

    /// The layer whose digest counts.
    pub fn layer(self, id: LayerId) -> LayerId {
        if matches!(self, Self::Whole(..)) { LayerId(0) } else { id }
    }
}

/// The stages of an object, or of the plate.
pub(super) fn stages(r: &Report, object: Option<mesh::ObjectId>) -> Vec<(Place, Output<'_>)> {
    let mut seen = HashMap::new();
    let mut nth = |name: &'static str, object: Option<mesh::ObjectId>| {
        let nth = seen.entry((name, object)).or_insert(0);
        *nth += 1;
        *nth
    };
    if let Some(id) = object {
        let Some(b) = r.plan.branches.iter().find(|b| b.id == id) else { return Vec::new() };
        let views = b.stage_views().map(|view| (view.name, Output::View(view)));
        let checks = graph::stages_of(r, b).into_iter().map(|node| (node.name, Output::Layers(node)));
        return views.chain(checks).map(|(name, output)| (Place::Stage(id, name, nth(name, None)), output)).collect();
    }
    let views = r.plan.studio.all();
    let mut all: Vec<_> = views
        .map(|view| (Place::Plate(view.object(), view.name, nth(view.name, view.object())), Output::View(view)))
        .collect();
    let mut own = HashSet::new();
    let whole = graph::stages_of_plate(r).into_iter().filter(|node| own.insert(node.id));
    all.extend(whole.map(|node| (Place::Whole(node.name, nth(node.name, None)), Output::Whole(node))));
    all
}

/// All that a preview has for an object, or for the plate.
pub(super) fn outputs(r: &Report, object: Option<mesh::ObjectId>) -> Vec<(Place, Output<'_>)> {
    let own = r.plan.branches.iter().find(|b| Some(b.id) == object);
    let features = own.into_iter().flat_map(|b| {
        Feature::ALL.map(|f| (Place::Feature(b.id, f as usize), Output::Feature(b, f)))
    });
    features.chain(stages(r, object)).collect()
}
