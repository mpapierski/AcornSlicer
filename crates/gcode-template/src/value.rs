use crate::{
    Diagnostic, ErrorCode, Result, Span, State,
    ast::{Binary, Builtin, Unary},
};
use std::{
    fmt,
    hash::{Hash, Hasher},
    sync::Arc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScalarType {
    Int,
    Float,
    Bool,
    String,
}

/// Numbers retain their type. In particular 5 / 2 and 5.0 / 2 differ.
/// Values are hashed by representation, not by approximate language equality.
#[derive(Debug, Clone)]
pub enum Value {
    Int(i64),
    Float(f64),
    Bool(bool),
    String(Arc<str>),
}
impl Hash for Value {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.ty().hash(state);
        match self {
            Self::Int(i) => i.hash(state),
            Self::Float(f) => f.to_bits().hash(state),
            Self::Bool(b) => b.hash(state),
            Self::String(s) => s.hash(state),
        }
    }
}
impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}
impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Self::Int(v.into())
    }
}
impl From<u32> for Value {
    fn from(v: u32) -> Self {
        Self::Int(v.into())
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

fn overflow(span: Span) -> Diagnostic {
    Diagnostic::new(
        ErrorCode::NumericRange,
        span,
        "Numeric overflow or non-finite value",
    )
}
fn to_integer(x: f64, span: Span) -> Result<i64> {
    if x >= i64::MIN as f64 && x < -(i64::MIN as f64) {
        Ok(x as i64)
    } else {
        Err(overflow(span))
    }
}

impl Value {
    pub fn ty(&self) -> ScalarType {
        match self {
            Self::Int(_) => ScalarType::Int,
            Self::Float(_) => ScalarType::Float,
            Self::Bool(_) => ScalarType::Bool,
            Self::String(_) => ScalarType::String,
        }
    }
    pub(crate) fn validate(&self, span: Span) -> Result<()> {
        if matches!(self, Self::Float(x) if !x.is_finite()) {
            return Err(overflow(span));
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
    pub(crate) fn integer(&self, span: Span) -> Result<i64> {
        if let Self::Int(i) = self {
            Ok(*i)
        } else {
            Err(Diagnostic::ty(span, "Expected an integer"))
        }
    }
    fn number(&self, span: Span) -> Result<f64> {
        match self {
            Self::Int(i) => Ok(*i as f64),
            Self::Float(x) => Ok(*x),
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
                Self::Int(n) => Self::Int(n.checked_neg().ok_or_else(|| overflow(span))?),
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
            let n = match op {
                Add => a.checked_add(*b),
                Sub => a.checked_sub(*b),
                Mul => a.checked_mul(*b),
                Div => a.checked_div(*b),
                Rem => a.checked_rem(*b),
                _ => unreachable!(),
            };
            return Ok(Self::Int(n.ok_or_else(|| overflow(span))?));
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
    state: &mut State,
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
                Value::Float(if function == Min { x.min(y) } else { x.max(y) })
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
            Value::Int(to_integer(n, span)?)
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
                    to_integer(a.number(span)?.round(), span)?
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
        Random => random(a, args[1], state, span)?,
    })
}

// A reproducible preview stream (SplitMix64). No system RNG, and no
// promise of the same sequence as a particular vendor's C++ runtime.
fn random(a: &Value, b: &Value, state: &mut State, span: Span) -> Result<Value> {
    let seed = state.seed.as_mut().ok_or_else(|| {
        Diagnostic::new(
            ErrorCode::MissingSeed,
            span,
            "random() requires an explicit seed",
        )
    })?;
    *seed = seed.wrapping_add(0x9e3779b97f4a7c15);
    let mut bits = *seed;
    bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d049bb133111eb);
    bits ^= bits >> 31;
    let invalid = || Diagnostic::new(ErrorCode::NumericRange, span, "Reversed random range");
    if let (Value::Int(lo), Value::Int(hi)) = (a, b) {
        if lo > hi {
            return Err(invalid());
        }
        let width = (i128::from(*hi) - i128::from(*lo) + 1) as u128;
        let delta = (u128::from(bits) * width) >> 64;
        return Ok(Value::Int((i128::from(*lo) + delta as i128) as i64));
    }
    let (lo, hi) = (a.number(span)?, b.number(span)?);
    if lo > hi {
        return Err(invalid());
    }
    let unit = (bits >> 11) as f64 / (1u64 << 53) as f64;
    Ok(Value::Float(lo + (hi - lo) * unit))
}
