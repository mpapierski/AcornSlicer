//! Indexed syntax, in source order for blocks and postorder for expressions.
//! Children always have lower IDs. Blocks are flat and balanced at compile time.
//! Each expression root ends the contiguous expression range for one directive.
use crate::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExprId(pub u32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SlotId(pub u32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SymbolId(pub u32);

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub kind: NodeKind,
    pub span: Span,
}
#[derive(Clone, Copy, Debug)]
pub enum NodeKind {
    Text,
    Emit(ExprId),
    Legacy(ExprId),
    If(ExprId),
    Elsif(ExprId),
    Else,
    EndIf,
}

#[derive(Clone, Copy, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}
#[derive(Clone, Copy, Debug)]
pub enum ExprKind {
    Integer(i32),
    Float(f64),
    Bool(bool),
    /// Contents without surrounding quotes.
    String(Span),
    Read {
        slot: SlotId,
        index: Option<ExprId>,
    },
    Unary(Unary, ExprId),
    Binary(Binary, ExprId, ExprId),
    Match {
        value: ExprId,
        pattern: u32,
        negated: bool,
    },
    Call(Builtin, Arguments),
    Conditional {
        test: ExprId,
        yes: ExprId,
        no: ExprId,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum Unary {
    Positive,
    Negative,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

/// All supported built-ins take one to three arguments.
#[derive(Clone, Copy, Debug)]
pub struct Arguments {
    pub(crate) ids: [ExprId; 3],
    pub(crate) len: u8,
}
impl Arguments {
    pub fn as_slice(&self) -> &[ExprId] {
        &self.ids[..self.len as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    Min,
    Max,
    Int,
    Round,
    Ceil,
    Floor,
    Digits,
    ZDigits,
    Random,
    FilamentChange,
}
impl Builtin {
    pub(crate) fn get(name: &str) -> Option<Self> {
        Some(match name {
            "min" => Self::Min,
            "max" => Self::Max,
            "int" => Self::Int,
            "round" => Self::Round,
            "ceil" => Self::Ceil,
            "floor" => Self::Floor,
            "digits" => Self::Digits,
            "zdigits" => Self::ZDigits,
            "random" => Self::Random,
            "filament_change" => Self::FilamentChange,
            _ => return None,
        })
    }
    pub(crate) fn accepts(self, n: u8) -> bool {
        match self {
            Self::Min | Self::Max | Self::Random => n == 2,
            Self::Digits | Self::ZDigits => n == 2 || n == 3,
            _ => n == 1,
        }
    }
}
