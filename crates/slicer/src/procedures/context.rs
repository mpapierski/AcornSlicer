//! Inputs to vendor procedures. Physical layers and execution ordinals are
//! distinct, particularly for sequential printing and empty cross sections.
use super::*;
use crate::{MoveKind, PrintPlan, Sequence};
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
    fn insert(&mut self, name: &str, ty: Type, origin: impl Into<Arc<str>>, value: DataValue) {
        self.entries.insert(
            name.into(),
            Variable {
                ty,
                origin: origin.into(),
                provider: Provider::Fixed(value),
            },
        );
    }
    pub(super) fn define_facts(&mut self, project_models: bool) {
        let area = if project_models {
            "Bed leveling · models and first-layer deposits"
        } else {
            "First layer"
        };
        use Fact::*;
        use ScalarType::*;
        for (name, fact, ty, origin) in [
            ("total_layer_count", Count, Type::Scalar(Int), "Print order"),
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
                "Highest deposition · mm",
            ),
            (
                "first_layer_print_min",
                Min(project_models),
                Type::Array(Float),
                &format!("{area} · machine XY, mm"),
            ),
            (
                "first_layer_print_max",
                Max(project_models),
                Type::Array(Float),
                &format!("{area} · machine XY, mm"),
            ),
            (
                "first_layer_print_size",
                Size(project_models),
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
            // At this point later layers have not been printed yet.
            ("max_layer_z", Fact::Z),
        ] {
            scoped.entries.insert(
                name.into(),
                Variable {
                    ty: Type::Scalar(ScalarType::Float),
                    origin: origin.into(),
                    provider: Provider::Print(fact),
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
    Number,
    Z,
    Height,
    MaxZ,
    FirstEnd(usize),
    Min(bool),
    Max(bool),
    Size(bool),
}
impl Fact {
    fn resolve(self, facts: &PrintFacts, index: Option<usize>) -> DataValue {
        use DataValue::*;
        let mm = |um: i64| Value::Float(um as f64 / 1000.);
        match self {
            Self::Count => Scalar((facts.runs.len() as i64).into()),
            Self::Number | Self::Z | Self::Height => {
                let Some(i) = index else {
                    return Unavailable("Needs a printed layer".into());
                };
                let layer = &facts.runs[i];
                Scalar(match self {
                    Self::Number => (i as i64).into(),
                    Self::Z => mm(layer.z_um),
                    _ => mm(layer.height_um.into()),
                })
            }
            Self::MaxZ => facts
                .max_z_um
                .map(|v| Scalar(mm(v)))
                .unwrap_or_else(|| Unavailable("No deposited paths".into())),
            Self::FirstEnd(axis) => facts
                .first_end_um
                .map(|p| Scalar(mm(p[axis])))
                .unwrap_or_else(|| Unavailable("No deposited paths".into())),
            Self::Min(project) | Self::Max(project) | Self::Size(project) => {
                let area = if project {
                    facts.probe_area
                } else {
                    facts.first_bounds_um.map(ProbeArea::from_um)
                };
                let Some(ProbeArea {
                    min_nm: min,
                    max_nm: max,
                }) = area
                else {
                    return Unavailable("No deposited paths".into());
                };
                let xy = match self {
                    Self::Min(_) => min,
                    Self::Max(_) => max,
                    _ => [max[0] - min[0], max[1] - min[1]],
                };
                Array(template::Array::new(xy.map(|v| Value::Float(v as f64 / 1e6))).unwrap())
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
}
/// Machine-space rectangle for the leveling placeholders. Sub-micron
/// precision preserves half-micron offsets of a centered, odd-width part.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ProbeArea {
    pub min_nm: [i64; 2],
    pub max_nm: [i64; 2],
}

impl ProbeArea {
    fn from_um([min, max]: [[i64; 2]; 2]) -> Self {
        Self {
            min_nm: min.map(|v| v * 1000),
            max_nm: max.map(|v| v * 1000),
        }
    }
}

impl From<mesh::Aabb> for ProbeArea {
    fn from(b: mesh::Aabb) -> Self {
        let nm = |p: mesh::Vec3| [p[0], p[1]].map(|v| (f64::from(v) * 1e6).round() as i64);
        Self {
            min_nm: nm(b.min),
            max_nm: nm(b.max),
        }
    }
}

#[derive(Default, Debug, Hash)]
pub struct PrintFacts {
    pub probe_area: Option<ProbeArea>,
    pub runs: Vec<PrintedLayer>,
    pub first_bounds_um: Option<[[i64; 2]; 2]>,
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
    pub models: Option<ProbeArea>,
    pub sequence: Sequence,
    pub origin_um: [i64; 2],
}
impl Stage for Measure {
    type Input = PrintPlan;
    type Output = PrintFacts;
    const NAME: &'static str = "Print facts";
    fn settings(&self) -> String {
        format!("{:?} · deposited paths in machine coordinates", self.sequence)
    }
    fn run(&self, p: &PrintPlan) -> Result<PrintFacts> {
        let index = match self.sequence {
            Sequence::ByLayer => &p.by_layer,
            Sequence::ByObject => &p.by_object,
        };
        let mut facts = PrintFacts::default();
        for run in index.runs.iter() {
            // Each nonempty run finishes with a deposition, even with Z lift.
            let m = &p.moves[run.moves.end - 1];
            facts.runs.push(PrintedLayer {
                layer: run.layer,
                object: (self.sequence == Sequence::ByObject).then_some(m.object),
                z_um: m.to[2],
                height_um: m.height_um,
            });
        }
        facts.max_z_um = facts.runs.iter().map(|l| l.z_um).max();
        if let Some(first) = index.runs.first() {
            let [x, y, z] = p.moves[first.moves.end - 1].to;
            facts.first_end_um = Some([x + self.origin_um[0], y + self.origin_um[1], z]);
            let (mut min, mut max) = ([i64::MAX; 2], [i64::MIN; 2]);
            for i in first.moves.clone() {
                let m = &p.moves[i];
                if m.kind == MoveKind::Travel {
                    continue;
                }
                let radius = (m.width_um + 1) / 2;
                for point in [p.start_of(i).unwrap(), m.to] {
                    for axis in 0..2 {
                        let coord = point[axis] + self.origin_um[axis];
                        min[axis] = min[axis].min(coord - radius);
                        max[axis] = max[axis].max(coord + radius);
                    }
                }
            }
            facts.first_bounds_um = Some([min, max]);
            let mut probe = ProbeArea::from_um([min, max]);
            if let Some(models) = self.models {
                for (i, origin) in self.origin_um.into_iter().enumerate() {
                    probe.min_nm[i] = probe.min_nm[i].min(models.min_nm[i] + origin * 1000);
                    probe.max_nm[i] = probe.max_nm[i].max(models.max_nm[i] + origin * 1000);
                }
            }
            facts.probe_area = Some(probe);
        }
        Ok(facts)
    }
    fn bytes(out: &PrintFacts) -> usize {
        size_of::<PrintFacts>() + out.runs.capacity() * size_of::<PrintedLayer>()
    }
}
