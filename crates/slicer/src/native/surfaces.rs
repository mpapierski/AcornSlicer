// SPDX-License-Identifier: AGPL-3.0-only
use super::fills::{Fillers, Filling};
use super::shown::{THIN, say_directions};
use super::walls::Inside;
use super::{
    At, Drawing, Facts, Line, LineRole, Look, Place, Results, Run, Show, StageResult, StageView,
    Surfaces, Told, WallBranch, Widths, polygon_bytes, shells,
};
use crate::{Density, Fingerprint, Heights, Islands, OptionKey, Planning, Strength, Switch, VerticalShell};
use clipper6::{Polyline, Polylines};
use pipeline::{
    Artifact, Boundary, LayerId, LayerPort, LayerStack, Port, Result, Stage, Window,
};
use studio::fill::Phase;
use studio::infill_bridges::{self, Bridge};
use studio::surfaces::{self, Kind, Shell, ShellSettings};
use studio::{Flow, external};

type Pair<A, B> = (Artifact<A>, Artifact<B>);

/// `PrintObject::detect_surfaces_type()`: what is open to the air or the bed.
#[derive(Hash)]
struct Classify {
    /// Whether there are top and bottom surfaces.
    detect: [bool; 2],
}

impl Stage for Classify {
    /// Slices, the islands of the layers around and the flow of outer walls.
    type Input = (Artifact<Pair<Islands, Window<Islands>>>, Artifact<[Flow; 1]>);
    type Output = Surfaces;
    const NAME: &'static str = "Surface types";
    fn settings(&self) -> String {
        let open = match self.detect {
            [true, true] => "Open areas",
            [true, false] => "Areas open to the top",
            [false, true] => "Areas open to the bottom",
            [false, false] => return "None are open".into(),
        };
        format!("{open} wider than a tenth of a wall")
    }
    fn run(&self, (input, flow): &Self::Input) -> Result<Surfaces> {
        let ((slices, near), [flow]) = (&**input, **flow);
        let near = |offset| near.at(offset).map(|islands| islands.0.as_slice());
        Ok(Surfaces(surfaces::classify(&slices.0, near(-1), near(1), flow, self.detect)))
    }
    fn bytes(out: &Surfaces) -> usize {
        out.bytes()
    }
}

/// `slices_to_fill_surfaces_clipped()`
#[derive(Hash)]
struct Clip;

impl Stage for Clip {
    type Input = Pair<Surfaces, Inside>;
    type Output = Surfaces;
    const NAME: &'static str = "Fill surfaces";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Inside the walls".into()
    }
    fn run(&self, (typed, inside): &Self::Input) -> Result<Surfaces> {
        Ok(Surfaces(surfaces::clip(&typed.0, &inside.fill)))
    }
    fn bytes(out: &Surfaces) -> usize {
        out.bytes()
    }
}

/// What a layer means for the solid layers above and below it.
#[derive(Hash)]
struct Shells;

impl Stage for Shells {
    /// The flow is that of solid infill.
    type Input = (Artifact<Pair<Surfaces, Inside>>, Artifact<[Flow; 1]>);
    type Output = Shell;
    const NAME: &'static str = "Shell surfaces";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Surfaces that layers near them support".into()
    }
    fn run(&self, (input, flow): &Self::Input) -> Result<Shell> {
        let ((typed, inside), [solid]) = (&**input, **flow);
        Ok(Shell::new(&typed.0, &inside.fill, solid))
    }
    fn bytes(out: &Shell) -> usize {
        let polygons = [&out.top, &out.bottom].into_iter().chain(&out.inside).flatten();
        size_of::<Shell>() + polygons.map(polygon_bytes).sum::<usize>()
    }
}

impl Show for Shell {
    fn facts(&self, out: &mut Facts) {
        out.some("Top outlines", self.top.len());
        out.some("Bottom outlines", self.bottom.len());
        out.some("Outlines inside walls", self.inside.iter().flatten().count());
    }
    fn draw(&self, out: &mut Drawing) {
        let inside = self.inside.as_deref().unwrap_or_default();
        for (look, outlines) in
            [(Look::Void, inside), (Look::Top, &self.top), (Look::Bottom, &self.bottom)]
        {
            outlines.iter().for_each(|ring| out.ring(look, ring));
        }
    }
}

type ShellSource = (Artifact<Pair<Shell, Islands>>, Artifact<Place>);

