//! Inputs to vendor procedures. Physical layers and execution ordinals are
//! distinct, particularly for sequential printing and empty cross sections.
use super::extent::Layers;
use super::*;
use crate::{LayerRun, Move, MoveKind, OptionKey, PrintPlan};
use mesh::ObjectId;
use template::{ScalarType, Type, Value};

#[derive(Clone, Debug, Hash)]
pub enum DataValue {
    Scalar(Value),
    Array(template::Array),
    Unavailable(Arc<str>),
}
impl DataValue {
    pub fn display(&self) -> String {
        match self {
            Self::Scalar(v) => v.to_string(),
            Self::Array(v) => format!(
                "[{}]",
                v.values()
                    .iter()
                    .map(|v| v.as_ref().map_or_else(|| "missing".into(), Value::to_string))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Unavailable(reason) => format!("Unavailable · {reason}"),
        }
    }
}

#[derive(Clone, Debug, Hash)]
pub struct Variable {
    pub ty: Type,
    /// Descriptive metadata stays on the plan, outside the computation keys.
    pub origin: Arc<str>,
    provider: Provider,
    /// The settings that it is made of, for the inspector.
    settings: Vec<OptionKey>,
}
#[derive(Clone, Debug, Hash)]
enum Provider {
    Fixed(DataValue),
    Print(Fact),
    ReloadTemperature,
}

#[derive(Clone, Debug, Default, Hash)]
pub struct Variables {
    entries: BTreeMap<Arc<str>, Variable>,
    pub state: template::State,
}

impl Variables {
    pub fn get(&self, name: &str) -> Option<&Variable> {
        self.entries.get(name)
    }
    pub fn scalar(&mut self, name: &str, value: impl Into<Value>, origin: impl Into<Arc<str>>) {
        let v = value.into();
        self.insert(name, Type::Scalar(v.ty()), origin, DataValue::Scalar(v));
    }
    pub fn array<V: Into<Value>>(
        &mut self,
        name: &str,
        values: impl IntoIterator<Item = V>,
        origin: impl Into<Arc<str>>,
    ) -> Result<()> {
        let array = template::Array::new(values).map_err(|e| format!("{name} · {e}"))?;
        self.vector(name, array, origin);
        Ok(())
    }
    pub fn vector(&mut self, name: &str, array: template::Array, origin: impl Into<Arc<str>>) {
        self.insert(name, Type::Array(array.ty()), origin, DataValue::Array(array));
    }
    pub fn unavailable(
        &mut self,
        name: &str,
        ty: Type,
        origin: impl Into<Arc<str>>,
        reason: impl Into<Arc<str>>,
    ) {
        self.insert(name, ty, origin, DataValue::Unavailable(reason.into()));
    }
    /// Names the settings that a variable is made of, after it got its value.
    pub fn made_of(&mut self, name: &str, settings: &[OptionKey]) {
        self.entries.get_mut(name).expect("a variable with a value").settings = settings.to_vec();
    }
    /// Those that variables with these names are made of.
    pub(crate) fn settings<'a>(&self, names: impl Iterator<Item = &'a str>) -> Vec<OptionKey> {
        let mut all: Vec<_> = names.filter_map(|name| self.get(name)).flat_map(|v| v.settings.clone()).collect();
        all.sort_unstable();
        all.dedup();
        all
    }
    fn insert(&mut self, name: &str, ty: Type, origin: impl Into<Arc<str>>, value: DataValue) {
        self.entries.insert(
            name.into(),
            Variable {
                ty,
                origin: origin.into(),
                provider: Provider::Fixed(value),
                settings: Vec::new(),
            },
        );
    }
    pub(super) fn define_facts(&mut self) {
        let area = "Bed leveling · models, first layer and brims";
        use Fact::*;
        use ScalarType::*;
        for (name, fact, ty, origin) in [
            ("total_layer_count", Count, Type::Scalar(Int), "Layers of the objects"),
            ("max_print_z", Top, Type::Scalar(Int), "Highest layer · whole mm"),
            ("layer_num", Number, Type::Scalar(Int), "Print order · zero based"),
            ("layer_z", Z, Type::Scalar(Float), "Printed layer · mm"),
            (
                "current_layer_height",
                Height,
                Type::Scalar(Float),
                "Printed thickness · mm",
            ),
            (
                "max_layer_z",
                MaxZ,
                Type::Scalar(Float),
                "Highest layer so far · mm",
            ),
            (
                "first_layer_print_min",
                Min,
                Type::Array(Float),
                &format!("{area} · machine XY, mm"),
            ),
            (
                "first_layer_print_max",
                Max,
                Type::Array(Float),
                &format!("{area} · machine XY, mm"),
            ),
            (
                "first_layer_print_size",
                Size,
                Type::Array(Float),
                &format!("{area} · width and depth, mm"),
            ),
        ] {
            self.entries.insert(
                name.into(),
                Variable {
                    ty,
                    origin: origin.into(),
                    provider: Provider::Print(fact),
                    settings: Vec::new(),
                },
            );
        }
    }
    pub(super) fn for_reload(&self, extra: &Variables) -> Self {
        let mut scoped = self.clone();
        scoped.entries.extend(extra.entries.clone());
        let origin = "Sample reload · end of first printed layer";
        for (name, fact) in [
            ("x_after_toolchange", Fact::FirstEnd(0)),
            ("y_after_toolchange", Fact::FirstEnd(1)),
            ("z_after_toolchange", Fact::FirstEnd(2)),
        ] {
            scoped.entries.insert(
                name.into(),
                Variable {
                    ty: Type::Scalar(ScalarType::Float),
                    origin: origin.into(),
                    provider: Provider::Print(fact),
                    settings: Vec::new(),
                },
            );
        }
        for name in ["old_filament_temp", "new_filament_temp"] {
            scoped.entries.insert(
                name.into(),
                Variable {
                    ty: Type::Scalar(ScalarType::Int),
                    origin: "Sample reload · active nozzle target at this layer".into(),
                    provider: Provider::ReloadTemperature,
                    settings: vec![OptionKey::FirstNozzle, OptionKey::Nozzle],
                },
            );
        }
        scoped
    }

