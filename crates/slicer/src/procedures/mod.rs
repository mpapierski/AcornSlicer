//! Independent previews. Only scheduled procedures feed a vendor listing.
//! The motion body and generic job never depend on template output.
mod composition;
mod context;
mod extent;
use crate::{LayerId, Plan, Report};
pub(crate) use composition::Part;
pub use composition::{
    ComposedJob, CompositionPlan, FirmwarePolicy, HookKind, ProcedureSource, ScheduledCall,
};
pub use context::{DataValue, PrintFacts, PrintedLayer, Variable, Variables};
pub use extent::ProbeArea;
pub(crate) use extent::{Extent, Layers, PlateExtent};
pub use gcode_template as template;
use pipeline::{Artifact, Port, Result, Stage};
use std::{collections::BTreeMap, sync::Arc};
use template::{
    BoundTemplate, Context, Diagnostic, Dialect, EvalOptions, Evaluation, Projected, Requirement, Schema,
    State, Template,
};

#[derive(Clone, Debug)]
pub enum Invocation {
    Job,
    EachLayer,
    /// One independent same-slot reload at the end of the first printed run.
    /// These extra inputs are available only to this hypothetical event.
    SampleReload(Variables),
}

#[derive(Clone, Debug)]
pub struct Procedure {
    pub name: Arc<str>,
    pub origin: Arc<str>,
    pub source: Arc<str>,
    pub invocation: Invocation,
}
impl Procedure {
    pub fn new(name: &str, origin: impl Into<Arc<str>>, source: impl Into<Arc<str>>) -> Self {
        Self {
            name: name.into(),
            origin: origin.into(),
            source: source.into(),
            invocation: match name {
                "layer_change_gcode"
                | "before_layer_change_gcode"
                | "layer_gcode"
                | "before_layer_gcode"
                | "time_lapse_gcode" => Invocation::EachLayer,
                _ => Invocation::Job,
            },
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Procedures {
    pub policy: FirmwarePolicy,
    /// Present only on resolved printers with a supported procedure contract.
    pub x1c: Option<crate::replay::X1cRequirements>,
    pub hooks: Vec<Procedure>,
    pub variables: Variables,
}

pub type Compiled = template::Result<Template>;
pub type Projection = std::result::Result<Projected, Vec<Diagnostic>>;

#[derive(Debug, Hash)]
pub struct Binding {
    pub bound: Option<BoundTemplate>,
    pub requirements: Vec<Requirement>,
    pub errors: Vec<Diagnostic>,
}
#[derive(Hash)]
pub struct Inputs {
    binding: Artifact<Binding>,
    pub values: BTreeMap<Arc<str>, DataValue>,
    pub state: State,
}

#[derive(Debug, Hash)]
pub enum Expansion {
    Rendered(Evaluation),
    Blocked(Vec<Diagnostic>),
    Failed(Diagnostic),
}
impl Expansion {
    pub fn errors(&self) -> &[Diagnostic] {
        match self {
            Self::Rendered(_) => &[],
            Self::Blocked(errors) => errors,
            Self::Failed(error) => std::slice::from_ref(error),
        }
    }
}

pub struct ProcedurePorts {
    pub hook: Procedure,
    pub variables: Arc<Variables>,
    pub compile: Port<Compiled>,
    pub bind: Port<Binding>,
    pub inputs: Port<Vec<Artifact<Inputs>>>,
    pub project: Port<Vec<Artifact<Projection>>>,
    pub expand: Port<Vec<Artifact<Expansion>>>,
}
pub struct ProcedurePlan {
    pub x1c: Option<crate::replay::X1cRequirements>,
    pub variables: Arc<Variables>,
    pub facts: Port<PrintFacts>,
    pub hooks: Vec<ProcedurePorts>,
    pub(super) all: Port<Vec<Artifact<Vec<Artifact<Expansion>>>>>,
}

impl Plan {
    /// Attach the inspector branches and select the final listing policy.
    pub fn with_procedures(mut self, mut procedures: Procedures) -> Self {
        self.export = None;
        // Reattach the checker to the new listing when a caller changes
        // firmware policy after requesting replay.
        if self.replay.take().is_some() {
            return self.with_procedures(procedures).with_replay();
        }
        let policy = procedures.policy;
        if procedures.hooks.is_empty() {
            self.procedures = None;
            return self.with_composition(policy);
        }
        let plate = self.extent.layers.zip(&self.extent.leveling);
        let facts = self.print.zip(&self.runs).zip(&plate).then(context::Measure {
            origin_um: self.planning.job.firmware.origin_um,
        });
        procedures.variables.define_facts();
        let variables = Arc::new(procedures.variables);
        let providers = Port::source("Template variables", Artifact::new(variables.clone()));
        let mut hooks = Vec::new();
        for hook in procedures.hooks {
            let (hook_vars, providers) = match &hook.invocation {
                Invocation::SampleReload(extra) => {
                    let scoped = Arc::new(variables.for_reload(extra));
                    let port = Port::source("Sample reload inputs", Artifact::new(scoped.clone()));
                    (scoped, port)
                }
                _ => (variables.clone(), providers.clone()),
            };
            let compile =
                Port::source("Procedure text", Artifact::new(hook.source.clone())).then(Compile {
                    dialect: Dialect::BambuStudio,
                    version: template::LANGUAGE_VERSION,
                });
            let bind = compile
                .zip(&providers)
                .derive("Referenced types", |(program, vars)| {
                    let schema = match &**program {
                        Ok(t) => t.referenced_schema(|name| vars.get(name).map(|v| v.ty)),
                        Err(_) => Schema::default(),
                    };
                    (program.clone(), schema)
                })
                .then(Bind);
            let per_layer = matches!(hook.invocation, Invocation::EachLayer);
            let sample = matches!(hook.invocation, Invocation::SampleReload(_));
            let inputs =
                bind.zip(&providers)
                    .zip(&facts)
                    .derive("Referenced values", move |(pair, facts)| {
                        let (binding, vars) = &**pair;
                        let count = if per_layer { facts.runs.len() } else { 1 };
                        let state = binding
                            .bound
                            .as_ref()
                            .map(|b| b.project_state(vars.state))
                            .unwrap_or_default();
                        (0..count)
                            .map(|i| {
                                let run = (per_layer || (sample && !facts.runs.is_empty())).then_some(i);
                                let mut values = BTreeMap::new();
                                for req in &binding.requirements {
                                    values
                                        .entry(req.name.clone())
                                        .or_insert_with(|| vars.value(&req.name, facts, run));
                                }
                                Artifact::new(Inputs {
                                    binding: binding.clone(),
                                    values,
                                    state,
                                })
                            })
                            .collect::<Vec<_>>()
                    });
            let project = inputs.map_items(Project);
            self.reads.script(&project.node, &bind, &hook_vars);
            let expand = project.map_items(Expand(EvalOptions {
                trace: true,
                ..Default::default()
            }));
            hooks.push(ProcedurePorts {
                hook,
                variables: hook_vars,
                compile,
                bind,
                inputs,
                project,
                expand,
            });
        }
        let all = Port::gather(hooks.iter().map(|h| h.expand.clone()).collect());
        self.procedures = Some(ProcedurePlan {
            x1c: procedures.x1c,
            variables,
            facts,
            hooks,
            all,
        });
        self.with_composition(policy)
    }
}

impl ProcedurePorts {
    pub fn occurrence(&self, report: &Report, layer: LayerId, object: mesh::ObjectId) -> Option<usize> {
        if matches!(self.hook.invocation, Invocation::EachLayer) {
            report
                .run
                .output(&report.plan.procedures.as_ref()?.facts)?
                .occurrence(layer, object)
        } else {
            Some(0)
        }
    }
    pub fn expansion<'a>(&self, report: &'a Report, index: usize) -> Option<&'a Expansion> {
        report.run.output(&self.expand)?.get(index).map(|a| &**a)
    }
}

#[derive(Hash)]
struct Compile {
    dialect: Dialect,
    version: u32,
}
impl Stage for Compile {
    type Input = Arc<str>;
    type Output = Compiled;
    const NAME: &'static str = "Compile";
    fn settings(&self) -> String {
        format!("{:?} · language v{}", self.dialect, self.version)
    }
    fn run(&self, source: &Arc<str>) -> Result<Compiled> {
        Ok(Template::compile(source.clone(), self.dialect))
    }
    fn bytes(out: &Compiled) -> usize {
        match out {
            Ok(t) => t.retained_bytes(),
            Err(e) => e.message.capacity(),
        }
    }
}

#[derive(Hash)]
struct Bind;
impl Stage for Bind {
    type Input = (Artifact<Compiled>, Schema);
    type Output = Binding;
    const NAME: &'static str = "Bind";
    fn settings(&self) -> String {
        "Names, types and array access".into()
    }
    fn run(&self, (compiled, schema): &Self::Input) -> Result<Binding> {
        let mut binding = Binding {
            bound: None,
            requirements: vec![],
            errors: vec![],
        };
        match &**compiled {
            Err(e) => binding.errors.push(e.clone()),
            Ok(t) => match t.bind(schema) {
                Ok(b) => {
                    binding.requirements = b.requirements().to_vec();
                    binding.bound = Some(b);
                }
                Err(_) => {
                    for req in t.check(schema) {
                        match req {
                            Ok(req) => binding.requirements.push(req),
                            Err(e) => binding.errors.push(e),
                        }
                    }
                }
            },
        }
        Ok(binding)
    }
    fn bytes(out: &Binding) -> usize {
        size_of::<Binding>()
            + out.bound.as_ref().map_or(0, |b| b.template().retained_bytes())
            + 2 * size_of_val(out.requirements.as_slice())
            + diagnostic_bytes(&out.errors)
    }
}

fn diagnostic_bytes(errors: &[Diagnostic]) -> usize {
    size_of_val(errors) + errors.iter().map(|e| e.message.capacity()).sum::<usize>()
}

#[derive(Hash)]
struct Project;
impl Stage for Project {
    type Input = Inputs;
    type Output = Projection;
    const NAME: &'static str = "Project";
    fn settings(&self) -> String {
        "Only observed state and selected array entries".into()
    }
    fn run(&self, input: &Inputs) -> Result<Projection> {
        let mut ctx = Context::default();
        ctx.state = input.state;
        let mut errors = input.binding.errors.clone();
        for (name, data) in &input.values {
            match data {
                DataValue::Scalar(v) => ctx.set(name.clone(), v.clone()),
                DataValue::Array(v) => ctx.set_vector(name.clone(), v.clone()),
                DataValue::Unavailable(reason) => {
                    let span = input
                        .binding
                        .requirements
                        .iter()
                        .find(|r| &r.name == name)
                        .unwrap()
                        .span;
                    errors.push(Diagnostic {
                        span,
                        code: template::ErrorCode::MissingVariable,
                        message: format!("{name} · {reason}"),
                    });
                }
            }
        }
        if !errors.is_empty() {
            return Ok(Err(errors));
        }
        Ok(input
            .binding
            .bound
            .as_ref()
            .unwrap()
            .project(&ctx)
            .map_err(|e| vec![e]))
    }
    fn bytes(out: &Projection) -> usize {
        match out {
            Ok(p) => p.retained_bytes(),
            Err(errors) => diagnostic_bytes(errors),
        }
    }
}

#[derive(Hash)]
struct Expand(EvalOptions);
impl Stage for Expand {
    type Input = Projection;
    type Output = Expansion;
    const NAME: &'static str = "Expand";
    fn settings(&self) -> String {
        "Text preview · trace reads and branches".into()
    }
    fn run(&self, input: &Projection) -> Result<Expansion> {
        Ok(match input {
            Err(errors) => Expansion::Blocked(errors.clone()),
            Ok(p) => match p.evaluate_with(self.0) {
                Ok(result) => Expansion::Rendered(result),
                Err(e) => Expansion::Failed(e),
            },
        })
    }
    fn bytes(out: &Expansion) -> usize {
        size_of::<Expansion>()
            + match out {
                Expansion::Rendered(e) => {
                    e.output.capacity()
                        + e.trace.as_ref().map_or(0, |t| {
                            size_of_val(t.reads.as_slice())
                                + size_of_val(t.mappings.as_slice())
                                + size_of_val(t.decisions.as_slice())
                                + t.reads
                                    .iter()
                                    .map(|r| r.name.len() + r.value.string_bytes())
                                    .sum::<usize>()
                        })
                }
                _ => diagnostic_bytes(out.errors()),
            }
    }
}
