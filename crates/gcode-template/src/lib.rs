//! Compile and render G-code text templates without executing printer commands.
//! A compiled program owns a shared UTF-8 source. All spans are byte offsets.
//!
//! ```
//! use gcode_template::{Context, Dialect, Template};
//! let template = Template::compile("M73 L{layer_num + 1}", Dialect::BambuStudio)?;
//! let mut vars = Context::default();
//! vars.set("layer_num", 6);
//! let bound = template.bind(&vars.schema())?;
//! let inputs = bound.project(&vars)?; // hashable before rendering
//! assert_eq!(inputs.evaluate()?.output, "M73 L7");
//! # Ok::<(), gcode_template::Diagnostic>(())
//! ```
#![forbid(unsafe_code)]

pub mod ast;
mod binding;
mod diagnostic;
mod eval;
mod lexer;
mod parser;
mod value;

pub use binding::{
    Access, Array, BoundTemplate, Context, Dependency, Effects, Projected, Requirement, Schema,
    State, Type,
};
pub use diagnostic::{Diagnostic, ErrorCode, Span};
pub use eval::{Decision, EvalOptions, EvalScratch, Evaluation, Mapping, Read, Trace};
pub use value::{ScalarType, Value};

use ast::{Expr, Node};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub type Result<T> = std::result::Result<T, Diagnostic>;

/// Increment when parsing or evaluation semantics change. Rust Hash is process-local.
pub const LANGUAGE_VERSION: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Dialect {
    BambuStudio,
}

/// Upper bounds also apply to malformed templates. Block nesting and Pratt
/// recursion are independent. Expression evaluation never recurses.
const MAX_SOURCE: usize = 1 << 20;
const MAX_NODES: usize = 100_000;
const MAX_DEPTH: usize = 64;
const MAX_PATTERNS: usize = 64;
const REGEX_BYTES: usize = 256 << 10;

#[derive(Debug)]
struct Program {
    source: Arc<str>,
    dialect: Dialect,
    nodes: Box<[Node]>,
    expressions: Box<[Expr]>,
    symbols: Box<[Span]>,
    dependencies: Box<[Dependency]>,
    effects: Effects,
    patterns: Box<[(Span, regex::Regex)]>,
}

/// A cheap, thread-safe handle to an immutable program. Reuse across
/// profiles by source content, language version, and dialect.
#[derive(Clone, Debug)]
pub struct Template(Arc<Program>);

impl Hash for Template {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // The rest is what the language makes of the source.
        let Program {
            source,
            dialect,
            nodes: _,
            expressions: _,
            symbols: _,
            dependencies: _,
            effects: _,
            patterns: _,
        } = &*self.0;
        (LANGUAGE_VERSION, dialect, source).hash(state);
    }
}

impl Template {
    pub fn compile(source: impl Into<Arc<str>>, dialect: Dialect) -> Result<Self> {
        parser::compile(source.into(), dialect)
    }
    pub fn source(&self) -> &str {
        &self.0.source
    }
    pub fn dialect(&self) -> Dialect {
        self.0.dialect
    }
    pub fn nodes(&self) -> &[Node] {
        &self.0.nodes
    }
    pub fn expressions(&self) -> &[Expr] {
        &self.0.expressions
    }
    /// Original /pattern/ literal for an [`ast::ExprKind::Match`].
    pub fn pattern(&self, id: u32) -> Option<&str> {
        let (span, _) = self.0.patterns.get(id as usize)?;
        Some(&self.source()[span.range()])
    }
    pub fn dependencies(&self) -> &[Dependency] {
        &self.0.dependencies
    }
    pub fn effects(&self) -> Effects {
        self.0.effects
    }
    /// Estimated cache cost, charging each regex its compilation and DFA
    /// budgets. Includes shared source bytes, excludes allocator overhead.
    pub fn retained_bytes(&self) -> usize {
        size_of::<Program>()
            + self.source().len()
            + size_of_val(self.nodes())
            + size_of_val(self.expressions())
            + size_of_val(&*self.0.symbols)
            + size_of_val(self.dependencies())
            + size_of_val(&*self.0.patterns)
            + self.0.patterns.len() * 2 * REGEX_BYTES
    }
    pub fn evaluate(&self, context: &Context) -> Result<Evaluation> {
        self.bind(&context.schema())?.project(context)?.evaluate()
    }
}