/// What a layer has above or below it.
#[derive(Hash)]
struct Side {
    next: Option<Artifact<Islands>>,
    /// Of the layers that count for the shell on this side, the nearest first.
    shells: Option<Vec<Artifact<Shell>>>,
}

impl Side {
    fn near(&self) -> surfaces::Near<'_> {
        surfaces::Near {
            next: self.next.as_ref().map(|islands| islands.0.as_slice()),
            shells: self.shells.as_ref().map(|shells| shells.iter().map(|s| &**s).collect()),
        }
    }
}

/// The neighbours that the shells of a layer need. A setting that reaches as far as another
/// gives the same.
#[derive(Hash)]
struct Reached {
    own: Artifact<Shell>,
    above: Side,
    below: Side,
}

impl Reached {
    fn new(
        shell: &Artifact<Shell>,
        near: &Window<ShellSource>,
        [top, bottom]: [ShellSettings; 2],
    ) -> Self {
        let own = near.at(0).expect("the layer itself");
        let side = |step: i32, settings: ShellSettings, distance: &dyn Fn(&Place) -> f64| {
            let layers: Vec<_> = (1..).map_while(|i| near.at(step * i)).collect();
            let reach = settings.reach(layers.iter().map(|other| distance(&other.1)));
            Side {
                next: layers.first().map(|other| other.0.1.clone()),
                shells: reach.map(|n| layers[..n].iter().map(|other| other.0.0.clone()).collect()),
            }
        };
        let bottom_z = |place: &Place| place.print_z - place.height();
        Self {
            own: shell.clone(),
            above: side(1, top, &|other| other.print_z - own.1.print_z),
            below: side(-1, bottom, &|other| bottom_z(&own.1) - bottom_z(other)),
        }
    }
}

/// `prepare_fill_surfaces()` and `PrintObject::discover_vertical_shells()`
#[derive(Hash)]
struct VerticalShells(Told);

impl Stage for VerticalShells {
    /// Surfaces and which of them are small, flows of solid infill and outer walls, and the
    /// layers around.
    type Input = (Artifact<Pair<Pair<Surfaces, Vec<usize>>, [Flow; 2]>>, Artifact<Reached>);
    type Output = Surfaces;
    const NAME: &'static str = "Vertical shells";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        format!("Solid where the layers near do not hold or cover · {}", self.0.0)
    }
    fn run(&self, (input, near): &Self::Input) -> Result<Surfaces> {
        let (own, flows) = &**input;
        let (surfaces, small) = &**own;
        let mut out = surfaces.0.clone();
        surfaces::fill_small_areas(&mut out, small);
        let (above, below) = (near.above.near(), near.below.near());
        surfaces::vertical_shells(&mut out, &near.own, &above, &below, **flows);
        Ok(Surfaces(out))
    }
    fn bytes(out: &Surfaces) -> usize {
        out.bytes()
    }
}

/// `prepare_fill_surfaces()` where no vertical shells follow.
#[derive(Hash)]
struct Prepare(Told);

impl Stage for Prepare {
    /// Surfaces and which of them are small.
    type Input = Pair<Surfaces, Vec<usize>>;
    /// The surfaces themselves if none are.
    type Output = Artifact<Surfaces>;
    const NAME: &'static str = "Prepared surfaces";
    fn settings(&self) -> String {
        format!("Solid infill in small areas · {}", self.0.0)
    }
    fn run(&self, (surfaces, small): &Self::Input) -> Result<Artifact<Surfaces>> {
        if small.is_empty() {
            return Ok(surfaces.clone());
        }
        let mut out = surfaces.0.clone();
        surfaces::fill_small_areas(&mut out, small);
        Ok(Artifact::new(Surfaces(out)))
    }
    fn bytes(out: &Artifact<Surfaces>) -> usize {
        size_of::<Artifact<Surfaces>>() + out.bytes()
    }
}

/// `LayerRegion::process_external_surfaces()`
#[derive(Hash)]
struct External {
    walls: u8,
    bridges: Told,
}

impl Stage for External {
    /// The flows are those of outer and inner walls and solid infill. The angle is that of the
    /// settings, in degrees, for a layer that has bridges.
    type Input = Pair<Pair<Surfaces, [Flow; 3]>, Option<u16>>;
    type Output = Surfaces;
    const NAME: &'static str = "External surfaces";
    const VERSION: u32 = 3;
    fn settings(&self) -> String {
        format!("Grown into the walls and sparse infill · bridges {}", self.bridges.0)
    }
    fn run(&self, (input, angle): &Self::Input) -> Result<Surfaces> {
        let (surfaces, flows) = &**input;
        let [external, inner, solid] = **flows;
        let flows = external::Flows { external, inner, solid };
        let angle = angle.map(f64::from);
        Ok(Surfaces(external::process(&surfaces.0, &flows, self.walls.into(), angle)))
    }
    fn bytes(out: &Surfaces) -> usize {
        out.bytes()
    }
}

