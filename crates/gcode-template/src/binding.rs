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

#[derive(Debug, Default, Clone)]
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

#[derive(Debug, Clone)]
enum Input {
    Scalar(Value),
    Array(ScalarType, Arc<[Value]>),
}
impl Input {
    fn ty(&self) -> Type {
        match self {
            Self::Scalar(v) => Type::Scalar(v.ty()),
            Self::Array(ty, _) => Type::Array(*ty),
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
        let values: Vec<_> = values.into_iter().map(Into::into).collect();
        let ty = values
            .first()
            .ok_or_else(|| {
                Diagnostic::new(
                    ErrorCode::InvalidIndex,
                    Span::default(),
                    "An array cannot be empty",
                )
            })?
            .ty();
        if values.iter().any(|v| v.ty() != ty) {
            return Err(Diagnostic::ty(
                Span::default(),
                "An array must contain one scalar type",
            ));
        }
        self.values
            .insert(name.into(), Input::Array(ty, values.into()));
        Ok(())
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

    /// Check every referenced name, even in a branch that emits no text.
    /// No concrete values or profile identifiers are retained here.
    pub fn bind(&self, schema: &Schema) -> Result<BoundTemplate> {
        let mut effects = self.effects();
        let mut requirements = Vec::with_capacity(self.dependencies().len());
        for dep in self.dependencies() {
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
                    effects.reads_state = true;
                }
                (Type::Scalar(_), Access::Constant(_) | Access::Dynamic) => {
                    return Err(Diagnostic::ty(
                        dep.span,
                        format!("Cannot index scalar {name}"),
                    ));
                }
                _ => {}
            }
            requirements.push(Requirement {
                name: key.clone(),
                access,
                ty,
                span: dep.span,
            });
        }
        Ok(BoundTemplate {
            template: self.clone(),
            requirements: requirements.into(),
            effects,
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
    Array(Arc<[Value]>),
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
                Input::Array(_, v) => {
                    let requested = match req.access {
                        Access::Constant(i) => Some(usize::try_from(i).unwrap_or(0)),
                        Access::Current if !self.effects.writes_state => {
                            Some(ctx.state.active_filament)
                        }
                        _ => None,
                    };
                    if let Some(i) = requested {
                        // Bambu falls back to the first element for an unavailable index.
                        let actual = if i < v.len() { i } else { 0 };
                        Slot::Selected {
                            actual,
                            value: v[actual].clone(),
                        }
                    } else {
                        Slot::Array(v.clone())
                    }
                }
            };
            slots.push(slot);
        }
        let state = State {
            active_filament: if self.effects.reads_state {
                ctx.state.active_filament
            } else {
                0
            },
            seed: if self.effects.uses_randomness {
                ctx.state.seed
            } else {
                None
            },
        };
        Ok(Projected {
            bound: self.clone(),
            slots: slots.into(),
            state,
        })
    }
}
