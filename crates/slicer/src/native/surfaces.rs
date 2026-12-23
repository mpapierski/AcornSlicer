// SPDX-License-Identifier: AGPL-3.0-only
use super::fills::{Fillers, Filling};
use super::walls::Inside;
use super::{Line, LineRole, Place, Present, Surfaces, WallBranch, Widths, polygon_bytes};
use crate::{Density, Heights, Islands, OptionKey, Planning, Strength};
use clipper6::{Polyline, Polylines};
use pipeline::{Artifact, Boundary, LayerPort, LayerStack, Node, Result, Stage, Window};
use std::sync::Arc;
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
    type Input = (Artifact<Pair<Islands, Window<Present>>>, Artifact<[Flow; 1]>);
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
        let near = |offset| near.at(offset).and_then(|p| Some(p.as_ref()?.0.as_slice()));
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
    fn settings(&self) -> String {
        "Surfaces that layers near them support".into()
    }
    fn run(&self, (input, flow): &Self::Input) -> Result<Shell> {
        let ((typed, inside), [solid]) = (&**input, **flow);
        Ok(Shell::new(&typed.0, &inside.fill, solid))
    }
    fn bytes(out: &Shell) -> usize {
        let polygons = [&out.top, &out.bottom, &out.inside].into_iter().flatten();
        size_of::<Shell>() + polygons.map(polygon_bytes).sum::<usize>()
    }
}

type ShellSource = (Artifact<Pair<Shell, Present>>, Artifact<Place>);

/// What a layer has above or below it.
#[derive(Hash)]
struct Side {
    next: Present,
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
    /// None above the top of the object.
    fn new(near: &Window<ShellSource>, top: ShellSettings, bottom: ShellSettings) -> Option<Self> {
        let layer = |offset| near.at(offset).filter(|source| source.0.1.is_some());
        let own = layer(0)?;
        let side = |step: i32, settings: ShellSettings, distance: &dyn Fn(&Place) -> f64| {
            let layers: Vec<_> = (1..).map_while(|i| layer(step * i)).collect();
            let reach = settings.reach(layers.iter().map(|other| distance(&other.1)));
            Side {
                next: layers.first().and_then(|other| (*other.0.1).clone()),
                shells: reach.map(|n| layers[..n].iter().map(|other| other.0.0.clone()).collect()),
            }
        };
        let bottom_z = |place: &Place| place.print_z - place.height();
        Some(Self {
            own: own.0.0.clone(),
            above: side(1, top, &|other| other.print_z - own.1.print_z),
            below: side(-1, bottom, &|other| bottom_z(&own.1) - bottom_z(other)),
        })
    }
}

/// `prepare_fill_surfaces()` and `PrintObject::discover_vertical_shells()`
#[derive(Hash)]
struct VerticalShells;

impl Stage for VerticalShells {
    /// Surfaces and which of them are small, flows of solid infill and outer walls, and the
    /// layers around.
    type Input = (Artifact<Pair<Pair<Surfaces, Vec<usize>>, [Flow; 2]>>, Artifact<Option<Reached>>);
    type Output = Surfaces;
    const NAME: &'static str = "Vertical shells";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Solid where the layers near do not hold or cover".into()
    }
    fn run(&self, (input, near): &Self::Input) -> Result<Surfaces> {
        let (own, flows) = &**input;
        let (surfaces, small) = &**own;
        let mut out = surfaces.0.clone();
        surfaces::fill_small_areas(&mut out, small);
        if let Some(near) = &**near {
            let (above, below) = (near.above.near(), near.below.near());
            surfaces::vertical_shells(&mut out, &near.own, &above, &below, **flows);
        }
        Ok(Surfaces(out))
    }
    fn bytes(out: &Surfaces) -> usize {
        out.bytes()
    }
}

/// `LayerRegion::process_external_surfaces()`
#[derive(Hash)]
struct External {
    walls: u8,
}

impl Stage for External {
    /// The flows are those of outer and inner walls and solid infill.
    type Input = Pair<Surfaces, [Flow; 3]>;
    type Output = Surfaces;
    const NAME: &'static str = "External surfaces";
    const VERSION: u32 = 2;
    fn settings(&self) -> String {
        "Grown into the walls and sparse infill · bridge directions".into()
    }
    fn run(&self, (surfaces, flows): &Self::Input) -> Result<Surfaces> {
        let [external, inner, solid] = **flows;
        let flows = external::Flows { external, inner, solid };
        Ok(Surfaces(external::process(&surfaces.0, &flows, self.walls.into())))
    }
    fn bytes(out: &Surfaces) -> usize {
        out.bytes()
    }
}

/// The end of `process_external_surfaces()`: it looks for small sparse areas again.
#[derive(Hash)]
struct FillSmall;