/// The end of `process_external_surfaces()`: it looks for small sparse areas again.
#[derive(Hash)]
struct FillSmall(Told);

impl Stage for FillSmall {
    /// Surfaces and which of them are small.
    type Input = Pair<Surfaces, Vec<usize>>;
    /// The surfaces themselves if none are.
    type Output = Artifact<Surfaces>;
    const NAME: &'static str = "Small sparse areas";
    fn settings(&self) -> String {
        format!("Solid infill instead · {}", self.0.0)
    }
    fn run(&self, (surfaces, small): &Self::Input) -> Result<Artifact<Surfaces>> {
        if small.is_empty() {
            return Ok(surfaces.clone());
        }
        Ok(Artifact::new(Surfaces(external::fill_small_areas(&surfaces.0, small))))
    }
    fn bytes(out: &Artifact<Surfaces>) -> usize {
        size_of::<Artifact<Surfaces>>() + out.bytes()
    }
}

/// Bridges of one layer, if it has any.
#[derive(Clone, Default, Hash)]
pub(crate) struct Bridges(Option<Vec<Bridge>>);

impl Bridges {
    fn bytes(&self) -> usize {
        let one = |b: &Bridge| size_of::<Bridge>() + b.area.iter().map(polygon_bytes).sum::<usize>();
        self.0.iter().flatten().map(one).sum()
    }
}

impl Bridges {
    fn list(&self) -> &[Bridge] {
        self.0.as_deref().unwrap_or_default()
    }

    fn draw_in(&self, look: Look, out: &mut Drawing) {
        self.list().iter().flat_map(|bridge| &bridge.area).for_each(|ring| out.ring(look, ring));
    }
}

/// Candidates have no direction yet.
impl Show for Bridges {
    fn facts(&self, out: &mut Facts) {
        out.some("Candidates", self.list().len());
    }
    fn draw(&self, out: &mut Drawing) {
        self.draw_in(Look::InnerBridge, out);
    }
}

type Filled = Pair<Surfaces, Inside>;

fn bridge_layer<'a>(
    (surfaces, inside): &'a Filled,
    print_z: f64,
    solid: Flow,
    dense: bool,
) -> infill_bridges::Layer<'a> {
    infill_bridges::Layer { surfaces: &surfaces.0, fill: &inside.fill, print_z, solid, dense }
}

/// `PrintObject::bridge_over_infill()`: solid areas that nothing holds.
#[derive(Hash)]
struct FindBridges;

impl Stage for FindBridges {
    /// The layer and the one below, the flow of solid infill, and whether there is sparse infill
    /// without gaps below.
    type Input = (Artifact<Pair<Window<Filled>, [Flow; 1]>>, Artifact<bool>);
    type Output = Bridges;
    const NAME: &'static str = "Bridge candidates";
    fn settings(&self) -> String {
        "Solid infill over sparse infill and voids".into()
    }
    fn run(&self, (input, dense): &Self::Input) -> Result<Bridges> {
        let (near, flow) = &**input;
        let (Some(own), Some(lower)) = (near.at(0), near.at(-1)) else {
            return Ok(Bridges::default());
        };
        // Neither the height nor the flow of the lower layer matters.
        let [solid] = **flow;
        let found = infill_bridges::candidates(
            &bridge_layer(own, 0., solid, **dense),
            &bridge_layer(lower, 0., solid, **dense),
        );
        Ok(Bridges((!found.is_empty()).then_some(found)))
    }
    fn bytes(out: &Bridges) -> usize {
        out.bytes()
    }
}

/// A layer below bridges: its surfaces, how they are filled, whether it is the first and the
/// phase of its sparse infill.
type Below = (Artifact<Pair<Surfaces, Filling>>, Artifact<Pair<bool, Phase>>);

/// Sparse infill lines, for a layer that has bridges above.
#[derive(Default, Hash)]
struct Anchors(Polylines);

