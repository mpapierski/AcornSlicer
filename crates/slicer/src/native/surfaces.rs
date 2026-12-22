// SPDX-License-Identifier: AGPL-3.0-only
use super::fills::{Fillers, Filling, fill_settings};
use super::walls::Inside;
use super::{Line, Place, Present, Surfaces, WallBranch, Widths, polygon_bytes};
use crate::{Heights, Islands, OptionKey, Planning, Strength};
use clipper6::{Polyline, Polylines};
use pipeline::{Artifact, Boundary, LayerPort, LayerStack, Node, Result, Stage, Window};
use rayon::prelude::*;
use std::sync::Arc;
use studio::infill_bridges::{self, Bridge};
use studio::surfaces::{self, Shell, ShellLayer, ShellSettings};
use studio::{Flow, external};

type Pair<A, B> = (Artifact<A>, Artifact<B>);

/// `PrintObject::detect_surfaces_type()`: what is open to the air or the bed.
#[derive(Hash)]
struct Classify;

impl Stage for Classify {
    /// Slices, the islands of the layers around and the flow of outer walls.
    type Input = (Artifact<Pair<Islands, Window<Present>>>, Artifact<[Flow; 1]>);
    type Output = Surfaces;
    const NAME: &'static str = "Surface types";
    fn settings(&self) -> String {
        "Open areas wider than a tenth of a wall".into()
    }
    fn run(&self, (input, flow): &Self::Input) -> Result<Surfaces> {
        let ((slices, near), [flow]) = (&**input, **flow);
        let near = |offset| near.at(offset).and_then(|p| Some(p.as_ref()?.0.as_slice()));
        Ok(Surfaces(surfaces::classify(&slices.0, near(-1), near(1), flow)))
    }
    fn bytes(out: &Surfaces) -> usize {
        out.bytes()
    }
}

/// `slices_to_fill_surfaces_clipped()` and `prepare_fill_surfaces()`
#[derive(Hash)]
struct Clip {
    smallest_milli_mm2: u32,
}

