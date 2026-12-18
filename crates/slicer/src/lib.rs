//! Headless FDM plan. PlateObject is the editable instance, Arc<Mesh> its
//! shared asset. Only assembly needs the instance ID and XY placement.
mod geometry;
mod stages;
pub use geometry::{Point, Ring, Segment};
use mesh::{LayerSpan, ObjectId, Plate, SliceSettings};
pub use pipeline::{
    Action, Event, Fingerprint, LayerId, LayerPort, LayerSchedule, LayerStack, Node, StageStats,
};
use pipeline::{Artifact, Evaluation, Port, Result, Stage};
use stages::{Classic, Cut, Normalize, Rectilinear, Source};
pub use stages::{
    Contour, Contours, Cuts, Direction, InfillPaths, LINE_WIDTH_UM, Perimeters, Regions, Wall, WallPaths,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, atomic::AtomicBool};

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub struct Density(u8);
impl Density {
    pub fn new(percent: u8) -> Option<Self> {
        (percent <= 100).then_some(Self(percent))
    }
    pub fn percent(self) -> u8 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strength {
    pub walls: u8,
    pub density: Density,
}
impl Default for Strength {
    fn default() -> Self {
        Self {
            walls: 2,
            density: Density(15),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overrides {
    pub walls: Option<u8>,
    pub density: Option<Density>,
}
impl Overrides {
    pub fn resolve(self, default: Strength) -> Strength {
        Strength {
            walls: self.walls.unwrap_or(default.walls),
            density: self.density.unwrap_or(default.density),
        }
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub struct Heights {
    first_um: u32,
    normal_um: u32,
}
impl Heights {
    pub fn settings(self) -> SliceSettings {
        SliceSettings {
            first_layer_height: self.first_um as f32 / 1000.,
            layer_height: self.normal_um as f32 / 1000.,
        }
    }
}
impl From<SliceSettings> for Heights {
    fn from(s: SliceSettings) -> Self {
        let um = |mm: f32| (mm.max(SliceSettings::MIN_LAYER_HEIGHT) * 1000.).round() as u32;
        Self {
            first_um: um(s.first_layer_height),
            normal_um: um(s.layer_height),
        }
    }
}

#[derive(Hash)]
pub struct PlacedPaths {
    pub id: ObjectId,
    xy: [u32; 2],
    pub walls: Artifact<LayerStack<WallPaths>>,
    pub infill: Artifact<LayerStack<InfillPaths>>,
}
impl PlacedPaths {
    pub fn offset(&self) -> [f32; 2] {
        self.xy.map(f32::from_bits)
    }
}

#[derive(Hash)]
pub struct PlatePaths {
    pub heights: Heights,
    pub objects: Vec<PlacedPaths>,
}

type LocalPaths = (Artifact<LayerStack<WallPaths>>, Artifact<LayerStack<InfillPaths>>);
#[derive(Hash)]
struct Assemble {
    heights: Heights,
    placements: Vec<(ObjectId, [u32; 2])>,
}
impl Stage for Assemble {
    type Input = Vec<Artifact<LocalPaths>>;
    type Output = PlatePaths;
    const NAME: &'static str = "Plate";
    fn settings(&self) -> String {
        format!("{} visible", self.placements.len())
    }
    fn run(&self, local: &Self::Input) -> Result<PlatePaths> {
        let objects = self
            .placements
            .iter()
            .zip(local)
            .map(|(&(id, xy), p)| PlacedPaths {
                id,
                xy,
                walls: p.0.clone(),
                infill: p.1.clone(),
            })
            .collect();
        Ok(PlatePaths {
            heights: self.heights,
            objects,
        })
    }
    fn bytes(p: &PlatePaths) -> usize {
        // A flat stack can have thousands of references to just one wall
        // geometry. Count shared allocations once within the plate.
        let mut walls = std::collections::HashSet::new();
        let mut infill = std::collections::HashSet::new();
        let mut bytes = p.objects.capacity() * size_of::<PlacedPaths>();
        for o in &p.objects {
            bytes += o.walls.len()
                * (size_of::<Artifact<WallPaths>>()
                    + size_of::<Artifact<InfillPaths>>()
                    + size_of::<u64>());
            for w in o.walls.iter() {
                if walls.insert(w.fingerprint()) {
                    bytes += stages::path_bytes(w);
                }
            }
            for f in o.infill.iter() {
                if infill.insert(f.fingerprint()) {
                    bytes += Rectilinear::bytes(f);
                }
            }
        }
        bytes
    }
}

pub struct Branch {
    pub id: ObjectId,
    pub name: String,
    pub strength: Strength,
    pub overrides: Overrides,
    pub cut: Port<Cuts>,
    pub contours: LayerPort<Contours>,
    pub regions: LayerPort<Regions>,
    pub perimeters: LayerPort<Perimeters>,
    pub walls: LayerPort<WallPaths>,
    pub interior: LayerPort<Regions>,
    pub direction: LayerPort<Direction>,
    pub infill: LayerPort<InfillPaths>,
}
pub struct Plan {
    pub branches: Vec<Branch>,
    pub plate: Port<PlatePaths>,
}

/// The executor and mesh digests persist across preview generations.
///
/// ```
/// use mesh::{Mesh, Plate, SliceSettings};
/// use slicer::{Density, Overrides, Slicer, Strength};
/// use std::{collections::HashMap, sync::atomic::AtomicBool};
///
/// let engine = Slicer::default();
/// let mut plate = Plate::default();
/// let id = plate.add("block", Mesh::cuboid([0.; 3], [20., 20., 2.])).unwrap();
/// let mut overrides = HashMap::new();
/// let preview = |options: &HashMap<_, _>| {
///     let plan = engine.plan(&plate, SliceSettings::default(), Strength::default(), options);
///     engine.slice(plan, &AtomicBool::new(false)).unwrap()
/// };
/// let first = preview(&overrides);
/// overrides.insert(id, Overrides { density: Density::new(30), walls: None });
/// let second = preview(&overrides);
/// let branch = &second.plan.branches[0];
/// assert_eq!(second.run.stats(&branch.perimeters.node).computed, 0);
/// assert_eq!(second.run.stats(&branch.infill.node).computed, 2);
/// assert_eq!(first.layers[0].infill * 2, second.layers[0].infill);
/// ```
#[derive(Clone)]
pub struct Slicer {
    pub engine: pipeline::Engine,
    assets: Arc<Mutex<HashMap<ObjectId, Artifact<Source>>>>,
}
impl Default for Slicer {
    fn default() -> Self {
        Self {
            engine: pipeline::Engine::new(256 << 20),
            assets: Arc::default(),
        }
    }
}
impl Slicer {
    pub fn plan(
        &self,
        plate: &Plate,
        settings: SliceSettings,
        defaults: Strength,
        overrides: &HashMap<ObjectId, Overrides>,
    ) -> Plan {
        let heights = Heights::from(settings);
        let mut branches = vec![];
        let mut placements = vec![];
        let mut parts = vec![];
        let mut assets = self.assets.lock().unwrap();
        assets.retain(|id, _| plate.get(*id).is_some());
        for object in plate.objects().iter().filter(|o| o.visible) {
            let id = object.id;
            let overrides = overrides.get(&id).copied().unwrap_or_default();
            let strength = overrides.resolve(defaults);
            if !assets.get(&id).is_some_and(|s| Arc::ptr_eq(&s.0, &object.mesh)) {
                let shared = assets.values().find(|s| Arc::ptr_eq(&s.0, &object.mesh)).cloned();
                assets.insert(
                    id,
                    shared.unwrap_or_else(|| Artifact::new(Source(object.mesh.clone()))),
                );
            }
            let mesh = Port::source("Mesh", assets[&id].clone());
            let cut = mesh.then(Cut {
                heights,
                z_bits: object.offset[2].to_bits(),
            });
            let contours = cut.project_layers(|batch| &batch.layers);
            let regions = contours.map(Normalize);
            let perimeters = regions.map(Classic {
                count: strength.walls,
                width_um: LINE_WIDTH_UM,
            });
            let walls = perimeters.select("Wall paths", |p| &p.walls);
            let interior = perimeters.select("Fill area", |p| &p.interior);
            let direction = contours.context("Direction", |_, id| {
                if id.0.is_multiple_of(2) {
                    Direction::Horizontal
                } else {
                    Direction::Vertical
                }
            });
            let infill = interior.zip(&direction).map(Rectilinear {
                density: strength.density,
                width_um: LINE_WIDTH_UM,
            });
            parts.push(walls.all().zip(&infill.all()));
            placements.push((id, [object.offset[0], object.offset[1]].map(f32::to_bits)));
            branches.push(Branch {
                id,
                name: object.name.clone(),
                strength,
                overrides,
                cut,
                contours,
                regions,
                perimeters,
                walls,
                interior,
                direction,
                infill,
            });
        }
        let plate = Port::gather(parts).then(Assemble { heights, placements });
        Plan { branches, plate }
    }
    pub fn slice(&self, plan: Plan, superseded: &AtomicBool) -> Result<Report> {
        let run = self.engine.evaluate(&plan.plate, superseded)?;
        let mut report = Report {
            run,
            plan,
            layers: vec![],
            open_contours: 0,
            truncated: false,
        };
        for (branch, part) in report.plan.branches.iter().zip(&report.run.value.objects) {
            let c = report.run.output(&branch.cut).unwrap();
            report.open_contours += c.open;
            report.truncated |= c.truncated;
            if report.layers.len() < c.layers.len() {
                for index in report.layers.len()..c.layers.len() {
                    let z = c.layers.schedule().span_um(LayerId(index)).unwrap();
                    let span = LayerSpan {
                        bottom: z.start as f32 / 1000.,
                        top: z.end as f32 / 1000.,
                    };
                    report.layers.push(Summary {
                        span,
                        index,
                        contours: 0,
                        walls: 0,
                        infill: 0,
                    });
                }
            }
            for (i, l) in c.layers.iter().enumerate() {
                let summary = &mut report.layers[i];
                summary.contours += l.len();
                summary.walls += part.walls[i].loops.len();
                summary.infill += part.infill[i].segments.len();
            }
        }
        Ok(report)
    }
}

pub struct Summary {
    pub index: usize,
    pub span: LayerSpan,
    pub contours: usize,
    pub walls: usize,
    pub infill: usize,
}
pub struct Report {
    pub plan: Plan,
    pub run: Evaluation<PlatePaths>,
    pub layers: Vec<Summary>,
    pub open_contours: usize,
    pub truncated: bool,
}
impl Report {
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }
    /// Batched and plate stages execute once per logical node.
    pub fn event<T>(&self, port: &Port<T>) -> Option<&Event> {
        self.run.event(&port.node, None)
    }

    /// Projections have no independent execution. Use `run.layer_output`
    /// for the individual wall paths and fill area from `perimeters`.
    pub fn layer_event<T>(&self, port: &LayerPort<T>, id: LayerId) -> Option<&Event> {
        self.run.event(&port.node, Some(id))
    }
}
