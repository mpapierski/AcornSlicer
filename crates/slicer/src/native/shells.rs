// SPDX-License-Identifier: AGPL-3.0-only
//! Solid layers near surfaces, for vertical shells that are not ensured:
//! `PrintObject::discover_horizontal_shells()`. A bottom changes the layers above it and a top
//! those below, so one scan goes up and another one down. Each layer hands on what the next one
//! has to be solid for.
use super::{Drawing, Facts, Place, Show, StageView, Surfaces, Told, polygon_bytes};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage};
use studio::Flow;
use studio::horizontal_shells::{Crossing, Spread};
use studio::surfaces::{Kind, ShellSettings};

/// Kinds of surfaces that need solid layers on one side, in Studio's order.
const fn kinds(top: bool) -> &'static [Kind] {
    if top { &[Kind::Top] } else { &[Kind::Bottom, Kind::BottomBridge] }
}

fn has(surfaces: &Surfaces, kinds: &[Kind]) -> bool {
    surfaces.0.iter().any(|surface| kinds.contains(&surface.kind))
}

/// A surface on its way to other layers.
#[derive(Clone, Hash)]
struct Shell {
    spread: Artifact<Spread>,
    /// How many more layers it reaches at most.
    left: usize,
}

/// What a layer needs to know for its own surfaces.
#[derive(Hash)]
struct Source {
    /// The slices, with the room that walls take.
    typed: Artifact<Surfaces>,
    /// Of solid infill.
    solid: Flow,
    /// How many layers the shell takes besides this one, which are all there.
    layers: usize,
    /// Without sparse infill.
    hollow: bool,
}

/// The part that belongs to one layer.
#[derive(Hash)]
struct Layer {
    surfaces: Artifact<Surfaces>,
    /// The flow of outer walls.
    outer: Artifact<[Flow; 1]>,
    /// If it has such surfaces and other layers near them.
    source: Option<Source>,
}

impl Layer {
    fn shells(&self, surfaces: &Surfaces, top: bool) -> Vec<Shell> {
        let Some(Source { typed, solid, layers, hollow }) = &self.source else { return Vec::new() };
        let spread = |&kind| Spread::new(kind, &typed.0, &surfaces.0, *solid, *hollow);
        let spread = kinds(top).iter().filter_map(spread);
        spread.map(|spread| Shell { spread: Artifact::new(spread), left: *layers }).collect()
    }
}

#[derive(Hash)]
struct Crossed {
    surfaces: Artifact<Surfaces>,
    /// The first ones change a layer first.
    shells: Artifact<Vec<Shell>>,
}

impl Show for Crossed {
    fn facts(&self, out: &mut Facts) {
        self.surfaces.facts(out);
        out.some("Shells that go on", self.shells.len());
    }
    fn draw(&self, out: &mut Drawing) {
        self.surfaces.draw(out);
    }
}

/// Surfaces at the top spread down, others up.
#[derive(Hash)]
struct SpreadShells<const TOP: bool>(Told);

impl<const TOP: bool> Stage for SpreadShells<TOP> {
    type Input = (Artifact<Layer>, Artifact<Vec<Shell>>);
    type Output = Crossed;
    const NAME: &'static str = if TOP { "Shells below tops" } else { "Shells above bottoms" };
    fn settings(&self) -> String {
        format!("Solid infill as far as each layer has some · {}", self.0.0)
    }
    fn run(&self, (layer, shells): &Self::Input) -> Result<Crossed> {
        let [outer] = *layer.outer;
        let mut surfaces = layer.surfaces.clone();
        // The surfaces of a layer count as they are when Studio gets there: after the bottoms
        // below it, but before the tops above.
        let mut next = if TOP { layer.shells(&surfaces, TOP) } else { Vec::new() };
        if !shells.is_empty() {
            let mut out = surfaces.0.clone();
            for Shell { spread, left } in shells.iter() {
                let spread = match spread.cross(&mut out, outer) {
                    Crossing::Ended => continue,
                    Crossing::Same => spread.clone(),
                    Crossing::Less(spread) => Artifact::new(spread),
                };
                next.extend((*left > 1).then(|| Shell { spread, left: left - 1 }));
            }
            surfaces = Artifact::new(Surfaces(out));
        }
        if !TOP {
            next.extend(layer.shells(&surfaces, TOP));
        }
        Ok(Crossed { surfaces, shells: Artifact::new(next) })
    }
    fn bytes(out: &Crossed) -> usize {
        let shell = |shell: &Shell| shell.spread.areas.iter().map(polygon_bytes).sum::<usize>();
        let shells = out.shells.iter().map(|one| size_of::<Shell>() + shell(one)).sum::<usize>();
        size_of::<Crossed>() + out.surfaces.bytes() + shells
    }
}