impl Stage for FillSmall {
    /// Surfaces and which of them are small.
    type Input = Pair<Surfaces, Vec<usize>>;
    /// The surfaces themselves if none are.
    type Output = Artifact<Surfaces>;
    const NAME: &'static str = "Small sparse areas";
    fn settings(&self) -> String {
        "Solid infill instead".into()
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

/// `generate_sparse_infill_polylines_for_anchoring()`
#[derive(Hash)]
struct FindAnchors;

impl Stage for FindAnchors {
    /// The layer below, if this one has candidates.
    type Input = Option<Artifact<Below>>;
    type Output = Anchors;
    const NAME: &'static str = "Infill below bridges";
    fn settings(&self) -> String {
        "Sparse infill of the layer below bridges".into()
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

/// Bridges of layers that are too close to each other to be worked on alone.
#[derive(Hash)]
struct FindClusters {
    /// Bridges are as thick as the nozzle.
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
    pub stages: Vec<Arc<Node>>,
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
        let around = slices.present.window(-1..=1, Boundary::Empty).expect("fixed window");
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
        let with_small = |surfaces: &LayerPort<Surfaces>| {
            let limit = smallest.map_or_else(String::new, |area| format!("Up to {area} mm²"));
            let small = move |surfaces: &Surfaces| {
                smallest.map_or_else(Vec::new, |area| surfaces::small_areas(&surfaces.0, area))
            };
            surfaces.zip(&surfaces.derive_with_settings("Which areas are small", limit, small))
        };
        let inside = typed.zip(&walls.inside);
        let clipped = inside.map(Clip);

        let shells = inside.zip(&solid).map(Shells);
        reads.lines(&shells.node, shape, |first| vec![key(LineRole::Solid, first)]);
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
        let near = shells
            .zip(&slices.present)
            .zip(places)
            .window(-down..=up, Boundary::Empty)
            .expect("bounded window")
            .derive_with_settings(
                "Layers of shells",
                format!("Top {} · bottom {}", one(&top), one(&bottom)),
                move |near| Reached::new(near, top, bottom),
            );
        let flows = widths.flows(lines, [LineRole::Solid, LineRole::Outer]);
        let shelled = with_small(&clipped).zip(&flows).zip(&near).map(VerticalShells);
        reads.lines(&shelled.node, shape, |first| {
            vec![key(LineRole::Solid, first), key(LineRole::Outer, first)]
        });
        // The heights tell which layers a thickness reaches.
        reads.also(&shelled.node, &[
            TopLayers, BottomLayers, LayerHeight, FirstLayerHeight, MinimumSparseArea, Infill,
        ]);

        let roles = [LineRole::Outer, LineRole::Inner, LineRole::Solid];
        let flows = widths.flows(lines, roles);
        let grown = shelled.zip(&flows).map(External { walls: strength.walls });
        reads.lines(&grown.node, shape, |first| {
            let mut keys = vec![Walls];
            keys.extend(roles.map(|role| key(role, first)));
            keys.dedup();
            keys
        });
        let joined = with_small(&grown).map(FillSmall);
        reads.bind(&joined.node, [MinimumSparseArea, Infill]);
        let external = joined.select("External and solid areas", |surfaces| surfaces);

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
        // Only the order of the fills matters here, not the narrow ones.
        let mut fillers = Fillers::new(planning, strength, heights);
        fillers.narrow = false;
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
            .map(FindAnchors);
        fillers.bind(&anchors.node, widths, shape, reads);
        if density > Density::NONE {
            fillers.bind_phase(&anchors.node, reads);
        }
        // The layer below may be the first.
        reads.also(&anchors.node, &[key(LineRole::Solid, true), FirstLayerHeight]);
        let nozzle = super::mm(widths.nozzle);
        let thick = Flow::bridging(nozzle, nozzle);
        let clusters = candidates.zip(places).all().then(FindClusters { thick });
        reads.bind(&clusters.node, [LayerHeight, FirstLayerHeight]);
        let expanded = filled
            .zip(&candidates.zip(&anchors).zip(places))
            .all()
            .zip(&clusters)
            .derive("Layers of clusters", |(layers, clusters)| {
                let near = |c: &Cluster| Artifact::new(Near {
                    layers: (c.first..=c.with[c.with.len() - 1]).map(|i| (*layers[i]).clone()).collect(),
                    with: c.with.iter().map(|i| i - c.first).collect(),
                });
                clusters.iter().map(near).collect::<Vec<_>>()
            })
            .map_items(ExpandBridges { thick, dense });
        reads.bind(&expanded.node, [Infill, LayerHeight, FirstLayerHeight]);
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
        let stages = [
            &typed.node, &clipped.node, &shells.node, &shelled.node, &grown.node, &joined.node,
            &candidates.node, &anchors.node, &clusters.node, &expanded.node, &bridged.node,
            &fill.node,
        ];
        Self { stages: stages.map(Arc::clone).into(), typed, fill }
    }
}
