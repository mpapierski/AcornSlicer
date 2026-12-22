// SPDX-License-Identifier: AGPL-3.0-only
use super::{Brims, Collections, Object, path_bytes};
use crate::{Islands, OptionKey, Placement, Planning, SpeedSettings};
use pipeline::{Artifact, LayerPort, LayerSchedule, LayerStack, Port, Result, Stage};
use std::hash::{Hash, Hasher};
use studio::extrusion::Role;
use studio::order::{self, Head, Loops, Stroke};
use studio::seam::LayerSeams;
use studio::speed::{Speeds, WallSpeeds};

/// The strokes of an object on one layer, in the order and direction of printing. They are
/// in the object's coordinates, and those of its brim in the coordinates of the plate.
#[derive(Clone, Default, Hash)]
pub(crate) struct Strokes {
    /// `has_extrusions()`: Studio also starts the layer for paths that the seam gap uses up.
    pub started: bool,
    pub strokes: Vec<Stroke>,
}

impl Strokes {
    pub(super) fn bytes(&self) -> usize {
        let one = |s: &Stroke| size_of::<Stroke>() + s.paths.iter().map(path_bytes).sum::<usize>();
        self.strokes.iter().map(one).sum()
    }
}

/// What Studio extrudes on the way to one point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Strand {
    pub role: Role,
    /// Of the line, not of its rounded end points.
    pub volume_mm3: f64,
    pub mm3_per_mm: f64,
    pub overhang_degree: f64,
    /// Zero unless a jump in the speed was eased.
    pub smooth_speed: f64,
}

impl Hash for Strand {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.role.hash(h);
        [self.volume_mm3, self.mm3_per_mm, self.overhang_degree, self.smooth_speed]
            .map(f64::to_bits)
            .hash(h);
    }
}

/// Studio's names for the speeds of walls.
fn wall_speeds(s: &SpeedSettings) -> WallSpeeds {
    let [a, b, c, d] = s.overhang_bands_mm_s.map(f64::from);
    let outer_wall = f64::from(s.wall_mm_s);
    WallSpeeds {
        inner_wall: s.inner_wall_mm_s.map_or(outer_wall, f64::from),
        outer_wall,
        overhangs: s.overhang_wall_mm_s.map(|open| [a, b, c, d, f64::from(open)]),
        bridge: s.bridge_mm_s.into(),
        first_layer: s.first_layer_mm_s.map(f64::from),
        flow: s.max_flow_mm3_s(),
        smoothing: s.smooth_coefficient_milli as f32 / 1000.,
    }
}

/// Studio's names for the speeds of a print.
pub(crate) fn speeds(s: &SpeedSettings) -> Speeds {
    let walls = wall_speeds(s);
    let solid = f64::from(s.skin_mm_s);
    Speeds {
        sparse: s.infill_mm_s.into(),
        solid,
        vertical_shell: s.vertical_shell.resolve(s.skin_mm_s).into(),
        top: s.top_mm_s.map_or(solid, f64::from),
        gap: s.gap_mm_s.into(),
        first_layer_infill: s.first_fill_mm_s.map(f64::from).or(walls.first_layer).unwrap_or(solid),
        walls,
    }
}

type Walls = (Artifact<LayerStack<Collections>>, Artifact<LayerStack<LayerSeams>>);
type Objects = (Artifact<Vec<Artifact<Layers>>>, Artifact<Vec<Placement>>);
type Layers = (Artifact<(Artifact<LayerStack<Islands>>, Artifact<LayerStack<Collections>>)>, Artifact<Walls>);

/// Strokes of each object.
#[derive(Hash)]
pub(crate) struct Route(pub(super) Vec<LayerStack<Strokes>>);

/// `GCode::process_layer()`: layer after layer, the objects in the order of the plate.
#[derive(Hash)]
struct Print {
    seam_gap_um: u32,
    /// Studio has the gap as a part of it, which decides how the gap is rounded.
    nozzle_um: u32,
    /// Distance of the wipe before the nozzle rises to a new layer.
    wipe_um: Option<u32>,
    /// Loops are cut where these make them speed up gradually. A wipe goes back over the cuts,
    /// and what comes next starts from its end. None cuts no loops.
    speeds: Option<WallSpeeds>,
}

