// SPDX-License-Identifier: AGPL-3.0-only
use super::{
    Collections, Drawing, Facts, Line, LineRole, Look, Place, Results, Run, Show, StageResult,
    StageView, WallBranch, Widths,
};
use crate::stages::Source;
use crate::{Islands, OptionKey};
use pipeline::{Artifact, Boundary, LayerId, LayerPort, LayerStack, Port, Result, Stage};
use std::hash::{Hash, Hasher};
use studio::Flow;
use studio::seam::{self, Candidate, LayerSeams, Outline, Position, Seams, Visibility};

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

/// The parts of the surface between the heights of a layer.
struct Seen {
    all: Port<Visibility>,
    places: LayerPort<Place>,
}

struct Around<'a> {
    samples: &'a [seam::Sample],
    heights: [f64; 2],
}

impl Results for Seen {
    fn at<'a>(&self, run: &'a Run, layer: LayerId) -> Option<StageResult<'a>> {
        let all = run.output(&self.all)?;
        let place = run.layer_output(&self.places, layer)?;
        let around = Around { samples: all.samples(), heights: [place.bottom, place.print_z] };
        Some(StageResult::new(all.fingerprint(), around))
    }
}

impl Around<'_> {
    fn here(&self) -> impl Iterator<Item = &seam::Sample> {
        let [bottom, top] = self.heights;
        self.samples.iter().filter(move |s| (bottom..top).contains(&f64::from(s.position[2])))
    }
}

fn share(value: f32) -> Look {
    Look::Share((255. * value.clamp(0., 1.)).round() as u8)
}

impl Show for Around<'_> {
    fn facts(&self, out: &mut Facts) {
        out.count("Samples", self.samples.len());
        out.count("Samples on this layer", self.here().count());
    }
    fn draw(&self, out: &mut Drawing) {
        for seam::Sample { position: [x, y, _], visibility, .. } in self.here() {
            out.mark(share(*visibility), [x, y].map(|&v| v.into()));
        }
    }
}

/// What the seams need to know of the place of a layer.
struct Heights {
    middle: f32,
    height: f64,
}

impl Hash for Heights {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Self { middle, height } = self;
        (middle.to_bits(), height.to_bits()).hash(h);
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
            inner: false,
        };
        let mut out = LayerSeams::new(&input, |position| visibility.at(position));
        if let Some(below) = &**below {
            out.add_overhangs(&Outline::new(&below.0), heights.height, false);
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

impl Show for LayerSeams {
    fn facts(&self, out: &mut Facts) {
        // A layer without walls has a point that is never used.
        let walls = || self.walls.iter().filter(|wall| wall.width > 0.);
        out.count("Outer walls", walls().count());
        out.count("Candidates", walls().map(|wall| wall.end - wall.start).sum());
        let used = walls().flat_map(|wall| &self.candidates[wall.start..wall.end]);
        out.some("Over air", used.filter(|candidate| candidate.overhang > 0.).count());
    }
    /// The more of the outside sees them, the worse they are.
    fn draw(&self, out: &mut Drawing) {
        for wall in self.walls.iter().filter(|wall| wall.width > 0.) {
            for Candidate { position: [x, y, _], visibility, overhang, .. } in
                &self.candidates[wall.start..wall.end]
            {
                let look = if *overhang > 0. { Look::Overhang } else { share(*visibility) };
                out.mark(look, [x, y].map(|&v| v.into()));
            }
        }
    }
}

impl Show for Seams {
    fn facts(&self, out: &mut Facts) {
        out.count("Seams", self.positions().count());
        out.count("Moved by other layers", self.positions().filter(|(_, moved)| *moved).count());
    }
    fn draw(&self, out: &mut Drawing) {
        for ([x, y, _], _) in self.positions() {
            out.mark(Look::Seam, [x, y].map(f64::from));
        }
    }
}

/// `align_seam_points()`
#[derive(Hash)]
struct Align;

impl Stage for Align {
    type Input = LayerStack<LayerSeams>;
    type Output = LayerStack<Seams>;
    const NAME: &'static str = "Aligned seams";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        "Along smooth curves through the layers".into()
    }
    fn run(&self, layers: &Self::Input) -> Result<Self::Output> {
        let mut seams: Vec<LayerSeams> = layers.iter().map(|layer| (**layer).clone()).collect();
        seam::align(&mut seams, Position::Aligned);
        let seams = seams.into_iter().map(|layer| Artifact::new(layer.chosen(Position::Aligned))).collect();
        LayerStack::new(layers.schedule().clone(), seams)
    }
    fn bytes(out: &Self::Output) -> usize {
        // A position, its place in the tree and its wall, or a seam, which has few of them.
        out.iter().map(|layer| size_of::<Seams>() + layer.len() * 48).sum()
    }
}

pub(crate) struct SeamBranch {
    pub aligned: LayerPort<Seams>,
    pub stages: Vec<StageView>,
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
        let all = candidates.all().then(Align);
        let aligned = all.layers();
        let seen = Seen { all: visibility.clone(), places: places.clone() };
        let stages = vec![
            StageView::new(&visibility.node, seen),
            StageView::layers(&candidates),
            StageView::new(&all.node, aligned.clone()),
        ];
        Self { aligned, stages }
    }
}