impl Show for Anchors {
    fn facts(&self, out: &mut Facts) {
        out.some("Lines to hold on to", self.0.len());
    }
    fn draw(&self, out: &mut Drawing) {
        self.0.iter().for_each(|line| out.line(Look::Sparse, &line.points, THIN));
    }
}

/// `generate_sparse_infill_polylines_for_anchoring()`
#[derive(Hash)]
struct FindAnchors(Told);

impl Stage for FindAnchors {
    /// The layer below, if this one has candidates.
    type Input = Option<Artifact<Below>>;
    type Output = Anchors;
    const NAME: &'static str = "Infill below bridges";
    fn settings(&self) -> String {
        format!("Sparse infill of the layer below bridges · {}", self.0.0)
    }
    fn run(&self, below: &Self::Input) -> Result<Anchors> {
        let Some(below) = below else { return Ok(Anchors::default()) };
        let ((surfaces, filling), (first, phase)) = (&*below.0, &*below.1);
        let Some((flows, choice)) = filling.lines()? else { return Ok(Anchors::default()) };
        // What is further down only splits narrow solid infill.
        let lower = (!**first).then_some([].as_slice());
        Ok(Anchors(infill_bridges::sparse_lines(&surfaces.0, lower, &flows, &choice, phase)))
    }
    fn bytes(out: &Anchors) -> usize {
        let one = |line: &Polyline| {
            size_of::<Polyline>() + line.points.capacity() * size_of::<clipper6::Point>()
        };
        size_of::<Anchors>() + out.0.iter().map(one).sum::<usize>()
    }
}

/// Candidates, the infill that they can hold on to and the height of their layer.
type Candidates = (Artifact<Pair<Bridges, Anchors>>, Artifact<Place>);

/// Layers whose bridges build on each other.
#[derive(Hash)]
struct Cluster {
    /// The lowest layer that they reach into.
    first: usize,
    /// Those with bridges, from the first to the last.
    with: Vec<usize>,
}

impl Cluster {
    fn last(&self) -> usize {
        self.with[self.with.len() - 1]
    }
}

/// Finds the cluster that reaches a layer.
struct Clusters {
    /// All layers, as clusters count from the first that there is.
    candidates: Port<LayerStack<Pair<Bridges, Place>>>,
    clusters: Port<Vec<Cluster>>,
}

/// A cluster, and the candidates of its layers. The numbers of layers are those of the plate.
struct Reach<'a> {
    first: usize,
    with: Vec<(usize, &'a Bridges)>,
    layer: usize,
}

impl Clusters {
    fn find<'a>(&self, run: &'a Run, layer: LayerId) -> Option<(usize, Reach<'a>)> {
        let layers = run.output(&self.candidates)?;
        let start = layers.schedule().ids().start;
        let place = layer.0.checked_sub(start)?;
        let clusters = run.output(&self.clusters)?;
        let i = clusters.iter().position(|c| (c.first..=c.last()).contains(&place))?;
        let bridges = |&i: &usize| (start + i, &*layers[i].0);
        let with = clusters[i].with.iter().map(bridges).collect();
        Some((i, Reach { first: start + clusters[i].first, with, layer: layer.0 }))
    }
}

impl Results for Clusters {
    fn at<'a>(&self, run: &'a Run, At { layer, .. }: At) -> Option<StageResult<'a>> {
        let (_, reach) = self.find(run, layer)?;
        let layers: Vec<_> = reach.with.iter().map(|(layer, _)| layer).collect();
        Some(StageResult::new(Fingerprint::of(&(reach.first, layers)), reach))
    }
}

impl Show for Reach<'_> {
    fn facts(&self, out: &mut Facts) {
        let (last, _) = self.with[self.with.len() - 1];
        out.say("Layers of the cluster", format!("{}–{}", self.first + 1, last + 1));
        out.count("Of them with bridges", self.with.len());
    }
    /// The candidates of all its layers.
    fn draw(&self, out: &mut Drawing) {
        for (layer, bridges) in &self.with {
            bridges.draw_in(if *layer == self.layer { Look::InnerBridge } else { Look::Void }, out);
        }
    }
}

/// Bridges with their directions, which a run finds for the layers of a cluster.
struct Expanded {
    clusters: Clusters,
    bridges: LayerPort<Bridges>,
}

struct Turned<'a>(&'a Bridges);

