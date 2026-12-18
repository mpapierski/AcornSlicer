//! Static discovery, schema binding, then value projection for the DAG.
//! These phases do not evaluate template instructions.
use crate::{Diagnostic, ErrorCode, Result, ScalarType, Span, Template, Value, ast::SymbolId};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Access {
    /// A name without an explicit index. Binding determines whether it
    /// denotes a scalar or the current entry of a vector.
    Direct,
    /// `[key_2]` may name an actual setting or index 2 of `key`.
    LegacySuffix,
    Constant(i64),
    Dynamic,
    /// An implicit index, resolved during binding.
    Current,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Dependency {
    pub symbol: SymbolId,
    pub access: Access,
    pub span: Span,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Effects {
    /// Implicit vector indexing is known after binding.
    pub reads_state: bool,
    pub writes_state: bool,
    pub uses_randomness: bool,
    /// Clock variables are explicit inputs, never read from the system.
    pub uses_clock: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Type {
    Scalar(ScalarType),
    Array(ScalarType),
}

#[derive(Debug, Default, Clone, Hash)]
pub struct Schema(BTreeMap<Arc<str>, Type>);
impl Schema {
    pub fn define(&mut self, name: impl Into<Arc<str>>, ty: Type) {
        self.0.insert(name.into(), ty);
    }
    pub fn get(&self, name: &str) -> Option<Type> {
        self.0.get(name).copied()
    }
}

/// No implicit global state. An evaluation returns the updated state for
/// the effects it uses. A caller may explicitly pass it to the next hook.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct State {
    pub active_filament: usize,
    pub seed: Option<u64>,
}

/// A homogeneous vector with stable indices. A missing tool value must not
/// shift the remaining entries or make another tool's temperature unavailable.
#[derive(Clone, Debug, Hash)]
pub struct Array {
    ty: ScalarType,
    values: Arc<[Option<Value>]>,
}
impl Array {
    pub fn new<V: Into<Value>>(values: impl IntoIterator<Item = V>) -> Result<Self> {
        let values = values
            .into_iter()
            .map(|v| Some(v.into()))
            .collect::<Vec<_>>();
        let ty = values
            .first()
            .and_then(Option::as_ref)
            .ok_or_else(Self::empty)?
            .ty();
        Self::checked(ty, values)
    }
    pub fn partial<V: Into<Value>>(
        ty: ScalarType,
        values: impl IntoIterator<Item = Option<V>>,
    ) -> Result<Self> {
        Self::checked(ty, values.into_iter().map(|v| v.map(Into::into)).collect())
    }
    fn empty() -> Diagnostic {
        Diagnostic::new(
            ErrorCode::InvalidIndex,
            Span::default(),
            "An array cannot be empty",
        )
    }
    fn checked(ty: ScalarType, values: Vec<Option<Value>>) -> Result<Self> {
        if values.is_empty() {
            return Err(Self::empty());
        }
        if values.iter().flatten().any(|v| v.ty() != ty) {
            return Err(Diagnostic::ty(
                Span::default(),
                "An array must contain one scalar type",
            ));
        }
        Ok(Self {
            ty,
            values: values.into(),
        })
    }
    pub fn ty(&self) -> ScalarType {
        self.ty
    }
    pub fn values(&self) -> &[Option<Value>] {
        &self.values
    }
    pub(crate) fn read(&self, name: &str, index: usize, span: Span) -> Result<&Value> {
        self.values[index].as_ref().ok_or_else(|| {
            Diagnostic::new(
                ErrorCode::MissingVariable,
                span,
                format!("No value for {name}[{index}]"),
            )
        })
    }
}

#[derive(Debug, Clone)]
enum Input {
    Scalar(Value),
    Array(Array),
}
impl Input {
    fn ty(&self) -> Type {
        match self {
            Self::Scalar(v) => Type::Scalar(v.ty()),
            Self::Array(v) => Type::Array(v.ty()),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Context {
    values: BTreeMap<Arc<str>, Input>,
    pub state: State,
}
impl Context {
    pub fn set(&mut self, name: impl Into<Arc<str>>, value: impl Into<Value>) {
        self.values.insert(name.into(), Input::Scalar(value.into()));
    }
    /// Vectors are homogeneous and nonempty. Invalid replacements leave the
    /// old entry intact. A context error has no template source location.
    pub fn set_array<V: Into<Value>>(
        &mut self,
        name: impl Into<Arc<str>>,
        values: impl IntoIterator<Item = V>,
    ) -> Result<()> {
        self.set_vector(name, Array::new(values)?);
        Ok(())
    }
    pub fn set_vector(&mut self, name: impl Into<Arc<str>>, array: Array) {
        self.values.insert(name.into(), Input::Array(array));
    }
    pub fn schema(&self) -> Schema {
        Schema(
            self.values
                .iter()
                .map(|(key, value)| (key.clone(), value.ty()))
                .collect(),
        )
    }
}

/// A dependency resolved against the provider's schema.
#[derive(Debug, Clone, Hash)]
pub struct Requirement {
    pub name: Arc<str>,
    pub ty: Type,
    pub access: Access,
    pub span: Span,
}

#[derive(Debug, Clone, Hash)]
pub struct BoundTemplate {
    pub(crate) template: Template,
    pub(crate) requirements: Arc<[Requirement]>,
    effects: Effects,
}

impl Template {
    pub fn symbol(&self, id: SymbolId) -> Option<&str> {
        self.0
            .symbols
            .get(id.0 as usize)
            .map(|s| &self.source()[s.range()])
    }

    /// Narrow a provider's schema for a binding cache key. Legacy names
    /// depend on the base array only when no exact setting shadows it.
    pub fn referenced_schema(&self, lookup: impl Fn(&str) -> Option<Type>) -> Schema {
        let mut schema = Schema::default();
        for dep in self.dependencies() {
            let name = self.symbol(dep.symbol).unwrap();
            if let Some(ty) = lookup(name) {
                schema.define(name, ty);
            } else if dep.access == Access::LegacySuffix
                && let Some((base, _)) = name.rsplit_once('_')
                && let Some(ty) = lookup(base)
            {
                schema.define(base, ty);
            }
        }
        schema
    }

    /// Check every referenced name, even in a branch that emits no text.
    /// No concrete values or profile identifiers are retained here.
    pub fn bind(&self, schema: &Schema) -> Result<BoundTemplate> {
        let requirements = self.check(schema).collect::<Result<Vec<_>>>()?;
        let mut effects = self.effects();
        effects.reads_state = requirements.iter().any(|r| r.access == Access::Current);
        Ok(BoundTemplate {
            template: self.clone(),
            requirements: requirements.into(),
            effects,
        })
    }

    /// Keep all independent binding errors available to an inspector.
    pub fn check<'a>(
        &'a self,
        schema: &'a Schema,
    ) -> impl Iterator<Item = Result<Requirement>> + 'a {
        self.dependencies().iter().map(move |dep| {
            let mut name = self.symbol(dep.symbol).unwrap();
            let mut access = dep.access;
            if access == Access::LegacySuffix {
                access = Access::Direct;
                if schema.get(name).is_none()
                    && let Some((base, index)) = name.rsplit_once('_')
                    && schema.get(base).is_some()
                {
                    name = base;
                    access = Access::Constant(index.parse().map_err(|_| {
                        Diagnostic::new(
                            ErrorCode::InvalidIndex,
                            dep.span,
                            "Legacy index is too large",
                        )
                    })?);
                }
            }
            let (key, &ty) = schema
                .0
                .get_key_value(name)
                .ok_or_else(|| missing(dep.span, name))?;
            match (ty, access) {
                (Type::Array(_), Access::Direct) => {
                    access = Access::Current;
                }
                (Type::Scalar(_), Access::Constant(_) | Access::Dynamic) => {
                    return Err(Diagnostic::ty(
                        dep.span,
                        format!("Cannot index scalar {name}"),
                    ));
                }
                _ => {}
            }
            Ok(Requirement {
                name: key.clone(),
                access,
                ty,
                span: dep.span,
            })
        })
    }
}

fn missing(span: Span, name: &str) -> Diagnostic {
    Diagnostic::new(
        ErrorCode::MissingVariable,
        span,
        format!("Unknown variable {name}"),
    )
}

#[derive(Debug, Clone, Hash)]
pub(crate) enum Slot {
    Scalar(Value),
    Selected { actual: usize, value: Value },
    Array(Array),
}

/// Hash this value as a stage input before rendering. It owns exactly the
/// selected values, the program, its bindings and any relevant initial state.
/// Rendering policy (limits, tracing) belongs in stage settings.
#[derive(Debug, Clone, Hash)]
pub struct Projected {
    pub(crate) bound: BoundTemplate,
    pub(crate) slots: Box<[Slot]>,
    pub(crate) state: State,
}

impl Projected {
    /// Conservative cache cost, counting shared inputs and program storage.
    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            + self.bound.template().retained_bytes()
            + size_of_val(self.bound.requirements())
            + size_of_val(&*self.slots)
            + self
                .slots
                .iter()
                .map(|slot| match slot {
                    Slot::Scalar(v) | Slot::Selected { value: v, .. } => v.string_bytes(),
                    Slot::Array(v) => {
                        size_of_val(v.values())
                            + v.values()
                                .iter()
                                .flatten()
                                .map(Value::string_bytes)
                                .sum::<usize>()
                    }
                })
                .sum::<usize>()
    }
}

impl BoundTemplate {
    pub fn requirements(&self) -> &[Requirement] {
        &self.requirements
    }
    pub fn effects(&self) -> Effects {
        self.effects
    }
    pub fn template(&self) -> &Template {
        &self.template
    }
    /// Keep the same state dependencies before and after projection.
    pub fn project_state(&self, state: State) -> State {
        State {
            active_filament: if self.effects.reads_state {
                state.active_filament
            } else {
                0
            },
            seed: if self.effects.uses_randomness {
                state.seed
            } else {
                None
            },
        }
    }

    pub fn project(&self, ctx: &Context) -> Result<Projected> {
        let mut slots = Vec::with_capacity(self.requirements.len());
        for (dep, req) in self
            .template
            .dependencies()
            .iter()
            .zip(self.requirements.iter())
        {
            // An added exact key can shadow a previous legacy vector alias.
            // Reject stale bindings rather than silently hashing the wrong input.
            if dep.access == Access::LegacySuffix && matches!(req.access, Access::Constant(_)) {
                let original = self.template.symbol(dep.symbol).unwrap();
                if ctx.values.contains_key(original) {
                    return Err(Diagnostic::ty(
                        req.span,
                        format!("Rebind template to use the exact key {original}"),
                    ));
                }
            }
            let input = ctx
                .values
                .get(&req.name)
                .ok_or_else(|| missing(req.span, &req.name))?;
            if input.ty() != req.ty {
                return Err(Diagnostic::ty(
                    req.span,
                    format!(
                        "Expected {:?} for {}, got {:?}",
                        req.ty,
                        req.name,
                        input.ty()
                    ),
                ));
            }
            let slot = match input {
                Input::Scalar(v) => Slot::Scalar(v.clone()),
                Input::Array(v) => {
                    let requested = match req.access {
                        Access::Constant(i) => Some(usize::try_from(i).unwrap_or(0)),
                        Access::Current if !self.effects.writes_state => {
                            Some(ctx.state.active_filament)
                        }
                        _ => None,
                    };
                    if let Some(i) = requested {
                        // Bambu falls back to the first element for an unavailable index.
                        let actual = if i < v.values().len() { i } else { 0 };
                        Slot::Selected {
                            actual,
                            value: v.read(&req.name, actual, req.span)?.clone(),
                        }
                    } else {
                        Slot::Array(v.clone())
                    }
                }
            };
            slots.push(slot);
        }
        Ok(Projected {
            bound: self.clone(),
            slots: slots.into(),
            state: self.project_state(ctx.state),
        })
    }
}
