use crate::{
    Access, Diagnostic, ErrorCode, Projected, Result, Span, Value,
    ast::{Expr, ExprId, ExprKind, NodeKind, SlotId},
    binding::Slot,
    value,
};
use rand::{Rng, SeedableRng, rngs::SmallRng};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Hash)]
pub struct EvalOptions {
    pub trace: bool,
    pub max_steps: usize,
    pub max_output_bytes: usize,
    /// Cumulative string values including intermediates and inactive branches.
    pub max_string_bytes: usize,
}
impl Default for EvalOptions {
    fn default() -> Self {
        Self {
            trace: false,
            max_steps: 200_000,
            max_output_bytes: 4 << 20,
            max_string_bytes: 8 << 20,
        }
    }
}

#[derive(Debug, Clone, Hash)]
pub struct Read {
    pub span: Span,
    pub name: Arc<str>,
    pub requested_index: Option<i64>,
    pub actual_index: Option<usize>,
    pub value: Value,
}
#[derive(Debug, Clone, Copy, Hash)]
pub struct Decision {
    pub span: Span,
    /// None denotes an else. For a ternary this records which arm was chosen.
    pub condition: Option<bool>,
    /// True for a selected template block, or for a ternary in an active block.
    pub selected: bool,
}
#[derive(Debug, Clone, Copy, Hash)]
pub struct Mapping {
    pub source: Span,
    pub output: Span,
}
#[derive(Debug, Default, Hash)]
pub struct Trace {
    pub reads: Vec<Read>,
    pub decisions: Vec<Decision>,
    pub mappings: Vec<Mapping>,
}
impl Trace {
    /// A substitution maps to its full directive. Literal bytes map exactly.
    pub fn mapping_at(&self, byte: usize) -> Option<&Mapping> {
        let i = self
            .mappings
            .partition_point(|m| m.output.end as usize <= byte);
        self.mappings
            .get(i)
            .filter(|m| m.output.range().contains(&byte))
    }
}
#[derive(Debug, Default, Hash)]
pub struct Evaluation {
    pub output: String,
    pub steps: usize,
    pub trace: Option<Trace>,
    /// Only effects used by this template are returned.
    pub final_filament: Option<usize>,
    /// Seed for the next hook, drawn after this template's random calls.
    pub next_seed: Option<u64>,
}

impl Evaluation {
    /// Zero-based source line for a byte in this expansion. Literal ranges
    /// can span many lines. Multiline substitutions belong to one directive.
    pub fn source_line(&self, source: &str, byte: usize) -> Option<usize> {
        let m = self.trace.as_ref()?.mapping_at(byte)?;
        let mut span = m.source;
        if source.get(m.source.range())? == self.output.get(m.output.range())? {
            span.start += byte as u32 - m.output.start;
        }
        Some(span.line_column(source)?.0 - 1)
    }
}

pub(crate) struct EvalState {
    pub active_filament: usize,
    pub rng: Option<SmallRng>,
}

struct Frame {
    parent: bool,
    taken: bool,
}

/// Reuse across renders on one worker. A failure never returns partial text.
#[derive(Default)]
pub struct EvalScratch {
    result: Evaluation,
    values: Vec<Value>,
    frames: Vec<Frame>,
}
impl EvalScratch {
    fn reset(&mut self, trace: bool) {
        self.values.clear();
        self.frames.clear();
        self.result.output.clear();
        self.result.steps = 0;
        self.result.final_filament = None;
        self.result.next_seed = None;
        if trace {
            let t = self.result.trace.get_or_insert_default();
            t.reads.clear();
            t.decisions.clear();
            t.mappings.clear();
        } else {
            self.result.trace = None;
        }
    }
    fn step(&mut self, span: Span, options: EvalOptions) -> Result<()> {
        if self.result.steps >= options.max_steps {
            return Err(Diagnostic::limit(span, "Evaluation step budget exceeded"));
        }
        self.result.steps += 1;
        Ok(())
    }
    fn append(&mut self, text: &str, source: Span, options: EvalOptions) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let start = self.result.output.len();
        let limit = options.max_output_bytes.min(u32::MAX as usize);
        if text.len() > limit.saturating_sub(start) {
            return Err(Diagnostic::limit(source, "Template output limit exceeded"));
        }
        self.result.output.push_str(text);
        if let Some(trace) = &mut self.result.trace {
            trace.mappings.push(Mapping {
                source,
                output: Span::new(start, self.result.output.len()),
            });
        }
        Ok(())
    }
}