impl Stage for Print {
    type Input = (Artifact<Objects>, Artifact<Brims>);
    type Output = Route;
    const NAME: &'static str = "Print order";
    fn settings(&self) -> String {
        format!(
            "Walls, then fills of each island · nearest first · {} µm seam gap",
            self.seam_gap_um
        )
    }
    fn run(&self, (input, brims): &Self::Input) -> Result<Route> {
        let (objects, placements) = &**input;
        let units = |um: u32| studio::scale(f64::from(um) / 1000.);
        let gap = units(self.nozzle_um) * (f64::from(self.seam_gap_um) / f64::from(self.nozzle_um));
        let shifts = placements.iter().map(Placement::shift).collect::<Result<Vec<_>>>()?;
        let count = objects.iter().map(|o| o.0.0.len()).max().unwrap_or(0);
        let mut head = Head::new(clipper6::Point::default());
        let mut origin = clipper6::Point::default();
        let mut out: Vec<Vec<Artifact<Strokes>>> = vec![Vec::new(); objects.len()];
        let filled = |paths: &Collections| paths.0.iter().any(|c| !c.entities.is_empty());
        let mut started = false;
        for layer in 0..count {
            // Studio leaves out a layer that has no paths.
            let prints = |object: &Artifact<Layers>| {
                let (fills, walls) = (&object.0.1, &object.1.0);
                [walls, fills].iter().any(|s| s.get(layer).is_some_and(|paths| filled(paths)))
            };
            if objects.iter().any(prints) {
                if let (Some(um), true) = (self.wipe_um, started) {
                    head.wipe(units(um));
                }
                started = true;
            }
            for (slot, ((object, &shift), out)) in objects.iter().zip(&shifts).zip(&mut out).enumerate() {
                let ((islands, fills), (walls, seams)) = (&*object.0, &*object.1);
                let Some(islands) = islands.get(layer) else { continue };
                let seams = &seams[layer];
                let input = order::Layer {
                    islands: &islands.0,
                    walls: &walls[layer].0,
                    fills: &fills[layer].0,
                };
                let loops = Loops {
                    gap,
                    smooth: self.speeds.as_ref(),
                    on_bed: layer == 0,
                };
                let mut strokes = Vec::new();
                if let (0, true, Some(brim)) = (layer, prints(object), brims.0.get(slot)) {
                    if !brim.is_empty() {
                        head = head.moved_to(clipper6::Point::default() - origin);
                        origin = clipper6::Point::default();
                    }
                    strokes = order::brim(&mut head, brim.clone(), loops);
                }
                head = head.moved_to(shift - origin);
                origin = shift;
                for island in order::islands(&input) {
                    strokes.extend(order::island(&mut head, island, loops, |l, _| seams.place(l)));
                }
                out.push(Artifact::new(Strokes { started: prints(object), strokes }));
            }
        }
        let stack = |(object, strokes): (&Artifact<Layers>, Vec<Artifact<Strokes>>)| {
            let schedule: LayerSchedule = object.0.0.schedule().clone();
            LayerStack::new(schedule, strokes)
        };
        Ok(Route(objects.iter().zip(out).map(stack).collect::<Result<_>>()?))
    }
    fn bytes(out: &Route) -> usize {
        out.0.iter().flat_map(|stack| stack.iter()).map(|layer| layer.bytes()).sum()
    }
}

impl Route {
    /// The strokes of the plate and those of each object.
    pub(crate) fn build(
        objects: &[Object],
        placements: &Port<Vec<Placement>>,
        brims: &Port<Brims>,
        planning: &Planning,
        reads: &mut crate::reads::Reads,
    ) -> (Port<Self>, Vec<LayerPort<Strokes>>) {
        use OptionKey::*;
        let layers = |o: &Object| {
            let shapes = o.islands.all().zip(&o.fills.paths.all());
            shapes.zip(&o.walls.loops.all().zip(&o.seams.aligned.all()))
        };
        let wipes = planning.wipe.enabled && planning.machine.retraction.on_layer_change;
        let layers = Port::gather(objects.iter().map(layers).collect()).zip(placements);
        let speed = &planning.machine.speed;
        let eased = speed.smooth_coefficient_milli > 0;
        let route = layers.zip(brims).then(Print {
            seam_gap_um: planning.seam_gap_um,
            nozzle_um: planning.bridges.nozzle_um,
            wipe_um: wipes.then_some(planning.wipe.distance_um),
            speeds: eased.then(|| wall_speeds(speed)),
        });
        let mut keys = vec![SeamGap];
        if wipes {
            keys.push(WipeDistance);
        }
        if eased {
            keys.extend([
                WallSpeed, InnerWallSpeed, FirstLayerSpeed, BridgeSpeed, OverhangWallSpeed,
                OverhangQuarter, OverhangHalf, OverhangThreeQuarters, OverhangFull, MaxFlow,
            ]);
        }
        reads.bind(&route.node, keys);
        let of_object = |slot: usize| {
            let strokes = route.derive("Printed strokes", move |route: &Route| {
                let stack = &route.0[slot];
                LayerStack::new(stack.schedule().clone(), stack.to_vec())
                    .expect("one stroke list for each layer")
            });
            strokes.layers()
        };
        let strokes = (0..objects.len()).map(of_object).collect();
        (route, strokes)
    }
}
