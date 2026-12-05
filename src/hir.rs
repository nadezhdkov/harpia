//! HIR: the program after name resolution and type checking.
//!
//! Every name points at what it means (a local by id, a function by id),
//! every expression has a type, `const` values are already computed, and
//! sugar is gone: `x += 1` is `x = x + 1`, and call arguments are listed in
//! parameter order with defaults filled in.

use crate::ast::{BinaryOp, UnaryOp};
use crate::span::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Type {
    Int,
    Float,
    Bool,
    Str,
    #[default]
    Void,
    /// The type of an expression that already produced an error; it matches
    /// anything, so one mistake is reported once.
    Error,
}

impl Type {
    pub fn name(self) -> &'static str {
        match self {
            Type::Int => "int",
            Type::Float => "float",
            Type::Bool => "bool",
            Type::Str => "string",
            Type::Void => "void",
            Type::Error => "{error}",
        }
    }

    /// Types that `print` and string interpolation can show.
    pub fn is_printable(self) -> bool {
        matches!(
            self,
            Type::Int | Type::Float | Type::Bool | Type::Str | Type::Error
        )
    }
}

pub type LocalId = usize;
pub type FuncId = usize;

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub functions: Vec<Function>,
    pub main: FuncId,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Local {
    pub name: String,
    pub ty: Type,
    pub mutable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    pub name: String,
    /// The first locals; `params[i]` is the id of the i-th parameter.
    pub params: Vec<LocalId>,
    pub ret: Type,
    pub locals: Vec<Local>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Let { local: LocalId, value: Expr },
    Assign { local: LocalId, value: Expr },
    Expr(Expr),
    Return(Option<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Local(LocalId),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    /// The operand types decide what the operator does (`+` on strings joins them).
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// `args` are in parameter order; `order` lists their indices in the
    /// order the source wrote them, which is the order they are evaluated in.
    Call {
        func: FuncId,
        args: Vec<Expr>,
        order: Vec<usize>,
    },
    Builtin(Builtin),
    /// An expression that already produced an error.
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Builtin {
    Print {
        args: Vec<Expr>,
        sep: Box<Expr>,
        end: Box<Expr>,
    },
    Input {
        prompt: Box<Expr>,
    },
    ToString(Box<Expr>),
    ToInt(Box<Expr>),
    ToFloat(Box<Expr>),
    /// `"a {b} c"`: the parts joined, each converted to a string.
    Interpolate(Vec<Expr>),
}
