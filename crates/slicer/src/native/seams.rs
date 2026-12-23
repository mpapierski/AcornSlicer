// SPDX-License-Identifier: AGPL-3.0-only
use super::{Collections, Line, LineRole, Place, WallBranch, Widths};
use crate::stages::Source;
use crate::{Islands, OptionKey};
use pipeline::{Artifact, Boundary, LayerPort, LayerStack, Node, Port, Result, Stage};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use studio::Flow;
use studio::seam::{self, Candidate, LayerSeams, Outline, Seams, Visibility};

/// `SeamPlacer::init()`: how well the parts of the surface are seen from outside.
#[derive(Hash)]
struct See;

impl Stage for See {
    type Input = Source;
    type Output = Visibility;
    const NAME: &'static str = "Surface visibility";
    fn settings(&self) -> String {
        "30,000 samples · 25 rays each".into()
    }
    fn run(&self, source: &Source) -> Result<Visibility> {
        let bounds = source.bounds.ok_or("Empty mesh")?;
        let frame = mesh::ObjectFrame::new(bounds);
        let surface = source.mesh.surface();
        Ok(Visibility::new(&frame.placed(&surface), &surface.triangles, frame.to_layers()))
    }
    fn bytes(out: &Visibility) -> usize {
        // The tree holds one more position and an index for each sample.
        out.samples().len() * (size_of::<seam::Sample>() + 32)
    }
}

/// What the seams need to know of the place of a layer.
struct Heights {
    middle: f32,
    height: f64,
}

impl Hash for Heights {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (self.middle.to_bits(), self.height.to_bits()).hash(h);
    }
}

type WallsInPlace = (Artifact<(Artifact<Collections>, Artifact<Heights>)>, Artifact<Option<Artifact<Islands>>>);

/// `gather_seam_candidates()` and `calculate_overhangs_and_layer_embedding()`
#[derive(Hash)]
struct Gather;

impl Stage for Gather {
    /// The flow is that of outer walls.
    type Input = (Artifact<(Artifact<WallsInPlace>, Artifact<[Flow; 1]>)>, Artifact<Visibility>);
    type Output = LayerSeams;
    const NAME: &'static str = "Seam candidates";
    fn settings(&self) -> String {
        "Corners and middles of outer walls · angle, visibility and overhang".into()
    }
    fn run(&self, (input, visibility): &Self::Input) -> Result<LayerSeams> {
        let (layer, flow) = &**input;
        let (walls, below) = &**layer;
        let ((walls, heights), [outer]) = (&**walls, **flow);
        let input = seam::Layer {
            walls: &walls.0,
            slice_z: heights.middle,
            width: outer.width,
            nozzle: outer.nozzle,
        };
        let mut out = LayerSeams::new(&input, |position| visibility.at(position));
        if let Some(below) = &**below {
            out.add_overhangs(&Outline::new(&below.0), heights.height);
        }
        Ok(out)
    }
    fn bytes(out: &LayerSeams) -> usize {
        // The tree holds each position once more.
        size_of::<LayerSeams>()
            + out.walls.capacity() * size_of::<seam::Wall>()
            + out.candidates.capacity() * (size_of::<Candidate>() + 32)
    }
}

/// `align_seam_points()`
#[derive(Hash)]
struct Align;

impl Stage for Align {
    /// The seams, and how many layers the object has.
    type Input = (Artifact<LayerStack<LayerSeams>>, Artifact<usize>);
    type Output = LayerStack<Seams>;
    const NAME: &'static str = "Aligned seams";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Along smooth curves through the layers".into()
    }
    fn run(&self, (layers, top): &Self::Input) -> Result<Self::Output> {
        let mut seams: Vec<LayerSeams> = layers.iter().map(|layer| (**layer).clone()).collect();
        seam::align(&mut seams[..**top]);
        let seams = seams.into_iter().map(|layer| Artifact::new(layer.chosen())).collect();
        LayerStack::new(layers.schedule().clone(), seams)
    }
    fn bytes(out: &Self::Output) -> usize {
        // A position, its place in the tree and its wall, or a seam, which has few of them.
        out.iter().map(|layer| size_of::<Seams>() + layer.len() * 48).sum()
    }
}

pub(crate) struct SeamBranch {
    pub aligned: LayerPort<Seams>,
    pub stages: Vec<Arc<Node>>,
}

impl SeamBranch {
    pub(super) fn build(
        mesh: &Port<Source>,
        slices: &crate::slices::SliceBranch,
        walls: &WallBranch,
        places: &LayerPort<Place>,
        lines: &LayerPort<Line>,
        widths: Widths,
        reads: &mut crate::reads::Reads,
    ) -> Self {
        let visibility = mesh.then(See);
        let below = slices
            .outlines
            .window(-1..=-1, Boundary::Empty)
            .expect("fixed window")
            .derive("Islands below", |near| near.at(-1).cloned());
        let heights = places.derive("Heights for seams", |place| Heights {
            middle: place.middle() as f32,
            height: place.height(),
        });
        let candidates = walls
            .loops
            .zip(&heights)
            .zip(&below)
            .zip(&widths.flows(lines, [LineRole::Outer]))
            .zip_shared(&visibility)
            .map(Gather);
        // The heights are those of the layer and of its middle above the bed.
        let [first, usual] = [true, false].map(|first| widths.key(LineRole::Outer, first));
        reads.bind(&candidates.node, [usual, OptionKey::LayerHeight, OptionKey::FirstLayerHeight]);
        reads.first(&candidates.node, [first, OptionKey::FirstLayerHeight]);
        let aligned = candidates.all().zip(&slices.layers).then(Align);
        let stages = [&visibility.node, &candidates.node, &aligned.node].map(Arc::clone).into();
        Self { aligned: aligned.layers(), stages }
    }
}