impl Results for Expanded {
    fn number(&self, run: &Run, At { layer, .. }: At) -> Option<LayerId> {
        self.clusters.find(run, layer).map(|(cluster, _)| LayerId(cluster))
    }
    fn at<'a>(&self, run: &'a Run, At { layer, .. }: At) -> Option<StageResult<'a>> {
        let bridges = run.layer_output(&self.bridges, layer)?;
        Some(StageResult::new(bridges.fingerprint(), Turned(bridges)))
    }
}

impl Show for Turned<'_> {
    fn facts(&self, out: &mut Facts) {
        out.some("Bridges", self.0.list().len());
        say_directions(self.0.list().iter().map(|bridge| bridge.angle), out);
    }
    fn draw(&self, out: &mut Drawing) {
        self.0.draw_in(Look::InnerBridge, out);
    }
}

/// Bridges of layers that are too close to each other to be worked on alone.
#[derive(Hash)]
struct FindClusters {
    /// Bridges over infill are threads as wide as the nozzle, whatever those over air are.
    thick: Flow,
}

impl Stage for FindClusters {
    type Input = LayerStack<Pair<Bridges, Place>>;
    type Output = Vec<Cluster>;
    const NAME: &'static str = "Bridge clusters";
    fn settings(&self) -> String {
        format!("Above each other within {} mm", self.thick.height)
    }
    fn run(&self, layers: &Self::Input) -> Result<Vec<Cluster>> {
        super::printable([self.thick])?;
        let z = |i: usize| layers[i].1.print_z;
        let bridges = |i: usize| Some((i, z(i), layers[i].0.0.as_deref()?));
        let with: Vec<_> = (0..layers.len()).filter_map(bridges).collect();
        let cluster = |with: Vec<usize>| {
            let top = with[0];
            let depth = infill_bridges::depth(z(top), (0..top).rev().map(z), self.thick);
            Cluster { first: top - depth, with }
        };
        Ok(infill_bridges::clusters(&with, self.thick).into_iter().map(cluster).collect())
    }
    fn bytes(out: &Vec<Cluster>) -> usize {
        out.iter().map(|c| size_of::<Cluster>() + c.with.capacity() * size_of::<usize>()).sum()
    }
}

/// The layers from the lowest to the last of a cluster, and which of them have bridges.
#[derive(Hash)]
struct Near {
    layers: Vec<Pair<Filled, Candidates>>,
    with: Vec<usize>,
}

/// Bridges with their anchors and directions.
#[derive(Hash)]
struct ExpandBridges {
    thick: Flow,
    dense: bool,
}

impl Stage for ExpandBridges {
    type Input = Near;
    /// Of the layers that have some.
    type Output = Vec<Artifact<Bridges>>;
    const NAME: &'static str = "Bridges over infill";
    fn settings(&self) -> String {
        format!("Anchored in the infill below · {} mm thick", self.thick.height)
    }
    fn run(&self, near: &Near) -> Result<Self::Output> {
        let thick = self.thick;
        // Expanding reads no lines of solid infill.
        let layers = near.layers.iter();
        let layers: Vec<_> = layers
            .map(|(filled, found)| bridge_layer(filled, found.1.print_z, thick, self.dense))
            .collect();
        // They build on each other, from the first to the last.
        let mut done: Vec<(f64, Vec<Bridge>)> = Vec::with_capacity(near.with.len());
        for &i in &near.with {
            let (found, _) = &*near.layers[i].1;
            let (own, anchors) = &**found;
            let below = || layers[..i].iter().rev();
            let z = layers[i].print_z;
            let depth = infill_bridges::depth(z, below().map(|l| l.print_z), thick);
            let nearest: Vec<_> = done.iter().rev().map(|(z, b)| (*z, b.as_slice())).collect();
            let expanded = infill_bridges::expand_bridges(
                &layers[i],
                own.0.clone().unwrap_or_default(),
                below().take(depth),
                &nearest,
                &anchors.0,
                thick,
            );
            done.push((z, expanded));
        }
        Ok(done.into_iter().map(|(_, bridges)| Artifact::new(Bridges(Some(bridges)))).collect())
    }
    fn bytes(out: &Self::Output) -> usize {
        out.iter().map(|b| size_of::<Bridges>() + b.bytes()).sum()
    }
}

/// Bridges cut out of the solid infill, and room for them in the layer below.
#[derive(Hash)]
struct ApplyBridges;

