// SPDX-License-Identifier: AGPL-3.0-only
use super::fills::{Fillers, fill_settings};
use super::walls::Inside;
use super::{Line, Place, Surfaces, WallBranch, Widths, polygon_bytes};
use crate::{Heights, Islands, OptionKey, Planning, Strength};
use pipeline::{Artifact, Boundary, LayerPort, LayerStack, Node, Result, Stage, Window};
use rayon::prelude::*;
use std::sync::Arc;
use studio::infill_bridges::{self, Bridge};
use studio::surfaces::{self, Shell, ShellLayer, ShellSettings};
use studio::{Flow, external};

type Pair<A, B> = (Artifact<A>, Artifact<B>);

/// `PrintObject::detect_surfaces_type()`: what is open to the air or the bed.
#[derive(Hash)]
struct Classify {
    widths: Widths,
}

impl Stage for Classify {
    /// Slices, and the islands of the layers around.
    type Input = (Artifact<Pair<Islands, Window<Islands>>>, Artifact<Line>);
    type Output = Surfaces;
    const NAME: &'static str = "Surface types";
    fn settings(&self) -> String {
        "Open areas wider than a tenth of a wall".into()
    }
    fn run(&self, (input, line): &Self::Input) -> Result<Surfaces> {
        let (slices, near) = &**input;
        let near = |offset| near.at(offset).map(|islands| islands.0.as_slice());
        let flow = self.widths.flow(self.widths.outer, line);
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
struct Shells {
    widths: Widths,
}

impl Stage for Shells {
    type Input = (Artifact<Pair<Surfaces, Inside>>, Artifact<Line>);
    type Output = Shell;
    const NAME: &'static str = "Shell surfaces";
    fn settings(&self) -> String {
        "Surfaces that layers near them support".into()
    }
    fn run(&self, (input, line): &Self::Input) -> Result<Shell> {
        let (typed, inside) = &**input;
        let solid = self.widths.flow(self.widths.solid, line);
        Ok(Shell::new(&typed.0, &inside.fill, solid))
    }
    fn bytes(out: &Shell) -> usize {
        let polygons = [&out.top, &out.bottom, &out.inside].into_iter().flatten();
        size_of::<Shell>() + polygons.map(polygon_bytes).sum::<usize>()
    }
}

type ShellSource = (Artifact<Pair<Shell, Islands>>, Artifact<Place>);

/// `PrintObject::discover_vertical_shells()`
#[derive(Hash)]
struct VerticalShells {
    widths: Widths,
    top: (u8, u32),
    bottom: (u8, u32),
}

impl Stage for VerticalShells {
    type Input = Pair<Surfaces, Window<ShellSource>>;
    type Output = Surfaces;
    const NAME: &'static str = "Vertical shells";
    fn settings(&self) -> String {
        let one = |(layers, um): (u8, u32)| {
            format!("{layers} layers or {:.2} mm", f64::from(um) / 1000.)
        };
        format!("Top {} · bottom {}", one(self.top), one(self.bottom))
    }
    fn run(&self, (surfaces, near): &Self::Input) -> Result<Surfaces> {
        let layer = |offset| -> Option<ShellLayer> {
            let source = near.at(offset)?;
            let ((shell, islands), place) = (&*source.0, &source.1);
            let (print_z, height) = (place.print_z, place.height());
            Some(ShellLayer { shell, islands: &islands.0, print_z, height })
        };
        let own = layer(0).ok_or("Missing shell layer")?;
        let above: Vec<_> = (1..).map_while(layer).collect();
        let below: Vec<_> = (1..).map_while(|i| layer(-i)).collect();
        let line = near.at(0).ok_or("Missing shell layer")?.1.line();
        let solid = self.widths.flow(self.widths.solid, &line);
        let external = self.widths.flow(self.widths.outer, &line);
        let mm = |um: u32| f64::from(um) / 1000.;
        let settings = ShellSettings {
            top_layers: self.top.0.into(),
            top_thickness: mm(self.top.1),
            bottom_layers: self.bottom.0.into(),
            bottom_thickness: mm(self.bottom.1),
        };
        let mut out = surfaces.0.clone();
        surfaces::vertical_shells(&mut out, &own, &above, &below, [solid, external], &settings);
        Ok(Surfaces(out))
    }
    fn bytes(out: &Surfaces) -> usize {
        out.bytes()
    }
}

/// `LayerRegion::process_external_surfaces()`
#[derive(Hash)]
struct External {
    widths: Widths,
    walls: u8,
    smallest_milli_mm2: u32,
}

impl Stage for External {
    type Input = Pair<Surfaces, Line>;
    type Output = Surfaces;
    const NAME: &'static str = "External surfaces";
    fn settings(&self) -> String {
        "Grown into the walls and sparse infill · bridge directions".into()
    }
    fn run(&self, (surfaces, line): &Self::Input) -> Result<Surfaces> {
        let w = self.widths;
        let flows = external::Flows {
            external: w.flow(w.outer, line),
            inner: w.flow(w.inner, line),
            solid: w.flow(w.solid, line),
        };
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
struct FindBridges {
    widths: Widths,
}

impl Stage for FindBridges {
    type Input = (Artifact<Window<Filled>>, Artifact<Line>);
    type Output = Bridges;
    const NAME: &'static str = "Bridge candidates";
    fn settings(&self) -> String {
        "Solid infill over sparse infill".into()
    }
    fn run(&self, (near, line): &Self::Input) -> Result<Bridges> {
        let (Some(own), Some(lower)) = (near.at(0), near.at(-1)) else {
            return Ok(Bridges::default());
        };
        // Neither the height nor the flow of the lower layer matters.
        let solid = self.widths.flow(self.widths.solid, line);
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

/// Bridges with their anchors and directions.
#[derive(Hash)]
struct ExpandBridges {
    widths: Widths,
    fillers: Fillers,
}

impl Stage for ExpandBridges {
    type Input = Pair<LayerStack<Filled>, LayerStack<(Artifact<Bridges>, Artifact<Place>)>>;
    type Output = LayerStack<Bridges>;
    const NAME: &'static str = "Bridges over infill";
    fn settings(&self) -> String {
        format!("Anchored in the infill below · {}", self.fillers.describe())
    }
    fn run(&self, (filled, found): &Self::Input) -> Result<Self::Output> {
        let w = self.widths;
        let layers: Vec<_> = filled
            .iter()
            .zip(found.iter())
            .map(|(filled, found)| {
                let place = &found.1;
                bridge_layer(filled, place.print_z, w.flow(w.solid, &place.line()))
            })
            .collect();
        let bridges = |i: usize| Some((i, layers[i].print_z, found[i].0.0.as_deref()?));
        let with: Vec<_> = (0..layers.len()).filter_map(bridges).collect();
        let nozzle = super::mm(w.nozzle);
        let thick = Flow::bridging(nozzle, nozzle);
        let clusters = infill_bridges::clusters(&with, thick);
        let choice = self.fillers.choice();
        // The bridges of a cluster build on each other, from the first to the last.
        let expand = |cluster: &Vec<usize>| {
            let mut done: Vec<(usize, Vec<Bridge>)> = Vec::with_capacity(cluster.len());
            for &i in cluster {
                let below = &found[i - 1].1;
                let lines = infill_bridges::sparse_lines(
                    layers[i - 1].surfaces,
                    i.checked_sub(2).map(|l| layers[l].surfaces),
                    i - 1,
                    &self.fillers.flows(&w, &below.line()),
                    &choice,
                    &fill_settings(),
                );
                let own = found[i].0.0.clone().unwrap_or_default();
                let nearest: Vec<_> =
                    done.iter().rev().map(|(l, b)| (layers[*l].print_z, b.as_slice())).collect();
                let expanded = infill_bridges::expand_bridges(
                    &layers[i],
                    own,
                    layers[..i].iter().rev(),
                    &nearest,
                    &lines,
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
struct ApplyBridges {
    widths: Widths,
}

impl Stage for ApplyBridges {
    type Input = Pair<(Artifact<Filled>, Artifact<Window<Bridges>>), Window<Line>>;
    type Output = Surfaces;
    const NAME: &'static str = "Infill surfaces";
    fn settings(&self) -> String {
        "Solid infill without bridges".into()
    }
    fn run(&self, (input, lines): &Self::Input) -> Result<Surfaces> {
        let (filled, near) = &**input;
        let bridges = |offset| near.at(offset).and_then(|b| b.0.as_deref());
        let solid = |offset| Some(self.widths.flow(self.widths.solid, lines.at(offset)?));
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
struct SubTops {
    widths: Widths,
}

impl Stage for SubTops {
    type Input = Pair<Window<Surfaces>, Line>;
    type Output = Surfaces;
    const NAME: &'static str = "Sub-top surfaces";
    fn settings(&self) -> String {
        "Solid infill below wide top surfaces".into()
    }
    fn run(&self, (near, line): &Self::Input) -> Result<Surfaces> {
        let mut out = near.at(0).ok_or("Missing surfaces")?.0.clone();
        if let Some(upper) = near.at(1) {
            surfaces::sub_tops(&mut out, &upper.0, self.widths.flow(self.widths.solid, line));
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
        let around = slices.outlines.window(-1..=1, Boundary::Empty).expect("fixed window");
        let typed = slices.slices.zip(&around).zip(lines).map(Classify { widths });
        reads.lines(&typed.node, shape, |first| vec![key(OuterWidth, first)]);
        let smallest_milli_mm2 =
            planning.surfaces.map_or(0, |settings| settings.minimum_sparse_area_milli_mm2);
        let inside = typed.zip(&walls.inside);
        let prepared = inside.map(Clip { smallest_milli_mm2 });
        reads.bind(&prepared.node, [MinimumSparseArea]);

        let shells = inside.zip(lines).map(Shells { widths });
        reads.lines(&shells.node, shape, |first| vec![key(SolidWidth, first)]);
        let vertical = VerticalShells {
            widths,
            top: (strength.top_layers, planning.top_shell_thickness_um),
            bottom: (strength.bottom_layers, planning.bottom_shell_thickness_um),
        };
        let reach = |(layers, um): (u8, u32)| {
            let thinnest = heights.first_um.min(heights.normal_um).max(1);
            i32::from(layers).max(um.div_ceil(thinnest) as i32 + 1).max(1)
        };
        let near = shells
            .zip(&slices.outlines)
            .zip(places)
            .window(-reach(vertical.bottom)..=reach(vertical.top), Boundary::Empty)
            .expect("bounded window");
        let shelled = prepared.zip(&near).map(vertical);
        reads.lines(&shelled.node, shape, |first| {
            vec![TopLayers, BottomLayers, key(SolidWidth, first), key(OuterWidth, first)]
        });

        let external =
            shelled.zip(lines).map(External { widths, walls: strength.walls, smallest_milli_mm2 });
        reads.lines(&external.node, shape, |first| {
            vec![Walls, MinimumSparseArea, key(OuterWidth, first), key(SolidWidth, first)]
        });

        let filled = external.zip(&walls.inside);
        let pairs = filled.window(-1..=0, Boundary::Empty).expect("fixed window");
        let candidates = pairs.zip(lines).map(FindBridges { widths });
        reads.lines(&candidates.node, shape, |first| vec![key(SolidWidth, first)]);
        let fillers = Fillers::new(planning, strength, heights);
        let expanded = filled
            .all()
            .zip(&candidates.zip(places).all())
            .then(ExpandBridges { widths, fillers });
        reads.lines(&expanded.node, shape, |first| {
            vec![Infill, key(SparseWidth, first), key(SolidWidth, first)]
        });
        let bridges = expanded.layers();
        let near = bridges.window(0..=1, Boundary::Empty).expect("fixed window");
        let above = lines.window(0..=1, Boundary::Empty).expect("fixed window");
        let bridged = filled.zip(&near).zip(&above).map(ApplyBridges { widths });
        reads.lines(&bridged.node, shape, |first| vec![key(SolidWidth, first)]);

        let above = bridged.window(0..=1, Boundary::Empty).expect("fixed window");
        let fill = above.zip(lines).map(SubTops { widths });
        reads.lines(&fill.node, shape, |first| vec![key(SolidWidth, first)]);
        let stages = [
            &typed.node, &prepared.node, &shells.node, &shelled.node, &external.node,
            &candidates.node, &expanded.node, &bridged.node, &fill.node,
        ];
        Self { stages: stages.map(Arc::clone).into(), typed, fill }
    }
}
