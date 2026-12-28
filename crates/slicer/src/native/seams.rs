// SPDX-License-Identifier: AGPL-3.0-only
use super::{
    At, Collections, Drawing, Facts, Line, LineRole, Look, Place, Results, Run, Show, StageResult,
    StageView, WallBranch, Widths,
};
use crate::stages::Source;
use crate::{Islands, OptionKey, Planning, Seam};
use clipper6::Point;
use pipeline::{Artifact, Boundary, LayerPort, LayerStack, Port, Result, Stage};
use std::hash::{Hash, Hasher};
use studio::Flow;
use studio::extrusion::Loop;
use studio::seam::{self, Candidate, LayerSeams, Outline, Position, Seams, Visibility};

/// `SeamPlacer::init()`: how well the parts of the surface are seen from outside. Without this
/// stage, for seams that do not depend on it, there is none.
#[derive(Hash)]
struct See;

impl Stage for See {
    type Input = Source;
    type Output = Option<Visibility>;
    const NAME: &'static str = "Surface visibility";
    fn settings(&self) -> String {
        "30,000 samples · 25 rays each".into()
    }
    fn run(&self, source: &Source) -> Result<Self::Output> {
        let bounds = source.bounds.ok_or("Empty mesh")?;
        let frame = mesh::ObjectFrame::new(bounds);
        let surface = source.mesh.surface();
        let seen = Visibility::new(&frame.placed(&surface), &surface.triangles, frame.to_layers());
        Ok(Some(seen))
    }
    fn bytes(out: &Self::Output) -> usize {
        // The tree holds one more position and an index for each sample.
        out.as_ref().map_or(0, |v| v.samples().len() * (size_of::<seam::Sample>() + 32))
    }
}

/// The parts of the surface between the heights of a layer.
struct Seen {
    all: Port<Option<Visibility>>,
    places: LayerPort<Place>,
}

struct Around<'a> {
    samples: &'a [seam::Sample],
    heights: [f64; 2],
}

impl Results for Seen {
    fn at<'a>(&self, run: &'a Run, At { layer, .. }: At) -> Option<StageResult<'a>> {
        let all = run.output(&self.all)?;
        let place = run.layer_output(&self.places, layer)?;
        let around = Around { samples: (**all).as_ref()?.samples(), heights: [place.bottom, place.print_z] };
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

/// The islands of the layer below, and whether seams stay away from where they end.
type Below = Option<(Artifact<Islands>, bool)>;
type WallsInPlace = (Artifact<(Artifact<Collections>, Artifact<Heights>)>, Artifact<Below>);

/// `gather_seam_candidates()` and `calculate_overhangs_and_layer_embedding()`
#[derive(Hash)]
struct Gather {
    /// Inner walls have seams of their own.
    inner: bool,
}

impl Stage for Gather {
    /// The flow is that of outer walls.
    type Input =
        (Artifact<(Artifact<WallsInPlace>, Artifact<[Flow; 1]>)>, Artifact<Option<Visibility>>);
    type Output = LayerSeams;
    const NAME: &'static str = "Seam candidates";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        let walls = if self.inner { "all" } else { "outer" };
        format!("Corners and middles of {walls} walls · angle, visibility and overhang")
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
            inner: self.inner,
        };
        let seen = |position| (**visibility).as_ref().map_or(0., |v| v.at(position));
        let mut out = LayerSeams::new(&input, seen);
        if let Some((below, away)) = &**below {
            out.add_overhangs(&Outline::new(&below.0), heights.height, *away);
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
        out.count("Beside their candidate", self.positions().filter(|(_, moved)| *moved).count());
    }
    fn draw(&self, out: &mut Drawing) {
        for ([x, y, _], _) in self.positions() {
            out.mark(Look::Seam, [x, y].map(f64::from));
        }
    }
}

/// `align_seam_points()`, for seams that lie above each other.
#[derive(Hash)]
struct Align(Position);

impl Stage for Align {
    type Input = LayerStack<LayerSeams>;
    type Output = LayerStack<Seams>;
    const NAME: &'static str = "Aligned seams";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        let first = if self.0 == Position::Rear { "At the back · along" } else { "Along" };
        format!("{first} smooth curves through the layers")
    }
    fn run(&self, layers: &Self::Input) -> Result<Self::Output> {
        let mut seams: Vec<LayerSeams> = layers.iter().map(|layer| (**layer).clone()).collect();
        seam::align(&mut seams, self.0);
        let seams = seams.into_iter().map(|layer| Artifact::new(layer.chosen(self.0))).collect();
        LayerStack::new(layers.schedule().clone(), seams)
    }
    fn bytes(out: &Self::Output) -> usize {
        out.iter().map(|layer| seams_bytes(layer)).sum()
    }
}

/// `pick_random_seam_point()`
#[derive(Hash)]
struct Scatter;