impl Projected {
    pub fn evaluate(&self) -> Result<Evaluation> {
        self.evaluate_with(EvalOptions::default())
    }
    pub fn evaluate_with(&self, options: EvalOptions) -> Result<Evaluation> {
        let mut scratch = EvalScratch::default();
        self.evaluate_into(&mut scratch, options)?;
        Ok(scratch.result)
    }

    pub fn evaluate_into<'a>(
        &self,
        scratch: &'a mut EvalScratch,
        options: EvalOptions,
    ) -> Result<&'a Evaluation> {
        use NodeKind::*;
        let template = &self.bound.template;
        let mut state = EvalState {
            active_filament: self.state.active_filament,
            rng: self.state.seed.map(SmallRng::seed_from_u64),
        };
        let mut active = true;
        let mut remaining = options.max_string_bytes;
        scratch.reset(options.trace);
        for node in template.nodes() {
            scratch.step(node.span, options)?;
            // Bambu evaluates both branch bodies as it processes the source.
            // Selection controls output only. Reads, errors and effects in a
            // discarded branch still matter for compatibility and caching.
            let root = match node.kind {
                Emit(id) | Legacy(id) | If(id) | Elsif(id) => id,
                Text => {
                    if active {
                        scratch.append(
                            &template.source()[node.span.range()],
                            node.span,
                            options,
                        )?;
                    }
                    continue;
                }
                Else => {
                    let frame = scratch.frames.last().unwrap();
                    active = frame.parent && !frame.taken;
                    if let Some(t) = &mut scratch.result.trace {
                        t.decisions.push(Decision {
                            span: node.span,
                            condition: None,
                            selected: active,
                        });
                    }
                    continue;
                }
                EndIf => {
                    active = scratch.frames.pop().unwrap().parent;
                    continue;
                }
            };
            // Expressions are in postorder. This also handles arbitrarily
            // long left-associative chains without recursion or a tree walk.
            let end = root.0 as usize;
            // An elsif predicate belongs to the enclosing block. The previous
            // arm's output selection doesn't indicate whether it can win.
            let expression_active = if matches!(node.kind, Elsif(_)) {
                let frame = scratch.frames.last().unwrap();
                frame.parent && !frame.taken
            } else {
                active
            };
            for expr in &template.expressions()[scratch.values.len()..=end] {
                scratch.step(expr.span, options)?;
                let v = self.eval_expr(
                    expr,
                    scratch,
                    &mut state,
                    expression_active,
                    matches!(node.kind, Legacy(_)),
                )?;
                v.validate(expr.span)?;
                if let Value::String(s) = &v {
                    remaining = remaining.checked_sub(s.len()).ok_or_else(|| {
                        Diagnostic::limit(expr.span, "String evaluation budget exceeded")
                    })?;
                }
                scratch.values.push(v);
            }
            let v = &scratch.values[end];
            match node.kind {
                Emit(_) | Legacy(_) if active => {
                    let text = match (node.kind, v) {
                        (Legacy(_), Value::Bool(b)) => {
                            if *b {
                                "1".into()
                            } else {
                                "0".into()
                            }
                        }
                        (_, Value::String(s)) => s.clone(),
                        _ => Arc::<str>::from(v.to_string()),
                    };
                    scratch.append(&text, node.span, options)?;
                }
                If(_) | Elsif(_) => {
                    let test = v.boolean(template.expressions()[end].span)?;
                    if matches!(node.kind, If(_)) {
                        scratch.frames.push(Frame {
                            parent: active,
                            taken: false,
                        });
                    }
                    let frame = scratch.frames.last_mut().unwrap();
                    active = frame.parent && !frame.taken && test;
                    frame.taken |= test;
                    if let Some(t) = &mut scratch.result.trace {
                        t.decisions.push(Decision {
                            span: node.span,
                            condition: Some(test),
                            selected: active,
                        });
                    }
                }
                _ => {}
            }
        }
        let effects = self.bound.effects();
        let result = &mut scratch.result;
        result.final_filament =
            (effects.reads_state || effects.writes_state).then_some(state.active_filament);
        result.next_seed = state.rng.map(|mut rng| rng.next_u64());
        Ok(result)
    }

    fn eval_expr(
        &self,
        expr: &Expr,
        scratch: &mut EvalScratch,
        state: &mut EvalState,
        active: bool,
        legacy: bool,
    ) -> Result<Value> {
        use ExprKind::*;
        let span = expr.span;
        let get = |id: ExprId| &scratch.values[id.0 as usize];
        let template = &self.bound.template;
        Ok(match expr.kind {
            Integer(i) => Value::Int(i),
            Float(x) => Value::Float(x),
            Bool(b) => Value::Bool(b),
            String(content) => Value::from(&template.source()[content.range()]),
            Read { slot, index } => {
                let requested = index
                    .map(|id| get(id).integer(template.expressions()[id.0 as usize].span))
                    .transpose()?
                    .map(i64::from);
                if legacy && requested.is_some_and(|i| i < 0) {
                    return Err(Diagnostic::new(
                        ErrorCode::InvalidIndex,
                        span,
                        "Negative legacy index",
                    ));
                }
                let read = self.read(slot, requested, state, span)?;
                let value = read.value.clone();
                let value = if legacy { value } else { value.plain() };
                if let Some(t) = &mut scratch.result.trace {
                    t.reads.push(read);
                }
                value
            }
            Unary(op, a) => get(a).unary(op, span)?,
            Binary(op, a, b) => get(a).binary(op, get(b), span)?,
            Conditional { test, yes, no } => {
                let condition = get(test).boolean(span)?;
                if let Some(t) = &mut scratch.result.trace {
                    t.decisions.push(Decision {
                        span,
                        condition: Some(condition),
                        selected: active,
                    });
                }
                get(if condition { yes } else { no }).clone()
            }
            Call(function, args) => {
                let values = args.ids.map(get);
                value::call(function, &values[..args.len as usize], state, span)?
            }
            Match {
                value,
                pattern,
                negated,
            } => {
                let Value::String(s) = get(value) else {
                    return Err(Diagnostic::ty(span, "Regex match needs a string"));
                };
                Value::Bool(template.0.patterns[pattern as usize].1.is_match(s) != negated)
            }
        })
    }

    fn read(
        &self,
        slot: SlotId,
        requested: Option<i64>,
        state: &EvalState,
        span: Span,
    ) -> Result<Read> {
        let i = slot.0 as usize;
        let req = &self.bound.requirements[i];
        let requested_index = match req.access {
            Access::Constant(n) => Some(n),
            Access::Current => Some(i64::try_from(state.active_filament).map_err(|_| {
                Diagnostic::new(ErrorCode::InvalidIndex, span, "Active index is too large")
            })?),
            _ => requested,
        };
        let (actual_index, v) = match &self.slots[i] {
            Slot::Scalar(v) => (None, v),
            Slot::Selected { actual, value } => (Some(*actual), value),
            Slot::Array(values) => {
                let n = requested_index
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&n| n < values.values().len())
                    .unwrap_or(0);
                (Some(n), values.read(&req.name, n, span)?)
            }
        };
        Ok(Read {
            span,
            name: req.name.clone(),
            requested_index,
            actual_index,
            value: v.clone(),
        })
    }
}