impl Stage for Clip {
    type Input = Pair<Surfaces, Inside>;
    type Output = Surfaces;
    const NAME: &'static str = "Fill surfaces";
    fn settings(&self) -> String {
        let area = f64::from(self.smallest_milli_mm2) / 1000.;
        format!("Inside the walls · solid up to {area} mm²")
    }
    fn run(&self, (typed, inside): &Self::Input) -> Result<Surfaces> {
        let mut out = surfaces::clip(&typed.0, &inside.fill);
        surfaces::fill_small_areas(&mut out, f64::from(self.smallest_milli_mm2) / 1000.);
        Ok(Surfaces(out))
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

/// `PrintObject::discover_vertical_shells()`
#[derive(Hash)]
struct VerticalShells {
    top: (u8, u32),
    bottom: (u8, u32),
}

impl Stage for VerticalShells {
    /// The flows are those of solid infill and outer walls.
    type Input = (Artifact<Pair<Surfaces, [Flow; 2]>>, Artifact<Window<ShellSource>>);
    type Output = Surfaces;
    const NAME: &'static str = "Vertical shells";
    fn settings(&self) -> String {
        let one = |(layers, um): (u8, u32)| {
            format!("{layers} layers or {:.2} mm", f64::from(um) / 1000.)
        };
        format!("Top {} · bottom {}", one(self.top), one(self.bottom))
    }
    fn run(&self, (input, near): &Self::Input) -> Result<Surfaces> {
        let (surfaces, flows) = &**input;
        let layer = |offset| -> Option<ShellLayer> {
            let source = near.at(offset)?;
            let ((shell, islands), place) = (&*source.0, &source.1);
            let (print_z, height) = (place.print_z, place.height());
            Some(ShellLayer { shell, islands: &islands.as_ref()?.0, print_z, height })
        };
        let Some(own) = layer(0) else { return Ok(Surfaces(surfaces.0.clone())) };
        let above: Vec<_> = (1..).map_while(layer).collect();
        let below: Vec<_> = (1..).map_while(|i| layer(-i)).collect();
        let mm = |um: u32| f64::from(um) / 1000.;
        let settings = ShellSettings {
            top_layers: self.top.0.into(),
            top_thickness: mm(self.top.1),
            bottom_layers: self.bottom.0.into(),
            bottom_thickness: mm(self.bottom.1),
        };
        let mut out = surfaces.0.clone();
        surfaces::vertical_shells(&mut out, &own, &above, &below, **flows, &settings);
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
    smallest_milli_mm2: u32,
}

impl Stage for External {
    /// The flows are those of outer and inner walls and solid infill.
    type Input = Pair<Surfaces, [Flow; 3]>;
    type Output = Surfaces;
    const NAME: &'static str = "External surfaces";
    fn settings(&self) -> String {
        "Grown into the walls and sparse infill · bridge directions".into()
    }
    fn run(&self, (surfaces, flows): &Self::Input) -> Result<Surfaces> {
        let [external, inner, solid] = **flows;
        let flows = external::Flows { external, inner, solid };
        let smallest = f64::from(self.smallest_milli_mm2) / 1000.;
        Ok(Surfaces(external::process(&surfaces.0, &flows, self.walls.into(), smallest)))
    }
    fn bytes(out: &Surfaces) -> usize {
        out.bytes()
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
) -> infill_bridges::Layer<'a> {
    infill_bridges::Layer { surfaces: &surfaces.0, fill: &inside.fill, print_z, solid }
}

/// `PrintObject::bridge_over_infill()`: solid areas that nothing holds.
#[derive(Hash)]
struct FindBridges;

impl Stage for FindBridges {
    /// The flow is that of solid infill.
    type Input = (Artifact<Window<Filled>>, Artifact<[Flow; 1]>);
    type Output = Bridges;
    const NAME: &'static str = "Bridge candidates";
    fn settings(&self) -> String {
        "Solid infill over sparse infill".into()
    }
    fn run(&self, (near, flow): &Self::Input) -> Result<Bridges> {
        let (Some(own), Some(lower)) = (near.at(0), near.at(-1)) else {
            return Ok(Bridges::default());
        };
        // Neither the height nor the flow of the lower layer matters.
        let [solid] = **flow;
        let found = infill_bridges::candidates(
            &bridge_layer(own, 0., solid),
            &bridge_layer(lower, 0., solid),
        );
        Ok(Bridges((!found.is_empty()).then_some(found)))
    }
    fn bytes(out: &Bridges) -> usize {
        out.bytes()
    }
}

/// A layer below bridges: its surfaces, how they are filled, whether it is the first and
/// whether its number is odd.
type Below = (Artifact<Pair<Surfaces, Filling>>, Artifact<(bool, bool)>);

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
        let ((surfaces, filling), (first, odd)) = (&*below.0, *below.1);
        let Some((flows, choice)) = filling.lines() else { return Ok(Anchors::default()) };
        // What is further down only splits narrow solid infill.
        let lower = (!first).then_some([].as_slice());
        let settings = fill_settings();
        let index = usize::from(odd);
        let lines =
            infill_bridges::sparse_lines(&surfaces.0, lower, index, &flows, &choice, &settings);
        Ok(Anchors(lines))
    }
    fn bytes(out: &Anchors) -> usize {
        let one = |line: &Polyline| {
            size_of::<Polyline>() + line.points.capacity() * size_of::<clipper6::Point>()
        };
        size_of::<Anchors>() + out.0.iter().map(one).sum::<usize>()
    }
}

/// Bridges with their anchors and directions.
#[derive(Hash)]
struct ExpandBridges {
    /// Bridges are as thick as the nozzle.
    thick: Flow,
}

/// Candidates, the infill that they can hold on to and the height of their layer.
type Candidates = (Artifact<Pair<Bridges, Anchors>>, Artifact<Place>);

impl Stage for ExpandBridges {
    type Input = Pair<LayerStack<Filled>, LayerStack<Candidates>>;
    type Output = LayerStack<Bridges>;
    const NAME: &'static str = "Bridges over infill";
    fn settings(&self) -> String {
        format!("Anchored in the infill below · {} mm thick", self.thick.height)
    }
    fn run(&self, (filled, found): &Self::Input) -> Result<Self::Output> {
        let thick = self.thick;
        // Expanding reads no lines of solid infill.
        let layers: Vec<_> = filled
            .iter()
            .zip(found.iter())
            .map(|(filled, found)| bridge_layer(filled, found.1.print_z, thick))
            .collect();
        let candidates = |i: usize| &found[i].0.0.0;
        let bridges = |i: usize| Some((i, layers[i].print_z, candidates(i).as_deref()?));
        let with: Vec<_> = (0..layers.len()).filter_map(bridges).collect();
        let clusters = infill_bridges::clusters(&with, thick);
        // The bridges of a cluster build on each other, from the first to the last.
        let expand = |cluster: &Vec<usize>| {
            let mut done: Vec<(usize, Vec<Bridge>)> = Vec::with_capacity(cluster.len());
            for &i in cluster {
                let own = candidates(i).clone().unwrap_or_default();
                let nearest: Vec<_> =
                    done.iter().rev().map(|(l, b)| (layers[*l].print_z, b.as_slice())).collect();
                let expanded = infill_bridges::expand_bridges(
                    &layers[i],
                    own,
                    layers[..i].iter().rev(),
                    &nearest,
                    &found[i].0.1.0,
                    thick,
                );
                done.push((i, expanded));
            }
            done
        };
        let expanded: Vec<_> = clusters.par_iter().flat_map_iter(expand).collect();
        let none = Artifact::new(Bridges::default());
        let mut out = vec![none; layers.len()];
        for (i, bridges) in expanded {
            out[i] = Artifact::new(Bridges(Some(bridges)));
        }
        LayerStack::new(filled.schedule().clone(), out)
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
        let layer = bridge_layer(filled, 0., solid(0).ok_or("Missing layer height")?);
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
        let key = |role, first: bool| if first && widths.first.is_some() { FirstWidth } else { role };
        let around = slices.present.window(-1..=1, Boundary::Empty).expect("fixed window");
        let outer = widths.flows(lines, |w| [w.outer]);
        let solid = widths.flows(lines, |w| [w.solid]);
        let typed = slices.slices.zip(&around).zip(&outer).map(Classify);
        reads.lines(&typed.node, shape, |first| vec![key(OuterWidth, first)]);
        let smallest_milli_mm2 =
            planning.surfaces.map_or(0, |settings| settings.minimum_sparse_area_milli_mm2);
        let inside = typed.zip(&walls.inside);
        let prepared = inside.map(Clip { smallest_milli_mm2 });
        reads.bind(&prepared.node, [MinimumSparseArea]);

        let shells = inside.zip(&solid).map(Shells);
        reads.lines(&shells.node, shape, |first| vec![key(SolidWidth, first)]);
        let vertical = VerticalShells {
            top: (strength.top_layers, planning.top_shell_thickness_um),
            bottom: (strength.bottom_layers, planning.bottom_shell_thickness_um),
        };
        let reach = |(layers, um): (u8, u32)| {
            let thinnest = heights.first_um.min(heights.normal_um).max(1);
            i32::from(layers).max(um.div_ceil(thinnest) as i32 + 1).max(1)
        };
        let near = shells
            .zip(&slices.present)
            .zip(places)
            .window(-reach(vertical.bottom)..=reach(vertical.top), Boundary::Empty)
            .expect("bounded window");
        let flows = widths.flows(lines, |w| [w.solid, w.outer]);
        let shelled = prepared.zip(&flows).zip(&near).map(vertical);
        reads.lines(&shelled.node, shape, |first| {
            vec![TopLayers, BottomLayers, key(SolidWidth, first), key(OuterWidth, first)]
        });

        let flows = widths.flows(lines, |w| [w.outer, w.inner, w.solid]);
        let external =
            shelled.zip(&flows).map(External { walls: strength.walls, smallest_milli_mm2 });
        reads.lines(&external.node, shape, |first| {
            let widths = [OuterWidth, InnerWidth, SolidWidth].map(|role| key(role, first));
            let mut keys = vec![Walls, MinimumSparseArea];
            keys.extend(widths);
            keys.dedup();
            keys
        });

        let filled = external.zip(&walls.inside);
        let pairs = filled.window(-1..=0, Boundary::Empty).expect("fixed window");
        let candidates = pairs.zip(&solid).map(FindBridges);
        reads.lines(&candidates.node, shape, |first| vec![key(SolidWidth, first)]);
        // Only the order of the fills matters here, not the narrow ones.
        let mut fillers = Fillers::new(planning, strength, heights);
        fillers.narrow = false;
        let parity = places.derive("Layer parity", |p| (p.index == 0, p.index % 2 == 1));
        let below = external
            .zip(&fillers.of(&external, lines, widths))
            .zip(&parity)
            .window(-1..=-1, Boundary::Empty)
            .expect("fixed window");
        let anchors = candidates
            .zip(&below)
            .derive("Layer below bridges", |(found, below)| {
                found.0.as_ref().and_then(|_| below.at(-1).cloned())
            })
            .map(FindAnchors);
        fillers.bind(&anchors.node, widths, shape, reads);
        let nozzle = super::mm(widths.nozzle);
        let expanded = filled
            .all()
            .zip(&candidates.zip(&anchors).zip(places).all())
            .then(ExpandBridges { thick: Flow::bridging(nozzle, nozzle) });
        reads.lines(&expanded.node, shape, |_| vec![]);
        let bridges = expanded.layers();
        let near = bridges.window(0..=1, Boundary::Empty).expect("fixed window");
        let flows = solid.window(0..=1, Boundary::Empty).expect("fixed window");
        let bridged = filled.zip(&near).zip(&flows).map(ApplyBridges);
        reads.lines(&bridged.node, shape, |first| vec![key(SolidWidth, first)]);

        let above = bridged.window(0..=1, Boundary::Empty).expect("fixed window");
        let fill = above.zip(&solid).map(SubTops);
        reads.lines(&fill.node, shape, |first| vec![key(SolidWidth, first)]);
        let stages = [
            &typed.node, &prepared.node, &shells.node, &shelled.node, &external.node,
            &candidates.node, &anchors.node, &expanded.node, &bridged.node, &fill.node,
        ];
        Self { stages: stages.map(Arc::clone).into(), typed, fill }
    }
}