impl Stage for Scatter {
    type Input = LayerSeams;
    type Output = Seams;
    const NAME: &'static str = "Random seams";
    fn settings(&self) -> String {
        "Anywhere but on overhangs · by the place of each wall".into()
    }
    fn run(&self, layer: &LayerSeams) -> Result<Seams> {
        let mut layer = layer.clone();
        layer.pick_random();
        Ok(layer.chosen(Position::Random))
    }
    fn bytes(out: &Seams) -> usize {
        seams_bytes(out)
    }
}

/// A position, its place in the tree and its wall, or a seam, which has few of them.
fn seams_bytes(layer: &Seams) -> usize {
    size_of::<Seams>() + layer.len() * 48
}

/// Where the loops of a layer start.
#[derive(Clone, Hash)]
pub(crate) enum Starts {
    Chosen(Artifact<Seams>),
    /// The place of the nozzle decides.
    Nearest(Artifact<LayerSeams>),
}

impl Starts {
    /// `place_seam()`, with the nozzle in the coordinates of the object.
    pub fn place(&self, l: &mut Loop, nozzle: Point) {
        match self {
            Self::Chosen(seams) => seams.place(l),
            Self::Nearest(candidates) => candidates.place_near(l, nozzle),
        }
    }
}

pub(crate) struct SeamBranch {
    pub starts: LayerPort<Starts>,
    /// The order of the print chooses among the candidates.
    pub nearest: bool,
    pub stages: Vec<StageView>,
}

impl SeamBranch {
    /// Of an object without walls.
    pub(super) fn none(slices: &crate::slices::SliceBranch) -> Self {
        let none = slices.outlines.derive("No seams", |_| Starts::Chosen(Artifact::default()));
        Self { starts: none, nearest: false, stages: Vec::new() }
    }

    #[expect(clippy::too_many_arguments, reason = "one call, from the object")]
    pub(super) fn build(
        mesh: &Port<Source>,
        slices: &crate::slices::SliceBranch,
        walls: &WallBranch,
        places: &LayerPort<Place>,
        lines: &LayerPort<Line>,
        widths: Widths,
        planning: &Planning,
        reads: &mut crate::reads::Reads,
    ) -> Self {
        use OptionKey::*;
        // Studio's algorithms are not used for `Seam::Front`.
        let position = match planning.seam {
            Seam::Aligned => Position::Aligned,
            Seam::Nearest => Position::Nearest,
            Seam::Random => Position::Random,
            Seam::Rear | Seam::Front => Position::Rear,
        };
        let seen = matches!(position, Position::Aligned | Position::Nearest).then(|| mesh.then(See));
        // The setting decides whether the stage is there.
        seen.iter().for_each(|seen| reads.bind(&seen.node, [WallSeam]));
        let unseen = || Port::source("No visibility", Artifact::new(None));
        let random = position == Position::Random;
        let away = planning.seam_placement_away_from_overhangs && !random;
        let below = slices
            .outlines
            .window(-1..=-1, Boundary::Empty)
            .expect("fixed window")
            .derive("Islands below", move |near| Some((near.at(-1)?.clone(), away)));
        let heights = places.derive("Heights for seams", |place| Heights {
            middle: place.middle() as f32,
            height: place.height(),
        });
        let candidates = walls
            .fitted
            .zip(&heights)
            .zip(&below)
            .zip(&widths.flows(lines, [LineRole::Outer]))
            .zip_shared(&seen.clone().unwrap_or_else(unseen))
            .map(Gather { inner: random });
        // The heights are those of the layer and of its middle above the bed.
        let [first, usual] = [true, false].map(|first| widths.key(LineRole::Outer, first));
        let mut keys = vec![usual, LayerHeight, FirstLayerHeight, WallSeam];
        if !random {
            keys.push(SeamsAvoidOverhangs);
        }
        reads.bind(&candidates.node, keys);
        reads.first(&candidates.node, [first, FirstLayerHeight, WallSeam]);
        let view = |seen: Port<Option<Visibility>>| {
            StageView::new(&seen.node.clone(), Seen { all: seen, places: places.clone() })
        };
        let mut stages: Vec<_> = seen.into_iter().map(view).collect();
        stages.push(StageView::layers(&candidates));
        let starts = match position {
            Position::Aligned | Position::Rear => {
                let all = candidates.all().then(Align(position));
                reads.bind(&all.node, [WallSeam]);
                let aligned = all.layers();
                stages.push(StageView::new(&all.node, aligned.clone()));
                aligned.wrap("Starts of loops", Starts::Chosen)
            }
            Position::Random => {
                let random = candidates.map(Scatter);
                reads.bind(&random.node, [WallSeam]);
                stages.push(StageView::layers(&random));
                random.wrap("Starts of loops", Starts::Chosen)
            }
            Position::Nearest => candidates.wrap("Starts of loops", Starts::Nearest),
        };
        Self { starts, nearest: position == Position::Nearest, stages }
    }
}
