use crate::{
    Diagnostic, ErrorCode, Result, Span,
    ast::{Binary, Builtin, Unary},
    eval::EvalState,
};
use rand::distr::uniform::SampleRange;
use std::{
    fmt,
    hash::{Hash, Hasher},
    sync::Arc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScalarType {
    Int,
    Float,
    /// A setting in percent, which only the old form `[name]` shows as such.
    Percent,
    Bool,
    String,
}

/// Numbers retain their type. In particular 5 / 2 and 5.0 / 2 differ.
/// Integers have the 32 bits of Studio's `expr` and wrap around like them.
/// Values are hashed by representation, not by approximate language equality.
#[derive(Debug, Clone)]
pub enum Value {
    Int(i32),
    Float(f64),
    /// Without the division by 100. Expressions take it for a plain number.
    Percent(f64),
    Bool(bool),
    String(Arc<str>),
}
impl Hash for Value {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.ty().hash(state);
        match self {
            Self::Int(i) => i.hash(state),
            Self::Float(f) | Self::Percent(f) => f.to_bits().hash(state),
            Self::Bool(b) => b.hash(state),
            Self::String(s) => s.hash(state),
        }
    }
}
impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Self::Int(v)
    }
}
/// Temperatures. Studio has no larger ones than fit.
impl From<u32> for Value {
    fn from(v: u32) -> Self {
        Self::Int(v.try_into().unwrap_or(i32::MAX))
    }
}
impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::String(v.into())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Self::String(v.into())
    }
}
impl From<Arc<str>> for Value {
    fn from(v: Arc<str>) -> Self {
        Self::String(v)
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(n) => write!(f, "{n}"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::String(s) => f.write_str(s),
            Self::Percent(v) => write!(f, "{}%", Self::Float(*v)),
            Self::Float(v) if v.is_finite() => format_number(*v, f),
            Self::Float(v) => write!(f, "{v}"),
        }
    }
}

/// Bambu's default stream format uses six significant digits, switching
/// to exponent notation below 1e-4 or at 1e6 after rounding.
fn format_number(v: f64, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let repr = format!("{v:.5e}");
    let (mantissa, exponent) = repr.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    if !(-4..6).contains(&exponent) {
        let number = mantissa.trim_end_matches('0').trim_end_matches('.');
        return write!(f, "{number}e{exponent:+03}");
    }
    let places = (5 - exponent) as usize;
    let s = format!("{v:.places$}");
    if places == 0 {
        f.write_str(&s)
    } else {
        f.write_str(s.trim_end_matches('0').trim_end_matches('.'))
    }
}


impl Value {
    /// String payload retained by a value, excluding the Arc header.
    pub fn string_bytes(&self) -> usize {
        match self {
            Self::String(s) => s.len(),
            _ => 0,
        }
    }
    pub fn ty(&self) -> ScalarType {
        match self {
            Self::Int(_) => ScalarType::Int,
            Self::Float(_) => ScalarType::Float,
            Self::Percent(_) => ScalarType::Percent,
            Self::Bool(_) => ScalarType::Bool,
            Self::String(_) => ScalarType::String,
        }
    }
    /// The value of `{name}`, which knows no percent.
    pub(crate) fn plain(self) -> Self {
        match self {
            Self::Percent(x) => Self::Float(x),
            v => v,
        }
    }
    pub(crate) fn validate(&self, span: Span) -> Result<()> {
        if matches!(self, Self::Float(x) | Self::Percent(x) if !x.is_finite()) {
            return Err(Diagnostic::new(
                ErrorCode::NumericRange,
                span,
                "Not a finite number",
            ));
        }
        Ok(())
    }
    pub(crate) fn boolean(&self, span: Span) -> Result<bool> {
        if let Self::Bool(b) = self {
            Ok(*b)
        } else {
            Err(Diagnostic::ty(span, "Expected a boolean"))
        }
    }
    pub(crate) fn integer(&self, span: Span) -> Result<i32> {
        if let Self::Int(i) = self {
            Ok(*i)
        } else {
            Err(Diagnostic::ty(span, "Expected an integer"))
        }
    }
    fn number(&self, span: Span) -> Result<f64> {
        match self {
            Self::Int(i) => Ok((*i).into()),
            Self::Float(x) | Self::Percent(x) => Ok(*x),
            _ => Err(Diagnostic::ty(span, "Expected a number")),
        }
    }
    pub(crate) fn unary(&self, op: Unary, span: Span) -> Result<Value> {
        Ok(match op {
            Unary::Not => Self::Bool(!self.boolean(span)?),
            Unary::Positive => {
                self.number(span)?;
                self.clone()
            }
            Unary::Negative => match self {
                Self::Int(n) => Self::Int(n.wrapping_neg()),
                _ => Self::Float(-self.number(span)?),
            },
        })
    }