/// What every layer has for its shells.
pub(super) struct Near<'a> {
    /// The slices.
    pub typed: &'a LayerPort<Surfaces>,
    pub places: &'a LayerPort<Place>,
    pub solid: &'a LayerPort<[Flow; 1]>,
    pub outer: &'a LayerPort<[Flow; 1]>,
}

impl Near<'_> {
    /// The surfaces with shells near bottoms and tops, and the stages for both. Each has its
    /// settings and the most layers that these can take.
    pub fn spread(
        &self,
        surfaces: &LayerPort<Surfaces>,
        [(bottom, up), (top, down)]: [(ShellSettings, i32); 2],
        hollow: bool,
    ) -> (LayerPort<Surfaces>, [StageView; 2]) {
        let none = Artifact::<Vec<Shell>>::default;
        let ends = if hollow { " · ends at walls" } else { "" };
        let told = |s: ShellSettings| Told(format!("{} layers or {:.2} mm{ends}", s.layers, s.thickness));
        let above = self.layers::<false>(surfaces, bottom, up, hollow);
        let above = above.scan(none(), SpreadShells::<false>(told(bottom)), |out| &out.shells);
        let surfaces = above.select("Solid above bottoms", |out| &out.surfaces);
        let below = self.layers::<true>(&surfaces, top, down, hollow);
        let below = below.scan_down(none(), SpreadShells::<true>(told(top)), |out| &out.shells);
        let surfaces = below.select("Solid below tops", |out| &out.surfaces);
        (surfaces, [StageView::layers(&above), StageView::layers(&below)])
    }

    fn layers<const TOP: bool>(
        &self,
        surfaces: &LayerPort<Surfaces>,
        shell: ShellSettings,
        most: i32,
        hollow: bool,
    ) -> LayerPort<Layer> {
        let around = if TOP { -most..=0 } else { 0..=most };
        let bottom_z = |place: &Place| place.print_z - place.height();
        let near = self.places.window(around, Boundary::Empty).expect("bounded window");
        let layers = near.derive("Layers of shells", move |near| {
            let own = near.at(0).expect("the layer itself");
            let others = (1..).map_while(|i| near.at(if TOP { -i } else { i }));
            let distance = |other: &Artifact<Place>| {
                if TOP { own.print_z - other.print_z } else { bottom_z(other) - bottom_z(own) }
            };
            shell.reach(others.map(distance)).unwrap_or(0)
        });
        surfaces.zip(self.outer).zip(&self.typed.zip(self.solid).zip(&layers)).derive(
            "Surfaces of shells",
            move |(own, source)| {
                let ((surfaces, outer), (typed, layers)) = (&**own, &**source);
                let ((typed, solid), layers) = (&**typed, **layers);
                let some = layers > 0 && (has(typed, kinds(TOP)) || has(surfaces, kinds(TOP)));
                let source = || Source { typed: typed.clone(), solid: solid[0], layers, hollow };
                Layer {
                    surfaces: surfaces.clone(),
                    outer: outer.clone(),
                    source: some.then(source),
                }
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipper6::{ApplySafetyOffset::No, EPSILON, ExPolygon, ExPolygons, Point, diff_ex, union_ex};
    use pipeline::{Data, Engine, LayerSchedule, LayerStack, Port};
    use std::hash::Hash;
    use std::sync::atomic::AtomicBool;
    use studio::scale;
    use studio::surfaces::{self, Surface};

    /// Numbers that look random and are always the same.
    struct Numbers(u32);

    impl Numbers {
        fn below(&mut self, limit: u32) -> u32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.0 >> 16) % limit
        }
        /// Of up to 8 mm, on a square of 20 mm.
        fn rectangles(&mut self, most: u32) -> ExPolygons {
            let count = self.below(most + 1);
            let one = |_| {
                let [x, y] = [0; 2].map(|_| f64::from(self.below(36)) / 2.);
                let [w, h] = [0; 2].map(|_| f64::from(self.below(16) + 1) / 2.);
                rectangle([x, y], [(x + w).min(20.), (y + h).min(20.)])
            };
            union_ex(&(0..count).map(one).collect::<Vec<_>>())
        }
    }

    fn rectangle([x0, y0]: [f64; 2], [x1, y1]: [f64; 2]) -> ExPolygon {
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        let corners = corners.map(|p| Point { x: scale(p[0]) as i32, y: scale(p[1]) as i32 });
        ExPolygon { contour: corners.to_vec().into(), holes: Vec::new() }
    }

    fn port<T: Data + Hash>(values: Vec<T>) -> LayerPort<T> {
        let schedule = LayerSchedule::new((1..=values.len() as u64).map(|i| 200 * i).collect()).unwrap();
        let layers = values.into_iter().map(Artifact::new).collect();
        Port::source("Layers", Artifact::new(LayerStack::new(schedule, layers).unwrap())).layers()
    }

    struct Part {
        slices: Vec<Vec<Surface>>,
        fill: Vec<Vec<Surface>>,
        places: Vec<Place>,
        flows: Vec<Flow>,
    }

    impl Part {
        fn new(seed: u32) -> Self {
            let mut numbers = Numbers(seed);
            let (mut slices, mut fill) = (Vec::new(), Vec::new());
            for i in 0..24 {
                let tops = numbers.rectangles(2);
                let bottoms = diff_ex(&numbers.rectangles(2), &tops, No);
                let bridges = diff_ex(&diff_ex(&numbers.rectangles(1), &tops, No), &bottoms, No);
                let other: Vec<_> = [&tops, &bottoms, &bridges].into_iter().flatten().collect();
                let whole = rectangle([0.; 2], [20.; 2]);
                let mut typed = Vec::new();
                surfaces::append(&mut typed, diff_ex(&whole, &other, No), Kind::Internal);
                surfaces::append(&mut typed, tops, Kind::Top);
                surfaces::append(&mut typed, bottoms, Kind::Bottom);
                surfaces::append(&mut typed, bridges, Kind::BottomBridge);
                // Some layers have room for infill only at a corner.
                let room = if i % 7 == 6 { [1., 5.] } else { [1., 19.] };
                let inside = [rectangle([room[0]; 2], [room[1]; 2])];
                let mut clipped = surfaces::clip(&typed, &inside);
                let bridge = clipped.iter_mut().filter(|surface| surface.kind == Kind::BottomBridge);
                bridge.for_each(|surface| surface.bridge_angle = f64::from(numbers.below(3)));
                fill.push(clipped);
                slices.push(typed);
            }
            let place = |i: usize| {
                let bottom = if i == 0 { 0. } else { 0.1 + 0.2 * i as f64 };
                Place { index: i, bottom, print_z: 0.3 + 0.2 * i as f64 }
            };
            let flow = |i| Flow::new(if i == 0 { 0.5 } else { 0.42 }, if i == 0 { 0.3 } else { 0.2 }, 0.4);
            Self { slices, fill, places: (0..24).map(place).collect(), flows: (0..24).map(flow).collect() }
        }

        /// The loops of `discover_horizontal_shells()`, layer by layer.
        fn in_order(&self, shells: [ShellSettings; 2], hollow: bool) -> Vec<Surfaces> {
            let mut fill = self.fill.clone();
            for i in 0..fill.len() {
                for kind in [Kind::Top, Kind::Bottom, Kind::BottomBridge] {
                    let top = kind == Kind::Top;
                    let shell = shells[usize::from(!top)];
                    let spread = Spread::new(kind, &self.slices[i], &fill[i], self.flows[i], hollow);
                    let Some(mut spread) = spread.filter(|_| shell.layers > 0) else { continue };
                    let next = |n: usize| if top { n.checked_sub(1) } else { Some(n + 1) };
                    for n in std::iter::successors(next(i), |&n| next(n)) {
                        let Some(other) = self.places.get(n) else { break };
                        let (own, bottom) = (&self.places[i], |place: &Place| place.print_z - place.height());
                        let distance =
                            if top { own.print_z - other.print_z } else { bottom(other) - bottom(own) };
                        if i.abs_diff(n) >= shell.layers && distance >= shell.thickness - EPSILON {
                            break;
                        }
                        match spread.cross(&mut fill[n], self.flows[n]) {
                            Crossing::Ended => break,
                            Crossing::Same => {}
                            Crossing::Less(rest) => spread = rest,
                        }
                    }
                }
            }
            fill.into_iter().map(Surfaces).collect()
        }

        fn in_scans(&self, [top, bottom]: [ShellSettings; 2], hollow: bool) -> Vec<Surfaces> {
            let of = |surfaces: &[Vec<Surface>]| port(surfaces.iter().cloned().map(Surfaces).collect());
            let flows = port(self.flows.iter().map(|&flow| [flow]).collect());
            let (typed, places) = (&of(&self.slices), &port(self.places.clone()));
            let near = Near { typed, places, solid: &flows, outer: &flows };
            let (spread, _) = near.spread(&of(&self.fill), [(bottom, 24), (top, 24)], hollow);
            let run = Engine::new(1 << 24).evaluate(&spread.all(), &AtomicBool::new(false)).unwrap();
            run.value.iter().map(|surfaces| (**surfaces).clone()).collect()
        }
    }

    /// Studio spreads the surfaces of the lowest layer first, up and down.
    #[test]
    fn one_scan_for_each_side_gives_what_studio_gets_layer_by_layer() {
        let shell = |layers, thickness| ShellSettings { layers, thickness };
        let solid = |all: &[Surfaces]| -> f64 {
            let surfaces = all.iter().flat_map(|layer| &layer.0);
            let solid = surfaces.filter(|surface| surface.kind == Kind::InternalSolid);
            solid.map(|surface| surface.expolygon.area()).sum()
        };
        for seed in 0..12 {
            let part = Part::new(seed);
            for shells in [
                [shell(5, 1.), shell(3, 0.)],
                [shell(2, 0.61), shell(1, 0.7)],
                [shell(0, 1.), shell(4, 0.)],
                [shell(3, 0.), shell(0, 0.)],
            ] {
                for hollow in [false, true] {
                    let (theirs, ours) = (part.in_order(shells, hollow), part.in_scans(shells, hollow));
                    assert!(solid(&theirs) > 0.);
                    for (i, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
                        assert_eq!(ours.0, theirs.0, "seed {seed}, {shells:?}, {hollow}, layer {i}");
                    }
                    assert_eq!(ours.len(), theirs.len());
                }
            }
            // The bottoms and the tops change some layers both, so that their order matters.
            let one = |shells| solid(&part.in_order(shells, false));
            let [tops, bottoms] = [[5, 0], [0, 5]].map(|[top, bottom]| one([shell(top, 0.), shell(bottom, 0.)]));
            assert!(one([shell(5, 0.); 2]) < tops + bottoms);
        }
    }
}
