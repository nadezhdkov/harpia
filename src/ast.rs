//! The syntax tree the parser builds.
//!
//! It records what the programmer wrote, not what it means: names are not
//! resolved and types are not checked yet. `Circle` in a pattern may be an enum
//! variant or a new binding, and `decode[Profile](text)` is an index followed by
//! a call; later stages decide.

use crate::span::Span;

#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub items: Vec<Item>,
}

// ---------------------------------------------------------------------------
// Items: top-level declarations
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub attrs: Vec<Attribute>,
    pub is_pub: bool,
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemKind {
    Fn(FnDecl),
    /// `extern "c" fn name(...) -> T`, a function implemented elsewhere.
    ExternFn {
        abi: String,
        decl: FnDecl,
    },
    Struct(TypeDecl),
    Class(TypeDecl),
    Enum(EnumDecl),
    Interface(InterfaceDecl),
    Import(Import),
    Const(LetDecl),
}

/// `@name` or `@name(args)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    pub name: Ident,
    pub args: Vec<Arg>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    /// As written: `std.io`, `github.com/ana/json`, `./api`.
    pub path: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GenericParam {
    pub name: Ident,
    pub bound: Option<TypeExpr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: Ident,
    pub ty: TypeExpr,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FnBody {
    Block(Block),
    /// `fn square(x: int) -> int = x * x`
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnDecl {
    pub name: Ident,
    /// `mut fn`: the method may change `self`.
    pub is_mut: bool,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    /// `None` for interface methods and `extern` functions.
    pub body: Option<FnBody>,
    pub span: Span,
}

/// A `struct` or a `class`.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeDecl {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub implements: Vec<TypeExpr>,
    pub members: Vec<Member>,
    /// `extern "c" struct`: the layout of a struct C defines.
    pub is_extern: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub attrs: Vec<Attribute>,
    pub is_pub: bool,
    pub kind: MemberKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MemberKind {
    Field(Field),
    Method(FnDecl),
    Init { params: Vec<Param>, body: Block },
    Deinit(Block),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: Ident,
    pub is_weak: bool,
    pub ty: TypeExpr,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDecl {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub variants: Vec<Variant>,
    pub methods: Vec<Member>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub name: Ident,
    pub fields: Vec<Param>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InterfaceDecl {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub methods: Vec<FnDecl>,
}

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct TypeExpr {
    pub kind: TypeKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeKind {
    /// `int`, `User`, `std.io.File`, `map[string, int]`, `Result[User, Error]`.
    Named {
        path: Vec<Ident>,
        args: Vec<TypeExpr>,
    },
    /// `?T`
    Optional(Box<TypeExpr>),
    /// `!T`, short for `Result[T, Error]`
    Fallible(Box<TypeExpr>),
    /// `[]T`
    List(Box<TypeExpr>),
    /// `[N]T`
    Array { len: String, elem: Box<TypeExpr> },
    /// `(T, U)`
    Tuple(Vec<TypeExpr>),
    /// `fn(T, U) -> R`
    Fn {
        params: Vec<TypeExpr>,
        ret: Option<Box<TypeExpr>>,
    },
    /// `*T`, only meaningful in `unsafe` and `extern` code
    Pointer(Box<TypeExpr>),
}

// ---------------------------------------------------------------------------
// Statements
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetKind {
    Let,
    Var,
    Const,
}

/// `let`, `var` or `const`, with an optional type and an optional `else` block.
#[derive(Debug, Clone, PartialEq)]
pub struct LetDecl {
    pub kind: LetKind,
    pub pattern: Pattern,
    pub ty: Option<TypeExpr>,
    pub value: Expr,
    /// `let user = find(10) else { return }`
    pub else_block: Option<Block>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

impl AssignOp {
    pub fn as_str(self) -> &'static str {
        match self {
            AssignOp::Assign => "=",
            AssignOp::Add => "+=",
            AssignOp::Sub => "-=",
            AssignOp::Mul => "*=",
            AssignOp::Div => "/=",
            AssignOp::Rem => "%=",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    Let(LetDecl),
    /// `fn name(...) -> T { ... }` inside a body: a lambda with a name and written types (decision 0018).
    Fn(FnDecl),
    /// `x = 1`, `count += 5`, `x, y = y, x`
    Assign {
        target: Expr,
        op: AssignOp,
        value: Expr,
    },
    Expr(Expr),
    Return(Option<Expr>),
    Break(Option<Expr>),
    Continue,
    Defer(Expr),
    While {
        cond: Expr,
        body: Block,
    },
    For {
        pattern: Pattern,
        iter: Expr,
        body: Block,
    },
}

// ---------------------------------------------------------------------------
// Expressions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
}

impl UnaryOp {
    pub fn as_str(self) -> &'static str {
        match self {
            UnaryOp::Neg => "-",
            UnaryOp::Not => "not",
            UnaryOp::BitNot => "~",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Or,
    And,
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    In,
    NotIn,
    Is,
    Coalesce,
    Range,
    RangeInclusive,
    BitOr,
    BitXor,
    BitAnd,
    Shl,
    Shr,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
}

impl BinaryOp {
    pub fn as_str(self) -> &'static str {
        match self {
            BinaryOp::Or => "or",
            BinaryOp::And => "and",
            BinaryOp::Eq => "==",
            BinaryOp::NotEq => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::LtEq => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::GtEq => ">=",
            BinaryOp::In => "in",
            BinaryOp::NotIn => "not in",
            BinaryOp::Is => "is",
            BinaryOp::Coalesce => "??",
            BinaryOp::Range => "..",
            BinaryOp::RangeInclusive => "..=",
            BinaryOp::BitOr => "|",
            BinaryOp::BitXor => "^",
            BinaryOp::BitAnd => "&",
            BinaryOp::Shl => "<<",
            BinaryOp::Shr => ">>",
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Rem => "%",
            BinaryOp::Pow => "**",
        }
    }

    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            BinaryOp::Eq
                | BinaryOp::NotEq
                | BinaryOp::Lt
                | BinaryOp::LtEq
                | BinaryOp::Gt
                | BinaryOp::GtEq
                | BinaryOp::In
                | BinaryOp::NotIn
                | BinaryOp::Is
        )
    }
}

/// A call argument: positional `f(1)` or named `f(port: 8080)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    pub name: Option<Ident>,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StrSegment {
    Lit(String),
    Interp(Expr),
    /// `:.2` in `{x:.2}`: how to show the value of the segment before it.
    Spec(String, Span),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    Expr(Box<Expr>),
    /// `if let pattern = value`
    Let {
        pattern: Pattern,
        value: Box<Expr>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LambdaParam {
    pub name: Ident,
    pub ty: Option<TypeExpr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Int(String),
    Float(String),
    Duration(String),
    Str(Vec<StrSegment>),
    Char(char),
    Bool(bool),
    None,
    SelfValue,
    Name(String),
    List(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    Tuple(Vec<Expr>),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Arg>,
    },
    /// `a.b`, or `a?.b` when `optional` is true.
    Field {
        expr: Box<Expr>,
        name: Ident,
        optional: bool,
    },
    /// `a[i]`, or `a[K, V]` (generic arguments are indexes until resolved).
    Index {
        expr: Box<Expr>,
        items: Vec<Expr>,
    },
    /// `a[start:end]`
    Slice {
        expr: Box<Expr>,
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
    },
    /// Postfix `?`: propagate an error or a missing value.
    Try(Box<Expr>),
    If {
        cond: Condition,
        then_block: Block,
        else_branch: Option<Box<Expr>>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Lambda {
        params: Vec<LambdaParam>,
        body: Box<Expr>,
    },
    Block(Block),
    Loop(Block),
    Scope(Block),
    Unsafe(Block),
    Spawn(Box<Expr>),
    Await(Box<Expr>),
}

// ---------------------------------------------------------------------------
// Patterns
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PatternKind {
    /// `_`
    Wildcard,
    /// A new binding, or a unit enum variant: decided by name resolution.
    Name(String),
    /// `Shape.Circle` with no fields: a dotted path is always a variant.
    Path(Vec<Ident>),
    /// `Circle(r)`, `Ok(user)`
    Variant {
        path: Vec<Ident>,
        fields: Vec<Pattern>,
    },
    /// A number, string, char, `true`, `false` or `none`.
    Literal(Box<Expr>),
    /// `90..=100`, `80..90`
    Range {
        start: Box<Expr>,
        end: Box<Expr>,
        inclusive: bool,
    },
    /// `(a, b)`, or `a, b` in `let` and `for`
    Tuple(Vec<Pattern>),
    /// `200 | 201 | 204`
    Or(Vec<Pattern>),
}