    fn compare(&self, op: Binary, rhs: &Self, span: Span) -> Result<Value> {
        use Binary::*;
        let (eq, lt, gt) = match (self, rhs) {
            (Self::Bool(a), Self::Bool(b)) if matches!(op, Eq | Ne) => (a == b, false, false),
            (Self::Int(a), Self::Int(b)) => (a == b, a < b, a > b),
            (Self::String(_), _) | (_, Self::String(_)) => {
                let (a, b) = (self.to_string(), rhs.to_string());
                (a == b, a < b, a > b)
            }
            _ => {
                let (a, b) = (self.number(span)?, rhs.number(span)?);
                ((a - b).abs() < 1e-8, a < b, a > b)
            }
        };
        Ok(Self::Bool(match op {
            Eq => eq,
            Ne => !eq,
            Lt => lt,
            Le => !gt,
            Gt => gt,
            Ge => !lt,
            _ => unreachable!(),
        }))
    }

    pub(crate) fn binary(&self, op: Binary, rhs: &Self, span: Span) -> Result<Value> {
        use Binary::*;
        match op {
            Eq | Ne | Lt | Le | Gt | Ge => return self.compare(op, rhs, span),
            And | Or => {
                let (a, b) = (self.boolean(span)?, rhs.boolean(span)?);
                return Ok(Self::Bool(if op == And { a && b } else { a || b }));
            }
            Add if matches!(self, Self::String(_)) || matches!(rhs, Self::String(_)) => {
                return Ok(format!("{self}{rhs}").into());
            }
            Div | Rem if rhs.number(span)? == 0. => {
                return Err(Diagnostic::new(
                    ErrorCode::DivisionByZero,
                    span,
                    "Division by zero",
                ));
            }
            _ => {}
        }
        if let (Self::Int(a), Self::Int(b)) = (self, rhs) {
            return Ok(Self::Int(match op {
                Add => a.wrapping_add(*b),
                Sub => a.wrapping_sub(*b),
                Mul => a.wrapping_mul(*b),
                Div => a.wrapping_div(*b),
                Rem => a.wrapping_rem(*b),
                _ => unreachable!(),
            }));
        }
        let (a, b) = (self.number(span)?, rhs.number(span)?);
        Ok(Self::Float(match op {
            Add => a + b,
            Sub => a - b,
            Mul => a * b,
            Div => a / b,
            Rem => a % b,
            _ => unreachable!(),
        }))
    }
}

pub(crate) fn call(
    function: Builtin,
    args: &[&Value],
    state: &mut EvalState,
    span: Span,
) -> Result<Value> {
    use Builtin::*;
    let a = args[0];
    Ok(match function {
        Min | Max => {
            if let (Value::Int(x), Value::Int(y)) = (a, args[1]) {
                Value::Int(if function == Min {
                    *x.min(y)
                } else {
                    *x.max(y)
                })
            } else {
                let (x, y) = (a.number(span)?, args[1].number(span)?);
                // std::min() and std::max() keep the first of two equal numbers.
                let second = if function == Min { y < x } else { x < y };
                Value::Float(if second { y } else { x })
            }
        }
        Int | Round | Ceil | Floor => {
            if let Value::Int(_) = a {
                return Ok(a.clone());
            }
            let x = a.number(span)?;
            let n = match function {
                Int => x.trunc(),
                Round => x.round(),
                Ceil => x.ceil(),
                Floor => x.floor(),
                _ => unreachable!(),
            };
            // A cast to int stays at the ends of its range, as in Studio's
            // build for ARM.
            Value::Int(n as i32)
        }
        Digits | ZDigits => {
            let width = args[1].integer(span)?.clamp(0, 64) as usize;
            let pad = function == ZDigits;
            let s = if let Some(decimals) = args.get(2) {
                let places = decimals.integer(span)?.clamp(0, 64) as usize;
                let x = a.number(span)?;
                if pad {
                    format!("{x:0width$.places$}")
                } else {
                    format!("{x:width$.places$}")
                }
            } else {
                let x = if let Value::Int(n) = a {
                    *n
                } else {
                    a.number(span)?.round() as i32
                };
                if pad {
                    format!("{x:0width$}")
                } else {
                    format!("{x:width$}")
                }
            };
            s.into()
        }
        FilamentChange => {
            state.active_filament = usize::try_from(a.integer(span)?).map_err(|_| {
                Diagnostic::new(ErrorCode::InvalidIndex, span, "Invalid filament index")
            })?;
            "".into()
        }
        Random => {
            let rng = state.rng.as_mut().ok_or_else(|| {
                Diagnostic::new(
                    ErrorCode::MissingSeed,
                    span,
                    "random() requires an explicit seed",
                )
            })?;
            // Fallible sampling lets invalid template ranges produce diagnostics.
            match (a, args[1]) {
                (Value::Int(lo), Value::Int(hi)) => (*lo..=*hi).sample_single(rng).map(Value::Int),
                (a, b) => {
                    let (lo, hi) = (a.number(span)?, b.number(span)?);
                    if lo == hi {
                        return Ok(Value::Float(lo));
                    }
                    (lo..hi).sample_single(rng).map(Value::Float)
                }
            }
            .map_err(|e| {
                Diagnostic::new(
                    ErrorCode::NumericRange,
                    span,
                    format!("Invalid random range: {e}"),
                )
            })?
        }
    })
}