impl Stage for ApplyBridges {
    /// The flows are those of solid infill.
    type Input = Pair<(Artifact<Filled>, Artifact<Window<Bridges>>), Window<[Flow; 1]>>;
    type Output = Surfaces;
    const NAME: &'static str = "Infill surfaces";
    fn settings(&self) -> String {
        "Solid infill without bridges".into()
    }
    fn run(&self, (input, flows): &Self::Input) -> Result<Surfaces> {
        let (filled, near) = &**input;
        let bridges = |offset| near.at(offset).and_then(|b| b.0.as_deref());
        let solid = |offset| flows.at(offset).map(|flows| flows[0]);
        // Applying them does not read how dense the infill is.
        let layer = bridge_layer(filled, 0., solid(0).ok_or("Missing layer height")?, false);
        let above = bridges(1).zip(solid(1));
        Ok(Surfaces(infill_bridges::apply(&layer, bridges(0), above)))
    }
    fn bytes(out: &Surfaces) -> usize {
        out.bytes()
    }
}

/// `PrintObject::discover_sub_top_surfaces()`
#[derive(Hash)]
struct SubTops;

impl Stage for SubTops {
    /// The flow is that of solid infill.
    type Input = Pair<Window<Surfaces>, [Flow; 1]>;
    type Output = Surfaces;
    const NAME: &'static str = "Sub-top surfaces";
    fn settings(&self) -> String {
        "Solid infill below wide top surfaces".into()
    }
    fn run(&self, (near, flow): &Self::Input) -> Result<Surfaces> {
        let mut out = near.at(0).ok_or("Missing surfaces")?.0.clone();
        if let Some(upper) = near.at(1) {
            surfaces::sub_tops(&mut out, &upper.0, flow[0]);
        }
        Ok(Surfaces(out))
    }
    fn bytes(out: &Surfaces) -> usize {
        out.bytes()
    }
}

pub(crate) struct SurfaceBranch {
    /// Of the slices, before walls take their share.
    pub typed: LayerPort<Surfaces>,
    /// What gets filled.
    pub fill: LayerPort<Surfaces>,
    pub stages: Vec<StageView>,
}

