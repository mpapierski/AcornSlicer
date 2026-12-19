//! Headless FDM plan. `PlateObject` is the editable instance, `Arc<Mesh>` its
//! shared asset. Assembly introduces the instance ID and XY placement.
mod commands;
pub use commands::{Command, CommandStream};
mod job;
pub use job::{
    FanSettings, Heater, JobAction, JobEvent, JobPhase, JobSettings, LayerRun, Lifecycle,
    LifecycleSettings, PrintJob, Targets, ThermalPlan, ThermalSettings,
};
mod cooling;
pub use cooling::{CoolingPlan, LayerControl, LayerTime, SlowdownSettings};
mod gcode;
pub mod replay;
pub use gcode::{Dialect, Firmware, Gcode, GcodeStyle, ProcedureLine};
mod geometry;
mod kinematics;
pub use kinematics::{
    AxisLimits, KinematicPlan, MachineProfile, Motion, MotionLimits, MotionTotals, SegmentLimits,
    ToolheadClearance,
};
mod validation;
pub use validation::{Axis, PrintArea, Validation, Warning, WarningKind};
mod machine;
pub use machine::{
    Deposit, Estimate, ExtrusionPlan, ExtrusionSettings, FilamentMapping, FilamentMove, FilamentPlan,
    FilamentUsage, FlowDemand, MachinePlan, MachineSettings, MachineStep, Rate, RetractionPlan,
    RetractionSettings, SpeedPlan, SpeedSettings, Timing, VolumeStats,
};
mod planning;
pub mod procedures;
pub use planning::{
    Fill, LIFT_UM, LineWidths, LocalOrder, LocalPath, Move, MoveKind, Planning, Position, PrintPlan,
    RunIndex, Schedule, Seam, Sequence, Travel, Visit,
};
mod skin;
mod stages;
pub use geometry::{Point, Ring, Segment};
use mesh::{LayerSpan, ObjectId, Plate, SliceSettings};
pub use pipeline::{
    Action, Dependency, Event, Fingerprint, LayerId, LayerPort, LayerSchedule, LayerStack, Node, StageStats,
};
use pipeline::{Artifact, Evaluation, Port, Result, Stage};
pub use skin::FillAreas;
use skin::{Side, SolidLines, SplitFill};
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
    pub top_layers: u8,
    pub bottom_layers: u8,
    pub density: Density,
}
impl Default for Strength {
    fn default() -> Self {
        Self {
            walls: 2,
            top_layers: 3,
            bottom_layers: 3,
            density: Density(15),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overrides {
    pub walls: Option<u8>,
    pub top_layers: Option<u8>,
    pub bottom_layers: Option<u8>,
    pub density: Option<Density>,
}
impl Overrides {
    pub fn resolve(self, default: Strength) -> Strength {
        Strength {
            walls: self.walls.unwrap_or(default.walls),
            top_layers: self.top_layers.unwrap_or(default.top_layers),
            bottom_layers: self.bottom_layers.unwrap_or(default.bottom_layers),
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
    pub order: Artifact<LayerStack<LocalOrder>>,
    pub walls: Artifact<LayerStack<WallPaths>>,
    pub top_skin: Artifact<LayerStack<InfillPaths>>,
    pub bottom_skin: Artifact<LayerStack<InfillPaths>>,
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
    visits: Artifact<Schedule>,
}

type Lines = Artifact<LayerStack<InfillPaths>>;
type LocalPaths = (Artifact<Features>, Artifact<LayerStack<LocalOrder>>);
type Features = (
    Artifact<(Artifact<LayerStack<WallPaths>>, Lines)>,
    Artifact<(Lines, Lines)>,
);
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
        let objects: Vec<_> = self
            .placements
            .iter()
            .zip(local)
            .map(|(&(id, xy), p)| {
                let (walls, infill) = &*p.0.0;
                let (top_skin, bottom_skin) = &*p.0.1;
                PlacedPaths {
                    id,
                    xy,
                    order: p.1.clone(),
                    walls: walls.clone(),
                    infill: infill.clone(),
                    top_skin: top_skin.clone(),
                    bottom_skin: bottom_skin.clone(),
                }
            })
            .collect();
        let mut visits = Vec::new();
        for (slot, part) in objects.iter().enumerate() {
            if part.offset().iter().any(|mm| !mm.is_finite() || mm.abs() > 1e8) {
                return Err("Object placement exceeds the path coordinate range".into());
            }
            for (i, paths) in part.order.iter().enumerate() {
                if !paths.is_empty() {
                    visits.push(Visit {
                        slot,
                        layer: LayerId(i),
                    });
                }
            }
        }
        Ok(PlatePaths {
            visits: Artifact::new(visits),
            heights: self.heights,
            objects,
        })
    }
    fn bytes(p: &PlatePaths) -> usize {
        // A flat stack can have thousands of references to just one wall
        // geometry. Count shared allocations once within the plate.
        let mut walls = std::collections::HashSet::new();
        let mut infill = std::collections::HashSet::new();
        let mut orders = std::collections::HashSet::new();
        let mut bytes = Sequence::bytes(&p.visits) + p.objects.capacity() * size_of::<PlacedPaths>();
        for o in &p.objects {
            bytes += o.walls.len()
                * (size_of::<Artifact<WallPaths>>()
                    + 3 * size_of::<Artifact<InfillPaths>>()
                    + size_of::<Artifact<LocalOrder>>()
                    + size_of::<u64>());
            for order in o.order.iter() {
                if orders.insert(order.fingerprint()) {
                    bytes += Seam::bytes(order);
                }
            }
            for w in o.walls.iter() {
                if walls.insert(w.fingerprint()) {
                    bytes += stages::path_bytes(w);
                }
            }
            for f in o
                .infill
                .iter()
                .chain(o.top_skin.iter())
                .chain(o.bottom_skin.iter())
            {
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
    pub top_mask: LayerPort<Regions>,
    pub bottom_mask: LayerPort<Regions>,
    pub fill_areas: LayerPort<FillAreas>,
    pub top_area: LayerPort<Regions>,
    pub bottom_area: LayerPort<Regions>,
    pub sparse_area: LayerPort<Regions>,
    pub direction: LayerPort<Direction>,
    pub top_skin: LayerPort<InfillPaths>,
    pub bottom_skin: LayerPort<InfillPaths>,
    pub infill: LayerPort<InfillPaths>,
    pub order: LayerPort<LocalOrder>,
}
pub struct Plan {
    pub replay: Option<replay::ReplayPlan>,
    pub procedures: Option<procedures::ProcedurePlan>,
    pub composition: Option<procedures::CompositionPlan>,
    runs: Port<Vec<LayerRun>>,
    pub branches: Vec<Branch>,
    pub plate: Port<PlatePaths>,
    pub planning: Planning,
    pub schedule: Port<Schedule>,
    pub print: Port<PrintPlan>,
    pub extrusion: Port<ExtrusionPlan>,
    pub filament: Port<FilamentPlan>,
    pub speed: Port<SpeedPlan>,
    pub retraction: Port<RetractionPlan>,
    pub limits: Port<MotionLimits>,
    pub nominal: Port<KinematicPlan>,
    pub kinematics: Port<KinematicPlan>,
    pub thermal: Port<ThermalPlan>,
    pub layer_times: Port<Vec<LayerTime>>,
    pub cooling: Port<CoolingPlan>,
    pub lifecycle: Port<Lifecycle>,
    pub job: Port<PrintJob>,
    pub validation: Port<Validation>,
    pub timing: Port<Timing>,
    pub estimate: Port<Estimate>,
    pub commands: Port<CommandStream>,
    pub gcode: Port<Gcode>,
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
/// overrides.insert(id, Overrides { density: Density::new(30), ..Overrides::default() });
/// let second = preview(&overrides);
/// let branch = &second.plan.branches[0];
/// assert_eq!(second.run.stats(&branch.perimeters.node).computed, 0);
/// assert_eq!(second.run.stats(&branch.top_skin.node).computed, 0);
/// assert_eq!(first.layers[4].infill * 2, second.layers[4].infill);
/// assert!(second.layers[0].bottom_skin > 0);
/// ```
#[derive(Clone)]
pub struct Slicer {
    pub engine: pipeline::Engine,
    assets: Arc<Mutex<HashMap<ObjectId, Artifact<Source>>>>,
}
impl Default for Slicer {
    fn default() -> Self {
        // Retain a Benchy job, several firmware listings and their replay
        // checkpoints when switching between profile and generic previews.
        Self::with_cache_budget(384 << 20)
    }
}
impl Slicer {
    /// Estimated retained artifact bytes, excluding live reports and GPU buffers.
    pub fn with_cache_budget(bytes: usize) -> Self {
        Self {
            engine: pipeline::Engine::new(bytes),
            assets: Arc::default(),
        }
    }

    pub fn plan(
        &self,
        plate: &Plate,
        settings: SliceSettings,
        defaults: Strength,
        overrides: &HashMap<ObjectId, Overrides>,
    ) -> Plan {
        self.plan_with(plate, settings, defaults, overrides, Planning::default())
    }
    pub fn plan_with(
        &self,
        plate: &Plate,
        settings: SliceSettings,
        defaults: Strength,
        overrides: &HashMap<ObjectId, Overrides>,
        planning: Planning,
    ) -> Plan {
        self.plan_in_area(
            plate,
            settings,
            defaults,
            overrides,
            planning,
            PrintArea::default(),
        )
    }

    /// The plate stays in world coordinates. Only validation consumes the
    /// non-rectangular bed and active tool constraints.
    pub fn plan_in_area(
        &self,
        plate: &Plate,
        settings: SliceSettings,
        defaults: Strength,
        overrides: &HashMap<ObjectId, Overrides>,
        planning: Planning,
        area: PrintArea,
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
            let widths = planning.widths;
            let classic = |first: Option<u32>| Classic {
                count: strength.walls,
                outer_um: if strength.walls > 0 {
                    first.unwrap_or(widths.outer_um).into()
                } else {
                    0
                },
                inner_um: if strength.walls > 1 {
                    first.unwrap_or(widths.inner_um).into()
                } else {
                    0
                },
            };
            let perimeters = regions.map_first(classic(widths.first_um), classic(None));
            let walls = perimeters.select("Wall paths", |p| &p.walls);
            let interior = perimeters.select("Fill area", |p| &p.interior);
            let top_mask = Side::Top.mask(&regions, strength.top_layers);
            let bottom_mask = Side::Bottom.mask(&regions, strength.bottom_layers);
            let fill_areas = interior.zip(&top_mask.zip(&bottom_mask)).map(SplitFill);
            let top_area = fill_areas.select("Top area", |areas| &areas.top);
            let bottom_area = fill_areas.select("Bottom area", |areas| &areas.bottom);
            let sparse_area = fill_areas.select("Sparse area", |areas| &areas.sparse);
            let direction = contours.context("Direction", |_, id| {
                if id.0.is_multiple_of(2) {
                    Direction::Horizontal
                } else {
                    Direction::Vertical
                }
            });
            let solid = |area: &LayerPort<Regions>| {
                let lines = |width: u32| SolidLines {
                    width_um: width.into(),
                };
                area.zip(&direction).map_first(
                    lines(widths.first_um.unwrap_or(widths.solid_um)),
                    lines(widths.solid_um),
                )
            };
            let top_skin = solid(&top_area);
            let bottom_skin = solid(&bottom_area);
            let sparse = |width: u32| Rectilinear {
                density: strength.density,
                width_um: width.into(),
            };
            let infill = sparse_area.zip(&direction).map_first(
                sparse(widths.first_um.unwrap_or(widths.sparse_um)),
                sparse(widths.sparse_um),
            );
            let order = walls
                .zip(&infill)
                .zip(&top_skin.zip(&bottom_skin))
                .map(planning.seam);
            let skins = top_skin.all().zip(&bottom_skin.all());
            parts.push(walls.all().zip(&infill.all()).zip(&skins).zip(&order.all()));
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
                top_mask,
                bottom_mask,
                fill_areas,
                top_area,
                bottom_area,
                sparse_area,
                direction,
                top_skin,
                bottom_skin,
                infill,
                order,
            });
        }
        let validate = validation::Validate::new(plate, planning, area);
        let plate = Port::gather(parts).then(Assemble { heights, placements });
        let schedule = plate.select("Visits", |p| &p.visits).then(planning.sequence);
        let print = plate.zip(&schedule).then(planning.travel);
        let extrusion = print.then(machine::Deposition {
            multiplier_permille: planning.machine.extrusion.multiplier_permille,
        });
        let filament = extrusion
            .select("Volume totals", |p| &p.volumes)
            .then(machine::MapFilament {
                diameter_um: planning.machine.extrusion.filament_diameter_um,
            });
        let speed = extrusion
            .select("Flow demand", |p| &p.demand)
            .then(planning.machine.speed);
        let retraction = print.then(planning.machine.retraction);
        let limits = print.then(planning.profile.axes);
        let stops = retraction.select("XYZ stops", |r| &r.stops);
        let runs = match planning.sequence {
            Sequence::ByLayer => print.select("Plate layers", |p| &p.by_layer),
            Sequence::ByObject => print.select("Object layers", |p| &p.by_object),
        };
        let settings = planning.job;
        let thermal = runs
            .select("Initial layers", |r| &r.initial)
            .then(settings.thermal);
        let runs = runs.select("Move ranges", |r| &r.runs);
        let lifecycle = print
            .select("Job endpoints", |p| &p.endpoints)
            .then(settings.lifecycle);
        let nominal = limits.zip(&speed).zip(&stops).then(kinematics::Kinematics {
            junction_deviation_um: planning.profile.junction_deviation_um,
        });
        let kinematics = if settings.slowdown.min_layer_ms == 0 {
            nominal.clone()
        } else {
            runs.zip(&nominal)
                .zip(&limits.zip(&speed).zip(&retraction))
                .then(cooling::Slowdown {
                    settings: settings.slowdown,
                    junction_deviation_um: planning.profile.junction_deviation_um,
                })
        };
        let layer_times = runs
            .zip(&nominal)
            .zip(&kinematics.zip(&retraction))
            .then(cooling::LayerTimes);
        let cooling = layer_times.then(cooling::Cooling {
            fan: settings.fan,
            full_fan_ms: settings.slowdown.min_layer_ms,
        });
        let validation = print.then(validate);
        let timing = extrusion
            .zip(&kinematics)
            .zip(&retraction)
            .then(machine::EstimateTime);
        let estimate = timing
            .zip(&filament.select("Consumption", |f| &f.usage))
            .then(machine::EstimatePrint);
        let feeds = kinematics.select("Feed ceilings", |p| &p.feeds);
        let commands = print
            .zip(&extrusion)
            .zip(&feeds.zip(&retraction))
            .then(commands::BuildCommands);
        let job = commands
            .zip(&lifecycle)
            .zip(&thermal.zip(&cooling))
            .then(job::AssembleJob);
        let gcode = job
            .zip(&filament.select("Linear E", |f| &f.mapping))
            .then(gcode::Emit {
                style: planning.gcode,
                firmware: settings.firmware,
            });
        Plan {
            replay: None,
            procedures: None,
            composition: None,
            runs,
            branches,
            plate,
            planning,
            schedule,
            print,
            extrusion,
            filament,
            speed,
            retraction,
            limits,
            nominal,
            kinematics,
            thermal,
            layer_times,
            cooling,
            lifecycle,
            job,
            validation,
            timing,
            estimate,
            commands,
            gcode,
        }
    }
    pub fn slice(&self, plan: Plan, superseded: &AtomicBool) -> Result<Report> {
        // All leaves remain independently addressable. A full preview
        // joins their results without coupling their cache keys.
        let preview = plan
            .estimate
            .zip(&plan.validation.zip(&plan.gcode))
            .select("Preview", |p| &p.0);
        let preview = match &plan.procedures {
            Some(p) => preview.zip(&p.all).select("Preview with procedures", |v| &v.0),
            None => preview,
        };
        let preview = match &plan.replay {
            Some(p) => preview.zip(&p.check).select("Preview with replay", |v| &v.0),
            None => preview,
        };
        let run = self.engine.evaluate(&preview, superseded)?;
        let mut report = Report {
            machine: MachinePlan {
                print: run.output(&plan.print).unwrap().clone(),
                extrusion: run.output(&plan.extrusion).unwrap().clone(),
                filament: run.output(&plan.filament).unwrap().clone(),
                speed: run.output(&plan.speed).unwrap().clone(),
                retraction: run.output(&plan.retraction).unwrap().clone(),
                limits: run.output(&plan.limits).unwrap().clone(),
                kinematics: run.output(&plan.kinematics).unwrap().clone(),
                validation: run.output(&plan.validation).unwrap().clone(),
            },
            plate: run.output(&plan.plate).unwrap().clone(),
            commands: run.output(&plan.commands).unwrap().clone(),
            job: run.output(&plan.job).unwrap().clone(),
            layer_times: run.output(&plan.layer_times).unwrap().clone(),
            cooling: run.output(&plan.cooling).unwrap().clone(),
            thermal: run.output(&plan.thermal).unwrap().clone(),
            gcode: run.output(&plan.gcode).unwrap().clone(),
            run,
            plan,
            layers: vec![],
            open_contours: 0,
            truncated: false,
        };
        for (branch, part) in report.plan.branches.iter().zip(&report.plate.objects) {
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
                        top_skin: 0,
                        bottom_skin: 0,
                        infill: 0,
                    });
                }
            }
            for (i, l) in c.layers.iter().enumerate() {
                let summary = &mut report.layers[i];
                summary.contours += l.len();
                summary.walls += part.walls[i].loops.len();
                summary.top_skin += part.top_skin[i].segments.len();
                summary.bottom_skin += part.bottom_skin[i].segments.len();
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
    pub top_skin: usize,
    pub bottom_skin: usize,
    pub infill: usize,
}
pub struct Report {
    pub plan: Plan,
    pub run: Evaluation<Estimate>,
    pub machine: MachinePlan,
    pub commands: Artifact<CommandStream>,
    pub job: Artifact<PrintJob>,
    pub layer_times: Artifact<Vec<LayerTime>>,
    pub cooling: Artifact<CoolingPlan>,
    pub thermal: Artifact<ThermalPlan>,
    pub gcode: Artifact<Gcode>,
    pub plate: Artifact<PlatePaths>,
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
