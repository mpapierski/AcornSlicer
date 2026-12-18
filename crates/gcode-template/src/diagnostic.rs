use std::{fmt, ops::Range};

/// Half-open UTF-8 byte interval in the original source or expanded output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}
impl Span {
    pub(crate) fn new(start: usize, end: usize) -> Self {
        Self {
            start: start as u32,
            end: end as u32,
        }
    }
    pub fn range(self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
    /// One-based line and character column for presentation. Only computed on request.
    pub fn line_column(self, source: &str) -> Option<(usize, usize)> {
        let prefix = source.get(..self.start as usize)?;
        Some((
            prefix.bytes().filter(|&b| b == b'\n').count() + 1,
            prefix.rsplit('\n').next()?.chars().count() + 1,
        ))
    }
    pub(crate) fn through(self, last: Self) -> Self {
        Self {
            start: self.start,
            end: last.end,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorCode {
    Syntax,
    UnclosedBlock,
    Unsupported,
    InvalidPattern,
    Arity,
    MissingVariable,
    TypeMismatch,
    InvalidIndex,
    DivisionByZero,
    NumericRange,
    MissingSeed,
    Limit,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Diagnostic {
    pub code: ErrorCode,
    pub span: Span,
    pub message: String,
}
impl Diagnostic {
    pub(crate) fn new(code: ErrorCode, span: Span, message: impl Into<String>) -> Self {
        Self {
            code,
            span,
            message: message.into(),
        }
    }
    pub(crate) fn syntax(span: Span, message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Syntax, span, message)
    }
    pub(crate) fn limit(span: Span, message: &str) -> Self {
        Self::new(ErrorCode::Limit, span, message)
    }
    pub(crate) fn ty(span: Span, message: impl Into<String>) -> Self {
        Self::new(ErrorCode::TypeMismatch, span, message)
    }
}
impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at bytes {}..{}",
            self.message, self.span.start, self.span.end
        )
    }
}
impl std::error::Error for Diagnostic {}