    pub(super) fn value(&self, name: &str, facts: &PrintFacts, index: Option<usize>) -> DataValue {
        match &self.entries[name].provider {
            Provider::Fixed(v) => v.clone(),
            Provider::Print(f) => f.resolve(facts, index),
            Provider::ReloadTemperature => {
                let Some(layer) = facts.runs.first() else {
                    return DataValue::Unavailable("No deposited paths".into());
                };
                let key = if layer.layer.0 == 0 {
                    "nozzle_temperature_initial_layer"
                } else {
                    "nozzle_temperature"
                };
                let slot = self.state.active_filament;
                let target = self.get(key).and_then(|v| match &v.provider {
                    Provider::Fixed(DataValue::Array(a)) => a.values().get(slot)?.as_ref(),
                    _ => None,
                });
                match target {
                    Some(Value::Int(t)) if *t > 0 => DataValue::Scalar((*t).into()),
                    _ => DataValue::Unavailable(format!("Missing {key}[{slot}]").into()),
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Hash)]
enum Fact {
    Count,
    Top,
    Number,
    Z,
    Height,
    MaxZ,
    FirstEnd(usize),
    Min,
    Max,
    Size,
}
impl Fact {
    fn resolve(self, facts: &PrintFacts, index: Option<usize>) -> DataValue {
        use DataValue::*;
        let mm = |um: i64| Value::Float(um as f64 / 1000.);
        match self {
            Self::Count => Scalar((facts.layer_count as i32).into()),
            Self::Top => Scalar(facts.height_mm.into()),
            Self::Number | Self::Z | Self::Height => {
                let Some(i) = index else {
                    return Unavailable("Needs a printed layer".into());
                };
                let layer = &facts.runs[i];
                Scalar(match self {
                    Self::Number => (i as i32).into(),
                    Self::Z => layer.print_z().into(),
                    _ => mm(layer.height_um.into()),
                })
            }
            // A job hook follows the last layer.
            Self::MaxZ => index
                .map_or(facts.runs.last(), |i| facts.runs.get(i))
                .map(|layer| Scalar(f64::from(layer.max_layer_z()).into()))
                .unwrap_or_else(|| Unavailable("No deposited paths".into())),
            Self::FirstEnd(axis) => facts
                .first_end_um
                .map(|p| Scalar(mm(p[axis])))
                .unwrap_or_else(|| Unavailable("No deposited paths".into())),
            Self::Min | Self::Max | Self::Size => {
                let Some(area) = facts.probe_area else {
                    return Unavailable("No deposited paths".into());
                };
                let xy = match self {
                    Self::Min => area.min,
                    Self::Max => area.max,
                    _ => area.size(),
                };
                Array(template::Array::new(xy).unwrap())
            }
        }
    }
}

#[derive(Clone, Debug, Hash)]
pub struct PrintedLayer {
    pub layer: LayerId,
    /// Present only for a per-object run.
    pub object: Option<ObjectId>,
    pub z_um: i64,
    pub height_um: u32,
    print_z: u64,
    max_layer_z: u32,
}
impl PrintedLayer {
    /// Studio's own height in millimetres: the sum of all layers up to here.
    #[must_use]
    pub fn print_z(&self) -> f64 {
        f64::from_bits(self.print_z)
    }
    /// `m_max_layer_z`: the highest layer up to this one, in single precision.
    #[must_use]
    pub fn max_layer_z(&self) -> f32 {
        f32::from_bits(self.max_layer_z)
    }
}

type Bounds = [[i64; 2]; 2];

#[derive(Default, Debug, Hash)]
pub struct PrintFacts {
    /// `first_layer_projection()` in machine coordinates.
    pub probe_area: Option<ProbeArea>,
    /// `m_layer_count`: also layers on which nothing is printed.
    pub layer_count: usize,
    /// `max_print_z`
    pub height_mm: i32,
    pub runs: Vec<PrintedLayer>,
    /// Material of the first printed run.
    pub first_bounds_um: Option<Bounds>,
    /// The nozzle on the first layer of all objects.
    pub first_path_um: Option<Bounds>,
    /// Machine-space position immediately after the first printed run.
    pub first_end_um: Option<[i64; 3]>,
    pub max_z_um: Option<i64>,
}
impl PrintFacts {
    pub fn occurrence(&self, layer: LayerId, object: ObjectId) -> Option<usize> {
        self.runs
            .iter()
            .position(|v| v.layer == layer && v.object.is_none_or(|o| o == object))
    }
}
#[derive(Hash)]
pub(super) struct Measure {
    pub origin_um: [i64; 2],
}
impl Measure {
    /// Bounds of what `moves` deposit in machine coordinates, `radius` around the nozzle.
    fn deposits(
        &self,
        plan: &PrintPlan,
        moves: impl Iterator<Item = usize>,
        radius: impl Fn(&Move) -> i64,
    ) -> Bounds {
        let [mut min, mut max] = [[i64::MAX; 2], [i64::MIN; 2]];
        for i in moves {
            let m = &plan.moves[i];
            if m.kind == MoveKind::Travel {
                continue;
            }
            let radius = radius(m);
            for point in [plan.start_of(i).unwrap(), m.to] {
                for axis in 0..2 {
                    let coord = point[axis] + self.origin_um[axis];
                    min[axis] = min[axis].min(coord - radius);
                    max[axis] = max[axis].max(coord + radius);
                }
            }
        }
        [min, max]
    }
}
impl Stage for Measure {
    type Input = (
        Artifact<(Artifact<PrintPlan>, Artifact<Vec<LayerRun>>)>,
        Artifact<(Artifact<Layers>, Artifact<Option<ProbeArea>>)>,
    );
    type Output = PrintFacts;
    const NAME: &'static str = "Print facts";
    const VERSION: u32 = 4;
    fn settings(&self) -> String {
        "Deposited paths in machine coordinates".into()
    }
    fn run(&self, (paths, plate): &Self::Input) -> Result<PrintFacts> {
        let ((p, runs), (layers, leveling)) = (&**paths, &**plate);
        let mut facts = PrintFacts {
            layer_count: layers.count,
            height_mm: layers.height_mm,
            ..Default::default()
        };
        let mut max_layer_z = 0_f32;
        for run in runs.iter() {
            let print_z = layers.print_z(run.object, run.layer)?;
            let (z_um, height_um) = layers.plane_um(run.object, run.layer)?;
            max_layer_z = max_layer_z.max(print_z as f32);
            facts.runs.push(PrintedLayer {
                layer: run.layer,
                object: run.object,
                z_um,
                height_um,
                print_z: print_z.to_bits(),
                max_layer_z: max_layer_z.to_bits(),
            });
        }
        facts.max_z_um = facts.runs.iter().map(|l| l.z_um).max();
        // Each run with moves finishes with a deposition, even with Z lift.
        if let Some(first) = runs.iter().find(|run| !run.moves.is_empty()) {
            let [x, y, z] = p.moves[first.moves.end - 1].to;
            facts.first_end_um = Some([x + self.origin_um[0], y + self.origin_um[1], z]);
            let moves = first.moves.clone();
            facts.first_bounds_um = Some(self.deposits(p, moves, |m| (m.width_um + 1) / 2));
            // Each object has a first layer of its own when they are printed one by one.
            let runs = runs.iter().filter(|run| run.layer == first.layer);
            let moves = runs.flat_map(|run| run.moves.clone());
            facts.first_path_um = Some(self.deposits(p, moves, |_| 0));
            facts.probe_area = **leveling;
        }
        Ok(facts)
    }
    fn bytes(out: &PrintFacts) -> usize {
        size_of::<PrintFacts>() + out.runs.capacity() * size_of::<PrintedLayer>()
    }
}