impl SurfaceBranch {
    #[expect(clippy::too_many_arguments, reason = "one call, from the object")]
    pub(super) fn build(
        slices: &crate::slices::SliceBranch,
        walls: &WallBranch,
        places: &LayerPort<Place>,
        lines: &LayerPort<Line>,
        widths: Widths,
        planning: &Planning,
        strength: Strength,
        heights: Heights,
        reads: &mut crate::reads::Reads,
    ) -> Self {
        use OptionKey::*;
        let shape = planning.bead_shape;
        let key = |role, first| widths.key(role, first);
        let around = slices.outlines.window(-1..=1, Boundary::Empty).expect("fixed window");
        let outer = widths.flows(lines, [LineRole::Outer]);
        let solid = widths.flows(lines, [LineRole::Solid]);
        let detect = [strength.top_layers > 0, strength.bottom_layers > 0];
        let typed = slices.slices.zip(&around).zip(&outer).map(Classify { detect });
        reads.lines(&typed.node, shape, |first| vec![key(LineRole::Outer, first), TopLayers, BottomLayers]);
        let density = strength.density;
        let smallest =
            planning.surfaces.map_or(0, |settings| settings.minimum_sparse_area_milli_mm2);
        let smallest = (density > Density::NONE).then_some(f64::from(smallest) / 1000.);
        // Another limit only matters to layers with an area between it and the last one.
        let limit = smallest.map_or("no sparse infill".into(), |area| format!("up to {area} mm²"));
        let with_small = |surfaces: &LayerPort<Surfaces>| {
            let small = move |surfaces: &Surfaces| {
                smallest.map_or_else(Vec::new, |area| surfaces::small_areas(&surfaces.0, area))
            };
            surfaces.zip(&surfaces.derive("Which areas are small", small))
        };
        let inside = typed.zip(&walls.inside);
        let clipped = inside.map(Clip);

        let shell = |layers: u8, um: u32| ShellSettings {
            layers: layers.into(),
            thickness: f64::from(um) / 1000.,
        };
        let top = shell(strength.top_layers, planning.top_shell_thickness_um);
        let bottom = shell(strength.bottom_layers, planning.bottom_shell_thickness_um);
        // More layers than these cannot count.
        let reach = |layers: u8, um: u32| {
            let thinnest = heights.first_um.min(heights.normal_um).max(1);
            i32::from(layers).max(um.div_ceil(thinnest) as i32 + 1).max(1)
        };
        let down = reach(strength.bottom_layers, planning.bottom_shell_thickness_um);
        let up = reach(strength.top_layers, planning.top_shell_thickness_um);
        let one = |s: &ShellSettings| format!("{} layers or {:.2} mm", s.layers, s.thickness);
        let mut stages = vec![StageView::layers(&typed), StageView::layers(&clipped)];
        let small = with_small(&clipped);
        let shelled = if planning.vertical_shell == VerticalShell::Disabled {
            let prepared = small.map(Prepare(Told(limit.clone())));
            reads.bind(&prepared.node, [MinimumSparseArea, Infill]);
            reads.switches(&prepared.node, &[Switch::VerticalShells]);
            stages.push(StageView::layers(&prepared));
            prepared.select("Fill surfaces", |surfaces| surfaces)
        } else {
            let shells = inside.zip(&solid).map(Shells);
            reads.lines(&shells.node, shape, |first| vec![key(LineRole::Solid, first)]);
            // The setting decides whether the stage is there.
            reads.switches(&shells.node, &[Switch::VerticalShells]);
            let partial = planning.vertical_shell == VerticalShell::Partial;
            let seen = if partial { shells.derive("Skins of shells", Shell::partial) } else { shells.clone() };
            let near = seen
                .zip(&slices.outlines)
                .zip(places)
                .window(-down..=up, Boundary::Empty)
                .expect("bounded window");
            let near = shells
                .zip(&near)
                .derive("Layers of shells", move |(own, near)| Reached::new(own, near, [top, bottom]));
            let holds = if partial { "without the walls of other layers · " } else { "" };
            let told =
                format!("{holds}top {} · bottom {} · sparse areas {limit}", one(&top), one(&bottom));
            let flows = widths.flows(lines, [LineRole::Solid, LineRole::Outer]);
            let shelled = small.zip(&flows).zip(&near).map(VerticalShells(Told(told)));
            reads.lines(&shelled.node, shape, |first| {
                vec![key(LineRole::Solid, first), key(LineRole::Outer, first)]
            });
            // The heights tell which layers a thickness reaches.
            reads.also(&shelled.node, &[
                TopLayers, BottomLayers, LayerHeight, FirstLayerHeight, MinimumSparseArea, Infill,
            ]);
            reads.switches(&shelled.node, &[Switch::VerticalShells]);
            stages.extend([StageView::layers(&shells), StageView::layers(&shelled)]);
            shelled
        };

        // Without walls it does not matter how wide they would be.
        let roles = if strength.walls > 0 {
            [LineRole::Outer, LineRole::Inner, LineRole::Solid]
        } else {
            [LineRole::Solid; 3]
        };
        let flows = widths.flows(lines, roles);
        let degrees = planning.bridges.angle_degrees;
        let angle = shelled.derive("Direction of bridges", move |surfaces| {
            let bridges = || surfaces.0.iter().any(|s| s.kind == Kind::BottomBridge);
            (degrees > 0 && bridges()).then_some(degrees)
        });
        let bridges = if degrees > 0 { format!("at {degrees}°") } else { "in the best direction".into() };
        let external = External { walls: strength.walls, bridges: Told(bridges) };
        let grown = shelled.zip(&flows).zip(&angle).map(external);
        reads.lines(&grown.node, shape, |first| {
            let mut keys = vec![Walls, BridgeAngle];
            keys.extend(roles.map(|role| key(role, first)));
            keys.dedup();
            keys
        });
        let joined = with_small(&grown).map(FillSmall(Told(limit)));
        reads.bind(&joined.node, [MinimumSparseArea, Infill]);
        let external = joined.select("External and solid areas", |surfaces| surfaces);
        stages.extend([StageView::layers(&grown), StageView::layers(&joined)]);
        let external = if planning.vertical_shell == VerticalShell::Disabled {
            let near = shells::Near { typed: &typed, places, solid: &solid, outer: &outer };
            let hollow = density == Density::NONE;
            let (spread, scans) = near.spread(&external, [(bottom, down), (top, up)], hollow);
            for (scan, layers) in scans.iter().zip([BottomLayers, TopLayers]) {
                let node = scan.node();
                reads.lines(node, shape, |first| vec![key(LineRole::Outer, first)]);
                // A surface comes with the flow of its layer, which can be the first one.
                let solid = [true, false].map(|first| key(LineRole::Solid, first));
                reads.also(node, &solid);
                reads.also(node, &[layers, LayerHeight, FirstLayerHeight, Infill]);
                reads.switches(node, &[Switch::VerticalShells]);
            }
            stages.extend(scans);
            spread
        } else {
            external
        };

        let filled = external.zip(&walls.inside);
        let pairs = filled.window(-1..=0, Boundary::Empty).expect("fixed window");
        let dense = density == Density::FULL;
        let on_dense = pairs.derive("Dense infill below", move |near| {
            let has = |offset, kind| {
                near.at(offset).is_some_and(|filled| filled.0.0.iter().any(|s| s.kind == kind))
            };
            dense && has(0, Kind::InternalSolid) && has(-1, Kind::Internal)
        });
        let candidates = pairs.zip(&solid).zip(&on_dense).map(FindBridges);
        reads.lines(&candidates.node, shape, |first| vec![key(LineRole::Solid, first), Infill]);
        // Only the order of the fills matters here, not the narrow ones. The lines of bridges do
        // not change it.
        let mut fillers = Fillers::new(planning, strength, heights);
        fillers.narrow = false;
        fillers.bridges = false;
        let filling = fillers.of(&external, lines, widths);
        let first = places.derive("First layer", |place| place.index == 0);
        let below = external
            .zip(&filling)
            .zip(&first.zip(&fillers.sparse_phases(places, &filling)))
            .window(-1..=-1, Boundary::Empty)
            .expect("fixed window");
        let anchors = candidates
            .zip(&below)
            .derive("Layer below bridges", |(found, below)| {
                found.0.as_ref().and_then(|_| below.at(-1).cloned())
            })
            .map(FindAnchors(Told(format!("{} · {}", fillers.describe(), fillers.turned()))));
        fillers.bind(&anchors.node, widths, shape, reads);
        if density > Density::NONE {
            fillers.bind_phase(&anchors.node, reads);
        }
        // The layer below may be the first.
        reads.also(&anchors.node, &[key(LineRole::Solid, true), FirstLayerHeight]);
        let thick = widths.thick();
        let found = candidates.zip(places).all();
        let clusters = found.then(FindClusters { thick });
        reads.bind(&clusters.node, [BridgeFlow, LayerHeight, FirstLayerHeight]);
        let expanded = filled
            .zip(&candidates.zip(&anchors).zip(places))
            .all()
            .zip(&clusters)
            .derive("Layers of clusters", |(layers, clusters)| {
                let near = |c: &Cluster| Artifact::new(Near {
                    layers: (c.first..=c.last()).map(|i| (*layers[i]).clone()).collect(),
                    with: c.with.iter().map(|i| i - c.first).collect(),
                });
                clusters.iter().map(near).collect::<Vec<_>>()
            })
            .map_items(ExpandBridges { thick, dense });
        reads.bind(&expanded.node, [BridgeFlow, Infill, LayerHeight, FirstLayerHeight]);
        let bridges = candidates
            .all()
            .zip(&clusters.zip(&expanded))
            .derive("Bridges by layer", |(layers, found)| {
                let mut out = vec![Artifact::<Bridges>::default(); layers.len()];
                let (clusters, expanded) = &**found;
                for (cluster, bridges) in clusters.iter().zip(expanded.iter()) {
                    for (&i, bridges) in cluster.with.iter().zip(bridges.iter()) {
                        out[i] = bridges.clone();
                    }
                }
                LayerStack::new(layers.schedule().clone(), out).expect("one entry for each layer")
            })
            .layers();
        let near = bridges.window(0..=1, Boundary::Empty).expect("fixed window");
        let flows = solid.window(0..=1, Boundary::Empty).expect("fixed window");
        let bridged = filled.zip(&near).zip(&flows).map(ApplyBridges);
        reads.lines(&bridged.node, shape, |first| vec![key(LineRole::Solid, first)]);
        // The flow of the layer above, which is a usual one.
        reads.also(&bridged.node, &[key(LineRole::Solid, false), LayerHeight]);

        let above = bridged.window(0..=1, Boundary::Empty).expect("fixed window");
        let fill = above.zip(&solid).map(SubTops);
        reads.lines(&fill.node, shape, |first| vec![key(LineRole::Solid, first)]);
        let found = || Clusters { candidates: found.clone(), clusters: clusters.clone() };
        stages.extend([
            StageView::layers(&candidates),
            StageView::layers(&anchors),
            StageView::new(&clusters.node, found()),
            StageView::new(&expanded.node, Expanded { clusters: found(), bridges }),
            StageView::layers(&bridged),
            StageView::layers(&fill),
        ]);
        Self { stages, typed, fill }
    }
}
