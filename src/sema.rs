//! Semantic analysis: resolves names, checks types and builds the HIR.
//!
//! Roadmap phases 2 and 3 cover `int`, `float`, `bool` and `string`,
//! functions, `let` / `var` / `const`, operators, string interpolation, the
//! built-in functions `print`, `input`, `string`, `int` and `float`, and control
//! flow: `if`, `while`, `for` over ranges, `loop`, `break`, `continue`, `defer`
//! and blocks. Everything else the parser accepts is reported as "not supported
//! yet" with the phase that adds it.

use std::collections::HashMap;

use crate::ast::{self, BinaryOp, LetKind, UnaryOp};
use crate::diagnostic::Diagnostic;
use crate::hir::{
    self, Arm, Block, Builtin, CType, EnumDef, EnumId, Expr, ExprKind, FieldDef, FnType, Function,
    Local, LocalId, Pat, Place, Receiver, Step, Stmt, StructDef, StructId, Type, TypeNames,
    TypeTables, VariantDef, holds_reference,
};
use crate::span::{SourceFile, Span};

pub struct CheckResult {
    /// `None` when there were errors.
    pub program: Option<hir::Program>,
    pub diagnostics: Vec<Diagnostic>,
    /// The variables and parameters of the program, where each is declared and used, for the language server.
    /// It is filled even when there are errors.
    pub symbols: Vec<Symbol>,
    /// Every variable and parameter, with where it can be used, for completion.
    pub declarations: Vec<Declaration>,
    /// Every `value.name`, `value.name(...)` and `Enum.Variant`, with the type that owns the name.
    pub accesses: Vec<Access>,
}

/// A variable or parameter, and the part of the file where its name means it.
#[derive(Debug, Clone)]
pub struct Declaration {
    pub name: String,
    /// Where it is declared.
    pub def: Span,
    /// `let x: int`.
    pub detail: String,
    /// Where its scope ends (a byte offset).
    pub scope_end: usize,
}

/// A name after a dot whose owner is a struct, class, enum or interface of the program.
#[derive(Debug, Clone)]
pub struct Access {
    /// The name after the dot.
    pub span: Span,
    /// The owner as the program names it (`Point`, `api.Item`), without type arguments.
    pub owner: String,
}

/// A place where a local variable or parameter is declared or used.
#[derive(Debug, Clone)]
pub struct Symbol {
    /// The name as written here.
    pub span: Span,
    /// Where the variable is declared.
    pub def: Span,
    /// What to show on hover: `let x: int`.
    pub detail: String,
}

/// What the program is checked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Purpose {
    /// To run from `main`, which must exist.
    #[default]
    Run,
    /// To run its `@test` functions; `main` may be missing.
    Test,
    /// To be built as a library that C calls: `main` may be missing, and something must be exported.
    Library,
    /// To be checked only: like `Run`, but a file that exports functions is a library, which has no `main`.
    Check,
}

/// Checks a program to run, without its source: messages of `assert` then
/// carry no location.
pub fn check(program: &ast::Program) -> CheckResult {
    check_for(program, None, Purpose::Run)
}

/// Checks a program; `file` is its source, for the messages of `assert`.
pub fn check_for(
    program: &ast::Program,
    file: Option<&SourceFile>,
    purpose: Purpose,
) -> CheckResult {
    let mut checker = Checker {
        purpose,
        source: file.cloned(),
        ..Checker::default()
    };
    let program = checker.program(program);
    let mut diagnostics = checker.diagnostics;
    diagnostics.sort_by_key(|d| d.span.start);
    let program = if diagnostics.is_empty() {
        program
    } else {
        None
    };
    CheckResult {
        program,
        diagnostics,
        symbols: checker.symbols,
        declarations: checker.decls,
        accesses: checker.accesses,
    }
}

/// Names the library defines itself, which an exported function cannot take.
const RESERVED_EXPORTS: &[&str] = &["harpia_free"];

/// `5`, `2.5`, `-3`: a number written in the program.
fn is_number_literal(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::Float(_) => true,
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => is_number_literal(expr),
        _ => false,
    }
}

pub(crate) const BUILTINS: &[&str] = &[
    "c_char",
    "c_int",
    "c_uint",
    "c_long",
    "c_ulong",
    "c_size",
    "c_float",
    "c_double",
    "c_string",
    "c_new_string",
    "c_free",
    "is_null",
    "print",
    "input",
    "string",
    "int",
    "float",
    "error",
    "recur",
    "assert",
    "assert_eq",
];

/// Type names the language defines, which a struct cannot take.
const BUILTIN_TYPES: &[&str] = &[
    "int", "i64", "float", "f64", "bool", "string", "void", "Error", "i8", "i16", "i32", "u8",
    "u16", "u32", "u64", "usize", "uint", "byte", "f32", "char", "map", "set", "Duration",
];

/// The nanoseconds of a duration literal (`1500ms`, digits already without `_`).
fn duration_nanos(text: &str) -> Option<i64> {
    let split = text.find(|c: char| !c.is_ascii_digit())?;
    let (digits, unit) = text.split_at(split);
    let per: i64 = match unit {
        "ns" => 1,
        "us" => 1_000,
        "ms" => 1_000_000,
        "s" => 1_000_000_000,
        "min" => 60_000_000_000,
        "h" => 3_600_000_000_000,
        _ => return None,
    };
    digits.parse::<i64>().ok()?.checked_mul(per)
}

/// What `check_recurs` learns on its way: `recur`s in tail position, and why
/// some of them cannot jump.
struct RecurWalk {
    ok: Vec<Span>,
    problems: Vec<(Span, String, &'static str)>,
    /// `defer`s pending in the enclosing blocks.
    defers: usize,
    /// Variables in scope that hold counted references.
    counted: Vec<String>,
}

/// A format in `{value:spec}`.
struct Format {
    fill: char,
    align: Option<char>,
    zero: bool,
    width: Option<usize>,
    precision: Option<usize>,
    kind: Option<char>,
}

/// `[[fill]align][0][width][.precision][x|X|o|b]`
fn parse_format(spec: &str) -> Result<Format, String> {
    let chars: Vec<char> = spec.chars().collect();
    let mut format = Format {
        fill: ' ',
        align: None,
        zero: false,
        width: None,
        precision: None,
        kind: None,
    };
    if chars.is_empty() {
        return Err("it is empty".into());
    }
    let mut i = 0;
    let is_align = |c: char| matches!(c, '<' | '>' | '^');
    if chars.len() >= 2 && is_align(chars[1]) {
        format.fill = chars[0];
        format.align = Some(chars[1]);
        i = 2;
    } else if is_align(chars[0]) {
        format.align = Some(chars[0]);
        i = 1;
    }
    if chars.get(i) == Some(&'0') && chars.get(i + 1).is_some_and(char::is_ascii_digit) {
        if format.align.is_some() {
            return Err("`0` pads numbers with zeros and takes no alignment".into());
        }
        format.zero = true;
        i += 1;
    }
    let number = |i: &mut usize| -> Result<Option<usize>, String> {
        let start = *i;
        while chars.get(*i).is_some_and(char::is_ascii_digit) {
            *i += 1;
        }
        if *i == start {
            return Ok(None);
        }
        let digits: String = chars[start..*i].iter().collect();
        match digits.parse::<usize>() {
            Ok(n) if n <= 1000 => Ok(Some(n)),
            _ => Err(format!("`{digits}` is too large (the most is 1000)")),
        }
    };
    format.width = number(&mut i)?;
    if chars.get(i) == Some(&'.') {
        i += 1;
        format.precision = number(&mut i)?;
        if format.precision.is_none() {
            return Err("`.` must be followed by the number of digits".into());
        }
    }
    if let Some(&c) = chars.get(i)
        && matches!(c, 'x' | 'X' | 'o' | 'b')
    {
        format.kind = Some(c);
        i += 1;
    }
    if let Some(c) = chars.get(i) {
        return Err(format!("`{c}` is not expected here"));
    }
    if format.precision.is_some() && format.kind.is_some() {
        return Err("a precision is for `float`s and a base for `int`s, not both".into());
    }
    Ok(format)
}

/// Standard library modules that exist, and those that are planned.
pub(crate) const STD_MODULES: &[&str] = &["math", "io", "fs", "time", "secrets", "env", "strings"];
pub(crate) const STD_LATER: &[&str] = &["io", "fmt", "collections", "net", "http", "sync"];

type StdSignature = (Vec<Type>, Type, &'static str);

pub(crate) fn std_names(module: &str) -> Vec<&'static str> {
    match module {
        "math" => vec![
            "sqrt", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "exp", "ln", "log10",
            "log2", "pow", "hypot", "floor", "ceil", "round", "trunc", "abs", "min", "max",
            "clamp",
        ],
        "io" => vec![
            "stdout.write",
            "stdout.flush",
            "stderr.write",
            "stdin.read_line",
            "stdin.read_all",
        ],
        "time" => vec!["clock", "sleep", "unix", "unix_ms"],
        "secrets" => vec!["get", "wrap", "equal"],
        "env" => vec!["get", "has", "set", "args"],
        "strings" => vec!["parse_int", "parse_float", "from_code", "code"],
        "fs" => vec![
            "read", "write", "append", "exists", "remove", "list", "mkdir",
        ],
        _ => Vec::new(),
    }
}

/// The functions of a standard library module with what to show for each: `sqrt(float) -> float`. Only `std.math`
/// says its types for now.
pub fn std_members(module: &str) -> Vec<(String, String)> {
    let show = |ty: &Type| match ty {
        Type::Int => "int",
        Type::Float => "float",
        _ => "?",
    };
    std_names(module)
        .into_iter()
        .map(|name| {
            let detail = match math_signatures(module, name) {
                Some(signatures) => signatures
                    .iter()
                    .map(|(params, ret, _)| {
                        let params: Vec<&str> = params.iter().map(show).collect();
                        format!("{name}({}) -> {}", params.join(", "), show(ret))
                    })
                    .collect::<Vec<_>>()
                    .join("  |  "),
                None => name.to_string(),
            };
            (name.to_string(), detail)
        })
        .collect()
}

/// The functions of a standard library module: parameter types, result and runtime name.
fn math_signatures(module: &str, name: &str) -> Option<Vec<StdSignature>> {
    use Type::{Float as F, Int as I};
    if module != "math" {
        return None;
    }
    let unary = |c| Some(vec![(vec![F], F, c)]);
    match name {
        "sqrt" => unary("math_sqrt"),
        "sin" => unary("math_sin"),
        "cos" => unary("math_cos"),
        "tan" => unary("math_tan"),
        "asin" => unary("math_asin"),
        "acos" => unary("math_acos"),
        "atan" => unary("math_atan"),
        "exp" => unary("math_exp"),
        "ln" => unary("math_ln"),
        "log10" => unary("math_log10"),
        "log2" => unary("math_log2"),
        "floor" => unary("math_floor"),
        "ceil" => unary("math_ceil"),
        "round" => unary("math_round"),
        "trunc" => unary("math_trunc"),
        "atan2" => Some(vec![(vec![F, F], F, "math_atan2")]),
        "pow" => Some(vec![(vec![F, F], F, "math_pow")]),
        "hypot" => Some(vec![(vec![F, F], F, "math_hypot")]),
        "abs" => Some(vec![(vec![I], I, "math_abs_int"), (vec![F], F, "math_abs")]),
        "min" => Some(vec![
            (vec![I, I], I, "math_min_int"),
            (vec![F, F], F, "math_min"),
        ]),
        "max" => Some(vec![
            (vec![I, I], I, "math_max_int"),
            (vec![F, F], F, "math_max"),
        ]),
        "clamp" => Some(vec![
            (vec![I, I, I], I, "math_clamp_int"),
            (vec![F, F, F], F, "math_clamp"),
        ]),
        _ => None,
    }
}

/// The last roadmap phase that is done. A feature its phase did not deliver is
/// not scheduled any more: `unsupported` says so instead of naming a past phase.
const LAST_DONE_PHASE: u8 = 6;

fn phase_name(phase: u8) -> &'static str {
    match phase {
        7 => "tools",
        8 => "interop",
        9 => "concurrency",
        10 => "attributes",
        _ => "a later phase",
    }
}

/// What an attribute is written on.
#[derive(Clone, Copy, PartialEq)]
enum AttrTarget {
    Function,
    Generic,
    Method,
    Other,
}

#[derive(Debug, Clone)]
struct ParamSig {
    name: String,
    /// `Type::Error` accepts any type (used by built-ins that check by hand).
    ty: Type,
    /// A literal: defaults must be known at compile time.
    default: Option<Expr>,
}

#[derive(Debug, Clone)]
struct Signature {
    /// `area`, or `Circle.area` for a method.
    name: String,
    /// The function name, where errors about the signature point.
    span: Span,
    receiver: Option<Receiver>,
    params: Vec<ParamSig>,
    ret: Type,
}

/// What the checker knows about a struct beyond its `StructDef`.
#[derive(Debug, Clone)]
struct StructInfo {
    span: Span,
    /// Default values of the fields, in field order.
    defaults: Vec<Option<Expr>>,
    methods: HashMap<String, usize>,
}

/// The fields of a type for the cycle check: a name for messages, and the
/// type they hold, if it is a struct or an enum.
type EdgesOf<'a> = dyn Fn(&Checker, usize) -> Vec<(String, Option<usize>)> + 'a;

/// Tells whether a pattern fits one constructor of a type (a variant, `true`
/// or `false`), and gives the patterns for its fields when it does.
type CtorTest = Box<dyn Fn(&Pat) -> Option<Vec<Pat>>>;

/// A constructor: its text for messages, the types of its fields and its test.
type Constructor = (String, Vec<Type>, CtorTest);

/// What the checker knows about an enum beyond its `EnumDef`.
#[derive(Debug, Clone)]
struct EnumInfo {
    span: Span,
    /// Default values of the fields of each variant.
    defaults: Vec<Vec<Option<Expr>>>,
    methods: HashMap<String, usize>,
}

/// A generic `struct` or `enum`, kept as written until it is used with types.
#[derive(Debug, Clone)]
enum GenericType {
    Struct(ast::TypeDecl),
    Enum(ast::EnumDecl),
}

/// A function or method whose body still has to be checked, with the types its
/// type parameters stand for (empty for ordinary code).
struct Pending {
    id: usize,
    decl: ast::FnDecl,
    env: HashMap<String, Type>,
}

/// A method an interface asks for.
#[derive(Debug, Clone)]
struct InterfaceMethod {
    name: String,
    names: Vec<String>,
    mutable: bool,
    params: Vec<Type>,
    ret: Type,
}

#[derive(Debug, Clone)]
struct InterfaceInfo {
    name: String,
    methods: Vec<InterfaceMethod>,
}

/// A constraint that could not be checked yet because methods were not declared.
struct LateBound {
    ty: Type,
    interface: usize,
    param: String,
    span: Span,
}

/// What `match_args` is matching: messages speak of arguments or of fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArgsOf {
    Function,
    Struct,
}

#[derive(Debug, Clone)]
enum Binding {
    Local(LocalId),
    /// A variable of a function that encloses the lambda being checked: reading it captures it.
    Outer,
    /// A `const`, already computed: a literal expression.
    Const(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoopKind {
    Loop,
    While,
    For,
    /// Not a loop: marks the body of a `defer`, which `break` and `continue`
    /// cannot leave.
    Defer,
}

/// A loop being checked, for its `break` and `continue` statements.
struct LoopCtx {
    kind: LoopKind,
    /// A `loop` whose value is used: its `break` values must agree.
    as_value: bool,
    has_break: bool,
    /// The type of the first `break` (`void` for a plain `break`).
    break_ty: Option<Type>,
}

/// What the checker knows of the function whose body it is checking. A lambda has its own while its body is
/// checked; the context of the function around it waits in `Checker::frames`.
#[derive(Default)]
struct Ctx {
    locals: Vec<Local>,
    scopes: Vec<HashMap<String, Binding>>,
    ret: Type,
    param_count: usize,
    loops: Vec<LoopCtx>,
    defer_depth: usize,
    unsafe_depth: usize,
    recurs: Vec<Span>,
    for_vars: std::collections::HashSet<LocalId>,
    /// Variables the programmer wrote in the function being checked (name, where), and the ones read so far.
    tracked: Vec<(LocalId, String, Span)>,
    read: std::collections::HashSet<LocalId>,
    self_local: Option<LocalId>,
    local_defs: HashMap<LocalId, (Span, String)>,
    /// For a lambda: each variable it captured, as (the local of the function around it, its own local).
    captures: Vec<(LocalId, LocalId)>,
    /// The result type of the lambda is not known yet: the first `return` or the value of the body sets it.
    infer_ret: bool,
}

#[derive(Default)]
struct Checker {
    purpose: Purpose,
    /// Declarations and uses of locals, for the language server.
    symbols: Vec<Symbol>,
    decls: Vec<Declaration>,
    accesses: Vec<Access>,
    /// For each open scope, how many of `decls` there were when it opened.
    scope_marks: Vec<usize>,
    /// The end of the furthest expression checked so far: where a scope that closes now ends.
    max_end: usize,
    /// Where each local of the function being checked is declared, with what to show on hover.
    local_defs: HashMap<LocalId, (Span, String)>,
    /// The source, when known: `assert` quotes it and says where it failed.
    source: Option<SourceFile>,
    /// The `@test` functions, in source order.
    tests: Vec<hir::Test>,
    diagnostics: Vec<Diagnostic>,
    functions: Vec<Signature>,
    function_ids: HashMap<String, usize>,
    structs: Vec<StructDef>,
    struct_info: Vec<StructInfo>,
    struct_ids: HashMap<String, StructId>,
    enums: Vec<EnumDef>,
    enum_info: Vec<EnumInfo>,
    enum_ids: HashMap<String, EnumId>,
    /// The `T` of every `?T` and `!T` used so far (see `hir::Program`).
    optionals: Vec<Type>,
    results: Vec<Type>,
    lists: Vec<Type>,
    maps: Vec<(Type, Type)>,
    sets: Vec<Type>,
    /// The tuple types used so far, by the types of their elements: each is a struct no program can name.
    tuples: HashMap<Vec<Type>, StructId>,
    /// Statements a statement leaves before itself (`let (a, b) = f()` is a temporary and a `let` for each name).
    extra_stmts: Vec<Stmt>,
    /// The nested functions being checked: their names do not exist inside them yet (decision 0018).
    nested_names: Vec<String>,
    /// The variable of each nested function, with the function it holds and whether it captured nothing: one that
    /// captured nothing can be given to C as a callback.
    nested_fns: HashMap<LocalId, (usize, bool)>,
    /// Generic functions, structs and enums by name, as written.
    generic_fns: HashMap<String, ast::FnDecl>,
    generic_types: HashMap<String, GenericType>,
    /// What the type parameters of the code being checked stand for.
    type_env: HashMap<String, Type>,
    /// The function or type made from a generic and these types.
    fn_instances: HashMap<(String, Vec<Type>), usize>,
    type_instances: HashMap<(String, Vec<Type>), Type>,
    /// The generic and the types an instance was made from.
    instance_args: HashMap<Type, (String, Vec<Type>)>,
    pending: Vec<Pending>,
    interfaces: Vec<InterfaceInfo>,
    interface_ids: HashMap<String, usize>,
    interface_names: Vec<String>,
    /// The standard library modules the program imported (`math` for `import std.math`).
    modules: std::collections::HashSet<String>,
    /// Where each `import std.x` is written, and which of those modules the program used.
    module_imports: Vec<(String, Span)>,
    modules_used: std::cell::RefCell<std::collections::HashSet<String>>,
    /// The method of an interface, as a function that dispatches on the class.
    interface_stubs: HashMap<(usize, String), usize>,
    /// Set once every method is declared; constraints on interfaces wait for it.
    signatures_ready: bool,
    late_bounds: Vec<LateBound>,
    consts: HashMap<String, Expr>,
    /// Declarations already reported as not supported yet: uses of their
    /// names are not reported again.
    unsupported_names: std::collections::HashSet<String>,
    // State of the function being checked.
    locals: Vec<Local>,
    scopes: Vec<HashMap<String, Binding>>,
    ret: Type,
    /// Parameters are the first locals of the function being checked.
    param_count: usize,
    loops: Vec<LoopCtx>,
    /// How many `defer` bodies the code being checked is inside.
    defer_depth: usize,
    /// How many `unsafe { }` blocks the code being checked is inside.
    unsafe_depth: usize,
    /// The functions declared `extern "c"`, with the name C knows them by.
    extern_names: HashMap<usize, String>,
    /// The functions declared `extern "c"` with a body, which C calls, with the name C knows them by.
    export_names: HashMap<usize, String>,
    /// The function being checked, and the spans of its `recur` calls.
    current_fn: usize,
    recurs: Vec<Span>,
    /// Locals that are the variable of a `for` loop.
    for_vars: std::collections::HashSet<LocalId>,
    /// Variables the programmer wrote in the function being checked (name, where), and the ones read so far.
    tracked: Vec<(LocalId, String, Span)>,
    read: std::collections::HashSet<LocalId>,
    /// The `self` of the method being checked.
    self_local: Option<LocalId>,
    /// The variables a lambda being checked has captured so far, as (outer local, own local).
    captures: Vec<(LocalId, LocalId)>,
    infer_ret: bool,
    /// The contexts of the functions around the lambda being checked, the outermost first.
    frames: Vec<Ctx>,
    /// The parameters and result of every function type.
    fn_types: Vec<FnType>,
    /// Lambdas, already checked, by the id they were given: they join the program's functions.
    lifted: HashMap<usize, Function>,
    /// The lambdas given to C functions as callbacks.
    callbacks: Vec<usize>,
    lambda_count: usize,
    /// Unused variables already reported, by span: a generic function is checked once per instance.
    unused_reported: std::collections::HashSet<(usize, usize)>,
    /// The lambda made for a function used as a value, by the function.
    fn_values: HashMap<usize, usize>,
}

/// The place an expression reads, if it reads a local or a field of one.
/// `init` and `deinit` of a class are methods that the checker writes as `mut fn`.
fn special_method(
    name: &str,
    params: Vec<ast::Param>,
    body: &ast::Block,
    span: Span,
) -> ast::FnDecl {
    ast::FnDecl {
        name: ast::Ident {
            name: name.to_string(),
            span,
        },
        is_mut: true,
        generics: Vec::new(),
        params,
        ret: None,
        body: Some(ast::FnBody::Block(body.clone())),
        span,
    }
}

/// An expression that computes the same value every time and changes nothing.
fn is_pure(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) => true,
        ExprKind::Local(_) => true,
        ExprKind::Unary { expr, .. } | ExprKind::Field { expr, .. } => is_pure(expr),
        ExprKind::Binary { lhs, rhs, .. } => is_pure(lhs) && is_pure(rhs),
        ExprKind::Index { list, index } => is_pure(list) && is_pure(index),
        _ => false,
    }
}

fn as_place(expr: &Expr) -> Option<Place> {
    match &expr.kind {
        ExprKind::Local(local) => Some(Place {
            local: *local,
            steps: Vec::new(),
        }),
        ExprKind::Field { expr, field } => {
            let mut place = as_place(expr)?;
            place.steps.push(Step::Field(*field));
            Some(place)
        }
        ExprKind::Index { list, index } => {
            let mut place = as_place(list)?;
            place.steps.push(Step::Index((**index).clone()));
            Some(place)
        }
        _ => None,
    }
}

fn error_expr(span: Span) -> Expr {
    Expr {
        kind: ExprKind::Error,
        ty: Type::Error,
        span,
    }
}

fn parse_int(text: &str) -> Option<u64> {
    let (digits, radix) = match text.get(..2) {
        Some("0x" | "0X") => (&text[2..], 16),
        Some("0b" | "0B") => (&text[2..], 2),
        Some("0o" | "0O") => (&text[2..], 8),
        _ => (text, 10),
    };
    u64::from_str_radix(digits, radix).ok()
}

/// Edit distance, for "did you mean" hints.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let next = (prev + usize::from(ca != cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

pub(crate) fn closest<'n>(
    name: &str,
    candidates: impl Iterator<Item = &'n str>,
) -> Option<&'n str> {
    let limit = if name.chars().count() <= 3 { 1 } else { 2 };
    candidates
        .map(|c| (distance(name, c), c))
        .filter(|(d, c)| *d <= limit && *c != name)
        .min()
        .map(|(_, c)| c)
}

impl Checker {
    // -----------------------------------------------------------------------
    // Errors
    // -----------------------------------------------------------------------

    /// The name of a type, as the programmer writes it.
    fn tn(&self, ty: Type) -> String {
        ty.name(&TypeNames {
            fns: &self.fn_types,
            structs: &self.structs,
            enums: &self.enums,
            optionals: &self.optionals,
            results: &self.results,
            lists: &self.lists,
            maps: &self.maps,
            sets: &self.sets,
            interfaces: &self.interface_names,
        })
    }

    fn map_of(&mut self, key: Type, value: Type) -> Type {
        let id = self.maps.iter().position(|&t| t == (key, value));
        Type::Map(id.unwrap_or_else(|| {
            self.maps.push((key, value));
            self.maps.len() - 1
        }))
    }

    fn set_of(&mut self, elem: Type) -> Type {
        let id = self.sets.iter().position(|&t| t == elem);
        Type::Set(id.unwrap_or_else(|| {
            self.sets.push(elem);
            self.sets.len() - 1
        }))
    }

    /// Keys of a `map` and values of a `set` are `int`, `string` or `bool`.
    fn check_key(&mut self, ty: Type, span: Span) -> bool {
        match ty {
            Type::Int | Type::Str | Type::Bool | Type::Error => ty != Type::Error,
            other => {
                let help = if other == Type::Float {
                    "a `float` cannot be a key because `NaN` is not equal to itself; use an `int`"
                } else {
                    "keys can be `int`, `string` or `bool` for now"
                };
                self.report(
                    Diagnostic::error(
                        "E0244",
                        format!("`{}` cannot be a key", self.tn(other)),
                        span,
                    )
                    .with_help(help),
                );
                false
            }
        }
    }

    fn fn_of(&mut self, params: Vec<Type>, ret: Type) -> Type {
        let wanted = FnType { params, ret };
        let id = self.fn_types.iter().position(|t| *t == wanted);
        Type::Fn(id.unwrap_or_else(|| {
            self.fn_types.push(wanted);
            self.fn_types.len() - 1
        }))
    }

    /// The type `(A, B)`: a struct made for these element types, the same one every time.
    fn tuple_of(&mut self, elems: Vec<Type>) -> Type {
        if let Some(&id) = self.tuples.get(&elems) {
            return Type::Struct(id);
        }
        let names: Vec<String> = elems.iter().map(|&t| self.tn(t)).collect();
        let id = self.structs.len();
        self.structs.push(StructDef {
            name: format!("({})", names.join(", ")),
            is_tuple: true,
            fields: elems
                .iter()
                .enumerate()
                .map(|(i, &ty)| FieldDef {
                    name: format!("_{i}"),
                    ty,
                    weak: false,
                })
                .collect(),
            ..Default::default()
        });
        self.struct_info.push(StructInfo {
            span: Span::new(0, 0),
            defaults: vec![None; elems.len()],
            methods: HashMap::new(),
        });
        self.tuples.insert(elems, id);
        Type::Struct(id)
    }

    fn list_of(&mut self, elem: Type) -> Type {
        let id = self.lists.iter().position(|&t| t == elem);
        Type::List(id.unwrap_or_else(|| {
            self.lists.push(elem);
            self.lists.len() - 1
        }))
    }

    fn optional_of(&mut self, inner: Type) -> Type {
        let id = self.optionals.iter().position(|&t| t == inner);
        Type::Optional(id.unwrap_or_else(|| {
            self.optionals.push(inner);
            self.optionals.len() - 1
        }))
    }

    fn result_of(&mut self, ok: Type) -> Type {
        let id = self.results.iter().position(|&t| t == ok);
        Type::Result(id.unwrap_or_else(|| {
            self.results.push(ok);
            self.results.len() - 1
        }))
    }

    /// The type of branches that give `a` and `b` when one of them is `none`,
    /// `error(...)`, or a `?T` or `!T` the other converts to: `if c { none } else { 5 }`
    /// is a `?int`, and an `error` with a `float` is a `!float`. `None` when they do not
    /// go together this way.
    fn join(&mut self, a: Type, b: Type) -> Option<Type> {
        let value = |t: Type| {
            !matches!(
                t,
                Type::Void | Type::Never | Type::NoneLit | Type::Failure | Type::Error
            )
        };
        let wrapper = |t: Type| matches!(t, Type::Optional(_) | Type::Result(_));
        match (a, b) {
            // One branch is already the `?T` or `!T` the other converts to.
            _ if wrapper(b) && self.convertible(a, b) => Some(b),
            _ if wrapper(a) && self.convertible(b, a) => Some(a),
            (Type::NoneLit, t) | (t, Type::NoneLit)
                if value(t) && !matches!(t, Type::Result(_)) =>
            {
                Some(self.optional_of(t))
            }
            (Type::Failure, t) | (t, Type::Failure) if value(t) => Some(self.result_of(t)),
            _ => None,
        }
    }

    /// Converts the value a branch ends with to `ty`, the type `join` gave the
    /// branches, going into blocks, `if` and `match` so their parts agree too.
    fn coerce_branch(&mut self, expr: Expr, ty: Type) -> Expr {
        if matches!(expr.ty, Type::Never | Type::Error) || expr.ty == ty {
            return expr;
        }
        let Expr {
            kind,
            span,
            ty: before,
        } = expr;
        let kind = match kind {
            ExprKind::Block(block) => ExprKind::Block(self.coerce_block(block, ty)),
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => ExprKind::If {
                cond,
                then_block: self.coerce_block(then_block, ty),
                else_branch: else_branch.map(|e| Box::new(self.coerce_branch(*e, ty))),
            },
            ExprKind::Match { scrutinee, arms } => ExprKind::Match {
                scrutinee,
                arms: arms
                    .into_iter()
                    .map(|arm| Arm {
                        body: self.coerce_branch(arm.body, ty),
                        ..arm
                    })
                    .collect(),
            },
            kind => {
                let value = Expr {
                    kind,
                    ty: before,
                    span,
                };
                return self.coerce(value, ty, "this branch");
            }
        };
        Expr { kind, ty, span }
    }

    /// `coerce_branch` when `ty` may come from `join`; a branch of any other type is left alone.
    fn coerce_join(&mut self, expr: Expr, ty: Type) -> Expr {
        if matches!(ty, Type::Optional(_) | Type::Result(_)) {
            self.coerce_branch(expr, ty)
        } else {
            expr
        }
    }

    fn coerce_block(&mut self, mut block: Block, ty: Type) -> Block {
        if block.ty() != Type::Never
            && let Some(value) = block.value.take()
        {
            block.value = Some(Box::new(self.coerce_branch(*value, ty)));
        }
        block
    }

    /// `!void`: a function that gives no value but can fail.
    fn is_void_result(&self, ty: Type) -> bool {
        matches!(ty, Type::Result(id) if self.results[id] == Type::Void)
    }

    /// A local no name refers to: the value a `?.` chain is working on.
    fn hidden_local(&mut self, name: &str, ty: Type) -> LocalId {
        self.locals.push(Local {
            name: name.to_string(),
            ty,
            mutable: false,
        });
        self.locals.len() - 1
    }

    /// Whether a value of type `from` can be used where `to` is expected, as
    /// is or by wrapping: a `T` is a `?T` and a `!T`, `none` is any `?T` and an
    /// `Error` is any `!T`.
    fn convertible(&self, from: Type, to: Type) -> bool {
        if from == to {
            return true;
        }
        match (from, to) {
            (Type::Class(_), Type::Interface(i)) => self.implements(from, i).is_ok(),
            // As in C, a pointer to anything is a `*c_void`.
            (Type::CPtr(_) | Type::CStructPtr(_), Type::CPtr(CType::Void)) => true,
            (Type::NoneLit, Type::Optional(_))
            | (Type::Failure, Type::Result(_))
            | (Type::EmptyList, Type::List(_))
            | (Type::EmptyMap, Type::Map(_) | Type::Set(_)) => true,
            (_, Type::Optional(id)) => {
                !matches!(from, Type::Void | Type::Never | Type::NoneLit)
                    && self.convertible(from, self.optionals[id])
            }
            (_, Type::Result(id)) => {
                let ok = self.results[id];
                ok != Type::Void
                    && !matches!(
                        from,
                        Type::Void | Type::Never | Type::NoneLit | Type::Result(_)
                    )
                    && self.convertible(from, ok)
            }
            _ => false,
        }
    }

    /// Like `expect_type`, but also makes the conversions `convertible` allows.
    fn coerce(&mut self, expr: Expr, expected: Type, what: &str) -> Expr {
        let span = expr.span;
        // `{}` and `{k: v}` take their type the same way.
        if let ExprKind::Map(entries) = &expr.kind
            && expr.ty != expected
            && (matches!(expected, Type::Map(_))
                || (matches!(expected, Type::Set(_)) && entries.is_empty()))
        {
            let ExprKind::Map(entries) = expr.kind else {
                unreachable!()
            };
            let entries = match expected {
                Type::Map(id) => {
                    let (key, value) = self.maps[id];
                    entries
                        .into_iter()
                        .map(|(k, v)| {
                            (
                                self.coerce(k, key, "the key"),
                                self.coerce(v, value, "the value"),
                            )
                        })
                        .collect()
                }
                _ => Vec::new(),
            };
            return Expr {
                kind: ExprKind::Map(entries),
                ty: expected,
                span,
            };
        }
        // A list written out takes its type from what it is used for: each
        // element is converted, so `[1, 2]` can be a `[]?int` and `[]` any list.
        if let Type::List(id) = expected
            && expr.ty != expected
            && matches!(expr.kind, ExprKind::List(_))
        {
            let elem = self.lists[id];
            let ExprKind::List(items) = expr.kind else {
                unreachable!()
            };
            let items = items
                .into_iter()
                .map(|item| self.coerce(item, elem, "the list element"))
                .collect();
            return Expr {
                kind: ExprKind::List(items),
                ty: expected,
                span,
            };
        }
        // A number written in the program is as much a C `int` or `double` as the C function wants.
        if let Type::C(c) = expected
            && c != CType::Void
            && is_number_literal(&expr)
            && (expr.ty == Type::Int || (expr.ty == Type::Float && c.is_floating()))
        {
            return Expr {
                kind: ExprKind::Builtin(Builtin::ToC(c, Box::new(expr))),
                ty: expected,
                span,
            };
        }
        // `none` is the null pointer.
        if expr.ty == Type::NoneLit && matches!(expected, Type::CPtr(_) | Type::CStructPtr(_)) {
            return Expr {
                kind: ExprKind::None,
                ty: expected,
                span,
            };
        }
        if expr.ty == expected
            || expr.ty == Type::Error
            || expected == Type::Error
            || !self.convertible(expr.ty, expected)
        {
            self.expect_type(&expr, expected, what);
            return expr;
        }
        let wrap = |kind, ty| Expr { kind, ty, span };
        match (expected, expr.ty) {
            (Type::Interface(_), Type::Class(_)) => {
                wrap(ExprKind::ToInterface(Box::new(expr)), expected)
            }
            (Type::CPtr(CType::Void), Type::CPtr(_) | Type::CStructPtr(_)) => wrap(
                ExprKind::Builtin(Builtin::PtrCast(CType::Void, Box::new(expr))),
                expected,
            ),
            (Type::Optional(_), Type::NoneLit) => wrap(ExprKind::None, expected),
            (Type::Result(_), Type::Failure) => wrap(ExprKind::Fail(Box::new(expr)), expected),
            (Type::Optional(id), _) => {
                let inner = self.optionals[id];
                let value = self.coerce(expr, inner, what);
                wrap(ExprKind::Some(Box::new(value)), expected)
            }
            (Type::Result(id), _) => {
                let ok = self.results[id];
                let value = self.coerce(expr, ok, what);
                wrap(ExprKind::Ok(Some(Box::new(value))), expected)
            }
            _ => unreachable!("convertible lists the conversions"),
        }
    }

    /// "a `string`", "an `int`".
    fn a_type(&self, ty: Type) -> String {
        let name = self.tn(ty);
        let article = if name.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O', 'U']) {
            "an"
        } else {
            "a"
        };
        format!("{article} `{name}`")
    }

    fn report(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    fn unsupported(&mut self, what: &str, phase: u8, span: Span) {
        let help = if phase <= LAST_DONE_PHASE {
            "this is not scheduled yet; the roadmap lists it under \"Not scheduled\"".to_string()
        } else {
            format!(
                "this arrives in roadmap phase {phase} ({})",
                phase_name(phase)
            )
        };
        self.report(
            Diagnostic::error("E0299", format!("{what} not supported yet"), span).with_help(help),
        );
    }

    fn unsupported_expr(&mut self, what: &str, phase: u8, span: Span) -> Expr {
        self.unsupported(what, phase, span);
        error_expr(span)
    }

    fn conversion_help(expected: Type, found: Type) -> Option<&'static str> {
        match (expected, found) {
            (Type::C(c), Type::Int) => Some(match c.is_floating() {
                true => "convert it with `c_float(x)` or `c_double(x)`",
                false => "convert it with `c_int(x)`, `c_long(x)`, ... of the C type it should be",
            }),
            (Type::Int, Type::C(_)) => Some("convert it with `int(x)`"),
            (Type::Float, Type::C(c)) if c.is_floating() => Some("convert it with `float(x)`"),
            (Type::Float, Type::Int) => Some("convert it with `float(x)`"),
            (Type::Int, Type::Float) => Some("convert it with `int(x)`, which drops the fraction"),
            (Type::Str, Type::Int | Type::Float | Type::Bool) => {
                Some("convert it with `string(x)`, or use interpolation: \"{x}\"")
            }
            (Type::Str, Type::Secret) => Some(
                "a secret is never turned into text by accident; read it with `.expose()` if you mean to",
            ),
            _ => None,
        }
    }

    /// Reports a mismatch unless `expr` has the expected type.
    fn expect_type(&mut self, expr: &Expr, expected: Type, what: &str) {
        if expr.ty == expected || expr.ty == Type::Error || expected == Type::Error {
            return;
        }
        if expr.ty == Type::Never {
            self.expect_value(expr);
            return;
        }
        let mut diagnostic = Diagnostic::error(
            "E0202",
            format!(
                "{what} should be `{}`, but this is `{}`",
                self.tn(expected),
                self.tn(expr.ty)
            ),
            expr.span,
        );
        if let Some(help) = Self::conversion_help(expected, expr.ty) {
            diagnostic = diagnostic.with_help(help);
        }
        self.report(diagnostic);
    }

    /// Reports a `void` or `never` value used where a value is needed.
    fn expect_value(&mut self, expr: &Expr) -> bool {
        let help = match (expr.ty, &expr.kind) {
            (Type::EmptyMap, _) => {
                self.report(
                    Diagnostic::error(
                        "E0245",
                        "cannot tell what this `{}` is",
                        expr.span,
                    )
                    .with_help("give it a type: `let m: map[string, int] = {}` or `let s: set[int] = {}`"),
                );
                return false;
            }
            (Type::EmptyList, _) => {
                self.report(
                    Diagnostic::error(
                        "E0241",
                        "cannot tell the element type of this empty list",
                        expr.span,
                    )
                    .with_help("give it a type: `let xs: []int = []`"),
                );
                return false;
            }
            (Type::NoneLit, _) => {
                self.report(
                    Diagnostic::error("E0231", "cannot tell which type this `none` is", expr.span)
                        .with_help("give it a type: `let x: ?int = none`"),
                );
                return false;
            }
            // Reported as E0255 by `check_recurs`.
            (Type::Never, ExprKind::Recur { .. }) => return false,
            (Type::Never, ExprKind::Loop(_)) => {
                "this loop has no `break`, so it never ends; give it one with `break <value>`"
            }
            (Type::Never, _) => {
                "it never finishes: every way through it leaves with `return`, `break` or `continue`"
            }
            (Type::Void, ExprKind::Loop(_)) => "give it a value with `break <value>`",
            (Type::Void, ExprKind::If { .. } | ExprKind::Block(_)) => {
                "end each branch with the value it gives, like `if a > b { a } else { b }`"
            }
            (Type::Void, _) => {
                "the function returns nothing; give it a return type with `-> Type` to use its result"
            }
            _ => return true,
        };
        self.report(Diagnostic::error("E0214", "this has no value", expr.span).with_help(help));
        false
    }

    // -----------------------------------------------------------------------
    // Program and declarations
    // -----------------------------------------------------------------------

    fn program(&mut self, program: &ast::Program) -> Option<hir::Program> {
        // Declarations come in passes, so any item can use any other, wherever
        // it is written: struct names, then constants, then fields, then
        // function signatures, then bodies.
        let mut structs = Vec::new();
        let mut enums = Vec::new();
        let mut interface_decls = Vec::new();
        for item in &program.items {
            if let ast::ItemKind::Interface(decl) = &item.kind
                && let Some(id) = self.declare_interface(decl)
            {
                interface_decls.push((id, decl));
            }
        }
        for item in &program.items {
            if let ast::ItemKind::Struct(decl) = &item.kind
                && let Some(id) = self.declare_struct(decl, false)
            {
                structs.push((id, decl));
            }
            if let ast::ItemKind::Class(decl) = &item.kind
                && let Some(id) = self.declare_struct(decl, true)
            {
                structs.push((id, decl));
            }
            if let ast::ItemKind::Enum(decl) = &item.kind
                && let Some(id) = self.declare_enum(decl)
            {
                enums.push((id, decl));
            }
        }
        for item in &program.items {
            if let ast::ItemKind::Const(decl) = &item.kind {
                self.global_const(decl);
            }
        }
        for &(id, decl) in &structs {
            self.struct_fields(id, decl);
        }
        for &(id, decl) in &enums {
            self.enum_variants(id, decl);
        }
        for &(id, decl) in &interface_decls {
            self.interface_methods(id, decl);
        }
        self.check_cycles();

        let mut implements = Vec::new();
        for item in &program.items {
            let target = match &item.kind {
                ast::ItemKind::Fn(decl) if decl.generics.is_empty() => AttrTarget::Function,
                ast::ItemKind::Fn(_) => AttrTarget::Generic,
                _ => AttrTarget::Other,
            };
            let is_test = self.attributes(&item.attrs, target);
            match &item.kind {
                ast::ItemKind::Fn(decl) if !decl.generics.is_empty() => {
                    self.declare_generic_fn(decl)
                }
                ast::ItemKind::Fn(decl) => {
                    if let Some(id) = self.declare_fn(decl, None) {
                        if is_test {
                            self.declare_test(id, decl);
                        }
                        self.pending.push(Pending {
                            id,
                            decl: decl.clone(),
                            env: HashMap::new(),
                        });
                    }
                }
                ast::ItemKind::Const(_) => {}
                ast::ItemKind::Struct(decl) | ast::ItemKind::Class(decl) => {
                    let Some(&(owner, _)) = structs.iter().find(|(_, d)| std::ptr::eq(*d, decl))
                    else {
                        continue;
                    };
                    let is_class = self.structs[owner].is_class;
                    let owner_ty = self.struct_type(owner);
                    for interface in &decl.implements {
                        implements.push((owner_ty, interface.clone()));
                    }
                    for member in &decl.members {
                        self.attributes(&member.attrs, AttrTarget::Method);
                        match &member.kind {
                            ast::MemberKind::Method(method) if !method.generics.is_empty() => {
                                self.unsupported("generic methods are", 4, method.generics[0].name.span)
                            }
                            ast::MemberKind::Method(method) => {
                                let receiver = Receiver {
                                    owner: owner_ty,
                                    mutable: method.is_mut,
                                };
                                if let Some(id) = self.declare_fn(method, Some(receiver)) {
                                    self.pending.push(Pending {
                                        id,
                                        decl: method.clone(),
                                        env: HashMap::new(),
                                    });
                                }
                            }
                            ast::MemberKind::Init { params, body } if is_class => {
                                if self.structs[owner].init.is_some() {
                                    self.report(
                                        Diagnostic::error(
                                            "E0250",
                                            "a class has one `init`",
                                            member.span,
                                        )
                                        .with_help("give its parameters defaults instead of writing a second `init`"),
                                    );
                                    continue;
                                }
                                let method = special_method("init", params.clone(), body, member.span);
                                let receiver = Receiver {
                                    owner: owner_ty,
                                    mutable: true,
                                };
                                if let Some(id) = self.declare_fn(&method, Some(receiver)) {
                                    self.structs[owner].init = Some(id);
                                    self.pending.push(Pending {
                                        id,
                                        decl: method,
                                        env: HashMap::new(),
                                    });
                                    self.check_init_sets_fields(owner, body, member.span);
                                }
                            }
                            ast::MemberKind::Deinit(body) if is_class => {
                                if self.structs[owner].deinit.is_some() {
                                    self.report(Diagnostic::error(
                                        "E0250",
                                        "a class has one `deinit`",
                                        member.span,
                                    ));
                                    continue;
                                }
                                let method = special_method("deinit", Vec::new(), body, member.span);
                                let receiver = Receiver {
                                    owner: owner_ty,
                                    mutable: true,
                                };
                                if let Some(id) = self.declare_fn(&method, Some(receiver)) {
                                    self.structs[owner].deinit = Some(id);
                                    self.pending.push(Pending {
                                        id,
                                        decl: method,
                                        env: HashMap::new(),
                                    });
                                }
                            }
                            ast::MemberKind::Init { .. } => self.report(
                                Diagnostic::error("E0299", "`init` in a struct is not supported", member.span)
                                    .with_help(format!(
                                        "create the value with `{}(field: value, ...)`; `init` belongs to classes",
                                        decl.name.name
                                    )),
                            ),
                            ast::MemberKind::Deinit(_) => self.report(
                                Diagnostic::error(
                                    "E0251",
                                    "a struct has no `deinit`",
                                    member.span,
                                )
                                .with_help("structs are values and need no cleanup; `deinit` belongs to classes"),
                            ),
                            ast::MemberKind::Field(_) => {}
                        }
                    }
                }
                ast::ItemKind::Enum(decl) => {
                    let Some(&(owner, _)) = enums.iter().find(|(_, d)| std::ptr::eq(*d, decl))
                    else {
                        continue;
                    };
                    for member in &decl.methods {
                        self.attributes(&member.attrs, AttrTarget::Method);
                        match &member.kind {
                            ast::MemberKind::Method(method) if !method.generics.is_empty() => self
                                .unsupported(
                                    "generic methods are",
                                    4,
                                    method.generics[0].name.span,
                                ),
                            ast::MemberKind::Method(method) => {
                                let receiver = Receiver {
                                    owner: Type::Enum(owner),
                                    mutable: method.is_mut,
                                };
                                if let Some(id) = self.declare_fn(method, Some(receiver)) {
                                    self.pending.push(Pending {
                                        id,
                                        decl: method.clone(),
                                        env: HashMap::new(),
                                    });
                                }
                            }
                            ast::MemberKind::Field(_) => self.report(
                                Diagnostic::error(
                                    "E0229",
                                    "an enum cannot have fields",
                                    member.span,
                                )
                                .with_help("put the data in the variants: `Circle(radius: float)`"),
                            ),
                            ast::MemberKind::Init { .. } => {
                                self.unsupported("`init` in an enum is", 5, member.span)
                            }
                            ast::MemberKind::Deinit(_) => {
                                self.unsupported("`deinit` is", 5, member.span)
                            }
                        }
                    }
                }
                ast::ItemKind::Interface(_) => {}
                ast::ItemKind::Import(import) => self.import(import),
                ast::ItemKind::ExternFn { abi, decl } => self.declare_extern(abi, decl),
            }
        }

        let main = self.check_main();
        if self.purpose == Purpose::Library && self.export_names.is_empty() {
            self.report(
                Diagnostic::error("E0314", "this library exports nothing", Span::new(0, 0))
                    .with_help("export a function with `extern \"c\" fn name(...) { ... }`: a function with a body that C can call"),
            );
        }

        // Every method is declared: `implements` and constraints can be checked.
        self.signatures_ready = true;
        let mut stubs: HashMap<usize, Function> = HashMap::new();
        for interface in 0..self.interfaces.len() {
            let classes: Vec<StructId> = (0..self.structs.len())
                .filter(|&c| {
                    self.structs[c].is_class && self.implements(Type::Class(c), interface).is_ok()
                })
                .collect();
            for method in self.interfaces[interface].methods.clone() {
                let owner = Type::Interface(interface);
                let name = format!("{}.{}", self.interface_names[interface], method.name);
                let receiver = Receiver {
                    owner,
                    mutable: method.mutable,
                };
                let mut locals = vec![Local {
                    name: "self".into(),
                    ty: owner,
                    mutable: false,
                }];
                let mut params = Vec::new();
                let mut sigs = Vec::new();
                for (n, &ty) in method.names.iter().zip(&method.params) {
                    params.push(locals.len());
                    locals.push(Local {
                        name: n.clone(),
                        ty,
                        mutable: false,
                    });
                    sigs.push(ParamSig {
                        name: n.clone(),
                        ty,
                        default: None,
                    });
                }
                let dispatch = classes
                    .iter()
                    .map(|&c| (c, self.struct_info[c].methods[&method.name]))
                    .collect();
                let id = self.functions.len();
                self.functions.push(Signature {
                    name: name.clone(),
                    span: Span::new(0, 0),
                    receiver: Some(receiver),
                    params: sigs,
                    ret: method.ret,
                });
                self.interface_stubs
                    .insert((interface, method.name.clone()), id);
                stubs.insert(
                    id,
                    Function {
                        name,
                        receiver: Some(receiver),
                        params,
                        ret: method.ret,
                        locals,
                        body: Block::default(),
                        dispatch: Some(dispatch),
                        uses_recur: false,
                        c_name: None,
                        export: false,
                        captured: None,
                    },
                );
            }
        }
        for (ty, interface) in implements {
            self.check_implements(ty, &interface);
        }
        for bound in std::mem::take(&mut self.late_bounds) {
            self.check_interface_bound(bound.ty, bound.interface, &bound.param, bound.span);
        }

        // Bodies are checked one by one; checking one can make instances of
        // generics, whose bodies join the queue.
        let mut checked: HashMap<usize, Function> = stubs;
        while let Some(pending) = self.pending.pop() {
            let before = self.diagnostics.len();
            let function = self.check_fn(pending.id, &pending.decl, pending.env.clone());
            if !pending.env.is_empty() {
                let name = self.functions[pending.id].name.clone();
                for diagnostic in &mut self.diagnostics[before..] {
                    let note = format!("while checking `{name}`");
                    diagnostic.help = Some(match diagnostic.help.take() {
                        Some(help) => format!("{help} ({note})"),
                        None => note,
                    });
                }
            }
            checked.insert(pending.id, function);
        }
        self.report_unused_imports();
        // The lambdas, and the functions used as values, are functions of the program.
        checked.extend(std::mem::take(&mut self.lifted));
        // Instances made while checking bodies can hold themselves too.
        self.check_cycles();
        let mut functions = Vec::with_capacity(self.functions.len());
        for id in 0..self.functions.len() {
            functions.push(
                checked
                    .remove(&id)
                    .expect("every declared function has a body"),
            );
        }
        let mut structs = self.structs.clone();
        for (def, info) in structs.iter_mut().zip(&self.struct_info) {
            def.defaults = info.defaults.clone();
        }
        Some(hir::Program {
            structs,
            enums: self.enums.clone(),
            optionals: self.optionals.clone(),
            results: self.results.clone(),
            fn_types: self.fn_types.clone(),
            lists: self.lists.clone(),
            maps: self.maps.clone(),
            sets: self.sets.clone(),
            interfaces: self.interface_names.clone(),
            functions,
            callbacks: std::mem::take(&mut self.callbacks),
            main,
            tests: std::mem::take(&mut self.tests),
        })
    }

    /// `Type::Struct` or `Type::Class` for the struct table entry `id`.
    fn struct_type(&self, id: StructId) -> Type {
        if self.structs[id].is_class {
            Type::Class(id)
        } else {
            Type::Struct(id)
        }
    }

    /// Whether changing `place` goes through a reference to an object: that
    /// change is to the object, which any variable referring to it may do. A
    /// method that is not `mut fn` still cannot change its own `self`.
    fn through_reference(&self, place: &Place, method: bool) -> bool {
        let local = place.local;
        let mut ty = self.locals[local].ty;
        for (i, step) in place.steps.iter().enumerate() {
            if ty.is_reference() && !(i == 0 && self.self_local == Some(local)) {
                return true;
            }
            ty = match (step, ty) {
                (Step::Field(f), Type::Struct(id) | Type::Class(id)) => {
                    self.structs[id].fields[*f].ty
                }
                (Step::Index(_), Type::List(id)) => self.lists[id],
                (Step::Index(_), Type::Map(id)) => self.maps[id].1,
                _ => return false,
            };
        }
        method && ty.is_reference() && !(place.steps.is_empty() && self.self_local == Some(local))
    }

    /// Every field of a class without a default must be set by `init`, at the
    /// top of its body: `self.name = name`. Nothing reads a field before then.
    fn check_init_sets_fields(&mut self, id: StructId, body: &ast::Block, span: Span) {
        let mut set: Vec<&str> = Vec::new();
        for stmt in &body.stmts {
            if let ast::StmtKind::Assign { target, .. } = &stmt.kind
                && let ast::ExprKind::Field { expr, name, .. } = &target.kind
                && matches!(expr.kind, ast::ExprKind::SelfValue)
            {
                set.push(&name.name);
            }
        }
        let missing: Vec<String> = self.structs[id]
            .fields
            .iter()
            .zip(&self.struct_info[id].defaults)
            .filter(|(field, default)| {
                default.is_none() && !field.weak && !set.contains(&field.name.as_str())
            })
            .map(|(field, _)| format!("`{}`", field.name))
            .collect();
        if !missing.is_empty() {
            self.report(
                Diagnostic::error(
                    "E0246",
                    format!("`init` does not set {}", missing.join(", ")),
                    span,
                )
                .with_help("set it at the top level of `init` (`self.field = value`) or give the field a default"),
            );
        }
    }

    /// Registers a struct's name; its fields come later, once every type name is known.
    fn declare_struct(&mut self, decl: &ast::TypeDecl, is_class: bool) -> Option<StructId> {
        let name = &decl.name.name;
        let word = if is_class { "class" } else { "struct" };
        if is_class && let Some(generic) = decl.generics.first() {
            self.unsupported("generic classes are", 5, generic.name.span);
            self.unsupported_names.insert(name.clone());
            return None;
        }
        if decl.is_extern
            && let Some(generic) = decl.generics.first()
        {
            self.report(Diagnostic::error(
                "E0343",
                "an `extern \"c\" struct` cannot be generic",
                generic.name.span,
            ));
            self.unsupported_names.insert(name.clone());
            return None;
        }
        if !decl.generics.is_empty() {
            self.declare_generic_type(
                &decl.name,
                &decl.generics,
                GenericType::Struct(decl.clone()),
            );
            return None;
        }
        let taken = if BUILTIN_TYPES.contains(&name.as_str()) {
            Some(format!("`{name}` is a built-in type"))
        } else if self.struct_ids.contains_key(name) {
            Some(format!("the {word} `{name}` is defined twice"))
        } else if self.enum_ids.contains_key(name) {
            Some(format!("`{name}` is already the name of an enum"))
        } else if self.name_is_generic_or_interface(name) {
            Some(format!(
                "`{name}` is already the name of a generic or an interface"
            ))
        } else {
            None
        };
        if let Some(message) = taken {
            self.report(
                Diagnostic::error("E0213", message, decl.name.span)
                    .with_help(format!("choose another name for this {word}")),
            );
            return None;
        }
        let id = self.structs.len();
        self.structs.push(StructDef {
            name: name.clone(),
            is_class,
            is_c: decl.is_extern,
            ..Default::default()
        });
        self.struct_info.push(StructInfo {
            span: decl.name.span,
            defaults: Vec::new(),
            methods: HashMap::new(),
        });
        self.struct_ids.insert(name.clone(), id);
        Some(id)
    }

    /// Registers an enum's name; its variants come later, once every type name is known.
    fn declare_enum(&mut self, decl: &ast::EnumDecl) -> Option<EnumId> {
        let name = &decl.name.name;
        if !decl.generics.is_empty() {
            self.declare_generic_type(&decl.name, &decl.generics, GenericType::Enum(decl.clone()));
            return None;
        }
        let taken = if BUILTIN_TYPES.contains(&name.as_str()) {
            Some(format!("`{name}` is a built-in type"))
        } else if self.enum_ids.contains_key(name) {
            Some(format!("the enum `{name}` is defined twice"))
        } else if self.struct_ids.contains_key(name) {
            Some(format!("`{name}` is already the name of a struct"))
        } else if self.name_is_generic_or_interface(name) {
            Some(format!(
                "`{name}` is already the name of a generic or an interface"
            ))
        } else {
            None
        };
        if let Some(message) = taken {
            self.report(
                Diagnostic::error("E0213", message, decl.name.span)
                    .with_help("choose another name for this enum"),
            );
            return None;
        }
        let id = self.enums.len();
        self.enums.push(EnumDef {
            name: name.clone(),
            variants: Vec::new(),
        });
        self.enum_info.push(EnumInfo {
            span: decl.name.span,
            defaults: Vec::new(),
            methods: HashMap::new(),
        });
        self.enum_ids.insert(name.clone(), id);
        Some(id)
    }

    fn enum_variants(&mut self, id: EnumId, decl: &ast::EnumDecl) {
        for variant in &decl.variants {
            if self.enums[id]
                .variants
                .iter()
                .any(|v| v.name == variant.name.name)
            {
                self.report(Diagnostic::error(
                    "E0207",
                    format!("the variant `{}` is declared twice", variant.name.name),
                    variant.name.span,
                ));
                continue;
            }
            let mut fields: Vec<FieldDef> = Vec::new();
            let mut defaults = Vec::new();
            for param in &variant.fields {
                let ty = self.resolve_type(&param.ty);
                if ty == Type::Void {
                    self.report(Diagnostic::error(
                        "E0202",
                        "a field cannot have the type `void`",
                        param.ty.span,
                    ));
                }
                if fields.iter().any(|f| f.name == param.name.name) {
                    self.report(Diagnostic::error(
                        "E0207",
                        format!("the field `{}` is declared twice", param.name.name),
                        param.name.span,
                    ));
                    continue;
                }
                let default = param.default.as_ref().and_then(|default| {
                    let value = self.expr(default);
                    let value = self.coerce(value, ty, "the default value");
                    self.const_value(&value)
                });
                fields.push(FieldDef {
                    name: param.name.name.clone(),
                    ty,
                    weak: false,
                });
                defaults.push(default);
            }
            self.enums[id].variants.push(VariantDef {
                name: variant.name.name.clone(),
                fields,
            });
            self.enum_info[id].defaults.push(defaults);
        }
    }

    fn struct_fields(&mut self, id: StructId, decl: &ast::TypeDecl) {
        let is_c = self.structs[id].is_c;
        if is_c && let Some(interface) = decl.implements.first() {
            self.report(Diagnostic::error(
                "E0343",
                "an `extern \"c\" struct` cannot implement an interface",
                interface.span,
            ));
        }
        for member in &decl.members {
            let ast::MemberKind::Field(field) = &member.kind else {
                if is_c {
                    self.report(
                        Diagnostic::error(
                            "E0343",
                            "an `extern \"c\" struct` has only fields",
                            member.span,
                        )
                        .with_help(
                            "a struct C defines has no methods: write a function that takes it",
                        ),
                    );
                }
                continue;
            };
            let ty = self.resolve_type(&field.ty);
            if is_c {
                if !self.is_c_field_type(ty) {
                    self.report(
                        Diagnostic::error(
                            "E0343",
                            format!(
                                "the field `{}` of an `extern \"c\" struct` is a `{}`, which C does not have",
                                field.name.name,
                                self.tn(ty)
                            ),
                            field.ty.span,
                        )
                        .with_help("use a C type (`c_int`, `c_double`, `*c_char`, ...), a pointer, or another `extern \"c\" struct`"),
                    );
                }
                if let Some(default) = &field.default {
                    self.report(Diagnostic::error(
                        "E0343",
                        "a field of an `extern \"c\" struct` has no default value",
                        default.span,
                    ));
                }
            }
            if field.is_weak {
                let optional_class =
                    matches!(ty, Type::Optional(o) if matches!(self.optionals[o], Type::Class(_)));
                if !self.structs[id].is_class {
                    self.report(
                        Diagnostic::error(
                            "E0248",
                            "only a class can have `weak` fields",
                            member.span,
                        )
                        .with_help("a struct holds its fields by value; `weak` is for references"),
                    );
                } else if !optional_class && ty != Type::Error {
                    self.report(
                        Diagnostic::error(
                            "E0248",
                            "a `weak` field must be an optional class: `weak parent: ?Node`",
                            field.ty.span,
                        )
                        .with_help(
                            "it becomes `none` when the object goes away, so it has to be optional",
                        ),
                    );
                }
            }
            if ty == Type::Void {
                self.report(Diagnostic::error(
                    "E0202",
                    "a field cannot have the type `void`",
                    field.ty.span,
                ));
            }
            if self.structs[id]
                .fields
                .iter()
                .any(|f| f.name == field.name.name)
            {
                self.report(Diagnostic::error(
                    "E0207",
                    format!("the field `{}` is declared twice", field.name.name),
                    field.name.span,
                ));
                continue;
            }
            let default = field
                .default
                .as_ref()
                .filter(|_| !is_c)
                .and_then(|default| {
                    let value = self.expr(default);
                    let value = self.coerce(value, ty, "the default value");
                    self.const_value(&value)
                });
            self.structs[id].fields.push(FieldDef {
                name: field.name.name.clone(),
                ty,
                weak: field.is_weak,
            });
            self.struct_info[id].defaults.push(default);
        }
    }

    /// Structs and enums hold their fields by value, so none can hold
    /// itself, even through others: its size would be infinite.
    fn check_cycles(&mut self) {
        // Nodes are structs (their id), then enums (their id plus the struct count).
        let count = self.structs.len();
        fn node_of(c: &Checker, count: usize, ty: Type) -> Option<usize> {
            match ty {
                Type::Struct(id) => Some(id),
                Type::Enum(id) => Some(count + id),
                // `?T` and `!T` hold their `T` inline.
                Type::Optional(id) => node_of(c, count, c.optionals[id]),
                Type::Result(id) => node_of(c, count, c.results[id]),
                _ => None,
            }
        }
        // The fields of a node: a name for messages and the node it holds, if any.
        let edges = |c: &Self, node: usize| -> Vec<(String, Option<usize>)> {
            if node < count {
                c.structs[node]
                    .fields
                    .iter()
                    .map(|f| (f.name.clone(), node_of(c, count, f.ty)))
                    .collect()
            } else {
                let def = &c.enums[node - count];
                def.variants
                    .iter()
                    .flat_map(|v| {
                        v.fields
                            .iter()
                            .map(|f| (format!("{}.{}", v.name, f.name), node_of(c, count, f.ty)))
                    })
                    .collect()
            }
        };
        // 0: not visited, 1: on the current path, 2: done.
        fn visit(
            c: &Checker,
            edges: &EdgesOf<'_>,
            node: usize,
            state: &mut [u8],
            path: &mut Vec<String>,
        ) -> Option<Vec<String>> {
            match state[node] {
                1 => return Some(path.clone()),
                2 => return None,
                _ => {}
            }
            state[node] = 1;
            for (name, inner) in edges(c, node) {
                if let Some(inner) = inner {
                    path.push(name);
                    if let Some(cycle) = visit(c, edges, inner, state, path) {
                        return Some(cycle);
                    }
                    path.pop();
                }
            }
            state[node] = 2;
            None
        }
        let mut state = vec![0u8; count + self.enums.len()];
        for node in 0..state.len() {
            if state[node] != 0 {
                continue;
            }
            let mut path = Vec::new();
            if let Some(cycle) = visit(self, &edges, node, &mut state, &mut path) {
                let (kind, name, span) = if node < count {
                    (
                        "struct",
                        &self.structs[node].name,
                        self.struct_info[node].span,
                    )
                } else {
                    let id = node - count;
                    ("enum", &self.enums[id].name, self.enum_info[id].span)
                };
                let through = cycle.join(".");
                let message = format!("the {kind} `{name}` contains itself, through `{through}`");
                self.report(Diagnostic::error("E0223", message, span).with_help(
                    "values hold their fields directly, so their size would be infinite; \
                         classes, which hold references, arrive in roadmap phase 5",
                ));
                // Break the cycle, so later stages can still work on the program.
                if node < count {
                    for field in &mut self.structs[node].fields {
                        if matches!(
                            field.ty,
                            Type::Struct(_) | Type::Enum(_) | Type::Optional(_) | Type::Result(_)
                        ) {
                            field.ty = Type::Error;
                        }
                    }
                } else {
                    for variant in &mut self.enums[node - count].variants {
                        for field in &mut variant.fields {
                            if matches!(
                                field.ty,
                                Type::Struct(_)
                                    | Type::Enum(_)
                                    | Type::Optional(_)
                                    | Type::Result(_)
                            ) {
                                field.ty = Type::Error;
                            }
                        }
                    }
                }
                state.iter_mut().for_each(|s| *s = 0);
            }
        }
    }

    /// Checks the attributes of a declaration and says whether it is `@test`.
    /// `@test` is the one attribute before phase 10.
    fn attributes(&mut self, attrs: &[ast::Attribute], target: AttrTarget) -> bool {
        let mut is_test = false;
        for attr in attrs {
            if attr.name.name != "test" {
                self.unsupported("attributes are", 10, attr.span);
                continue;
            }
            let problem = match target {
                _ if is_test => Some("`@test` is written twice"),
                AttrTarget::Function => None,
                AttrTarget::Generic => Some("a test cannot be generic"),
                AttrTarget::Method => Some("a method cannot be a test"),
                AttrTarget::Other => Some("only a function can be a test"),
            };
            if let Some(problem) = problem {
                self.report(
                    Diagnostic::error("E0257", problem, attr.span)
                        .with_help("a test is a top-level `@test fn name() { ... }`"),
                );
            } else if !attr.args.is_empty() {
                self.report(
                    Diagnostic::error("E0257", "`@test` takes no arguments", attr.span)
                        .with_help("the test's name is the function's name"),
                );
            } else {
                is_test = true;
            }
        }
        is_test
    }

    /// A `@test` function takes nothing and returns nothing or `!void`.
    fn declare_test(&mut self, id: usize, decl: &ast::FnDecl) {
        let sig = &self.functions[id];
        let ret = sig.ret;
        let fits = sig.params.is_empty() && (ret == Type::Void || self.is_void_result(ret));
        let problem = if decl.name.name == "main" {
            Some((
                "`main` cannot be a test",
                "write the test as a function of its own: `@test fn runs() { ... }`",
            ))
        } else if !fits {
            Some((
                "a test takes no parameters and returns nothing or `!void`",
                "write the values the test needs inside it: `@test fn adds() { assert_eq(add(1, 2), 3) }`",
            ))
        } else {
            None
        };
        match problem {
            Some((problem, help)) => {
                self.report(Diagnostic::error("E0257", problem, decl.name.span).with_help(help))
            }
            None => self.tests.push(hir::Test {
                name: decl.name.name.clone(),
                func: id,
            }),
        }
    }

    fn check_main(&mut self) -> Option<usize> {
        let Some(&id) = self.function_ids.get("main") else {
            if matches!(self.purpose, Purpose::Test | Purpose::Library)
                || (self.purpose == Purpose::Check && !self.export_names.is_empty())
            {
                return None;
            }
            let help = if !self.export_names.is_empty() {
                "execution starts at `fn main() { ... }`; this file exports functions to C: build it with `harpia build --lib`"
            } else if self.tests.is_empty() {
                "execution starts at `fn main() { ... }`"
            } else {
                "execution starts at `fn main() { ... }`; to run the `@test` functions, use `harpia test`"
            };
            self.report(
                Diagnostic::error(
                    "E0212",
                    "this program has no `main` function",
                    Span::new(0, 0),
                )
                .with_help(help),
            );
            return None;
        };
        let sig = &self.functions[id];
        let ret = sig.ret;
        let ok_ret = ret == Type::Void || self.is_void_result(ret);
        let sig = &self.functions[id];
        if !sig.params.is_empty() || !ok_ret {
            let span = sig.span;
            self.report(
                Diagnostic::error(
                    "E0212",
                    "`main` must take no parameters and return nothing (or `!void`)",
                    span,
                )
                .with_help("declare it as `fn main() { ... }` or `fn main() -> !void { ... }`"),
            );
            return None;
        }
        Some(id)
    }

    fn resolve_type(&mut self, ty: &ast::TypeExpr) -> Type {
        match &ty.kind {
            ast::TypeKind::Named { path, args } if path.len() == 1 && args.is_empty() => {
                if let Some(&ty) = self.type_env.get(&path[0].name) {
                    return ty;
                }
                match path[0].name.as_str() {
                    "int" | "i64" => Type::Int,
                    "float" | "f64" => Type::Float,
                    "bool" => Type::Bool,
                    "string" => Type::Str,
                    "Duration" => Type::Duration,
                    "c_void" => {
                        self.report(
                            Diagnostic::error("E0312", "`c_void` has no values", ty.span)
                                .with_help(
                                    "it is only the thing a pointer points to: write `*c_void`",
                                ),
                        );
                        Type::Error
                    }
                    name if CType::from_name(name).is_some() => {
                        Type::C(CType::from_name(name).unwrap())
                    }
                    "void" => Type::Void,
                    "Error" => Type::Failure,
                    name @ ("map" | "set") => {
                        let help = if name == "map" {
                            "map[string, int]"
                        } else {
                            "set[int]"
                        };
                        self.report(
                            Diagnostic::error(
                                "E0235",
                                format!("`{name}` needs type arguments"),
                                ty.span,
                            )
                            .with_help(format!("write `{help}`")),
                        );
                        Type::Error
                    }
                    name @ ("i8" | "i16" | "i32" | "u8" | "u16" | "u32" | "u64" | "usize"
                    | "uint" | "byte" | "f32" | "char") => {
                        self.unsupported(&format!("the type `{name}` is"), 4, ty.span);
                        Type::Error
                    }
                    name if self.unsupported_names.contains(name) => Type::Error,
                    name if self.struct_ids.contains_key(name) => {
                        self.struct_type(self.struct_ids[name])
                    }
                    name if self.enum_ids.contains_key(name) => Type::Enum(self.enum_ids[name]),
                    "Secret" if !self.generic_types.contains_key("Secret") => {
                        self.report(
                            Diagnostic::error("E0235", "`Secret` needs a type argument", ty.span)
                                .with_help("write `Secret[string]`"),
                        );
                        Type::Error
                    }
                    name if self.generic_types.contains_key(name) => {
                        let needs = self.generic_params_of(name).join(", ");
                        self.report(
                            Diagnostic::error(
                                "E0235",
                                format!("`{name}` needs type arguments"),
                                ty.span,
                            )
                            .with_help(format!(
                                "write `{name}[{needs}]` with the types it should hold"
                            )),
                        );
                        Type::Error
                    }
                    name if self.interface_ids.contains_key(name) => {
                        Type::Interface(self.interface_ids[name])
                    }
                    name => {
                        let mut diagnostic =
                            Diagnostic::error("E0204", format!("unknown type `{name}`"), ty.span);
                        let mut known: Vec<&str> =
                            vec!["int", "float", "bool", "string", "void", "Error"];
                        known.extend(self.struct_ids.keys().map(String::as_str));
                        known.extend(self.enum_ids.keys().map(String::as_str));
                        if let Some(similar) = closest(name, known.into_iter()) {
                            diagnostic = diagnostic.with_help(format!("did you mean `{similar}`?"));
                        }
                        self.report(diagnostic);
                        Type::Error
                    }
                }
            }
            ast::TypeKind::Named { path, args } if path.len() == 1 && !args.is_empty() => {
                let name = path[0].name.clone();
                let types: Vec<Type> = args.iter().map(|a| self.resolve_type(a)).collect();
                if types.contains(&Type::Error) {
                    return Type::Error;
                }
                if matches!(name.as_str(), "map" | "set")
                    && self.lookup_type_shadow(&name).is_none()
                {
                    let wanted = if name == "map" { 2 } else { 1 };
                    if types.len() != wanted {
                        let plural = if wanted == 1 { "" } else { "s" };
                        self.report(Diagnostic::error(
                            "E0235",
                            format!(
                                "`{name}` takes {wanted} type argument{plural}, but {} were given",
                                types.len()
                            ),
                            ty.span,
                        ));
                        return Type::Error;
                    }
                    if !self.check_key(types[0], args[0].span) {
                        return Type::Error;
                    }
                    if name == "set" {
                        return self.set_of(types[0]);
                    }
                    if types[1] == Type::Void {
                        self.report(Diagnostic::error(
                            "E0202",
                            "a map cannot hold `void`",
                            args[1].span,
                        ));
                        return Type::Error;
                    }
                    return self.map_of(types[0], types[1]);
                }
                if name == "Secret"
                    && self.lookup_type_shadow(&name).is_none()
                    && !self.struct_ids.contains_key(&name)
                    && !self.enum_ids.contains_key(&name)
                    && !self.generic_types.contains_key(&name)
                {
                    if types.len() != 1 {
                        self.report(Diagnostic::error(
                            "E0235",
                            format!(
                                "`Secret` takes 1 type argument, but {} were given",
                                types.len()
                            ),
                            ty.span,
                        ));
                        return Type::Error;
                    }
                    if types[0] != Type::Str {
                        self.report(
                            Diagnostic::error(
                                "E0322",
                                format!(
                                    "`Secret[{}]` is not supported: a secret holds a `string`",
                                    self.tn(types[0])
                                ),
                                args[0].span,
                            )
                            .with_help(
                                "write `Secret[string]`; convert the value with `string(x)` first",
                            ),
                        );
                        return Type::Error;
                    }
                    return Type::Secret;
                }
                if self.generic_types.contains_key(&name) {
                    return self.instantiate_type(&name, types, ty.span);
                }
                let known = self.struct_ids.contains_key(&name)
                    || self.enum_ids.contains_key(&name)
                    || matches!(name.as_str(), "int" | "float" | "bool" | "string" | "void");
                if known {
                    self.report(
                        Diagnostic::error("E0235", format!("`{name}` is not generic"), ty.span)
                            .with_help("remove the type arguments"),
                    );
                } else {
                    self.report(Diagnostic::error(
                        "E0204",
                        format!("unknown type `{name}`"),
                        ty.span,
                    ));
                }
                Type::Error
            }
            ast::TypeKind::Named { args, .. } if !args.is_empty() => {
                self.unsupported("module paths in types are", 6, ty.span);
                Type::Error
            }
            ast::TypeKind::Named { .. } => {
                self.unsupported("module paths in types are", 6, ty.span);
                Type::Error
            }
            ast::TypeKind::Optional(inner) => {
                let inner = self.resolve_type(inner);
                match inner {
                    Type::Error => Type::Error,
                    Type::Void => {
                        self.report(
                            Diagnostic::error("E0202", "`void` cannot be optional", ty.span)
                                .with_help("a function that returns nothing has no `?void`; use `!void` if it can fail"),
                        );
                        Type::Error
                    }
                    inner => self.optional_of(inner),
                }
            }
            ast::TypeKind::Fallible(inner) => {
                let ok = self.resolve_type(inner);
                match ok {
                    Type::Error => Type::Error,
                    Type::Result(_) => {
                        self.report(Diagnostic::error(
                            "E0202",
                            "`!` cannot be applied to a type that already is `!T`",
                            ty.span,
                        ));
                        Type::Error
                    }
                    ok => self.result_of(ok),
                }
            }
            ast::TypeKind::List(inner) => {
                let elem = self.resolve_type(inner);
                match elem {
                    Type::Error => Type::Error,
                    Type::Void => {
                        self.report(Diagnostic::error(
                            "E0202",
                            "a list cannot hold `void`",
                            ty.span,
                        ));
                        Type::Error
                    }
                    elem => self.list_of(elem),
                }
            }
            ast::TypeKind::Array { .. } => {
                self.unsupported("fixed-size arrays are", 5, ty.span);
                Type::Error
            }
            ast::TypeKind::Tuple(items) => {
                let elems: Vec<Type> = items.iter().map(|t| self.resolve_type(t)).collect();
                if elems.contains(&Type::Error) {
                    return Type::Error;
                }
                if !(2..=4).contains(&elems.len()) {
                    self.report(
                        Diagnostic::error("E0344", "a tuple has two to four elements", ty.span)
                            .with_help("for more, or for names, declare a `struct`"),
                    );
                    return Type::Error;
                }
                if let Some(bad) = elems.iter().position(|t| !t.has_value()) {
                    self.report(Diagnostic::error(
                        "E0202",
                        format!("a tuple cannot hold `{}`", self.tn(elems[bad])),
                        items[bad].span,
                    ));
                    return Type::Error;
                }
                self.tuple_of(elems)
            }
            ast::TypeKind::Fn { params, ret } => {
                let params: Vec<Type> = params.iter().map(|p| self.resolve_type(p)).collect();
                let ret = match ret {
                    Some(ret) => self.resolve_type(ret),
                    None => Type::Void,
                };
                if params.contains(&Type::Error) || ret == Type::Error {
                    return Type::Error;
                }
                self.fn_of(params, ret)
            }
            ast::TypeKind::Pointer(inner) => {
                // `*c_void` is the only place `c_void` can be written.
                let pointee = match &inner.kind {
                    ast::TypeKind::Named { path, args }
                        if path.len() == 1 && args.is_empty() && path[0].name == "c_void" =>
                    {
                        Some(CType::Void)
                    }
                    _ => match self.resolve_type(inner) {
                        Type::C(c) => Some(c),
                        Type::Struct(id) if self.structs[id].is_c => return Type::CStructPtr(id),
                        Type::Error => return Type::Error,
                        _ => None,
                    },
                };
                match pointee {
                    Some(c) => Type::CPtr(c),
                    None => {
                        self.report(
                            Diagnostic::error(
                                "E0312",
                                "a pointer can only point to a C type or an `extern \"c\" struct`",
                                inner.span,
                            )
                            .with_help(
                                "write `*c_char`, `*c_int`, `*c_double`, `*Name` for an `extern \"c\" struct`, or `*c_void` for any pointer",
                            ),
                        );
                        Type::Error
                    }
                }
            }
        }
    }

    fn declare_fn(&mut self, decl: &ast::FnDecl, receiver: Option<Receiver>) -> Option<usize> {
        self.declare_fn_as(decl, receiver, None)
    }

    /// Declares a function; `instance_name` names an instance of a generic, which
    /// no name clash can concern.
    fn declare_fn_as(
        &mut self,
        decl: &ast::FnDecl,
        receiver: Option<Receiver>,
        instance_name: Option<&str>,
    ) -> Option<usize> {
        let name = &instance_name.map_or_else(|| decl.name.name.clone(), str::to_string);
        let taken = match receiver {
            Some(Receiver {
                owner: Type::Struct(owner) | Type::Class(owner),
                ..
            }) => {
                let def = &self.structs[owner];
                if def.fields.iter().any(|f| &f.name == name) {
                    Some(format!("`{}` already has a field named `{name}`", def.name))
                } else if self.struct_info[owner].methods.contains_key(name) {
                    Some(format!("the method `{}.{name}` is defined twice", def.name))
                } else {
                    None
                }
            }
            Some(Receiver {
                owner: Type::Enum(owner),
                ..
            }) => {
                let def = &self.enums[owner];
                if def.variants.iter().any(|v| &v.name == name) {
                    Some(format!(
                        "`{}` already has a variant named `{name}`",
                        def.name
                    ))
                } else if self.enum_info[owner].methods.contains_key(name) {
                    Some(format!("the method `{}.{name}` is defined twice", def.name))
                } else {
                    None
                }
            }
            Some(_) => unreachable!("methods belong to structs and enums"),
            None if BUILTINS.contains(&name.as_str()) => {
                Some(format!("`{name}` is a built-in function"))
            }
            None if self.struct_ids.contains_key(name) => {
                Some(format!("`{name}` is already the name of a struct"))
            }
            None if self.enum_ids.contains_key(name) => {
                Some(format!("`{name}` is already the name of an enum"))
            }
            None if self.function_ids.contains_key(name) => {
                Some(format!("the function `{name}` is defined twice"))
            }
            None if instance_name.is_none() && self.name_is_generic_or_interface(name) => Some(
                format!("`{name}` is already the name of a generic or an interface"),
            ),
            None => None,
        };
        if instance_name.is_none()
            && let Some(message) = taken
        {
            let what = if receiver.is_some() {
                "method"
            } else {
                "function"
            };
            self.report(
                Diagnostic::error("E0213", message, decl.name.span)
                    .with_help(format!("choose another name for this {what}")),
            );
            return None;
        }
        let mut params: Vec<ParamSig> = Vec::new();
        for param in &decl.params {
            let ty = self.resolve_type(&param.ty);
            if ty == Type::Void {
                self.report(Diagnostic::error(
                    "E0202",
                    "a parameter cannot have the type `void`",
                    param.ty.span,
                ));
            }
            if params.iter().any(|p| p.name == param.name.name) {
                self.report(Diagnostic::error(
                    "E0207",
                    format!("the parameter `{}` is declared twice", param.name.name),
                    param.name.span,
                ));
            }
            let default = param.default.as_ref().and_then(|default| {
                let value = self.expr(default);
                let value = self.coerce(value, ty, "the default value");
                self.const_value(&value)
            });
            params.push(ParamSig {
                name: param.name.name.clone(),
                ty,
                default,
            });
        }
        let ret = match &decl.ret {
            Some(ty) => self.resolve_type(ty),
            None => Type::Void,
        };

        let full_name = match receiver {
            Some(r) => format!("{}.{name}", self.tn(r.owner)),
            None => name.clone(),
        };
        let id = self.functions.len();
        self.functions.push(Signature {
            name: full_name,
            span: decl.name.span,
            receiver,
            params,
            ret,
        });
        match receiver {
            Some(Receiver {
                owner: Type::Struct(owner) | Type::Class(owner),
                ..
            }) => {
                self.struct_info[owner].methods.insert(name.clone(), id);
            }
            Some(Receiver {
                owner: Type::Enum(owner),
                ..
            }) => {
                self.enum_info[owner].methods.insert(name.clone(), id);
            }
            Some(_) => unreachable!("methods belong to structs and enums"),
            None => {
                self.function_ids.insert(name.clone(), id);
            }
        }
        Some(id)
    }

    /// `extern "c" fn name(...) -> T`: a C function the program calls. It is a function with no body; the
    /// types it can have are the ones C has.
    /// What can be a parameter or a result of a C function: C types, pointers and the structs C defines.
    fn crosses_to_c(&self, ty: Type) -> bool {
        match ty {
            Type::C(_) | Type::CPtr(_) | Type::CStructPtr(_) | Type::Error => true,
            Type::Struct(id) => self.structs[id].is_c,
            _ => false,
        }
    }

    /// What a field of an `extern "c" struct` can hold.
    fn is_c_field_type(&self, ty: Type) -> bool {
        match ty {
            Type::C(c) => c != CType::Void,
            Type::CPtr(_) | Type::CStructPtr(_) | Type::Error => true,
            Type::Struct(id) => self.structs[id].is_c,
            _ => false,
        }
    }

    fn declare_extern(&mut self, abi: &str, decl: &ast::FnDecl) {
        if abi != "c" {
            self.report(
                Diagnostic::error(
                    "E0311",
                    format!("the ABI \"{abi}\" is not supported"),
                    decl.name.span,
                )
                .with_help("write `extern \"c\" fn ...`: C is the only ABI"),
            );
            return;
        }
        if !decl.generics.is_empty() {
            self.report(Diagnostic::error(
                "E0311",
                "an `extern` function cannot be generic",
                decl.generics[0].name.span,
            ));
            return;
        }
        let Some(id) = self.declare_fn(decl, None) else {
            return;
        };
        // What crosses to C: C types and pointers. A `string` is lent as a `*c_char`, not passed as it is.
        let export = decl.body.is_some();
        let sig = self.functions[id].clone();
        for (written, param) in decl.params.iter().zip(&sig.params) {
            if !self.crosses_to_c(param.ty) {
                // A function type is a callback C can call, when it takes and gives only C types.
                if !export && self.is_c_callback_type(param.ty) {
                    continue;
                }
                self.report(self.crossing_error(param.ty, written.ty.span, export));
            }
        }
        if let Some(ret) = &decl.ret
            && !self.crosses_to_c(sig.ret)
        {
            self.report(self.crossing_error(sig.ret, ret.span, export));
        }
        // The name C knows: the last part of `api.cfn` for a module.
        let c_name = decl.name.name.rsplit('.').next().unwrap_or(&decl.name.name);
        if export {
            // The names of the library are the names of its functions in C: each one, once.
            if RESERVED_EXPORTS.contains(&c_name)
                || self.export_names.values().any(|taken| taken == c_name)
            {
                self.report(
                    Diagnostic::error(
                        "E0313",
                        format!("the name `{c_name}` is already exported to C"),
                        decl.name.span,
                    )
                    .with_help(
                        "C has one namespace: give each exported function a name of its own",
                    ),
                );
            }
            self.export_names.insert(id, c_name.to_string());
        } else {
            self.extern_names.insert(id, c_name.to_string());
        }
        self.pending.push(Pending {
            id,
            decl: decl.clone(),
            env: HashMap::new(),
        });
    }

    fn crossing_error(&self, ty: Type, span: Span, export: bool) -> Diagnostic {
        let help = match ty {
            Type::Str if export => {
                "write `*c_char`: read it with `c_string(p)` in `unsafe`, and return text with `c_new_string(s)`, which C frees with `harpia_free`"
            }
            Type::Str => {
                "write `*c_char`: a `string` passed for it is lent to C for the call, and `c_string(p)` turns a `*c_char` back into a `string`"
            }
            Type::Int => {
                "C has several integers: write `c_int`, `c_long`, `c_size`, ... as the C function declares it"
            }
            Type::Float => "write `c_double` or `c_float`, as the C function declares it",
            Type::Fn(_) if export => {
                "a function that C gives to the library is not supported yet; only a function Harpia gives to C is"
            }
            Type::Fn(_) => "a callback takes and gives only C types: `fn(c_int, *c_char) -> c_int`",
            _ => {
                "use the C types: `c_int`, `c_char`, `c_double`, ..., pointers `*c_char`, `*c_void`, ..., or an `extern \"c\" struct`"
            }
        };
        Diagnostic::error(
            "E0312",
            format!(
                "`{}` cannot be passed to or returned from C as it is",
                self.tn(ty)
            ),
            span,
        )
        .with_help(help)
    }

    fn global_const(&mut self, decl: &ast::LetDecl) {
        let ast::PatternKind::Name(name) = &decl.pattern.kind else {
            self.unsupported("destructuring is", 4, decl.pattern.span);
            return;
        };
        let mut value = self.expr(&decl.value);
        if let Some(ty) = &decl.ty {
            let ty = self.resolve_type(ty);
            value = self.coerce(value, ty, "the value");
        }
        let Some(literal) = self.const_value(&value) else {
            return;
        };
        if self.consts.contains_key(name) {
            self.report(Diagnostic::error(
                "E0207",
                format!("the constant `{name}` is defined twice"),
                decl.pattern.span,
            ));
            return;
        }
        self.consts.insert(name.clone(), literal);
    }

    // -----------------------------------------------------------------------
    // Functions and statements
    // -----------------------------------------------------------------------

    fn new_local(&mut self, name: &str, ty: Type, mutable: bool) -> LocalId {
        let id = self.locals.len();
        self.locals.push(Local {
            name: name.to_string(),
            ty,
            mutable,
        });
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name.to_string(), Binding::Local(id));
        id
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
        self.scope_marks.push(self.decls.len());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        if let Some(mark) = self.scope_marks.pop() {
            let end = self.max_end;
            for decl in &mut self.decls[mark..] {
                // A scope inside this one has already said where it ends.
                decl.scope_end = decl.scope_end.min(end);
            }
        }
    }

    /// Records that `name` after a dot belongs to the type `ty`, if the program declares it.
    fn access(&mut self, name: &ast::Ident, ty: Type) {
        let owner = match ty {
            Type::Struct(id) | Type::Class(id) => self.structs[id].name.clone(),
            Type::Enum(id) => self.enums[id].name.clone(),
            Type::Interface(id) => self.interface_names[id].clone(),
            _ => return,
        };
        let owner = owner.split('[').next().unwrap_or(&owner).to_string();
        self.accesses.push(Access {
            span: name.span,
            owner,
        });
    }

    /// Declares a variable the user wrote at `span`, and remembers it for the language server.
    fn declare_at(
        &mut self,
        name: &str,
        ty: Type,
        mutable: bool,
        kind: &str,
        span: Span,
    ) -> LocalId {
        let local = self.new_local(name, ty, mutable);
        if kind != "param" {
            self.tracked.push((local, name.to_string(), span));
        }
        let detail = format!("{kind} {name}: {}", self.tn(ty));
        self.symbols.push(Symbol {
            span,
            def: span,
            detail: detail.clone(),
        });
        self.decls.push(Declaration {
            name: name.to_string(),
            def: span,
            detail: detail.clone(),
            scope_end: usize::MAX,
        });
        self.local_defs.insert(local, (span, detail));
        local
    }

    /// Exchanges the state of the function being checked with `ctx`.
    fn swap_ctx(&mut self, ctx: &mut Ctx) {
        std::mem::swap(&mut self.locals, &mut ctx.locals);
        std::mem::swap(&mut self.scopes, &mut ctx.scopes);
        std::mem::swap(&mut self.ret, &mut ctx.ret);
        std::mem::swap(&mut self.param_count, &mut ctx.param_count);
        std::mem::swap(&mut self.loops, &mut ctx.loops);
        std::mem::swap(&mut self.defer_depth, &mut ctx.defer_depth);
        std::mem::swap(&mut self.unsafe_depth, &mut ctx.unsafe_depth);
        std::mem::swap(&mut self.recurs, &mut ctx.recurs);
        std::mem::swap(&mut self.for_vars, &mut ctx.for_vars);
        std::mem::swap(&mut self.tracked, &mut ctx.tracked);
        std::mem::swap(&mut self.read, &mut ctx.read);
        std::mem::swap(&mut self.self_local, &mut ctx.self_local);
        std::mem::swap(&mut self.local_defs, &mut ctx.local_defs);
        std::mem::swap(&mut self.captures, &mut ctx.captures);
        std::mem::swap(&mut self.infer_ret, &mut ctx.infer_ret);
    }

    /// Reports the variables of the function or lambda just checked that nothing reads. `errors_before` is how many
    /// diagnostics there were when it started: with a mistake in it, a read may have been missed, so nothing is said.
    fn report_unused(&mut self, errors_before: usize) {
        let tracked = std::mem::take(&mut self.tracked);
        if self.diagnostics.len() != errors_before {
            return;
        }
        for (local, name, span) in tracked {
            if self.read.contains(&local) || !self.unused_reported.insert((span.start, span.end)) {
                continue;
            }
            self.report(
                Diagnostic::error("E0333", format!("`{name}` is never used"), span)
                    .with_help("read it, remove it, or ignore the value on purpose: `let _ = ...`, `for _ in ...`, `_` in a pattern"),
            );
        }
    }

    /// The local of the function being checked that holds `name` (`self` too): a variable of its own, or, in a
    /// lambda, a copy of one of a function around it, made now and kept for the rest of the lambda.
    fn capture(&mut self, name: &str) -> Option<LocalId> {
        if name == "self" {
            if let Some(local) = self.self_local {
                return Some(local);
            }
        } else if let Some(Binding::Local(local)) =
            self.scopes.iter().rev().find_map(|s| s.get(name)).cloned()
        {
            self.read.insert(local);
            return Some(local);
        }
        let mut parent = self.frames.pop()?;
        self.swap_ctx(&mut parent);
        let outer = self.capture(name);
        self.swap_ctx(&mut parent);
        self.frames.push(parent);
        let outer = outer?;
        let ty = self.frames.last().unwrap().locals[outer].ty;
        let own = self.locals.len();
        self.locals.push(Local {
            name: name.to_string(),
            ty,
            mutable: false,
        });
        if name == "self" {
            self.self_local = Some(own);
        } else {
            self.scopes[0].insert(name.to_string(), Binding::Local(own));
        }
        self.captures.push((outer, own));
        Some(own)
    }

    /// Whether `local` is a copy of a variable of a function around the lambda being checked.
    fn is_captured(&self, local: LocalId) -> bool {
        self.captures.iter().any(|&(_, own)| own == local)
    }

    /// `expr`, knowing the type its place wants: a lambda takes its parameter types from it.
    fn expr_expecting(&mut self, expr: &ast::Expr, expected: Option<Type>) -> Expr {
        match &expr.kind {
            ast::ExprKind::Lambda { params, body } => {
                self.lambda(params, body, expected, expr.span)
            }
            ast::ExprKind::Map(entries) => match expected {
                Some(Type::Map(id)) => {
                    let value = self.maps[id].1;
                    self.map_literal(entries, expr.span, Some(value))
                }
                _ => self.expr(expr),
            },
            ast::ExprKind::Tuple(items) => {
                let elems = match expected {
                    Some(Type::Struct(id)) if self.structs[id].is_tuple => {
                        Some(self.structs[id].fields.iter().map(|f| f.ty).collect())
                    }
                    _ => None,
                };
                self.tuple_expr(items, expr.span, elems)
            }
            // `[x => x + 1, double]` for a `[]fn(int) -> int`.
            ast::ExprKind::List(items) => match expected {
                Some(Type::List(id)) => {
                    let elem = self.lists[id];
                    self.list_literal(items, expr.span, Some(elem))
                }
                _ => self.expr(expr),
            },
            _ => self.expr(expr),
        }
    }

    /// `x => x + 1`, `(a: int, b) => { ... }`: a function with no name, closed over the variables it uses.
    fn lambda(
        &mut self,
        params: &[ast::LambdaParam],
        body: &ast::Expr,
        expected: Option<Type>,
        span: Span,
    ) -> Expr {
        // `?fn(int) -> int`: the lambda is for the function inside.
        let expected = match expected {
            Some(Type::Optional(id)) => Some(self.optionals[id]),
            other => other,
        };
        let wanted = match expected {
            Some(Type::Fn(id)) => Some(self.fn_types[id].clone()),
            _ => None,
        };
        if let Some(sig) = &wanted
            && sig.params.len() != params.len()
        {
            let plural = |n: usize| if n == 1 { "" } else { "s" };
            self.report(Diagnostic::error(
                "E0331",
                format!(
                    "this lambda takes {} parameter{}, but `{}` takes {}",
                    params.len(),
                    plural(params.len()),
                    self.tn(expected.unwrap_or(Type::Error)),
                    sig.params.len()
                ),
                span,
            ));
            return error_expr(span);
        }
        let mut types = Vec::with_capacity(params.len());
        let mut known = true;
        for (i, param) in params.iter().enumerate() {
            let written = param.ty.as_ref().map(|t| self.resolve_type(t));
            let from_place = wanted.as_ref().map(|s| s.params[i]);
            let ty = match (written, from_place) {
                (Some(w), Some(p)) if w != p && w != Type::Error && p != Type::Error => {
                    self.report(Diagnostic::error(
                        "E0202",
                        format!(
                            "the parameter `{}` is `{}`, but `{}` takes a `{}` there",
                            param.name.name,
                            self.tn(w),
                            self.tn(expected.unwrap_or(Type::Error)),
                            self.tn(p)
                        ),
                        param.name.span,
                    ));
                    known = false;
                    w
                }
                (Some(w), _) => w,
                (None, Some(p)) => p,
                (None, None) => {
                    self.report(
                        Diagnostic::error(
                            "E0330",
                            format!("cannot tell the type of the parameter `{}`", param.name.name),
                            param.name.span,
                        )
                        .with_help(format!(
                            "write it, `({}: int) => ...`, or give the lambda a place with a function type: `let f: fn(int) -> int = ...`",
                            param.name.name
                        )),
                    );
                    known = false;
                    Type::Error
                }
            };
            types.push(ty);
        }
        if !known || types.contains(&Type::Error) {
            return error_expr(span);
        }
        let known_ret = wanted.as_ref().map(|s| s.ret);

        // The lambda is a function of the program; its id is taken now, its body checked in a context of its own.
        let id = self.functions.len();
        self.lambda_count += 1;
        let name = format!(
            "{}.lambda{}",
            self.functions[self.current_fn].name, self.lambda_count
        );
        self.functions.push(Signature {
            name: name.clone(),
            span,
            receiver: None,
            params: params
                .iter()
                .zip(&types)
                .map(|(p, &ty)| ParamSig {
                    name: p.name.name.clone(),
                    ty,
                    default: None,
                })
                .collect(),
            ret: known_ret.unwrap_or(Type::Error),
        });
        let errors_before = self.diagnostics.len();
        let mut parent = Ctx::default();
        self.swap_ctx(&mut parent);
        self.frames.push(parent);
        self.scopes = vec![HashMap::new()];
        self.ret = known_ret.unwrap_or(Type::Error);
        self.infer_ret = known_ret.is_none();
        self.param_count = params.len();
        let param_ids: Vec<LocalId> = params
            .iter()
            .zip(&types)
            .map(|(p, &ty)| self.declare_at(&p.name.name, ty, false, "param", p.name.span))
            .collect();

        // `b => c => a + b + c`: the lambda that is the body takes its parameter types from the result type.
        let value = match &body.kind {
            ast::ExprKind::Lambda { .. } | ast::ExprKind::List(_) => {
                self.expr_expecting(body, known_ret)
            }
            _ => self.expr_as(body, known_ret != Some(Type::Void)),
        };
        let ret = match known_ret {
            Some(ret) => ret,
            None if self.ret != Type::Error => self.ret,
            None if matches!(value.ty, Type::Never) => Type::Void,
            None => value.ty,
        };
        let stmt = if matches!(value.ty, Type::Never | Type::Error) || ret == Type::Void {
            Stmt::Expr(value)
        } else {
            let value = self.coerce(value, ret, "the return value");
            Stmt::Return(Some(value))
        };

        self.report_unused(errors_before);
        let mut lambda = self
            .frames
            .pop()
            .expect("the context of the enclosing function");
        self.swap_ctx(&mut lambda);
        let captures: Vec<Expr> = lambda
            .captures
            .iter()
            .map(|&(outer, own)| Expr {
                kind: ExprKind::Local(outer),
                ty: lambda.locals[own].ty,
                span,
            })
            .collect();
        let captured: Vec<LocalId> = lambda.captures.iter().map(|&(_, own)| own).collect();
        self.functions[id].ret = ret;
        self.lifted.insert(
            id,
            Function {
                name,
                receiver: None,
                params: param_ids,
                ret,
                locals: lambda.locals,
                body: Block {
                    stmts: vec![stmt],
                    value: None,
                },
                dispatch: None,
                uses_recur: false,
                c_name: None,
                export: false,
                captured: Some(captured),
            },
        );
        let ty = self.fn_of(types, ret);
        Expr {
            kind: ExprKind::Lambda { func: id, captures },
            ty,
            span,
        }
    }

    /// A function used as a value, `apply(double, 3)`: a lambda that calls it, made once for each function.
    fn function_value(&mut self, name: &str, span: Span) -> Expr {
        let func = self.function_ids[name];
        let sig = self.functions[func].clone();
        if sig.receiver.is_some() || self.extern_names.contains_key(&func) {
            let what = if sig.receiver.is_some() {
                "a method"
            } else {
                "a C function"
            };
            self.report(
                Diagnostic::error("E0209", format!("`{name}` is {what}, not a value"), span)
                    .with_help("write a lambda that calls it: `x => ...`"),
            );
            return error_expr(span);
        }
        let types: Vec<Type> = sig.params.iter().map(|p| p.ty).collect();
        let id = match self.fn_values.get(&func) {
            Some(&id) => id,
            None => {
                let id = self.functions.len();
                self.functions.push(Signature {
                    name: format!("{}.value", sig.name),
                    span: sig.span,
                    receiver: None,
                    params: sig.params.clone(),
                    ret: sig.ret,
                });
                let locals: Vec<Local> = sig
                    .params
                    .iter()
                    .map(|p| Local {
                        name: p.name.clone(),
                        ty: p.ty,
                        mutable: false,
                    })
                    .collect();
                let args: Vec<Expr> = locals
                    .iter()
                    .enumerate()
                    .map(|(i, l)| Expr {
                        kind: ExprKind::Local(i),
                        ty: l.ty,
                        span: sig.span,
                    })
                    .collect();
                let call = Expr {
                    kind: ExprKind::Call {
                        func,
                        order: (0..args.len()).collect(),
                        args,
                    },
                    ty: sig.ret,
                    span: sig.span,
                };
                let stmt = if sig.ret == Type::Void {
                    Stmt::Expr(call)
                } else {
                    Stmt::Return(Some(call))
                };
                self.lifted.insert(
                    id,
                    Function {
                        name: format!("{}.value", sig.name),
                        receiver: None,
                        params: (0..locals.len()).collect(),
                        ret: sig.ret,
                        locals,
                        body: Block {
                            stmts: vec![stmt],
                            value: None,
                        },
                        dispatch: None,
                        uses_recur: false,
                        c_name: None,
                        export: false,
                        captured: Some(Vec::new()),
                    },
                );
                self.fn_values.insert(func, id);
                id
            }
        };
        let ty = self.fn_of(types, sig.ret);
        Expr {
            kind: ExprKind::Lambda {
                func: id,
                captures: Vec::new(),
            },
            ty,
            span,
        }
    }

    /// `f(a, b)` where `f` is a value of a function type.
    fn call_value(&mut self, callee: Expr, args: &[ast::Arg], span: Span) -> Expr {
        let Type::Fn(id) = callee.ty else {
            if callee.ty != Type::Error {
                self.report(
                    Diagnostic::error(
                        "E0209",
                        format!("this cannot be called: it is a `{}`", self.tn(callee.ty)),
                        callee.span,
                    )
                    .with_help(
                        "only functions, lambdas and values of a function type can be called",
                    ),
                );
            }
            for arg in args {
                self.expr(&arg.value);
            }
            return error_expr(span);
        };
        let sig = self.fn_types[id].clone();
        let mut values = Vec::with_capacity(args.len());
        let mut ok = true;
        for (i, arg) in args.iter().enumerate() {
            if let Some(name) = &arg.name {
                self.report(
                    Diagnostic::error(
                        "E0215",
                        format!(
                            "a function value takes its arguments by position, not `{}:`",
                            name.name
                        ),
                        name.span,
                    )
                    .with_help("the names of the parameters are not part of a function type"),
                );
                ok = false;
            }
            let hint = sig.params.get(i).copied();
            let value = self.expr_expecting(&arg.value, hint);
            match sig.params.get(i) {
                Some(&param) if self.expect_value(&value) => {
                    values.push(self.coerce(value, param, &format!("argument {}", i + 1)));
                }
                Some(_) => values.push(value),
                None => {}
            }
        }
        if args.len() != sig.params.len() {
            let plural = if sig.params.len() == 1 { "" } else { "s" };
            self.report(Diagnostic::error(
                "E0205",
                format!(
                    "`{}` takes {} argument{plural}, but {} were given",
                    self.tn(callee.ty),
                    sig.params.len(),
                    args.len()
                ),
                span,
            ));
            return error_expr(span);
        }
        if !ok {
            return error_expr(span);
        }
        Expr {
            kind: ExprKind::CallValue {
                callee: Box::new(callee),
                args: values,
            },
            ty: sig.ret,
            span,
        }
    }

    fn lookup(&self, name: &str) -> Option<Binding> {
        for scope in self.scopes.iter().rev() {
            if let Some(binding) = scope.get(name) {
                return Some(binding.clone());
            }
        }
        // A variable of a function around a lambda.
        for frame in self.frames.iter().rev() {
            for scope in frame.scopes.iter().rev() {
                match scope.get(name) {
                    Some(Binding::Const(literal)) => return Some(Binding::Const(literal.clone())),
                    Some(_) => return Some(Binding::Outer),
                    None => {}
                }
            }
        }
        self.consts
            .get(name)
            .map(|literal| Binding::Const(literal.clone()))
    }

    fn visible_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.scopes.iter().flat_map(|s| s.keys().cloned()).collect();
        names.extend(self.consts.keys().cloned());
        names
    }

    fn check_fn(&mut self, id: usize, decl: &ast::FnDecl, env: HashMap<String, Type>) -> Function {
        self.type_env = env;
        let errors_before = self.diagnostics.len();
        self.tracked.clear();
        self.read.clear();
        let sig = self.functions[id].clone();
        self.locals = Vec::new();
        self.local_defs.clear();
        self.max_end = decl.span.start;
        self.scopes = vec![HashMap::new()];
        self.ret = sig.ret;
        self.param_count = sig.params.len() + usize::from(sig.receiver.is_some());
        self.loops = Vec::new();
        self.defer_depth = 0;
        self.unsafe_depth = 0;
        self.for_vars.clear();
        self.current_fn = id;
        self.recurs.clear();
        // `self` is local 0 of a method. It is a keyword, so it is not in any scope.
        self.self_local = sig.receiver.map(|r| {
            self.locals.push(Local {
                name: "self".into(),
                ty: r.owner,
                mutable: r.mutable,
            });
            0
        });

        let params: Vec<LocalId> = sig
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| match decl.params.get(i) {
                Some(written) => self.declare_at(&p.name, p.ty, false, "param", written.name.span),
                None => self.new_local(&p.name, p.ty, false),
            })
            .collect();

        let body = match &decl.body {
            Some(ast::FnBody::Block(block)) => {
                // Parameters and the body share one scope: a `let` cannot hide a parameter.
                let body = self.stmts(&block.stmts, false);
                if sig.ret != Type::Void
                    && sig.ret != Type::Error
                    && !self.is_void_result(sig.ret)
                    && body.ty() != Type::Never
                {
                    let help = match block.stmts.last().map(|s| &s.kind) {
                        Some(ast::StmtKind::While { .. }) => {
                            "a `while` loop can stop when its condition is false; \
                             to repeat until a `return`, use `loop { ... }`"
                        }
                        Some(ast::StmtKind::For { .. }) => {
                            "a `for` loop can run zero times; add a `return` after it"
                        }
                        Some(ast::StmtKind::Expr(ast::Expr {
                            kind: ast::ExprKind::If { .. },
                            ..
                        })) => {
                            "every branch of the `if` must end with `return`, or add a `return` after it"
                        }
                        _ => "end the function with `return <value>`",
                    };
                    self.report(
                        Diagnostic::error(
                            "E0208",
                            format!(
                                "`{}` should return `{}`, but it can end without `return`",
                                sig.name,
                                self.tn(sig.ret)
                            ),
                            decl.name.span,
                        )
                        .with_help(help),
                    );
                }
                body
            }
            Some(ast::FnBody::Expr(expr)) => {
                let value = self.expr_as(expr, sig.ret != Type::Void);
                let stmt = if matches!(value.kind, ExprKind::Recur { .. }) {
                    Stmt::Return(Some(value))
                } else if sig.ret == Type::Void {
                    Stmt::Expr(value)
                } else {
                    let value = self.coerce(value, sig.ret, "the return value");
                    Stmt::Return(Some(value))
                };
                Block {
                    stmts: vec![stmt],
                    value: None,
                }
            }
            None => Block::default(),
        };

        let uses_recur = !self.recurs.is_empty();
        self.check_recurs(&body, &params);
        self.report_unused(errors_before);
        Function {
            name: sig.name,
            receiver: sig.receiver,
            params,
            ret: sig.ret,
            locals: std::mem::take(&mut self.locals),
            body,
            dispatch: None,
            uses_recur,
            c_name: self
                .extern_names
                .get(&id)
                .or_else(|| self.export_names.get(&id))
                .cloned(),
            export: self.export_names.contains_key(&id),
            captured: None,
        }
    }

    /// Checks a block in a new scope. With `as_value`, an expression at its
    /// end is its value; otherwise it is one more statement.
    fn block(&mut self, block: &ast::Block, as_value: bool) -> Block {
        self.push_scope();
        let block = self.stmts(&block.stmts, as_value);
        self.pop_scope();
        block
    }

    /// Checks statements in the current scope.
    fn stmts(&mut self, stmts: &[ast::Stmt], as_value: bool) -> Block {
        let mut block = Block::default();
        for (i, stmt) in stmts.iter().enumerate() {
            if as_value
                && i + 1 == stmts.len()
                && let ast::StmtKind::Expr(expr) = &stmt.kind
            {
                block.value = Some(Box::new(self.expr(expr)));
            } else {
                let stmt = self.stmt(stmt);
                block.stmts.append(&mut self.extra_stmts);
                if let Some(stmt) = stmt {
                    block.stmts.push(stmt);
                }
            }
        }
        block
    }

    fn stmt(&mut self, stmt: &ast::Stmt) -> Option<Stmt> {
        match &stmt.kind {
            ast::StmtKind::Let(decl) => self.let_stmt(decl),
            ast::StmtKind::Fn(decl) => self.nested_fn(decl),
            ast::StmtKind::Assign { target, op, value } => self.assign(target, *op, value),
            ast::StmtKind::Expr(expr) => Some(Stmt::Expr(self.expr_as(expr, false))),
            ast::StmtKind::Return(value) => Some(self.return_stmt(value.as_ref(), stmt.span)),
            ast::StmtKind::While { cond, body } => {
                let cond = self.condition(cond);
                let body = self
                    .loop_body(LoopKind::While, false, |c| c.block(body, false))
                    .0;
                Some(Stmt::While { cond, body })
            }
            ast::StmtKind::For {
                pattern,
                iter,
                body,
            } => self.for_stmt(pattern, iter, body),
            ast::StmtKind::Break(value) => self.break_stmt(value.as_ref(), stmt.span),
            ast::StmtKind::Continue => {
                self.loop_target("continue", stmt.span)?;
                Some(Stmt::Continue)
            }
            ast::StmtKind::Defer(action) => {
                self.loops.push(LoopCtx {
                    kind: LoopKind::Defer,
                    as_value: false,
                    has_break: false,
                    break_ty: None,
                });
                self.defer_depth += 1;
                let body = match &action.kind {
                    ast::ExprKind::Block(block) => self.block(block, false),
                    _ => Block {
                        stmts: vec![Stmt::Expr(self.expr_as(action, false))],
                        value: None,
                    },
                };
                self.defer_depth -= 1;
                self.loops.pop();
                Some(Stmt::Defer(body))
            }
        }
    }

    /// A condition of `if` or `while`: a `bool`.
    fn condition(&mut self, cond: &ast::Expr) -> Expr {
        let cond = self.expr(cond);
        if cond.ty == Type::Int {
            self.report(
                Diagnostic::error(
                    "E0202",
                    "the condition should be `bool`, but this is `int`",
                    cond.span,
                )
                .with_help("numbers are not true or false by themselves; compare: `x != 0`"),
            );
        } else if cond.ty == Type::Str {
            self.report(
                Diagnostic::error(
                    "E0202",
                    "the condition should be `bool`, but this is `string`",
                    cond.span,
                )
                .with_help("to test for empty text, compare: `text != \"\"`"),
            );
        } else {
            self.expect_type(&cond, Type::Bool, "the condition");
        }
        cond
    }

    /// Checks a loop body with `kind` on the loop stack; returns what its
    /// `break` statements did.
    fn loop_body(
        &mut self,
        kind: LoopKind,
        as_value: bool,
        check: impl FnOnce(&mut Self) -> Block,
    ) -> (Block, LoopCtx) {
        self.loops.push(LoopCtx {
            kind,
            as_value,
            has_break: false,
            break_ty: None,
        });
        let body = check(self);
        let ctx = self.loops.pop().unwrap();
        (body, ctx)
    }

    /// The loop a `break` or `continue` leaves, or `None` after reporting why there is none.
    fn loop_target(&mut self, keyword: &str, span: Span) -> Option<usize> {
        match self.loops.last().map(|l| l.kind) {
            None => {
                self.report(
                    Diagnostic::error("E0216", format!("`{keyword}` outside a loop"), span)
                        .with_help(format!(
                            "`{keyword}` works inside `loop`, `while` and `for`; to leave a function, use `return`"
                        )),
                );
                None
            }
            Some(LoopKind::Defer) => {
                self.report(
                    Diagnostic::error("E0220", format!("`{keyword}` cannot leave a `defer`"), span)
                        .with_help(
                            "deferred code runs while a block ends, so it must run to its end",
                        ),
                );
                None
            }
            Some(_) => Some(self.loops.len() - 1),
        }
    }

    fn break_stmt(&mut self, value: Option<&ast::Expr>, span: Span) -> Option<Stmt> {
        let value = value.map(|v| self.expr(v));
        let target = self.loop_target("break", span)?;
        let ctx = &mut self.loops[target];
        ctx.has_break = true;
        let (kind, as_value, previous) = (ctx.kind, ctx.as_value, ctx.break_ty);
        if let Some(value) = &value
            && kind != LoopKind::Loop
        {
            let keyword = if kind == LoopKind::While {
                "while"
            } else {
                "for"
            };
            self.report(
                Diagnostic::error(
                    "E0217",
                    format!("a `{keyword}` loop has no value to give"),
                    value.span,
                )
                .with_help(
                    "only `loop { ... }` gives a value with `break <value>`; write a plain `break`",
                ),
            );
            return Some(Stmt::Break(None));
        }
        if as_value {
            let ty = match &value {
                Some(value) if !self.expect_value(value) => Type::Error,
                Some(value) => value.ty,
                None => Type::Void,
            };
            match previous {
                None => self.loops[target].break_ty = Some(ty),
                Some(Type::Error) => {}
                Some(_) if ty == Type::Error => {}
                Some(previous) if previous != ty => {
                    let described = |t: Type| {
                        if t == Type::Void {
                            "no value".to_string()
                        } else {
                            self.a_type(t)
                        }
                    };
                    let mut diagnostic = Diagnostic::error(
                        "E0218",
                        format!(
                            "this `break` gives {}, but an earlier one gave {}",
                            described(ty),
                            described(previous)
                        ),
                        value.as_ref().map_or(span, |v| v.span),
                    );
                    if let Some(help) = Self::conversion_help(previous, ty) {
                        diagnostic = diagnostic.with_help(help);
                    }
                    self.report(diagnostic);
                    self.loops[target].break_ty = Some(Type::Error);
                }
                Some(_) => {}
            }
        }
        Some(Stmt::Break(value))
    }

    fn for_stmt(
        &mut self,
        pattern: &ast::Pattern,
        iter: &ast::Expr,
        body: &ast::Block,
    ) -> Option<Stmt> {
        let (start, end, inclusive) = match &iter.kind {
            ast::ExprKind::Binary {
                op: op @ (BinaryOp::Range | BinaryOp::RangeInclusive),
                lhs,
                rhs,
            } => {
                let start = self.expr(lhs);
                let end = self.expr(rhs);
                self.expect_type(&start, Type::Int, "the start of the range");
                self.expect_type(&end, Type::Int, "the end of the range");
                (start, end, *op == BinaryOp::RangeInclusive)
            }
            _ => {
                let mut value = self.expr(iter);
                if value.ty == Type::Str {
                    // `for c in text` walks the characters: `text.split("")`.
                    let vspan = value.span;
                    let ty = self.list_of(Type::Str);
                    value = Expr {
                        kind: ExprKind::Builtin(Builtin::StrOp {
                            op: "split",
                            recv: Box::new(value),
                            args: vec![Expr {
                                kind: ExprKind::Str(String::new()),
                                ty: Type::Str,
                                span: vspan,
                            }],
                        }),
                        ty,
                        span: vspan,
                    };
                }
                if let Type::List(id) = value.ty {
                    let elem = self.lists[id];
                    self.push_scope();
                    let (index, var) = self.for_each_vars(pattern, Type::Int, elem, false);
                    let body = self
                        .loop_body(LoopKind::For, false, |c| c.block(body, false))
                        .0;
                    self.pop_scope();
                    return Some(Stmt::ForEach {
                        index,
                        var,
                        list: value,
                        body,
                    });
                }
                if matches!(value.ty, Type::Map(_) | Type::Set(_)) {
                    let (first, second, single_first) = match value.ty {
                        Type::Map(id) => (self.maps[id].0, self.maps[id].1, true),
                        Type::Set(id) => (Type::Int, self.sets[id], false),
                        _ => unreachable!(),
                    };
                    self.push_scope();
                    let is_set = matches!(value.ty, Type::Set(_));
                    let (index, var) =
                        if is_set && matches!(pattern.kind, ast::PatternKind::Tuple(_)) {
                            self.report(
                                Diagnostic::error(
                                    "E0221",
                                    "a set has no index: `for` takes one variable",
                                    pattern.span,
                                )
                                .with_help("write `for x in set`"),
                            );
                            self.bind_unsupported(pattern);
                            (None, None)
                        } else {
                            self.for_each_vars(pattern, first, second, single_first)
                        };
                    let body = self
                        .loop_body(LoopKind::For, false, |c| c.block(body, false))
                        .0;
                    self.pop_scope();
                    return Some(Stmt::ForEach {
                        index,
                        var,
                        list: value,
                        body,
                    });
                }
                match value.ty {
                    Type::Error => {}
                    ty => self.report(
                        Diagnostic::error("E0221", format!("cannot loop over `{}`", self.tn(ty)), iter.span)
                            .with_help("loop over a list, or over a range of numbers: `for i in 0..n`, or `0..=n` to include `n`"),
                    ),
                }
                // Still check the body, to report its own errors.
                self.push_scope();
                self.for_var(pattern);
                self.loop_body(LoopKind::For, false, |c| c.block(body, false));
                self.pop_scope();
                return None;
            }
        };
        self.push_scope();
        let var = self.for_var(pattern);
        let body = self
            .loop_body(LoopKind::For, false, |c| c.block(body, false))
            .0;
        self.pop_scope();
        Some(Stmt::For {
            var,
            start,
            end,
            inclusive,
            body,
        })
    }

    /// Declares the names in a pattern that is not supported yet, with the
    /// error type, so their uses do not report "unknown name" on top.
    fn bind_unsupported(&mut self, pattern: &ast::Pattern) {
        match &pattern.kind {
            ast::PatternKind::Name(name) => {
                self.new_local(name, Type::Error, false);
            }
            ast::PatternKind::Tuple(items) | ast::PatternKind::Or(items) => {
                items.iter().for_each(|p| self.bind_unsupported(p));
            }
            ast::PatternKind::Variant { fields, .. } => {
                fields.iter().for_each(|p| self.bind_unsupported(p));
            }
            _ => {}
        }
    }

    /// Declares the variable of a `for` loop, in the current scope.
    fn for_var(&mut self, pattern: &ast::Pattern) -> Option<LocalId> {
        match &pattern.kind {
            ast::PatternKind::Name(name) => {
                let local = self.declare_at(name, Type::Int, false, "let", pattern.span);
                self.for_vars.insert(local);
                Some(local)
            }
            ast::PatternKind::Wildcard => None,
            ast::PatternKind::Tuple(_) => {
                self.report(
                    Diagnostic::error(
                        "E0221",
                        "a range gives one number at a time, so `for` takes one variable here",
                        pattern.span,
                    )
                    .with_help("`for i, x in list` is for lists"),
                );
                self.bind_unsupported(pattern);
                None
            }
            _ => {
                self.unsupported("patterns in `for` are", 4, pattern.span);
                self.bind_unsupported(pattern);
                None
            }
        }
    }

    /// The variables of `for x in list` and `for i, x in list`.
    fn for_each_vars(
        &mut self,
        pattern: &ast::Pattern,
        first: Type,
        second: Type,
        single_first: bool,
    ) -> (Option<LocalId>, Option<LocalId>) {
        let declare = |c: &mut Self, p: &ast::Pattern, ty: Type| match &p.kind {
            ast::PatternKind::Name(name) => {
                let local = c.declare_at(name, ty, false, "let", p.span);
                c.for_vars.insert(local);
                Some(local)
            }
            ast::PatternKind::Wildcard => None,
            _ => {
                c.unsupported("patterns in `for` are", 4, p.span);
                c.bind_unsupported(p);
                None
            }
        };
        match &pattern.kind {
            ast::PatternKind::Tuple(items) if items.len() == 2 => {
                let index = declare(self, &items[0], first);
                let var = declare(self, &items[1], second);
                (index, var)
            }
            ast::PatternKind::Tuple(_) => {
                self.report(
                    Diagnostic::error(
                        "E0221",
                        "`for` over a collection takes one variable, or two",
                        pattern.span,
                    )
                    .with_help("write `for x in xs`, `for i, x in xs` or `for key, value in map`"),
                );
                self.bind_unsupported(pattern);
                (None, None)
            }
            _ if single_first => (declare(self, pattern, first), None),
            _ => (None, declare(self, pattern, second)),
        }
    }

    fn let_stmt(&mut self, decl: &ast::LetDecl) -> Option<Stmt> {
        if let Some(else_block) = &decl.else_block {
            self.unsupported("`let ... else` is", 4, else_block.span);
        }
        if decl.pattern.kind == ast::PatternKind::Wildcard {
            return self.discard(decl);
        }
        if let ast::PatternKind::Tuple(names) = &decl.pattern.kind {
            return self.destructure(decl, names);
        }
        let ast::PatternKind::Name(name) = &decl.pattern.kind else {
            self.unsupported("destructuring is", 4, decl.pattern.span);
            self.expr(&decl.value);
            self.bind_unsupported(&decl.pattern);
            return None;
        };

        let declared = decl.ty.as_ref().map(|ty| self.resolve_type(ty));
        let mut value = self.expr_expecting(&decl.value, declared);
        // `let x: ?int = none` gives `none` its type; without one it has none.
        let has_value = (declared.is_some()
            && matches!(value.ty, Type::NoneLit | Type::EmptyList | Type::EmptyMap))
            || self.expect_value(&value);
        if let Some(declared) = declared {
            value = self.coerce(value, declared, "the value");
        }
        let ty = match declared {
            Some(ty) => ty,
            None if has_value => value.ty,
            None => Type::Error,
        };

        if self.scopes.last().unwrap().contains_key(name) {
            self.report(
                Diagnostic::error(
                    "E0207",
                    format!("`{name}` is already declared in this scope"),
                    decl.pattern.span,
                )
                .with_help(format!(
                    "to change it, declare it with `var` and write `{name} = ...`"
                )),
            );
        }

        if decl.kind == LetKind::Const {
            let literal = self
                .const_value(&value)
                .unwrap_or_else(|| error_expr(value.span));
            self.scopes
                .last_mut()
                .unwrap()
                .insert(name.clone(), Binding::Const(literal));
            return None;
        }
        let kind = if decl.kind == LetKind::Var {
            "var"
        } else {
            "let"
        };
        let local = self.declare_at(name, ty, decl.kind == LetKind::Var, kind, decl.pattern.span);
        Some(Stmt::Let { local, value })
    }

    /// `fn name(p: T) -> R { ... }` inside a body: a lambda with a name and written types, as `let name = ...` would
    /// declare it (decision 0018). It is visible after its declaration, so it cannot call itself.
    fn nested_fn(&mut self, decl: &ast::FnDecl) -> Option<Stmt> {
        let name = &decl.name.name;
        let mut ok = true;
        if let Some(generic) = decl.generics.first() {
            self.report(
                Diagnostic::error(
                    "E0346",
                    "a function inside a function cannot be generic",
                    generic.name.span,
                )
                .with_help("declare it at the top level of the file"),
            );
            // Its types name the parameter, which exists nowhere else: nothing more to say about it.
            self.new_local(name, Type::Error, false);
            return None;
        }
        for param in &decl.params {
            if let Some(default) = &param.default {
                self.report(
                    Diagnostic::error(
                        "E0346",
                        "a function inside a function has no default values",
                        default.span,
                    )
                    .with_help("a function value is called by position; declare it at the top level to use defaults"),
                );
                ok = false;
            }
        }
        if self.scopes.last().unwrap().contains_key(name) {
            self.report(
                Diagnostic::error(
                    "E0207",
                    format!("`{name}` is already declared in this scope"),
                    decl.name.span,
                )
                .with_help("use another name"),
            );
            ok = false;
        }
        let params: Vec<Type> = decl
            .params
            .iter()
            .map(|p| self.resolve_type(&p.ty))
            .collect();
        let ret = match &decl.ret {
            Some(ret) => self.resolve_type(ret),
            None => Type::Void,
        };
        if !ok || params.contains(&Type::Error) || ret == Type::Error {
            self.new_local(name, Type::Error, false);
            return None;
        }
        let fn_ty = self.fn_of(params, ret);
        let lambda_params: Vec<ast::LambdaParam> = decl
            .params
            .iter()
            .map(|p| ast::LambdaParam {
                name: p.name.clone(),
                ty: Some(p.ty.clone()),
            })
            .collect();
        let body = match &decl.body {
            Some(ast::FnBody::Expr(expr)) => expr.clone(),
            Some(ast::FnBody::Block(block)) => ast::Expr {
                kind: ast::ExprKind::Block(block.clone()),
                span: decl.span,
            },
            None => return None,
        };
        self.nested_names.push(name.clone());
        let value = self.lambda(&lambda_params, &body, Some(fn_ty), decl.span);
        self.nested_names.pop();
        if value.ty == Type::Error {
            self.new_local(name, Type::Error, false);
            return None;
        }
        let local = self.declare_at(name, fn_ty, false, "fn", decl.name.span);
        if let ExprKind::Lambda { func, captures } = &value.kind {
            self.nested_fns.insert(local, (*func, captures.is_empty()));
        }
        Some(Stmt::Let { local, value })
    }

    /// `(a, b)`: the elements, in a struct for their types. `expected` gives the types of the elements when the
    /// context knows them, so that `let p: (float, ?int) = (1.5, none)` works.
    fn tuple_expr(&mut self, items: &[ast::Expr], span: Span, expected: Option<Vec<Type>>) -> Expr {
        if !(2..=4).contains(&items.len()) {
            if items.is_empty() {
                return self.unsupported_expr("the empty tuple is", 4, span);
            }
            self.report(
                Diagnostic::error("E0344", "a tuple has two to four elements", span)
                    .with_help("for more, or for names, declare a `struct`"),
            );
            return error_expr(span);
        }
        let expected = expected.filter(|e| e.len() == items.len());
        let mut values = Vec::new();
        let mut ok = true;
        for (i, item) in items.iter().enumerate() {
            let want = expected.as_ref().map(|e| e[i]);
            let mut value = self.expr_expecting(item, want);
            if let Some(want) = want {
                value = self.coerce(value, want, "the element");
                // A mismatch was reported by `coerce`; the tuple is not built from it.
                if value.ty != want {
                    ok = false;
                }
            } else if !self.expect_value(&value) {
                ok = false;
            }
            if value.ty == Type::Error {
                ok = false;
            }
            values.push(value);
        }
        if !ok {
            return error_expr(span);
        }
        let ty = self.tuple_of(values.iter().map(|v| v.ty).collect());
        let Type::Struct(id) = ty else {
            unreachable!("a tuple is a struct")
        };
        let order = (0..values.len()).collect();
        Expr {
            kind: ExprKind::Construct {
                id,
                args: values,
                order,
            },
            ty,
            span,
        }
    }

    /// `let (a, b) = value`: a temporary holds the tuple, and each name is a `let` of one of its fields.
    fn destructure(&mut self, decl: &ast::LetDecl, names: &[ast::Pattern]) -> Option<Stmt> {
        let span = decl.pattern.span;
        let declared = decl.ty.as_ref().map(|ty| self.resolve_type(ty));
        let mut value = self.expr_expecting(&decl.value, declared);
        if let Some(declared) = declared {
            value = self.coerce(value, declared, "the value");
        }
        let mut ok = true;
        for item in names {
            if !matches!(
                item.kind,
                ast::PatternKind::Name(_) | ast::PatternKind::Wildcard
            ) {
                self.unsupported("patterns inside a tuple pattern are", 4, item.span);
                ok = false;
            }
        }
        if decl.kind == LetKind::Const {
            self.unsupported("`const` with a tuple pattern is", 4, span);
            ok = false;
        }
        let fields: Option<Vec<Type>> = match value.ty {
            Type::Struct(id) if self.structs[id].is_tuple => {
                Some(self.structs[id].fields.iter().map(|f| f.ty).collect())
            }
            _ => None,
        };
        let Some(fields) = fields else {
            if value.ty != Type::Error && self.expect_value(&value) {
                self.report(
                    Diagnostic::error(
                        "E0345",
                        format!(
                            "only a tuple can be taken apart this way, and this is `{}`",
                            self.tn(value.ty)
                        ),
                        value.span,
                    )
                    .with_help("a struct is read by its fields: `value.name`"),
                );
            }
            self.bind_unsupported(&decl.pattern);
            return None;
        };
        if fields.len() != names.len() {
            self.report(
                Diagnostic::error(
                    "E0345",
                    format!(
                        "the tuple has {} elements, and the pattern has {}",
                        fields.len(),
                        names.len()
                    ),
                    span,
                )
                .with_help("write one name for each element, `_` for those you do not need"),
            );
            self.bind_unsupported(&decl.pattern);
            return None;
        }
        if !ok {
            self.bind_unsupported(&decl.pattern);
            return None;
        }
        // Not in any scope: no name of the program can reach it.
        let temp = self.locals.len();
        self.locals.push(Local {
            name: "tuple".to_string(),
            ty: value.ty,
            mutable: false,
        });
        self.extra_stmts.push(Stmt::Let { local: temp, value });
        let kind = if decl.kind == LetKind::Var {
            "var"
        } else {
            "let"
        };
        let mut lets = Vec::new();
        for (i, item) in names.iter().enumerate() {
            let ast::PatternKind::Name(name) = &item.kind else {
                continue;
            };
            if self.scopes.last().unwrap().contains_key(name) {
                self.report(
                    Diagnostic::error(
                        "E0207",
                        format!("`{name}` is already declared in this scope"),
                        item.span,
                    )
                    .with_help("use another name, or write `_` for an element you do not need"),
                );
                continue;
            }
            let local =
                self.declare_at(name, fields[i], decl.kind == LetKind::Var, kind, item.span);
            lets.push(Stmt::Let {
                local,
                value: Expr {
                    kind: ExprKind::Field {
                        expr: Box::new(Expr {
                            kind: ExprKind::Local(temp),
                            ty: self.locals[temp].ty,
                            span,
                        }),
                        field: i,
                    },
                    ty: fields[i],
                    span: item.span,
                },
            });
        }
        // The last `let` is the statement; the others wait in front of it.
        let last = lets.pop();
        self.extra_stmts.extend(lets);
        last
    }

    /// `let _ = value`: the value is computed and thrown away, as when a result is ignored on purpose
    /// (`let _ = fs.remove(path)`). Nothing is declared.
    fn discard(&mut self, decl: &ast::LetDecl) -> Option<Stmt> {
        let mut value = self.expr(&decl.value);
        if decl.kind != LetKind::Let {
            let word = if decl.kind == LetKind::Var {
                "var"
            } else {
                "const"
            };
            self.report(
                Diagnostic::error(
                    "E0258",
                    format!("`{word} _` declares nothing"),
                    decl.pattern.span,
                )
                .with_help("to ignore a value, write `let _ = value`"),
            );
            return None;
        }
        let declared = decl.ty.as_ref().map(|ty| self.resolve_type(ty));
        let has_value = (declared.is_some()
            && matches!(value.ty, Type::NoneLit | Type::EmptyList | Type::EmptyMap))
            || self.expect_value(&value);
        if let Some(declared) = declared {
            value = self.coerce(value, declared, "the value");
        } else if !has_value {
            return None;
        }
        Some(Stmt::Expr(value))
    }

    fn assign(&mut self, target: &ast::Expr, op: ast::AssignOp, value: &ast::Expr) -> Option<Stmt> {
        let (place, ty) = match &target.kind {
            ast::ExprKind::Name(name) => {
                let local = match self.lookup(name) {
                    Some(Binding::Local(local)) => local,
                    Some(Binding::Outer) => self.capture(name)?,
                    Some(Binding::Const(_)) => {
                        self.report(Diagnostic::error(
                            "E0206",
                            format!("cannot change the constant `{name}`"),
                            target.span,
                        ));
                        self.expr(value);
                        return None;
                    }
                    None if self.function_ids.contains_key(name)
                        || BUILTINS.contains(&name.as_str()) =>
                    {
                        self.report(Diagnostic::error(
                            "E0206",
                            format!("cannot assign to `{name}`, which is a function"),
                            target.span,
                        ));
                        self.expr(value);
                        return None;
                    }
                    None => {
                        self.unknown_name(name, target.span);
                        self.expr(value);
                        return None;
                    }
                };
                let place = Place {
                    local,
                    steps: Vec::new(),
                };
                (place, self.locals[local].ty)
            }
            ast::ExprKind::Field { .. } | ast::ExprKind::Index { .. } => {
                let lhs = self.expr(target);
                if lhs.ty == Type::Error {
                    self.expr(value);
                    return None;
                }
                if let ExprKind::Builtin(Builtin::StrOp {
                    op: "at" | "slice", ..
                }) = lhs.kind
                {
                    self.report(
                        Diagnostic::error(
                            "E0206",
                            "the characters of a string cannot be changed",
                            target.span,
                        )
                        .with_help(
                            "strings never change; build a new one, e.g. with `replace` or `+`",
                        ),
                    );
                    self.expr(value);
                    return None;
                }
                let Some(place) = as_place(&lhs) else {
                    self.report(
                        Diagnostic::error(
                            "E0206",
                            "cannot change part of a value that is not stored in a variable",
                            target.span,
                        )
                        .with_help("store the value in a `var` first, then change its field"),
                    );
                    self.expr(value);
                    return None;
                };
                (place, lhs.ty)
            }
            ast::ExprKind::Tuple(_) => {
                self.unsupported("assigning several values at once is", 4, target.span);
                return None;
            }
            _ => {
                self.report(Diagnostic::error(
                    "E0206",
                    "this cannot be assigned to",
                    target.span,
                ));
                self.expr(value);
                return None;
            }
        };
        let value = self.expr_expecting(value, Some(ty));
        self.check_mutable(&place, target.span, None);
        // `xs[i] += 1` reads `xs[i]` and writes it back: a computed index would run twice.
        if op != ast::AssignOp::Assign
            && place
                .steps
                .iter()
                .any(|s| matches!(s, Step::Index(i) if !is_pure(i)))
        {
            self.report(
                Diagnostic::error(
                    "E0242",
                    "this index is computed twice by a compound assignment",
                    target.span,
                )
                .with_help("store the index in a variable first, or write `xs[i] = xs[i] + ...`"),
            );
            return None;
        }

        let value = match op {
            ast::AssignOp::Assign => value,
            compound => {
                let op = match compound {
                    ast::AssignOp::Add => BinaryOp::Add,
                    ast::AssignOp::Sub => BinaryOp::Sub,
                    ast::AssignOp::Mul => BinaryOp::Mul,
                    ast::AssignOp::Div => BinaryOp::Div,
                    _ => BinaryOp::Rem,
                };
                let current = self.place_expr(&place, target.span);
                let span = Span::new(target.span.start, value.span.end);
                self.binary(op, current, value, span)
            }
        };
        let text = self.place_text(&place);
        let value = self.coerce(value, ty, &format!("the new value of `{text}`"));
        Some(Stmt::Assign { place, value })
    }

    /// `p.pos.x`, as the programmer wrote it.
    fn place_text(&self, place: &Place) -> String {
        let mut text = self.locals[place.local].name.clone();
        let mut ty = self.locals[place.local].ty;
        for step in &place.steps {
            match step {
                Step::Field(field) => {
                    let (Type::Struct(id) | Type::Class(id)) = ty else {
                        break;
                    };
                    let def = &self.structs[id].fields[*field];
                    text.push('.');
                    text.push_str(&def.name);
                    ty = def.ty;
                }
                Step::Index(_) => {
                    text.push_str("[..]");
                    ty = match ty {
                        Type::List(id) => self.lists[id],
                        Type::Map(id) => self.maps[id].1,
                        _ => break,
                    };
                }
            }
        }
        text
    }

    /// Reading a place, for `x += 1`.
    fn place_expr(&self, place: &Place, span: Span) -> Expr {
        let mut expr = Expr {
            kind: ExprKind::Local(place.local),
            ty: self.locals[place.local].ty,
            span,
        };
        for step in &place.steps {
            expr = match step {
                Step::Field(field) => {
                    let (Type::Struct(id) | Type::Class(id)) = expr.ty else {
                        break;
                    };
                    let ty = self.structs[id].fields[*field].ty;
                    Expr {
                        kind: ExprKind::Field {
                            expr: Box::new(expr),
                            field: *field,
                        },
                        ty,
                        span,
                    }
                }
                Step::Index(index) => {
                    let ty = match expr.ty {
                        Type::List(id) => self.lists[id],
                        Type::Map(id) => self.maps[id].1,
                        _ => break,
                    };
                    Expr {
                        kind: ExprKind::Index {
                            list: Box::new(expr),
                            index: Box::new(index.clone()),
                        },
                        ty,
                        span,
                    }
                }
            };
        }
        expr
    }

    /// Reports a change to a place whose variable cannot change: by an
    /// assignment, or by calling the `mut fn` named `method` on it.
    fn check_mutable(&mut self, place: &Place, span: Span, method: Option<&str>) {
        let local = place.local;
        if self.locals[local].mutable || self.through_reference(place, method.is_some()) {
            return;
        }
        let text = self.place_text(place);
        let root = self.locals[local].name.clone();
        let action = match method {
            Some(method) => format!("cannot call `mut fn {method}` on `{text}`"),
            None => format!("cannot change `{text}`"),
        };
        let (reason, help) = if self.self_local == Some(local) {
            (
                ", because this method is not `mut fn`".to_string(),
                "declare the method with `mut fn` to let it change `self`".to_string(),
            )
        } else {
            let (what, help) = if self.is_captured(local) {
                (
                    "a variable the lambda captured",
                    format!(
                        "a lambda keeps a copy of the variables it uses; to share a change, keep `{root}` in a class or a list"
                    ),
                )
            } else if local < self.param_count {
                (
                    "a parameter",
                    format!("parameters cannot change; copy it first: `var {root} = {root}`"),
                )
            } else if self.for_vars.contains(&local) {
                (
                    "the variable of a `for` loop",
                    format!(
                        "the variable of a `for` loop cannot change; copy it first: `var {root} = {root}`"
                    ),
                )
            } else {
                (
                    "declared with `let`",
                    format!("declare it with `var` to allow changes: `var {root} = ...`"),
                )
            };
            let reason = if place.steps.is_empty() {
                format!(", {what}")
            } else {
                format!(", because `{root}` is {what}")
            };
            (reason, help)
        };
        self.report(Diagnostic::error("E0206", format!("{action}{reason}"), span).with_help(help));
    }

    fn return_stmt(&mut self, value: Option<&ast::Expr>, span: Span) -> Stmt {
        if self.defer_depth > 0 {
            self.report(
                Diagnostic::error("E0220", "`return` cannot leave a `defer`", span)
                    .with_help("deferred code runs while a block ends, so it must run to its end"),
            );
        }
        let Some(value) = value else {
            if self.ret != Type::Void && self.ret != Type::Error && !self.is_void_result(self.ret) {
                self.report(Diagnostic::error(
                    "E0202",
                    format!(
                        "this function returns `{}`, so `return` needs a value",
                        self.tn(self.ret)
                    ),
                    span,
                ));
            }
            return Stmt::Return(None);
        };
        let expected = (self.ret != Type::Error).then_some(self.ret);
        let value = self.expr_expecting(value, expected);
        if self.infer_ret && self.ret == Type::Error && value.ty != Type::Error {
            // The first `return` of a lambda says what it returns.
            self.ret = value.ty;
            return Stmt::Return(Some(value));
        }
        // `return recur(...)` never returns; the jump is all it does.
        if matches!(value.kind, ExprKind::Recur { .. }) {
            return Stmt::Return(Some(value));
        }
        if self.ret == Type::Void {
            if !matches!(value.ty, Type::Void | Type::Error | Type::Never) {
                self.report(
                    Diagnostic::error("E0202", "this function does not return a value", value.span)
                        .with_help(format!(
                            "add `-> {}` after the parameters to return it",
                            self.tn(value.ty)
                        )),
                );
            }
            return Stmt::Return(Some(value));
        }
        let value = self.coerce(value, self.ret, "the return value");
        Stmt::Return(Some(value))
    }

    // -----------------------------------------------------------------------
    // Expressions
    // -----------------------------------------------------------------------

    /// An expression whose value is used.
    fn expr(&mut self, expr: &ast::Expr) -> Expr {
        self.expr_as(expr, true)
    }

    /// An expression; with `as_value` false, its value is thrown away, so the
    /// branches of an `if` or the `break`s of a `loop` need not agree.
    fn expr_as(&mut self, expr: &ast::Expr, as_value: bool) -> Expr {
        let span = expr.span;
        self.max_end = self.max_end.max(span.end);
        let literal = |kind, ty| Expr { kind, ty, span };
        match &expr.kind {
            ast::ExprKind::Int(text) => match parse_int(text) {
                Some(value) if value <= i64::MAX as u64 => {
                    literal(ExprKind::Int(value as i64), Type::Int)
                }
                _ => self.int_too_large(text, span),
            },
            ast::ExprKind::Float(text) => literal(
                ExprKind::Float(text.parse().unwrap_or(f64::NAN)),
                Type::Float,
            ),
            ast::ExprKind::Bool(value) => literal(ExprKind::Bool(*value), Type::Bool),
            ast::ExprKind::Str(segments) => self.string(segments, span),
            ast::ExprKind::Name(name) => self.name(name, span),
            ast::ExprKind::Unary { op, expr } => self.unary(*op, expr, span),
            ast::ExprKind::Binary { op, lhs, rhs } => {
                let lhs = self.expr(lhs);
                let rhs = self.expr(rhs);
                self.binary(*op, lhs, rhs, span)
            }
            ast::ExprKind::Call { callee, args } => self.call(callee, args, span),
            ast::ExprKind::Duration(text) => match duration_nanos(text) {
                Some(nanos) => Expr {
                    kind: ExprKind::Int(nanos),
                    ty: Type::Duration,
                    span,
                },
                None => {
                    self.report(
                        Diagnostic::error(
                            "E0210",
                            format!("the duration `{text}` is too long"),
                            span,
                        )
                        .with_help("a `Duration` holds up to about 292 years"),
                    );
                    error_expr(span)
                }
            },
            ast::ExprKind::Char(_) => self.unsupported_expr("the `char` type is", 4, span),
            ast::ExprKind::None => literal(ExprKind::None, Type::NoneLit),
            ast::ExprKind::SelfValue => match self.capture("self") {
                Some(local) => Expr {
                    kind: ExprKind::Local(local),
                    ty: self.locals[local].ty,
                    span,
                },
                None => {
                    self.report(
                        Diagnostic::error("E0224", "`self` exists only inside methods", span)
                            .with_help("methods are the `fn` declared inside a `struct`"),
                    );
                    error_expr(span)
                }
            },
            ast::ExprKind::List(items) => self.list_literal(items, span, None),
            ast::ExprKind::Map(entries) => self.map_literal(entries, span, None),
            ast::ExprKind::Tuple(items) => self.tuple_expr(items, span, None),
            ast::ExprKind::Field {
                expr: base,
                name,
                optional,
            } => {
                if !*optional && let Some(module) = self.module_of(base) {
                    return self.module_constant(&module, name, span);
                }
                self.field(base, name, *optional, span)
            }
            ast::ExprKind::Index { expr: base, items } => self.index_expr(base, items, span),
            ast::ExprKind::Slice {
                expr: base,
                start,
                end,
            } => self.slice_expr(base, start.as_deref(), end.as_deref(), span),
            ast::ExprKind::Try(inner) => self.try_expr(inner, span),
            ast::ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => self.if_expr(cond, then_block, else_branch.as_deref(), span, as_value),
            ast::ExprKind::Match { scrutinee, arms } => {
                self.match_expr(scrutinee, arms, span, as_value)
            }
            ast::ExprKind::Lambda { params, body } => self.lambda(params, body, None, span),
            ast::ExprKind::Block(block) => {
                let block = self.block(block, as_value);
                let ty = block.ty();
                Expr {
                    kind: ExprKind::Block(block),
                    ty,
                    span,
                }
            }
            ast::ExprKind::Loop(body) => {
                let (body, ctx) =
                    self.loop_body(LoopKind::Loop, as_value, |c| c.block(body, false));
                let ty = match ctx.break_ty {
                    _ if !ctx.has_break => Type::Never,
                    Some(ty) if as_value => ty,
                    _ => Type::Void,
                };
                Expr {
                    kind: ExprKind::Loop(body),
                    ty,
                    span,
                }
            }
            ast::ExprKind::Scope(_) | ast::ExprKind::Spawn(_) | ast::ExprKind::Await(_) => {
                self.unsupported_expr("concurrency is", 9, span)
            }
            ast::ExprKind::Unsafe(block) => {
                self.unsafe_depth += 1;
                let block = self.block(block, as_value);
                self.unsafe_depth -= 1;
                let ty = block.ty();
                Expr {
                    kind: ExprKind::Block(block),
                    ty,
                    span,
                }
            }
        }
    }

    fn if_expr(
        &mut self,
        cond: &ast::Condition,
        then_block: &ast::Block,
        else_branch: Option<&ast::Expr>,
        span: Span,
        as_value: bool,
    ) -> Expr {
        let cond = match cond {
            ast::Condition::Let { pattern, value } => {
                return self.if_let(pattern, value, then_block, else_branch, span, as_value);
            }
            ast::Condition::Expr(cond) => cond,
        };
        self.push_scope();
        let cond = self.condition(cond);
        let then_block = self.block(then_block, as_value);
        self.pop_scope();
        let else_branch = else_branch.map(|e| Box::new(self.expr_as(e, as_value)));

        let then_ty = then_block.ty();
        let ty = self.if_type(then_ty, else_branch.as_deref(), span, as_value);
        let (then_block, else_branch) = if matches!(ty, Type::Optional(_) | Type::Result(_)) {
            (
                self.coerce_block(then_block, ty),
                else_branch.map(|e| Box::new(self.coerce_branch(*e, ty))),
            )
        } else {
            (then_block, else_branch)
        };
        Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_block,
                else_branch,
            },
            ty,
            span,
        }
    }

    /// The type of an `if` (or `if let`) from the type of its `then` branch and its `else`.
    fn if_type(
        &mut self,
        then_ty: Type,
        else_branch: Option<&Expr>,
        span: Span,
        as_value: bool,
    ) -> Type {
        match else_branch {
            None if as_value && then_ty.has_value() => {
                self.report(
                    Diagnostic::error(
                        "E0219",
                        "this `if` has no `else`, so it has no value when its condition is false",
                        span,
                    )
                    .with_help(format!(
                        "add `else {{ ... }}` ending with {}",
                        self.a_type(then_ty)
                    )),
                );
                Type::Error
            }
            None => Type::Void,
            Some(else_branch) => match (then_ty, else_branch.ty) {
                (Type::Error, _) | (_, Type::Error) => Type::Error,
                (Type::Never, other) | (other, Type::Never) => other,
                (a, b) if a == b => a,
                (a, b) if as_value && self.join(a, b).is_some() => self.join(a, b).unwrap(),
                (a, b) => {
                    let at = else_branch.span;
                    let mut diagnostic = Diagnostic::error(
                        "E0218",
                        format!(
                            "the branches of this `if` have different types: `{}` and `{}`",
                            self.tn(a),
                            self.tn(b)
                        ),
                        at,
                    );
                    if let Some(help) = Self::conversion_help(a, b) {
                        diagnostic = diagnostic.with_help(help);
                    } else if a == Type::Void || b == Type::Void {
                        diagnostic = diagnostic
                            .with_help("every branch must end with a value of the same type");
                    }
                    self.report(diagnostic);
                    Type::Error
                }
            },
        }
    }

    fn field(&mut self, base: &ast::Expr, name: &ast::Ident, optional: bool, span: Span) -> Expr {
        if !optional && let Some(id) = self.enum_path(base) {
            self.access(name, Type::Enum(id));
            return self.variant_expr(id, name, None, span);
        }
        if !optional && let Some((generic, explicit)) = self.generic_enum_base(base) {
            return match explicit {
                Some(targs) => match self.instantiate_type(&generic, targs, span) {
                    Type::Enum(id) => {
                        self.access(name, Type::Enum(id));
                        self.variant_expr(id, name, None, span)
                    }
                    _ => error_expr(span),
                },
                None => self.generic_variant_infer(&generic, Some(name), None, &[], span),
            };
        }
        let value = self.expr(base);
        if optional {
            return self.opt_chain(value, base, name, None, span);
        }
        self.field_of(value, name, span)
    }

    /// `value.name`, once `value` is checked.
    fn field_of(&mut self, value: Expr, name: &ast::Ident, span: Span) -> Expr {
        self.access(name, value.ty);
        let id = match value.ty {
            Type::Struct(id) | Type::Class(id) => id,
            Type::Failure if name.name == "message" => {
                return Expr {
                    kind: ExprKind::Builtin(Builtin::ErrorMessage(Box::new(value))),
                    ty: Type::Str,
                    span,
                };
            }
            Type::Failure => {
                self.report(
                    Diagnostic::error(
                        "E0222",
                        "an `Error` has only the field `message`",
                        name.span,
                    )
                    .with_help("read it with `e.message`"),
                );
                return error_expr(span);
            }
            Type::Optional(_) => {
                self.report(
                    Diagnostic::error(
                        "E0222",
                        format!("`{}` may be `none`, so it has no fields", self.tn(value.ty)),
                        name.span,
                    )
                    .with_help(format!(
                        "use `?.{}` to get `none` when it is missing, or unwrap it with `if let`",
                        name.name
                    )),
                );
                return error_expr(span);
            }
            Type::Error => return error_expr(span),
            Type::Str | Type::List(_) | Type::Map(_) | Type::Set(_) if name.name == "len" => {
                return Expr {
                    kind: ExprKind::Builtin(Builtin::Len(Box::new(value))),
                    ty: Type::Int,
                    span,
                };
            }
            Type::Str | Type::List(_) | Type::Map(_) | Type::Set(_) => {
                self.report(
                    Diagnostic::error(
                        "E0222",
                        format!("`{}` has only the property `len`", self.tn(value.ty)),
                        name.span,
                    )
                    .with_help("read its length with `.len`"),
                );
                return error_expr(span);
            }
            Type::Void | Type::Never => {
                self.expect_value(&value);
                return error_expr(span);
            }
            ty => {
                self.report(Diagnostic::error(
                    "E0222",
                    format!("`{}` has no fields", self.tn(ty)),
                    name.span,
                ));
                return error_expr(span);
            }
        };
        let def = &self.structs[id];
        if let Some(field) = def.fields.iter().position(|f| f.name == name.name) {
            return Expr {
                ty: def.fields[field].ty,
                kind: ExprKind::Field {
                    expr: Box::new(value),
                    field,
                },
                span,
            };
        }
        let struct_name = def.name.clone();
        let diagnostic = if self.struct_info[id].methods.contains_key(&name.name) {
            Diagnostic::error(
                "E0222",
                format!(
                    "`{}` is a method of `{struct_name}`, not a field",
                    name.name
                ),
                name.span,
            )
            .with_help(format!("call it: `.{}()`", name.name))
        } else {
            self.no_member(id, &name.name, "field", name.span)
        };
        self.report(diagnostic);
        error_expr(span)
    }

    /// "`Point` has no field named `z`", with a suggestion.
    fn no_member(&self, id: StructId, name: &str, what: &str, span: Span) -> Diagnostic {
        let def = &self.structs[id];
        let info = &self.struct_info[id];
        let mut diagnostic = Diagnostic::error(
            "E0222",
            format!("`{}` has no {what} named `{name}`", def.name),
            span,
        );
        if def.is_tuple {
            return Diagnostic::error(
                "E0222",
                format!("a tuple has no {what} named `{name}`"),
                span,
            )
            .with_help("a tuple is taken apart by destructuring: `let (a, b) = pair`");
        }
        let candidates = def
            .fields
            .iter()
            .map(|f| f.name.as_str())
            .chain(info.methods.keys().map(String::as_str));
        if let Some(similar) = closest(name, candidates) {
            diagnostic = diagnostic.with_help(format!("did you mean `{similar}`?"));
        } else if what == "field" && !def.fields.is_empty() {
            let names: Vec<String> = def.fields.iter().map(|f| format!("`{}`", f.name)).collect();
            diagnostic = diagnostic.with_help(format!("its fields are {}", names.join(", ")));
        }
        diagnostic
    }

    fn method_call(
        &mut self,
        base: &ast::Expr,
        name: &ast::Ident,
        optional: bool,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let receiver = self.expr(base);
        if optional {
            return self.opt_chain(receiver, base, name, Some(args), span);
        }
        self.method_call_on(receiver, base, name, args, span)
    }

    /// The methods of a C pointer: `read()`, `write(v)`, `offset(n)`, `elem_size()` and `cast_int()`, `cast_char()`, ...
    /// Reading and writing need `unsafe`: C does not say how much memory is there.
    fn pointer_method(
        &mut self,
        receiver: Expr,
        c: CType,
        strukt: Option<StructId>,
        name: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let method = name.name.as_str();
        // The type behind the pointer, and the pointer type itself.
        let elem = strukt.map_or(Type::C(c), Type::Struct);
        let ptr_ty = strukt.map_or(Type::CPtr(c), Type::CStructPtr);
        let cast_name = method.strip_prefix("cast_");
        let cast = cast_name.and_then(|t| CType::from_name(&format!("c_{t}")));
        // `cast_Point` for an `extern "c" struct Point`.
        let cast_struct = cast_name
            .and_then(|t| self.struct_ids.get(t).copied())
            .filter(|&id| self.structs[id].is_c);
        let typed = matches!(method, "read" | "write" | "offset" | "elem_size");
        if typed && strukt.is_none() && c == CType::Void {
            self.report(
                Diagnostic::error(
                    "E0342",
                    format!("`{method}` needs a pointer to a type, and `*c_void` points to nothing in particular"),
                    name.span,
                )
                .with_help("convert it first: `p.cast_int()`, `p.cast_char()`, `p.cast_double()`, ..."),
            );
            for arg in args {
                self.expr(&arg.value);
            }
            return error_expr(span);
        }
        let (params, ty, kind): (Vec<ParamSig>, Type, u8) = if let Some(target) = cast {
            (Vec::new(), Type::CPtr(target), 0)
        } else if let Some(id) = cast_struct {
            (Vec::new(), Type::CStructPtr(id), 0)
        } else {
            let one = |name: &str, ty: Type| {
                vec![ParamSig {
                    name: name.into(),
                    ty,
                    default: None,
                }]
            };
            match method {
                "read" => (Vec::new(), elem, 1),
                "write" => (one("value", elem), Type::Void, 2),
                "offset" => (one("count", Type::Int), ptr_ty, 3),
                "elem_size" => (Vec::new(), Type::C(CType::Size), 4),
                _ => {
                    self.report(
                        Diagnostic::error(
                            "E0222",
                            format!("a pointer has no method named `{method}`"),
                            name.span,
                        )
                        .with_help(
                            "a pointer has `read()`, `write(v)`, `offset(n)`, `elem_size()` and `cast_int()`, `cast_char()`, ...",
                        ),
                    );
                    for arg in args {
                        self.expr(&arg.value);
                    }
                    return error_expr(span);
                }
            }
        };
        if matches!(kind, 0..=3) {
            self.needs_unsafe(&format!("`{method}` on a pointer"), span);
        }
        let Some((mut args, _)) = self.match_args(method, &params, args, span, ArgsOf::Function)
        else {
            return error_expr(span);
        };
        let receiver = Box::new(receiver);
        let builtin = match (kind, cast) {
            (0, Some(target)) => Builtin::PtrCast(target, receiver),
            (0, None) => {
                Builtin::PtrCastStruct(cast_struct.expect("a conversion to a struct"), receiver)
            }
            (1, _) => Builtin::PtrRead(receiver),
            (2, _) => Builtin::PtrWrite {
                ptr: receiver,
                value: Box::new(args.remove(0)),
            },
            (3, _) => Builtin::PtrOffset {
                ptr: receiver,
                count: Box::new(args.remove(0)),
            },
            _ => Builtin::PtrElemSize(c, receiver),
        };
        Expr {
            kind: ExprKind::Builtin(builtin),
            ty,
            span,
        }
    }

    /// The methods of `Secret[string]`: `expose()`, the one way out.
    fn secret_method(
        &mut self,
        receiver: Expr,
        name: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        if name.name != "expose" {
            self.report(
                Diagnostic::error(
                    "E0222",
                    format!("`Secret[string]` has no method named `{}`", name.name),
                    name.span,
                )
                .with_help(
                    "a secret has one method, `expose()`, which returns the `string` inside",
                ),
            );
            for arg in args {
                self.expr(&arg.value);
            }
            return error_expr(span);
        }
        if self
            .match_args("expose", &[], args, span, ArgsOf::Function)
            .is_none()
        {
            return error_expr(span);
        }
        Expr {
            kind: ExprKind::Builtin(Builtin::Expose(Box::new(receiver))),
            ty: Type::Str,
            span,
        }
    }

    /// `receiver.name(args)`, once `receiver` is checked.
    fn method_call_on(
        &mut self,
        receiver: Expr,
        base: &ast::Expr,
        name: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        self.access(name, receiver.ty);
        let check_args = |c: &mut Self| {
            for arg in args {
                c.expr(&arg.value);
            }
        };
        if let Type::Enum(id) = receiver.ty {
            let Some(&func) = self.enum_info[id].methods.get(&name.name) else {
                let def = &self.enums[id];
                let mut diagnostic = Diagnostic::error(
                    "E0222",
                    format!("`{}` has no method named `{}`", def.name, name.name),
                    name.span,
                );
                let candidates = def
                    .variants
                    .iter()
                    .map(|v| v.name.as_str())
                    .chain(self.enum_info[id].methods.keys().map(String::as_str));
                if let Some(similar) = closest(&name.name, candidates) {
                    diagnostic = diagnostic.with_help(format!("did you mean `{similar}`?"));
                }
                self.report(diagnostic);
                check_args(self);
                return error_expr(span);
            };
            return self.call_method(func, receiver, base, name, args, span);
        }
        if let Type::Interface(interface) = receiver.ty {
            let Some(&func) = self.interface_stubs.get(&(interface, name.name.clone())) else {
                let mut diagnostic = Diagnostic::error(
                    "E0222",
                    format!(
                        "`{}` has no method named `{}`",
                        self.interface_names[interface], name.name
                    ),
                    name.span,
                );
                let methods = self.interfaces[interface]
                    .methods
                    .iter()
                    .map(|m| m.name.as_str());
                if let Some(similar) = closest(&name.name, methods) {
                    diagnostic = diagnostic.with_help(format!("did you mean `{similar}`?"));
                }
                self.report(diagnostic);
                check_args(self);
                return error_expr(span);
            };
            return self.call_method(func, receiver, base, name, args, span);
        }
        let id = match receiver.ty {
            Type::Struct(id) | Type::Class(id) => id,
            Type::Error => {
                check_args(self);
                return error_expr(span);
            }
            Type::Str => return self.string_method(receiver, name, args, span),
            Type::Secret => return self.secret_method(receiver, name, args, span),
            Type::CPtr(c) => return self.pointer_method(receiver, c, None, name, args, span),
            Type::CStructPtr(id) => {
                return self.pointer_method(receiver, CType::Void, Some(id), name, args, span);
            }
            Type::Duration => return self.duration_method(receiver, name, args, span),
            Type::List(id) => return self.list_method(receiver, id, base, name, args, span),
            Type::Map(_) | Type::Set(_) => {
                return self.map_method(receiver, base, name, args, span);
            }
            Type::Void | Type::Never => {
                self.expect_value(&receiver);
                check_args(self);
                return error_expr(span);
            }
            ty => {
                self.report(Diagnostic::error(
                    "E0222",
                    format!("`{}` has no methods", self.tn(ty)),
                    name.span,
                ));
                check_args(self);
                return error_expr(span);
            }
        };
        if matches!(name.name.as_str(), "init" | "deinit") && self.structs[id].is_class {
            self.report(
                Diagnostic::error(
                    "E0247",
                    format!("`{}` cannot be called", name.name),
                    name.span,
                )
                .with_help(if name.name == "init" {
                    "`init` runs when the object is made: `User(name: \"Ana\")`"
                } else {
                    "`deinit` runs by itself when the last reference goes away"
                }),
            );
            check_args(self);
            return error_expr(span);
        }
        // `button.on_click(x)` calls the function a field holds.
        if !self.struct_info[id].methods.contains_key(&name.name)
            && let Some(field) = self.structs[id]
                .fields
                .iter()
                .position(|f| f.name == name.name && matches!(f.ty, Type::Fn(_)))
        {
            let ty = self.structs[id].fields[field].ty;
            let callee = Expr {
                kind: ExprKind::Field {
                    expr: Box::new(receiver),
                    field,
                },
                ty,
                span: Span::new(base.span.start, name.span.end),
            };
            return self.call_value(callee, args, span);
        }
        let Some(&func) = self.struct_info[id].methods.get(&name.name) else {
            let def = &self.structs[id];
            let diagnostic = if def.fields.iter().any(|f| f.name == name.name) {
                Diagnostic::error(
                    "E0209",
                    format!("`{}` is a field of `{}`, not a method", name.name, def.name),
                    name.span,
                )
                .with_help(format!("read it without parentheses: `.{}`", name.name))
            } else {
                self.no_member(id, &name.name, "method", name.span)
            };
            self.report(diagnostic);
            check_args(self);
            return error_expr(span);
        };
        self.call_method(func, receiver, base, name, args, span)
    }

    /// A call to the method `func` on `receiver`, once the method is known.
    fn call_method(
        &mut self,
        func: usize,
        receiver: Expr,
        base: &ast::Expr,
        name: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let sig = self.functions[func].clone();
        if sig.receiver.is_some_and(|r| r.mutable) {
            match as_place(&receiver) {
                Some(place) => self.check_mutable(&place, base.span, Some(&name.name)),
                None => self.report(
                    Diagnostic::error(
                        "E0206",
                        format!(
                            "cannot call `mut fn {}` on a value that is not stored in a variable",
                            name.name
                        ),
                        base.span,
                    )
                    .with_help(format!(
                        "`{}` changes the value it is called on; store it with `var` first",
                        name.name
                    )),
                ),
            }
        }
        match self.match_args(&sig.name, &sig.params, args, span, ArgsOf::Function) {
            Some((args, order)) => Expr {
                kind: ExprKind::MethodCall {
                    func,
                    receiver: Box::new(receiver),
                    args,
                    order,
                },
                ty: sig.ret,
                span,
            },
            None => error_expr(span),
        }
    }

    fn construct(&mut self, id: StructId, args: &[ast::Arg], span: Span) -> Expr {
        self.construct_with(id, args, None, span)
    }

    fn construct_with(
        &mut self,
        id: StructId,
        args: &[ast::Arg],
        values: Option<Vec<Expr>>,
        span: Span,
    ) -> Expr {
        let init = self.structs[id].init;
        let params: Vec<ParamSig> = match init {
            // A class with `init` is made with the parameters of `init`.
            Some(init) => self.functions[init].params.clone(),
            None => self.structs[id]
                .fields
                .iter()
                .zip(&self.struct_info[id].defaults)
                .map(|(field, default)| ParamSig {
                    name: field.name.clone(),
                    ty: field.ty,
                    default: default.clone(),
                })
                .collect(),
        };
        let of = if init.is_some() {
            ArgsOf::Function
        } else {
            ArgsOf::Struct
        };
        let name = self.structs[id].name.clone();
        match self.match_args_with(&name, &params, args, values, span, of) {
            Some((args, order)) => Expr {
                kind: ExprKind::Construct { id, args, order },
                ty: self.struct_type(id),
                span,
            },
            None => error_expr(span),
        }
    }

    // -----------------------------------------------------------------------
    // Enums and `match`
    // -----------------------------------------------------------------------

    /// `Shape` in `Shape.Circle`: an enum name that no variable hides.
    fn enum_path(&self, base: &ast::Expr) -> Option<EnumId> {
        match &base.kind {
            ast::ExprKind::Name(name) if self.lookup(name).is_none() => {
                self.enum_ids.get(name).copied()
            }
            _ => None,
        }
    }

    fn variant_index(&self, id: EnumId, name: &str) -> Option<usize> {
        self.enums[id].variants.iter().position(|v| v.name == name)
    }

    /// "`Shape` has no variant named `Squre`", with a suggestion.
    fn no_variant(&mut self, id: EnumId, name: &str, span: Span) {
        let def = &self.enums[id];
        let mut diagnostic = Diagnostic::error(
            "E0222",
            format!("the enum `{}` has no variant named `{name}`", def.name),
            span,
        );
        if let Some(similar) = closest(name, def.variants.iter().map(|v| v.name.as_str())) {
            diagnostic = diagnostic.with_help(format!("did you mean `{similar}`?"));
        } else if !def.variants.is_empty() {
            let names: Vec<String> = def
                .variants
                .iter()
                .map(|v| format!("`{}`", v.name))
                .collect();
            diagnostic = diagnostic.with_help(format!("its variants are {}", names.join(", ")));
        }
        self.report(diagnostic);
    }

    /// `Shape.Circle(radius: 1.0)`, or `Shape.Red` when `args` is `None`.
    fn variant_expr(
        &mut self,
        id: EnumId,
        name: &ast::Ident,
        args: Option<&[ast::Arg]>,
        span: Span,
    ) -> Expr {
        self.variant_expr_with(id, name, args, None, span)
    }

    fn variant_expr_with(
        &mut self,
        id: EnumId,
        name: &ast::Ident,
        args: Option<&[ast::Arg]>,
        values: Option<Vec<Expr>>,
        span: Span,
    ) -> Expr {
        let Some(variant) = self.variant_index(id, &name.name) else {
            if self.enum_info[id].methods.contains_key(&name.name) {
                self.report(
                    Diagnostic::error(
                        "E0209",
                        format!(
                            "`{}` is a method of `{}`, not a variant",
                            name.name, self.enums[id].name
                        ),
                        name.span,
                    )
                    .with_help("call it on a value of the enum"),
                );
            } else {
                self.no_variant(id, &name.name, name.span);
            }
            for arg in args.unwrap_or(&[]) {
                self.expr(&arg.value);
            }
            return error_expr(span);
        };
        let def = &self.enums[id].variants[variant];
        if args.is_none() && !def.fields.is_empty() {
            let fields: Vec<String> = def
                .fields
                .iter()
                .map(|f| format!("{}: ...", f.name))
                .collect();
            self.report(
                Diagnostic::error(
                    "E0205",
                    format!(
                        "the variant `{}.{}` carries data, so it needs its fields",
                        self.enums[id].name, name.name
                    ),
                    span,
                )
                .with_help(format!(
                    "write `{}.{}({})`",
                    self.enums[id].name,
                    name.name,
                    fields.join(", ")
                )),
            );
            return error_expr(span);
        }
        let params: Vec<ParamSig> = def
            .fields
            .iter()
            .zip(&self.enum_info[id].defaults[variant])
            .map(|(field, default)| ParamSig {
                name: field.name.clone(),
                ty: field.ty,
                default: default.clone(),
            })
            .collect();
        let full_name = format!("{}.{}", self.enums[id].name, name.name);
        match self.match_args_with(
            &full_name,
            &params,
            args.unwrap_or(&[]),
            values,
            span,
            ArgsOf::Struct,
        ) {
            Some((args, order)) => Expr {
                kind: ExprKind::Variant {
                    id,
                    variant,
                    args,
                    order,
                },
                ty: Type::Enum(id),
                span,
            },
            None => error_expr(span),
        }
    }

    fn match_expr(
        &mut self,
        scrutinee: &ast::Expr,
        arms: &[ast::MatchArm],
        span: Span,
        as_value: bool,
    ) -> Expr {
        let scrutinee = self.expr(scrutinee);
        let sty = if self.expect_value(&scrutinee) {
            scrutinee.ty
        } else {
            Type::Error
        };
        if arms.is_empty() {
            self.report(
                Diagnostic::error("E0226", "this `match` has no arms", span)
                    .with_help("add an arm: `pattern => value`"),
            );
            return error_expr(span);
        }
        let errors_before = self.diagnostics.len();
        let mut checked = Vec::with_capacity(arms.len());
        // The type of the arms that finish; `None` while all of them never do.
        let mut result: Option<Type> = None;
        for arm in arms {
            self.push_scope();
            let mut bound = Vec::new();
            let pattern = self.pattern(&arm.pattern, sty, &mut bound);
            let guard = arm.guard.as_ref().map(|guard| self.condition(guard));
            let body = self.expr_as(&arm.body, as_value);
            self.pop_scope();
            match (result, body.ty) {
                (_, Type::Never) => {}
                (None, ty) => result = Some(ty),
                (Some(Type::Error), _) | (Some(_), Type::Error) => result = Some(Type::Error),
                (Some(a), b) if a == b => {}
                (Some(a), b) if !as_value => {
                    let _ = (a, b);
                    result = Some(Type::Void);
                }
                (Some(a), b) if self.join(a, b).is_some() => result = self.join(a, b),
                (Some(a), b) => {
                    let mut diagnostic = Diagnostic::error(
                        "E0218",
                        format!(
                            "the arms of this `match` have different types: `{}` and `{}`",
                            self.tn(a),
                            self.tn(b)
                        ),
                        arm.body.span,
                    );
                    if let Some(help) = Self::conversion_help(a, b) {
                        diagnostic = diagnostic.with_help(help);
                    } else if a == Type::Void || b == Type::Void {
                        diagnostic =
                            diagnostic.with_help("every arm must give a value of the same type");
                    }
                    self.report(diagnostic);
                    result = Some(Type::Error);
                }
            }
            checked.push(Arm {
                pattern,
                guard,
                body,
            });
        }
        let ty = match result {
            None => Type::Never,
            Some(_) if !as_value => Type::Void,
            Some(ty) => ty,
        };
        let checked: Vec<Arm> = checked
            .into_iter()
            .map(|arm| Arm {
                body: self.coerce_join(arm.body, ty),
                ..arm
            })
            .collect();

        // Only arms without a guard count: a guard can be false.
        if sty != Type::Error && self.diagnostics.len() == errors_before {
            let rows: Vec<Vec<Pat>> = checked
                .iter()
                .filter(|arm| arm.guard.is_none())
                .map(|arm| vec![arm.pattern.clone()])
                .collect();
            if let Some(witness) = self.missing(rows, &[sty]) {
                let guarded = checked.iter().any(|arm| arm.guard.is_some());
                let mut help =
                    format!("add an arm for `{}`, or a catch-all `_ => ...`", witness[0]);
                if guarded {
                    help.push_str(
                        "; arms with an `if` guard do not count, as the guard can be false",
                    );
                }
                self.report(
                    Diagnostic::error(
                        "E0227",
                        format!(
                            "this `match` does not cover every case: `{}` is missing",
                            witness[0]
                        ),
                        scrutinee.span,
                    )
                    .with_help(help),
                );
            }
        }
        Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms: checked,
            },
            ty,
            span,
        }
    }

    /// The first value no row matches, one text per type in `tys`; `None`
    /// when the rows cover everything.
    fn missing(&self, rows: Vec<Vec<Pat>>, tys: &[Type]) -> Option<Vec<String>> {
        let Some((&ty, rest)) = tys.split_first() else {
            return rows.is_empty().then(Vec::new);
        };
        let rows = expand_or(rows);
        // Constructors to try: each variant, or `true` and `false`.
        let constructors: Vec<Constructor> = match ty {
            Type::Enum(id) => self.enums[id]
                .variants
                .iter()
                .enumerate()
                .map(|(v, variant)| {
                    let tys: Vec<Type> = variant.fields.iter().map(|f| f.ty).collect();
                    let n = tys.len();
                    let text = if n == 0 {
                        format!("{}.{}", self.enums[id].name, variant.name)
                    } else {
                        let holes = vec!["_"; n].join(", ");
                        format!("{}.{}({holes})", self.enums[id].name, variant.name)
                    };
                    let test: CtorTest = Box::new(move |pat| match pat {
                        Pat::Variant { variant, fields } if *variant == v => Some(fields.clone()),
                        Pat::Wild | Pat::Bind(_) => Some(vec![Pat::Wild; n]),
                        _ => None,
                    });
                    (text, tys, test)
                })
                .collect(),
            Type::Struct(id) if self.structs[id].is_tuple => {
                let tys: Vec<Type> = self.structs[id].fields.iter().map(|f| f.ty).collect();
                let n = tys.len();
                let holes = vec!["_"; n].join(", ");
                let test: CtorTest = Box::new(move |pat| match pat {
                    Pat::Tuple(items) => Some(items.clone()),
                    Pat::Wild | Pat::Bind(_) => Some(vec![Pat::Wild; n]),
                    _ => None,
                });
                vec![(format!("({holes})"), tys, test)]
            }
            Type::Optional(id) => {
                let inner = self.optionals[id];
                let none: CtorTest = Box::new(|pat| match pat {
                    Pat::None | Pat::Wild | Pat::Bind(_) => Some(Vec::new()),
                    _ => None,
                });
                let some: CtorTest = Box::new(|pat| match pat {
                    Pat::Some(p) => Some(vec![(**p).clone()]),
                    Pat::Wild | Pat::Bind(_) => Some(vec![Pat::Wild]),
                    _ => None,
                });
                vec![
                    ("none".to_string(), Vec::new(), none),
                    ("Some(_)".to_string(), vec![inner], some),
                ]
            }
            Type::Result(id) => {
                let ok = self.results[id];
                let ok_tys = if ok == Type::Void {
                    Vec::new()
                } else {
                    vec![ok]
                };
                let n = ok_tys.len();
                let ok_test: CtorTest = Box::new(move |pat| match pat {
                    Pat::Ok(p) => Some(p.iter().map(|p| (**p).clone()).collect()),
                    Pat::Wild | Pat::Bind(_) => Some(vec![Pat::Wild; n]),
                    _ => None,
                });
                let err: CtorTest = Box::new(|pat| match pat {
                    Pat::Err(p) => Some(vec![(**p).clone()]),
                    Pat::Wild | Pat::Bind(_) => Some(vec![Pat::Wild]),
                    _ => None,
                });
                let ok_text = if n == 0 { "Ok" } else { "Ok(_)" };
                vec![
                    (ok_text.to_string(), ok_tys, ok_test),
                    ("Err(_)".to_string(), vec![Type::Failure], err),
                ]
            }
            Type::Bool => [true, false]
                .into_iter()
                .map(|b| {
                    let test: CtorTest = Box::new(move |pat| match pat {
                        Pat::Bool(v) if *v == b => Some(Vec::new()),
                        Pat::Wild | Pat::Bind(_) => Some(Vec::new()),
                        _ => None,
                    });
                    (b.to_string(), Vec::new(), test)
                })
                .collect(),
            // Numbers, text and structs have too many values to list: only a
            // catch-all covers them.
            _ => {
                let default: Vec<Vec<Pat>> = rows
                    .iter()
                    .filter(|row| matches!(row[0], Pat::Wild | Pat::Bind(_)))
                    .map(|row| row[1..].to_vec())
                    .collect();
                let mut witness = self.missing(default, rest)?;
                witness.insert(0, "_".to_string());
                return Some(witness);
            }
        };
        for (text, field_tys, test) in constructors {
            let n = field_tys.len();
            let sub: Vec<Vec<Pat>> = rows
                .iter()
                .filter_map(|row| {
                    let mut fields = test(&row[0])?;
                    fields.extend(row[1..].iter().cloned());
                    Some(fields)
                })
                .collect();
            let mut sub_tys = field_tys;
            sub_tys.extend_from_slice(rest);
            if let Some(mut witness) = self.missing(sub, &sub_tys) {
                let tail = witness.split_off(n);
                // Name the fields that are missing something, like `Shape.Circle(true)`.
                let text = if n == 0 || witness.iter().all(|w| w == "_") {
                    text
                } else {
                    let head = text.split_once('(').map_or(text.as_str(), |(h, _)| h);
                    format!("{head}({})", witness.join(", "))
                };
                let mut out = vec![text];
                out.extend(tail);
                return Some(out);
            }
        }
        None
    }

    /// Resolves the variant a pattern names: `Circle` or `Shape.Circle`.
    fn pattern_variant(
        &mut self,
        path: &[ast::Ident],
        ty: Type,
        span: Span,
    ) -> Option<(EnumId, usize)> {
        let Type::Enum(id) = ty else {
            let shown: Vec<&str> = path.iter().map(|p| p.name.as_str()).collect();
            self.report(Diagnostic::error(
                "E0202",
                format!(
                    "`{}` is a variant of an enum, but the value matched is {}",
                    shown.join("."),
                    self.a_type(ty)
                ),
                span,
            ));
            return None;
        };
        let variant = match path {
            [variant] => variant,
            [owner, variant] => {
                if self.enum_ids.get(&owner.name) != Some(&id) {
                    self.report(Diagnostic::error(
                        "E0202",
                        format!(
                            "this pattern is for `{}`, but the value matched is {}",
                            owner.name,
                            self.a_type(ty)
                        ),
                        owner.span,
                    ));
                    return None;
                }
                variant
            }
            _ => {
                self.unsupported("module paths in patterns are", 6, span);
                return None;
            }
        };
        match self.variant_index(id, &variant.name) {
            Some(index) => Some((id, index)),
            None => {
                self.no_variant(id, &variant.name, variant.span);
                None
            }
        }
    }

    fn variant_pattern(
        &mut self,
        id: EnumId,
        variant: usize,
        subs: &[ast::Pattern],
        span: Span,
        bound: &mut Vec<String>,
    ) -> Pat {
        let def = &self.enums[id].variants[variant];
        let types: Vec<Type> = def.fields.iter().map(|f| f.ty).collect();
        if types.len() != subs.len() {
            let (name, count) = (def.name.clone(), types.len());
            let plural = if count == 1 { "" } else { "s" };
            let mut diagnostic = Diagnostic::error(
                "E0228",
                format!(
                    "the variant `{name}` has {count} field{plural}, but this pattern has {}",
                    subs.len()
                ),
                span,
            );
            if count > 0 {
                let holes = vec!["_"; count].join(", ");
                diagnostic =
                    diagnostic.with_help(format!("write `{name}({holes})` to ignore them"));
            }
            self.report(diagnostic);
            subs.iter().for_each(|p| self.bind_unsupported(p));
            return Pat::Wild;
        }
        let fields = subs
            .iter()
            .zip(types)
            .map(|(sub, ty)| self.pattern(sub, ty, bound))
            .collect();
        Pat::Variant { variant, fields }
    }

    /// An `int` in a pattern: `5` or `-5`.
    fn int_pattern(&self, expr: &ast::Expr) -> Option<i64> {
        match &expr.kind {
            ast::ExprKind::Int(text) => parse_int(text).and_then(|v| i64::try_from(v).ok()),
            ast::ExprKind::Unary {
                op: UnaryOp::Neg,
                expr,
            } => match &expr.kind {
                ast::ExprKind::Int(text) => {
                    parse_int(text).and_then(|v| i64::try_from(-(v as i128)).ok())
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn literal_pattern(&mut self, expr: &ast::Expr, ty: Type, span: Span) -> Pat {
        let (found, pat) = match &expr.kind {
            ast::ExprKind::Bool(b) => (Type::Bool, Pat::Bool(*b)),
            ast::ExprKind::Str(segments) => {
                let text = segments
                    .iter()
                    .map(|s| match s {
                        ast::StrSegment::Lit(text) => text.as_str(),
                        ast::StrSegment::Interp(_) | ast::StrSegment::Spec(..) => "",
                    })
                    .collect::<String>();
                (Type::Str, Pat::Str(text))
            }
            ast::ExprKind::Float(_) => {
                self.report(
                    Diagnostic::error("E0225", "a `float` cannot be a pattern", span)
                        .with_help("floats are not exact; use a guard: `x if x > 1.5 => ...`"),
                );
                return Pat::Wild;
            }
            ast::ExprKind::Char(_) => {
                self.unsupported("the `char` type is", 4, span);
                return Pat::Wild;
            }
            ast::ExprKind::None => {
                if matches!(ty, Type::Optional(_)) {
                    return Pat::None;
                }
                self.report(Diagnostic::error(
                    "E0202",
                    format!(
                        "this pattern is `none`, but the value matched is {}",
                        self.a_type(ty)
                    ),
                    span,
                ));
                return Pat::Wild;
            }
            _ => match self.int_pattern(expr) {
                Some(value) => (Type::Int, Pat::Int(value)),
                None => {
                    self.report(Diagnostic::error(
                        "E0210",
                        "this number does not fit in an `int`",
                        span,
                    ));
                    return Pat::Wild;
                }
            },
        };
        if found != ty {
            self.report(Diagnostic::error(
                "E0202",
                format!(
                    "this pattern is {}, but the value matched is {}",
                    self.a_type(found),
                    self.a_type(ty)
                ),
                span,
            ));
            return Pat::Wild;
        }
        pat
    }

    /// Checks a pattern against the type of the value it matches. Names it
    /// binds become locals of the current scope.
    fn pattern(&mut self, pattern: &ast::Pattern, ty: Type, bound: &mut Vec<String>) -> Pat {
        let span = pattern.span;
        if ty == Type::Error {
            self.bind_unsupported(pattern);
            return Pat::Wild;
        }
        match &pattern.kind {
            ast::PatternKind::Wildcard => Pat::Wild,
            ast::PatternKind::Name(name) => {
                if matches!(name.as_str(), "Some" | "Ok" | "Err")
                    && let Some(pat) = self.wrapper_pattern(name, &[], ty, span, bound)
                {
                    return pat;
                }
                if let Type::Enum(id) = ty
                    && let Some(variant) = self.variant_index(id, name)
                {
                    return self.variant_pattern(id, variant, &[], span, bound);
                }
                if let Some(Binding::Const(literal)) = self.lookup(name) {
                    let (kind, lit_ty) = (literal.kind, literal.ty);
                    return match kind {
                        ExprKind::Int(v) if ty == Type::Int => Pat::Int(v),
                        ExprKind::Bool(v) if ty == Type::Bool => Pat::Bool(v),
                        ExprKind::Str(v) if ty == Type::Str => Pat::Str(v),
                        ExprKind::Float(_) => {
                            self.report(
                                Diagnostic::error("E0225", "a `float` cannot be a pattern", span)
                                    .with_help("floats are not exact; use a guard instead"),
                            );
                            Pat::Wild
                        }
                        _ => {
                            self.report(Diagnostic::error(
                                "E0202",
                                format!(
                                    "the constant `{name}` is {}, but the value matched is {}",
                                    self.a_type(lit_ty),
                                    self.a_type(ty)
                                ),
                                span,
                            ));
                            Pat::Wild
                        }
                    };
                }
                if let Type::Enum(id) = ty
                    && name.starts_with(char::is_uppercase)
                {
                    // A typo in a variant would otherwise bind a name and match everything.
                    self.no_variant(id, name, span);
                    self.new_local(name, Type::Error, false);
                    return Pat::Wild;
                }
                if bound.contains(name) {
                    self.report(Diagnostic::error(
                        "E0207",
                        format!("the name `{name}` is bound twice in this pattern"),
                        span,
                    ));
                }
                bound.push(name.clone());
                Pat::Bind(self.declare_at(name, ty, false, "let", span))
            }
            ast::PatternKind::Path(path) => match self.pattern_variant(path, ty, span) {
                Some((id, variant)) => self.variant_pattern(id, variant, &[], span, bound),
                None => Pat::Wild,
            },
            ast::PatternKind::Variant { path, fields } => {
                if let [only] = path.as_slice()
                    && let Some(pat) = self.wrapper_pattern(&only.name, fields, ty, span, bound)
                {
                    return pat;
                }
                match self.pattern_variant(path, ty, span) {
                    Some((id, variant)) => self.variant_pattern(id, variant, fields, span, bound),
                    None => {
                        fields.iter().for_each(|p| self.bind_unsupported(p));
                        Pat::Wild
                    }
                }
            }
            ast::PatternKind::Literal(expr) => self.literal_pattern(expr, ty, span),
            ast::PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                if ty != Type::Int {
                    self.report(Diagnostic::error(
                        "E0202",
                        format!(
                            "a range pattern matches an `int`, but the value matched is {}",
                            self.a_type(ty)
                        ),
                        span,
                    ));
                    return Pat::Wild;
                }
                let (Some(a), Some(b)) = (self.int_pattern(start), self.int_pattern(end)) else {
                    self.report(Diagnostic::error(
                        "E0202",
                        "the ends of a range pattern should be `int` numbers",
                        span,
                    ));
                    return Pat::Wild;
                };
                if a > b || (a == b && !inclusive) {
                    self.report(
                        Diagnostic::error("E0230", "this range pattern matches nothing", span)
                            .with_help("the start must come before the end"),
                    );
                    return Pat::Wild;
                }
                Pat::Range {
                    start: a,
                    end: b,
                    inclusive: *inclusive,
                }
            }
            ast::PatternKind::Tuple(items) => {
                let elems: Option<Vec<Type>> = match ty {
                    Type::Struct(id) if self.structs[id].is_tuple => {
                        Some(self.structs[id].fields.iter().map(|f| f.ty).collect())
                    }
                    _ => None,
                };
                match elems {
                    Some(elems) if elems.len() == items.len() => Pat::Tuple(
                        items
                            .iter()
                            .zip(elems)
                            .map(|(p, ty)| self.pattern(p, ty, bound))
                            .collect(),
                    ),
                    Some(elems) => {
                        self.report(
                            Diagnostic::error(
                                "E0345",
                                format!(
                                    "the tuple has {} elements, and the pattern has {}",
                                    elems.len(),
                                    items.len()
                                ),
                                span,
                            )
                            .with_help(
                                "write one pattern for each element, `_` for those you do not need",
                            ),
                        );
                        items.iter().for_each(|p| self.bind_unsupported(p));
                        Pat::Wild
                    }
                    None => {
                        if ty != Type::Error {
                            self.report(Diagnostic::error(
                                "E0345",
                                format!("a tuple pattern cannot match a `{}`", self.tn(ty)),
                                span,
                            ));
                        }
                        items.iter().for_each(|p| self.bind_unsupported(p));
                        Pat::Wild
                    }
                }
            }
            ast::PatternKind::Or(alts) => {
                let before = bound.len();
                let alts: Vec<Pat> = alts.iter().map(|p| self.pattern(p, ty, bound)).collect();
                if bound.len() != before {
                    self.unsupported("names in `|` patterns are", 4, span);
                }
                Pat::Or(alts)
            }
        }
    }

    // -----------------------------------------------------------------------
    // Lists
    // -----------------------------------------------------------------------

    /// `[a, b, c]`. Its type is a list of the type of the elements; `[]` has
    /// none until it is used where a list type is known.
    fn list_literal(&mut self, items: &[ast::Expr], span: Span, elem: Option<Type>) -> Expr {
        let values: Vec<Expr> = items.iter().map(|i| self.expr_expecting(i, elem)).collect();
        let first = values
            .iter()
            .map(|v| v.ty)
            .find(|ty| !matches!(ty, Type::EmptyList | Type::NoneLit | Type::Error));
        let Some(elem) = first else {
            // Empty, or only `[]` and `none` inside: the context decides.
            let all_unknown = values
                .iter()
                .all(|v| matches!(v.ty, Type::EmptyList | Type::NoneLit));
            return Expr {
                kind: ExprKind::List(values),
                ty: if all_unknown {
                    Type::EmptyList
                } else {
                    Type::Error
                },
                span,
            };
        };
        if !elem.has_value() {
            for value in &values {
                self.expect_value(value);
            }
            return error_expr(span);
        }
        // Objects of different classes: the list takes the interface it is used
        // as (`let xs: []Shape = [Square(..), Circle(..)]`) from its context.
        if values
            .iter()
            .all(|v| matches!(v.ty, Type::Class(_) | Type::NoneLit))
            && values.iter().any(|v| v.ty != elem && v.ty != Type::NoneLit)
        {
            return Expr {
                kind: ExprKind::List(values),
                ty: Type::EmptyList,
                span,
            };
        }
        // `[1, none]` is a list of `?int`.
        let elem =
            if values.iter().any(|v| v.ty == Type::NoneLit) && !matches!(elem, Type::Optional(_)) {
                self.optional_of(elem)
            } else {
                elem
            };
        let values: Vec<Expr> = values
            .into_iter()
            .map(|v| self.coerce(v, elem, "the list element"))
            .collect();
        let ty = self.list_of(elem);
        Expr {
            kind: ExprKind::List(values),
            ty,
            span,
        }
    }

    /// `list[i]`; a negative `i` counts from the end.
    fn index_expr(&mut self, base: &ast::Expr, items: &[ast::Expr], span: Span) -> Expr {
        let list = self.expr(base);
        let indexes: Vec<Expr> = items.iter().map(|i| self.expr(i)).collect();
        let [index] = <[Expr; 1]>::try_from(indexes).unwrap_or_else(|v| {
            let first = v.first().map_or(span, |e| e.span);
            self.report(
                Diagnostic::error("E0243", "an index is a single value", first)
                    .with_help("`xs[i]` takes one index"),
            );
            [error_expr(span)]
        });
        match list.ty {
            Type::List(id) => {
                let index = self.coerce(index, Type::Int, "the index");
                Expr {
                    kind: ExprKind::Index {
                        list: Box::new(list),
                        index: Box::new(index),
                    },
                    ty: self.lists[id],
                    span,
                }
            }
            Type::Map(id) => {
                let key = self.maps[id].0;
                let index = self.coerce(index, key, "the key");
                Expr {
                    kind: ExprKind::Index {
                        list: Box::new(list),
                        index: Box::new(index),
                    },
                    ty: self.maps[id].1,
                    span,
                }
            }
            Type::Error => error_expr(span),
            Type::Str => {
                let index = self.coerce(index, Type::Int, "the index");
                Expr {
                    kind: ExprKind::Builtin(Builtin::StrOp {
                        op: "at",
                        recv: Box::new(list),
                        args: vec![index],
                    }),
                    ty: Type::Str,
                    span,
                }
            }
            ty => {
                self.report(
                    Diagnostic::error(
                        "E0201",
                        format!("cannot index `{}`", self.tn(ty)),
                        base.span,
                    )
                    .with_help(if matches!(ty, Type::Optional(_)) {
                        "it may be `none`: unwrap it first with `if let`"
                    } else {
                        "only lists can be indexed"
                    }),
                );
                error_expr(span)
            }
        }
    }

    /// `list[a:b]`, `list[:b]`, `list[a:]`: a new list.
    fn slice_expr(
        &mut self,
        base: &ast::Expr,
        start: Option<&ast::Expr>,
        end: Option<&ast::Expr>,
        span: Span,
    ) -> Expr {
        let list = self.expr(base);
        let bound = |c: &mut Self, e: Option<&ast::Expr>, what: &str| {
            e.map(|e| {
                let value = c.expr(e);
                Box::new(c.coerce(value, Type::Int, what))
            })
        };
        let start = bound(self, start, "the start of the slice");
        let end = bound(self, end, "the end of the slice");
        match list.ty {
            Type::List(_) => Expr {
                ty: list.ty,
                kind: ExprKind::Slice {
                    list: Box::new(list),
                    start,
                    end,
                },
                span,
            },
            Type::Error => error_expr(span),
            Type::Str => {
                let bound = |b: Option<Box<Expr>>| match b {
                    Some(value) => (true, *value),
                    None => (
                        false,
                        Expr {
                            kind: ExprKind::Int(0),
                            ty: Type::Int,
                            span,
                        },
                    ),
                };
                let flag = |on: bool| Expr {
                    kind: ExprKind::Bool(on),
                    ty: Type::Bool,
                    span,
                };
                let (has_start, start) = bound(start);
                let (has_end, end) = bound(end);
                Expr {
                    kind: ExprKind::Builtin(Builtin::StrOp {
                        op: "slice",
                        recv: Box::new(list),
                        args: vec![flag(has_start), start, flag(has_end), end],
                    }),
                    ty: Type::Str,
                    span,
                }
            }
            ty => {
                self.report(
                    Diagnostic::error(
                        "E0201",
                        format!("cannot slice `{}`", self.tn(ty)),
                        base.span,
                    )
                    .with_help("only lists can be sliced"),
                );
                error_expr(span)
            }
        }
    }

    /// `push`, `pop` and `clear` on a list. They change it, so it must be a `var`.
    /// The methods of `string`: name, parameter types, result type, runtime name.
    fn string_method_table(&mut self, name: &str) -> Option<(Vec<Type>, Type, &'static str)> {
        let list = self.list_of(Type::Str);
        let found_index = self.optional_of(Type::Int);
        Some(match name {
            "contains" => (vec![Type::Str], Type::Bool, "contains"),
            "starts_with" => (vec![Type::Str], Type::Bool, "starts_with"),
            "ends_with" => (vec![Type::Str], Type::Bool, "ends_with"),
            "index_of" => (vec![Type::Str], found_index, "index_of"),
            "trim" => (vec![], Type::Str, "trim"),
            "upper" => (vec![], Type::Str, "upper"),
            "lower" => (vec![], Type::Str, "lower"),
            "replace" => (vec![Type::Str, Type::Str], Type::Str, "replace"),
            "repeat" => (vec![Type::Int], Type::Str, "repeat"),
            "reverse" => (vec![], Type::Str, "reverse"),
            "split" => (vec![Type::Str], list, "split"),
            _ => return None,
        })
    }

    /// Checks the arguments of a built-in method: how many, and their types.
    fn builtin_args(
        &mut self,
        name: &ast::Ident,
        args: &[ast::Arg],
        params: &[Type],
        span: Span,
    ) -> Option<Vec<Expr>> {
        let values: Vec<Expr> = args.iter().map(|a| self.expr(&a.value)).collect();
        if values.len() != params.len() || args.iter().any(|a| a.name.is_some()) {
            let plural = if params.len() == 1 { "" } else { "s" };
            self.report(Diagnostic::error(
                "E0215",
                format!(
                    "`{}` takes {} argument{plural}, but {} were given",
                    name.name,
                    params.len(),
                    values.len()
                ),
                span,
            ));
            return None;
        }
        Some(
            values
                .into_iter()
                .zip(params)
                .map(|(v, &ty)| self.coerce(v, ty, "the argument"))
                .collect(),
        )
    }

    /// `d.seconds()`, `d.millis()`, `d.nanos()`
    fn duration_method(
        &mut self,
        receiver: Expr,
        name: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let (ret, c) = match name.name.as_str() {
            "seconds" => (Type::Float, "dur_seconds"),
            "millis" => (Type::Int, "dur_millis"),
            "nanos" => (Type::Int, "dur_nanos"),
            other => {
                let mut diagnostic = Diagnostic::error(
                    "E0222",
                    format!("`Duration` has no method named `{other}`"),
                    name.span,
                );
                diagnostic = match closest(other, ["seconds", "millis", "nanos"].into_iter()) {
                    Some(similar) => diagnostic.with_help(format!("did you mean `{similar}`?")),
                    None => {
                        diagnostic.with_help("durations have `seconds()`, `millis()` and `nanos()`")
                    }
                };
                self.report(diagnostic);
                for arg in args {
                    self.expr(&arg.value);
                }
                return error_expr(span);
            }
        };
        if self.builtin_args(name, args, &[], span).is_none() {
            return error_expr(span);
        }
        Expr {
            kind: ExprKind::Builtin(Builtin::Std {
                name: c,
                args: vec![receiver],
            }),
            ty: ret,
            span,
        }
    }

    fn string_method(
        &mut self,
        receiver: Expr,
        name: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let Some((params, ret, op)) = self.string_method_table(&name.name) else {
            let names = [
                "contains",
                "starts_with",
                "ends_with",
                "index_of",
                "trim",
                "upper",
                "lower",
                "replace",
                "repeat",
                "reverse",
                "split",
            ];
            let mut diagnostic = Diagnostic::error(
                "E0222",
                format!("`string` has no method named `{}`", name.name),
                name.span,
            );
            diagnostic = match closest(&name.name, names.into_iter()) {
                Some(similar) => diagnostic.with_help(format!("did you mean `{similar}`?")),
                None => diagnostic.with_help(format!(
                    "strings have {}, and `.len`",
                    names.map(|n| format!("`{n}`")).join(", ")
                )),
            };
            self.report(diagnostic);
            for arg in args {
                self.expr(&arg.value);
            }
            return error_expr(span);
        };
        let Some(args) = self.builtin_args(name, args, &params, span) else {
            return error_expr(span);
        };
        Expr {
            kind: ExprKind::Builtin(Builtin::StrOp {
                op,
                recv: Box::new(receiver),
                args,
            }),
            ty: ret,
            span,
        }
    }

    fn list_method(
        &mut self,
        list: Expr,
        id: usize,
        base: &ast::Expr,
        name: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let elem = self.lists[id];
        if name.name == "join" && elem == Type::Str {
            let Some(args) = self.builtin_args(name, args, &[Type::Str], span) else {
                return error_expr(span);
            };
            return Expr {
                kind: ExprKind::Builtin(Builtin::StrOp {
                    op: "join",
                    recv: Box::new(list),
                    args,
                }),
                ty: Type::Str,
                span,
            };
        }
        let wanted = match name.name.as_str() {
            "push" => 1,
            "pop" | "clear" => 0,
            other => {
                let mut diagnostic = Diagnostic::error(
                    "E0222",
                    format!("`{}` has no method named `{other}`", self.tn(list.ty)),
                    name.span,
                );
                if let Some(similar) = closest(other, ["push", "pop", "clear"].into_iter()) {
                    diagnostic = diagnostic.with_help(format!("did you mean `{similar}`?"));
                } else {
                    diagnostic =
                        diagnostic.with_help("lists have `push`, `pop`, `clear` and `.len`");
                }
                self.report(diagnostic);
                for arg in args {
                    self.expr(&arg.value);
                }
                return error_expr(span);
            }
        };
        let values: Vec<Expr> = args.iter().map(|a| self.expr(&a.value)).collect();
        if values.len() != wanted || args.iter().any(|a| a.name.is_some()) {
            let plural = if wanted == 1 { "" } else { "s" };
            self.report(Diagnostic::error(
                "E0215",
                format!(
                    "`{}` takes {wanted} argument{plural}, but {} were given",
                    name.name,
                    values.len()
                ),
                span,
            ));
            return error_expr(span);
        }
        match as_place(&list) {
            Some(place) => self.check_mutable(&place, base.span, Some(&name.name)),
            None => self.report(
                Diagnostic::error(
                    "E0206",
                    format!(
                        "cannot call `{}` on a list that is not stored in a variable",
                        name.name
                    ),
                    base.span,
                )
                .with_help("store the list with `var` first"),
            ),
        }
        let list = Box::new(list);
        match name.name.as_str() {
            "push" => {
                let value = values.into_iter().next().unwrap();
                let value = self.coerce(value, elem, "the new element");
                Expr {
                    kind: ExprKind::Builtin(Builtin::Push {
                        list,
                        value: Box::new(value),
                    }),
                    ty: Type::Void,
                    span,
                }
            }
            "pop" => Expr {
                kind: ExprKind::Builtin(Builtin::Pop(list)),
                ty: self.optional_of(elem),
                span,
            },
            _ => Expr {
                kind: ExprKind::Builtin(Builtin::Clear(list)),
                ty: Type::Void,
                span,
            },
        }
    }

    // -----------------------------------------------------------------------
    // Maps and sets
    // -----------------------------------------------------------------------

    /// Whether `name` stands for the built-in `map` / `set` and not a type of the program.
    fn lookup_type_shadow(&self, name: &str) -> Option<()> {
        (self.struct_ids.contains_key(name) || self.enum_ids.contains_key(name)).then_some(())
    }

    /// `{"a": 1, "b": 2}`. `{}` has no type until it is used where one is known.
    fn map_literal(
        &mut self,
        entries: &[(ast::Expr, ast::Expr)],
        span: Span,
        value_hint: Option<Type>,
    ) -> Expr {
        let pairs: Vec<(Expr, Expr)> = entries
            .iter()
            .map(|(k, v)| (self.expr(k), self.expr_expecting(v, value_hint)))
            .collect();
        let unknown = |t: Type| {
            matches!(
                t,
                Type::EmptyList | Type::EmptyMap | Type::NoneLit | Type::Error
            )
        };
        let key = pairs.iter().map(|p| p.0.ty).find(|&t| !unknown(t));
        let value = pairs.iter().map(|p| p.1.ty).find(|&t| !unknown(t));
        if pairs.is_empty() {
            return Expr {
                kind: ExprKind::Map(pairs),
                ty: Type::EmptyMap,
                span,
            };
        }
        let Some(key) = key else {
            for (k, _) in &pairs {
                self.expect_value(k);
            }
            return error_expr(span);
        };
        if !self.check_key(key, pairs[0].0.span) {
            return error_expr(span);
        }
        let Some(value) = value else {
            // Only `[]`, `{}` or `none` as values: the context decides.
            return Expr {
                kind: ExprKind::Map(pairs),
                ty: Type::EmptyMap,
                span,
            };
        };
        if !value.has_value() {
            for (_, v) in &pairs {
                self.expect_value(v);
            }
            return error_expr(span);
        }
        let value = if pairs.iter().any(|p| p.1.ty == Type::NoneLit)
            && !matches!(value, Type::Optional(_))
        {
            self.optional_of(value)
        } else {
            value
        };
        let pairs: Vec<(Expr, Expr)> = pairs
            .into_iter()
            .map(|(k, v)| {
                (
                    self.coerce(k, key, "the key"),
                    self.coerce(v, value, "the value"),
                )
            })
            .collect();
        let ty = self.map_of(key, value);
        Expr {
            kind: ExprKind::Map(pairs),
            ty,
            span,
        }
    }

    /// `get`, `has`, `remove`, `clear` on a map; `add`, `has`, `remove`, `clear` on a set.
    fn map_method(
        &mut self,
        coll: Expr,
        base: &ast::Expr,
        name: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let (key, is_set) = match coll.ty {
            Type::Map(id) => (self.maps[id].0, false),
            Type::Set(id) => (self.sets[id], true),
            _ => unreachable!(),
        };
        let methods: &[&str] = if is_set {
            &["add", "has", "remove", "clear"]
        } else {
            &["get", "has", "remove", "clear"]
        };
        let wanted = match name.name.as_str() {
            "clear" => 0,
            m if methods.contains(&m) => 1,
            other => {
                let mut diagnostic = Diagnostic::error(
                    "E0222",
                    format!("`{}` has no method named `{other}`", self.tn(coll.ty)),
                    name.span,
                );
                diagnostic = match closest(other, methods.iter().copied()) {
                    Some(similar) => diagnostic.with_help(format!("did you mean `{similar}`?")),
                    None => diagnostic.with_help(format!(
                        "it has {} and `.len`",
                        methods
                            .iter()
                            .map(|m| format!("`{m}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                };
                self.report(diagnostic);
                for arg in args {
                    self.expr(&arg.value);
                }
                return error_expr(span);
            }
        };
        let values: Vec<Expr> = args.iter().map(|a| self.expr(&a.value)).collect();
        if values.len() != wanted || args.iter().any(|a| a.name.is_some()) {
            let plural = if wanted == 1 { "" } else { "s" };
            self.report(Diagnostic::error(
                "E0215",
                format!(
                    "`{}` takes {wanted} argument{plural}, but {} were given",
                    name.name,
                    values.len()
                ),
                span,
            ));
            return error_expr(span);
        }
        let changes = matches!(name.name.as_str(), "add" | "remove" | "clear");
        if changes {
            match as_place(&coll) {
                Some(place) => self.check_mutable(&place, base.span, Some(&name.name)),
                None => self.report(
                    Diagnostic::error(
                        "E0206",
                        format!(
                            "cannot call `{}` on a value that is not stored in a variable",
                            name.name
                        ),
                        base.span,
                    )
                    .with_help("store it with `var` first"),
                ),
            }
        }
        let coll_box = Box::new(coll.clone());
        let key_arg = values
            .into_iter()
            .next()
            .map(|v| Box::new(self.coerce(v, key, if is_set { "the value" } else { "the key" })));
        let (builtin, ty) = match (name.name.as_str(), key_arg) {
            ("get", Some(key)) => {
                let Type::Map(id) = coll.ty else {
                    unreachable!()
                };
                let value = self.maps[id].1;
                (
                    Builtin::MapGet { map: coll_box, key },
                    self.optional_of(value),
                )
            }
            ("has", Some(key)) => (
                Builtin::Has {
                    coll: coll_box,
                    key,
                },
                Type::Bool,
            ),
            ("remove", Some(key)) => (
                Builtin::Remove {
                    coll: coll_box,
                    key,
                },
                Type::Bool,
            ),
            ("add", Some(value)) => (
                Builtin::SetAdd {
                    set: coll_box,
                    value,
                },
                Type::Void,
            ),
            _ => (Builtin::Clear(coll_box), Type::Void),
        };
        Expr {
            kind: ExprKind::Builtin(builtin),
            ty,
            span,
        }
    }

    // -----------------------------------------------------------------------
    // Optionals and errors
    // -----------------------------------------------------------------------

    /// Whether a value of `ty` is, or holds, a `Secret`: a struct, enum, optional, result, list, map or set with one
    /// inside. Such a value can never be shown, compared or turned into text.
    fn holds_secret(&self, ty: Type) -> bool {
        self.holds_secret_in(ty, &mut Vec::new())
    }

    fn holds_secret_in(&self, ty: Type, seen: &mut Vec<Type>) -> bool {
        match ty {
            Type::Secret => true,
            _ if seen.contains(&ty) => false,
            Type::Struct(id) | Type::Class(id) => {
                seen.push(ty);
                self.structs[id]
                    .fields
                    .iter()
                    .any(|f| self.holds_secret_in(f.ty, seen))
            }
            Type::Enum(id) => {
                seen.push(ty);
                self.enums[id]
                    .variants
                    .iter()
                    .flat_map(|v| &v.fields)
                    .any(|f| self.holds_secret_in(f.ty, seen))
            }
            Type::Optional(id) => self.holds_secret_in(self.optionals[id], seen),
            Type::Result(id) => self.holds_secret_in(self.results[id], seen),
            Type::List(id) => self.holds_secret_in(self.lists[id], seen),
            Type::Set(id) => self.holds_secret_in(self.sets[id], seen),
            Type::Map(id) => {
                let (key, value) = self.maps[id];
                self.holds_secret_in(key, seen) || self.holds_secret_in(value, seen)
            }
            _ => false,
        }
    }

    /// `print`, interpolation and `string(x)` can show a value of `ty`: it is printable and holds no secret.
    fn printable(&self, ty: Type) -> bool {
        ty.is_printable() && !self.holds_secret(ty)
    }

    /// The error for showing a value that is, or holds, a secret (E0320).
    fn secret_shown(&self, what: &str, ty: Type, span: Span) -> Diagnostic {
        let name = self.tn(ty);
        let message = if ty == Type::Secret {
            format!("{what} cannot show a `{name}`")
        } else {
            format!("{what} cannot show a `{name}`: it holds a `Secret[string]`")
        };
        Diagnostic::error("E0320", message, span).with_help(
            "a secret is never turned into text by accident; read it with `.expose()` if you mean to",
        )
    }

    /// Types `==` can compare: not `void`, errors or results, and no optional of them.
    fn comparable(&self, ty: Type) -> bool {
        self.comparable_in(ty, &mut Vec::new())
    }

    /// `seen` holds the structs and enums being looked at: one that holds itself through a list or a map (a tree) is
    /// comparable if its other parts are.
    fn comparable_in(&self, ty: Type, seen: &mut Vec<Type>) -> bool {
        match ty {
            Type::Void
            | Type::Never
            | Type::Failure
            | Type::Result(_)
            | Type::NoneLit
            | Type::Fn(_) => false,
            Type::Optional(id) => self.comparable_in(self.optionals[id], seen),
            Type::List(id) => self.comparable_in(self.lists[id], seen),
            Type::Map(id) => self.comparable_in(self.maps[id].1, seen),
            Type::EmptyList | Type::EmptyMap => false,
            Type::Struct(id) | Type::Enum(id) => {
                if seen.contains(&ty) {
                    return true;
                }
                seen.push(ty);
                let ok = if matches!(ty, Type::Struct(_)) {
                    self.structs[id]
                        .fields
                        .iter()
                        .all(|f| self.comparable_in(f.ty, seen))
                } else {
                    self.enums[id]
                        .variants
                        .iter()
                        .all(|v| v.fields.iter().all(|f| self.comparable_in(f.ty, seen)))
                };
                seen.pop();
                ok
            }
            _ => true,
        }
    }

    /// For `==`: `x == none` and `x == 5` with `x: ?int` compare two `?int`.
    fn align_optionals(&mut self, mut lhs: Expr, mut rhs: Expr) -> (Expr, Expr) {
        if matches!(lhs.ty, Type::Optional(_))
            && rhs.ty != lhs.ty
            && self.convertible(rhs.ty, lhs.ty)
        {
            rhs = self.coerce(rhs, lhs.ty, "the right side");
        } else if matches!(rhs.ty, Type::Optional(_))
            && lhs.ty != rhs.ty
            && self.convertible(lhs.ty, rhs.ty)
        {
            lhs = self.coerce(lhs, rhs.ty, "the left side");
        }
        (lhs, rhs)
    }

    /// `a ?? b`: `a` when it is there, else `b`.
    fn coalesce(&mut self, lhs: Expr, rhs: Expr, span: Span) -> Expr {
        let Type::Optional(id) = lhs.ty else {
            if lhs.ty != Type::Error {
                self.report(
                    Diagnostic::error(
                        "E0201",
                        format!(
                            "`??` needs an optional on its left, but this is {}",
                            self.a_type(lhs.ty)
                        ),
                        lhs.span,
                    )
                    .with_help(
                        "only a `?T` can be `none`, so only it has something to fall back from",
                    ),
                );
            }
            return error_expr(span);
        };
        let inner = self.optionals[id];
        if rhs.ty == Type::Error {
            return error_expr(span);
        }
        // `a ?? b` with `b` optional too stays optional: `a ?? b ?? 0`.
        let (rhs, ty) = if rhs.ty == lhs.ty || rhs.ty == Type::NoneLit {
            (self.coerce(rhs, lhs.ty, "the fallback"), lhs.ty)
        } else {
            let rhs = self.coerce(rhs, inner, "the fallback");
            let ty = if rhs.ty == inner { inner } else { Type::Error };
            (rhs, ty)
        };
        Expr {
            kind: ExprKind::Coalesce {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            ty,
            span,
        }
    }

    /// `value?`: the value inside, or return `none` or the error at once.
    fn try_expr(&mut self, inner: &ast::Expr, span: Span) -> Expr {
        let value = self.expr(inner);
        if self.defer_depth > 0 {
            self.report(
                Diagnostic::error("E0220", "`?` cannot leave a `defer`", span)
                    .with_help("deferred code runs while a block ends, so it must run to its end"),
            );
        }
        let (ty, same_kind) = match value.ty {
            Type::Error => return error_expr(span),
            Type::Optional(id) => (
                self.optionals[id],
                matches!(self.ret, Type::Optional(_) | Type::Error),
            ),
            Type::Result(id) => (
                self.results[id],
                matches!(self.ret, Type::Result(_) | Type::Error),
            ),
            other => {
                self.report(
                    Diagnostic::error(
                        "E0233",
                        format!(
                            "`?` works on `?T` and `!T`, but this is {}",
                            self.a_type(other)
                        ),
                        value.span,
                    )
                    .with_help("a value that cannot be missing or fail needs no `?`"),
                );
                return error_expr(span);
            }
        };
        if !same_kind {
            let (what, wants) = if matches!(value.ty, Type::Optional(_)) {
                ("`none`", "an optional, like `-> ?T`")
            } else {
                ("the error", "a fallible type, like `-> !T`")
            };
            self.report(
                Diagnostic::error(
                    "E0232",
                    format!(
                        "`?` returns {what} to the caller, but this function returns `{}`",
                        self.tn(self.ret)
                    ),
                    span,
                )
                .with_help(format!(
                    "make the function return {wants}, or handle the value here"
                )),
            );
        }
        Expr {
            kind: ExprKind::Try(Box::new(value)),
            ty,
            span,
        }
    }

    /// `a?.b` and `a?.m(args)`: `none` when `a` is, else `b` (or the call) on what is inside.
    fn opt_chain(
        &mut self,
        value: Expr,
        base: &ast::Expr,
        name: &ast::Ident,
        args: Option<&[ast::Arg]>,
        span: Span,
    ) -> Expr {
        let inner = match value.ty {
            Type::Optional(id) => self.optionals[id],
            other => {
                for arg in args.unwrap_or(&[]) {
                    self.expr(&arg.value);
                }
                if other != Type::Error {
                    self.report(
                        Diagnostic::error(
                            "E0234",
                            format!(
                                "`?.` needs an optional on its left, but this is {}",
                                self.a_type(other)
                            ),
                            base.span,
                        )
                        .with_help(format!("use `.{}`; only a `?T` can be `none`", name.name)),
                    );
                }
                return error_expr(span);
            }
        };
        let tmp = self.hidden_local("chain", inner);
        let receiver = Expr {
            kind: ExprKind::Local(tmp),
            ty: inner,
            span: base.span,
        };
        let member = match args {
            None => self.field_of(receiver, name, span),
            Some(args) => self.method_call_on(receiver, base, name, args, span),
        };
        if member.ty == Type::Error {
            return error_expr(span);
        }
        let ty = match member.ty {
            Type::Void => Type::Void,
            Type::Optional(_) => member.ty,
            other => self.optional_of(other),
        };
        let present = match member.ty {
            Type::Void | Type::Optional(_) => member,
            _ => Expr {
                kind: ExprKind::Some(Box::new(member)),
                ty,
                span,
            },
        };
        let absent = if ty == Type::Void {
            Expr {
                kind: ExprKind::Block(Block::default()),
                ty: Type::Void,
                span,
            }
        } else {
            Expr {
                kind: ExprKind::None,
                ty,
                span,
            }
        };
        Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(value),
                arms: vec![
                    Arm {
                        pattern: Pat::Some(Box::new(Pat::Bind(tmp))),
                        guard: None,
                        body: present,
                    },
                    Arm {
                        pattern: Pat::None,
                        guard: None,
                        body: absent,
                    },
                ],
            },
            ty,
            span,
        }
    }

    /// `if let pattern = value { ... } else { ... }`, written as a `match` with two arms.
    /// With an optional or a fallible `value`, a pattern that is not `Some(..)`,
    /// `none`, `Ok(..)` or `Err(..)` matches the value inside.
    fn if_let(
        &mut self,
        pattern: &ast::Pattern,
        value: &ast::Expr,
        then_block: &ast::Block,
        else_branch: Option<&ast::Expr>,
        span: Span,
        as_value: bool,
    ) -> Expr {
        let scrutinee = self.expr(value);
        let sty = if self.expect_value(&scrutinee) {
            scrutinee.ty
        } else {
            Type::Error
        };
        self.push_scope();
        let mut bound = Vec::new();
        let explicit = matches!(
            &pattern.kind,
            ast::PatternKind::Variant { path, .. } if path.len() == 1 && matches!(path[0].name.as_str(), "Some" | "Ok" | "Err")
        ) || matches!(&pattern.kind, ast::PatternKind::Literal(e) if matches!(e.kind, ast::ExprKind::None))
            || matches!(&pattern.kind, ast::PatternKind::Name(n) if n == "Ok");
        let pat = match sty {
            Type::Optional(id) if !explicit => {
                let inner = self.optionals[id];
                Pat::Some(Box::new(self.pattern(pattern, inner, &mut bound)))
            }
            Type::Result(id) if !explicit => {
                let ok = self.results[id];
                if ok == Type::Void {
                    self.report(
                        Diagnostic::error("E0202", "a `!void` has no value to bind", pattern.span)
                            .with_help("use `Err(e)` to get the error"),
                    );
                    self.bind_unsupported(pattern);
                    Pat::Wild
                } else {
                    Pat::Ok(Some(Box::new(self.pattern(pattern, ok, &mut bound))))
                }
            }
            _ => self.pattern(pattern, sty, &mut bound),
        };
        let then_block = self.block(then_block, as_value);
        self.pop_scope();
        let else_branch = else_branch.map(|e| Box::new(self.expr_as(e, as_value)));
        let then_ty = then_block.ty();
        let ty = self.if_type(then_ty, else_branch.as_deref(), span, as_value);
        let then_expr = Expr {
            kind: ExprKind::Block(then_block),
            ty: then_ty,
            span,
        };
        let then_expr = self.coerce_join(then_expr, ty);
        let else_expr = match else_branch {
            Some(branch) => self.coerce_join(*branch, ty),
            None => Expr {
                kind: ExprKind::Block(Block::default()),
                ty: Type::Void,
                span,
            },
        };
        Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms: vec![
                    Arm {
                        pattern: pat,
                        guard: None,
                        body: then_expr,
                    },
                    Arm {
                        pattern: Pat::Wild,
                        guard: None,
                        body: else_expr,
                    },
                ],
            },
            ty,
            span,
        }
    }

    /// `Some(p)`, `Ok(p)`, `Err(p)` and `Ok` patterns, when `ty` is the type they are for.
    fn wrapper_pattern(
        &mut self,
        name: &str,
        fields: &[ast::Pattern],
        ty: Type,
        span: Span,
        bound: &mut Vec<String>,
    ) -> Option<Pat> {
        let (inner, expected) = match (name, ty) {
            ("Some", Type::Optional(id)) => (Some(self.optionals[id]), 1),
            ("Ok", Type::Result(id)) => {
                let ok = self.results[id];
                if ok == Type::Void {
                    (None, 0)
                } else {
                    (Some(ok), 1)
                }
            }
            ("Err", Type::Result(_)) => (Some(Type::Failure), 1),
            _ => return None,
        };
        if fields.len() != expected {
            let plural = if expected == 1 { "" } else { "s" };
            self.report(Diagnostic::error(
                "E0228",
                format!(
                    "`{name}` has {expected} field{plural}, but this pattern has {}",
                    fields.len()
                ),
                span,
            ));
            fields.iter().for_each(|p| self.bind_unsupported(p));
            return Some(Pat::Wild);
        }
        let sub = inner.map(|inner| Box::new(self.pattern(&fields[0], inner, bound)));
        Some(match (name, sub) {
            ("Some", Some(sub)) => Pat::Some(sub),
            ("Err", Some(sub)) => Pat::Err(sub),
            (_, sub) => Pat::Ok(sub),
        })
    }

    // -----------------------------------------------------------------------
    // Generics and interfaces
    // -----------------------------------------------------------------------

    fn name_is_generic_or_interface(&self, name: &str) -> bool {
        self.generic_fns.contains_key(name)
            || self.generic_types.contains_key(name)
            || self.interface_ids.contains_key(name)
    }

    /// The type parameter names of a generic struct or enum.
    fn generic_params_of(&self, name: &str) -> Vec<String> {
        let generics = match self.generic_types.get(name) {
            Some(GenericType::Struct(decl)) => &decl.generics,
            Some(GenericType::Enum(decl)) => &decl.generics,
            None => return Vec::new(),
        };
        generics.iter().map(|g| g.name.name.clone()).collect()
    }

    fn declare_generic_fn(&mut self, decl: &ast::FnDecl) {
        let name = &decl.name.name;
        let taken = BUILTINS.contains(&name.as_str())
            || self.function_ids.contains_key(name)
            || self.struct_ids.contains_key(name)
            || self.enum_ids.contains_key(name)
            || self.name_is_generic_or_interface(name);
        if taken {
            self.report(
                Diagnostic::error(
                    "E0213",
                    format!("`{name}` is already taken by another function, type or built-in"),
                    decl.name.span,
                )
                .with_help("choose another name for this function"),
            );
            return;
        }
        if name == "main" {
            self.report(Diagnostic::error(
                "E0212",
                "`main` cannot be generic",
                decl.name.span,
            ));
            return;
        }
        self.check_generic_params(&decl.generics);
        self.generic_fns.insert(name.clone(), decl.clone());
    }

    fn declare_generic_type(
        &mut self,
        name: &ast::Ident,
        generics: &[ast::GenericParam],
        kind: GenericType,
    ) {
        let taken = BUILTIN_TYPES.contains(&name.name.as_str())
            || self.struct_ids.contains_key(&name.name)
            || self.enum_ids.contains_key(&name.name)
            || self.function_ids.contains_key(&name.name)
            || self.name_is_generic_or_interface(&name.name);
        if taken {
            self.report(
                Diagnostic::error(
                    "E0213",
                    format!(
                        "`{}` is already taken by another type, function or built-in",
                        name.name
                    ),
                    name.span,
                )
                .with_help("choose another name for this type"),
            );
            return;
        }
        self.check_generic_params(generics);
        self.generic_types.insert(name.name.clone(), kind);
    }

    /// Type parameters have distinct names that no type already has.
    fn check_generic_params(&mut self, generics: &[ast::GenericParam]) {
        let mut seen: Vec<&str> = Vec::new();
        for generic in generics {
            if seen.contains(&generic.name.name.as_str()) {
                self.report(Diagnostic::error(
                    "E0207",
                    format!(
                        "the type parameter `{}` is declared twice",
                        generic.name.name
                    ),
                    generic.name.span,
                ));
            }
            seen.push(&generic.name.name);
        }
    }

    // ----- interfaces

    fn declare_interface(&mut self, decl: &ast::InterfaceDecl) -> Option<usize> {
        let name = &decl.name.name;
        if let Some(generic) = decl.generics.first() {
            self.unsupported("generic interfaces are", 4, generic.name.span);
            return None;
        }
        let taken = BUILTIN_TYPES.contains(&name.as_str())
            || self.interface_ids.contains_key(name)
            || self.struct_ids.contains_key(name)
            || self.enum_ids.contains_key(name);
        if taken {
            self.report(
                Diagnostic::error(
                    "E0213",
                    format!("`{name}` is already the name of a type, an interface or a built-in"),
                    decl.name.span,
                )
                .with_help("choose another name for this interface"),
            );
            return None;
        }
        let id = self.interfaces.len();
        self.interfaces.push(InterfaceInfo {
            name: name.clone(),
            methods: Vec::new(),
        });
        self.interface_ids.insert(name.clone(), id);
        self.interface_names.push(name.clone());
        Some(id)
    }

    fn interface_methods(&mut self, id: usize, decl: &ast::InterfaceDecl) {
        for method in &decl.methods {
            if method.body.is_some() {
                self.unsupported("default methods in interfaces are", 4, method.name.span);
            }
            if !method.generics.is_empty() {
                self.unsupported("generic methods are", 4, method.generics[0].name.span);
                continue;
            }
            if self.interfaces[id]
                .methods
                .iter()
                .any(|m| m.name == method.name.name)
            {
                self.report(Diagnostic::error(
                    "E0207",
                    format!("the method `{}` is declared twice", method.name.name),
                    method.name.span,
                ));
                continue;
            }
            let params: Vec<Type> = method
                .params
                .iter()
                .map(|p| self.resolve_type(&p.ty))
                .collect();
            let ret = match &method.ret {
                Some(ty) => self.resolve_type(ty),
                None => Type::Void,
            };
            self.interfaces[id].methods.push(InterfaceMethod {
                name: method.name.name.clone(),
                names: method.params.iter().map(|p| p.name.name.clone()).collect(),
                mutable: method.is_mut,
                params,
                ret,
            });
        }
    }

    /// `Ok` when `ty` has every method of the interface; else what is wrong.
    fn implements(&self, ty: Type, interface: usize) -> Result<(), String> {
        let methods = match ty {
            Type::Interface(i) if i == interface => return Ok(()),
            Type::Struct(id) | Type::Class(id) => &self.struct_info[id].methods,
            Type::Enum(id) => &self.enum_info[id].methods,
            other => {
                return Err(format!("{} has no methods", self.a_type(other)));
            }
        };
        for wanted in &self.interfaces[interface].methods {
            let Some(&func) = methods.get(&wanted.name) else {
                return Err(format!("it has no method `{}`", wanted.name));
            };
            let sig = &self.functions[func];
            let mutable = sig.receiver.is_some_and(|r| r.mutable);
            if mutable != wanted.mutable {
                let (has, wants) = if mutable {
                    ("mut fn", "fn")
                } else {
                    ("fn", "mut fn")
                };
                return Err(format!(
                    "`{}` is a `{has}`, but the interface wants a `{wants}`",
                    wanted.name
                ));
            }
            let have: Vec<Type> = sig.params.iter().map(|p| p.ty).collect();
            if have != wanted.params {
                let list = |types: &[Type]| {
                    types
                        .iter()
                        .map(|&t| self.tn(t))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                return Err(format!(
                    "`{}` takes ({}), but the interface wants ({})",
                    wanted.name,
                    list(&have),
                    list(&wanted.params)
                ));
            }
            if sig.ret != wanted.ret {
                return Err(format!(
                    "`{}` returns `{}`, but the interface wants `{}`",
                    wanted.name,
                    self.tn(sig.ret),
                    self.tn(wanted.ret)
                ));
            }
        }
        Ok(())
    }

    /// `struct S implements I`: `S` must have the methods of `I`.
    fn check_implements(&mut self, ty: Type, interface: &ast::TypeExpr) {
        let name = match &interface.kind {
            ast::TypeKind::Named { path, args } if path.len() == 1 && args.is_empty() => {
                path[0].name.clone()
            }
            _ => {
                self.report(Diagnostic::error(
                    "E0240",
                    "`implements` needs the name of an interface",
                    interface.span,
                ));
                return;
            }
        };
        let Some(&id) = self.interface_ids.get(&name) else {
            if !self.unsupported_names.contains(&name) {
                let mut diagnostic = Diagnostic::error(
                    "E0240",
                    format!("`{name}` is not an interface"),
                    interface.span,
                );
                if let Some(similar) = closest(&name, self.interface_ids.keys().map(String::as_str))
                {
                    diagnostic = diagnostic.with_help(format!("did you mean `{similar}`?"));
                }
                self.report(diagnostic);
            }
            return;
        };
        if let Err(reason) = self.implements(ty, id) {
            self.report(
                Diagnostic::error(
                    "E0239",
                    format!("`{}` does not implement `{name}`", self.tn(ty)),
                    interface.span,
                )
                .with_help(reason),
            );
        }
    }

    fn check_interface_bound(&mut self, ty: Type, interface: usize, param: &str, span: Span) {
        if let Err(reason) = self.implements(ty, interface) {
            let name = self.interfaces[interface].name.clone();
            self.report(
                Diagnostic::error(
                    "E0238",
                    format!(
                        "`{}` cannot be used for `{param}`, which must implement `{name}`",
                        self.tn(ty)
                    ),
                    span,
                )
                .with_help(reason),
            );
        }
    }

    /// Whether `ty` is allowed for a type parameter with this bound (`T: Comparable`).
    fn check_bound(&mut self, ty: Type, generic: &ast::GenericParam, span: Span) -> bool {
        let Some(bound) = &generic.bound else {
            return true;
        };
        let errors = self.diagnostics.len();
        let name = match &bound.kind {
            ast::TypeKind::Named { path, args } if path.len() == 1 && args.is_empty() => {
                path[0].name.as_str()
            }
            _ => {
                self.report(Diagnostic::error(
                    "E0237",
                    "a constraint is the name of an interface or of a built-in constraint",
                    bound.span,
                ));
                return false;
            }
        };
        let param = &generic.name.name;
        let (ok, wants) = match name {
            "Comparable" => (
                matches!(ty, Type::Int | Type::Float | Type::Str),
                "numbers and strings, which can be ordered with `<` and `>`",
            ),
            "Numeric" => (matches!(ty, Type::Int | Type::Float), "`int` and `float`"),
            "Equatable" => (self.comparable(ty), "types that can be compared with `==`"),
            other => {
                match self.interface_ids.get(other).copied() {
                    Some(id) if self.signatures_ready => self.check_interface_bound(ty, id, param, span),
                    Some(id) => self.late_bounds.push(LateBound {
                        ty,
                        interface: id,
                        param: param.clone(),
                        span,
                    }),
                    None => self.report(
                        Diagnostic::error("E0237", format!("unknown constraint `{other}`"), bound.span)
                            .with_help("a constraint is an interface, or `Comparable`, `Numeric` or `Equatable`"),
                    ),
                }
                return self.diagnostics.len() == errors;
            }
        };
        if !ok {
            self.report(
                Diagnostic::error(
                    "E0238",
                    format!(
                        "`{}` cannot be used for `{param}`, which must be `{name}`",
                        self.tn(ty)
                    ),
                    span,
                )
                .with_help(format!("`{name}` is for {wants}")),
            );
        }
        ok
    }

    // ----- instances

    /// `Pair[string, int]`: the struct or enum made from the generic.
    fn instantiate_type(&mut self, name: &str, targs: Vec<Type>, span: Span) -> Type {
        let key = (name.to_string(), targs.clone());
        if let Some(&ty) = self.type_instances.get(&key) {
            return ty;
        }
        let generic = self.generic_types[name].clone();
        let generics = match &generic {
            GenericType::Struct(decl) => decl.generics.clone(),
            GenericType::Enum(decl) => decl.generics.clone(),
        };
        if generics.len() != targs.len() {
            let wanted = generics.len();
            let plural = if wanted == 1 { "" } else { "s" };
            self.report(Diagnostic::error(
                "E0235",
                format!(
                    "`{name}` takes {wanted} type argument{plural}, but {} were given",
                    targs.len()
                ),
                span,
            ));
            return Type::Error;
        }
        let mut bounds_ok = true;
        for (generic, &ty) in generics.iter().zip(&targs) {
            bounds_ok &= self.check_bound(ty, generic, span);
        }
        if !bounds_ok {
            return Type::Error;
        }
        let env: HashMap<String, Type> = generics
            .iter()
            .map(|g| g.name.name.clone())
            .zip(targs.iter().copied())
            .collect();
        let shown: Vec<String> = targs.iter().map(|&t| self.tn(t)).collect();
        let full_name = format!("{name}[{}]", shown.join(", "));
        let saved = std::mem::replace(&mut self.type_env, env.clone());
        let ty = match generic {
            GenericType::Struct(decl) => {
                let id = self.structs.len();
                self.structs.push(StructDef {
                    name: full_name,
                    ..Default::default()
                });
                self.struct_info.push(StructInfo {
                    span: decl.name.span,
                    defaults: Vec::new(),
                    methods: HashMap::new(),
                });
                let ty = Type::Struct(id);
                self.type_instances.insert(key, ty);
                self.instance_args.insert(ty, (name.to_string(), targs));
                self.struct_fields(id, &decl);
                for member in &decl.members {
                    self.instance_member(member, ty, &env);
                }
                ty
            }
            GenericType::Enum(decl) => {
                let id = self.enums.len();
                self.enums.push(EnumDef {
                    name: full_name,
                    variants: Vec::new(),
                });
                self.enum_info.push(EnumInfo {
                    span: decl.name.span,
                    defaults: Vec::new(),
                    methods: HashMap::new(),
                });
                let ty = Type::Enum(id);
                self.type_instances.insert(key, ty);
                self.instance_args.insert(ty, (name.to_string(), targs));
                self.enum_variants(id, &decl);
                for member in &decl.methods {
                    self.instance_member(member, ty, &env);
                }
                ty
            }
        };
        self.type_env = saved;
        ty
    }

    /// A method of an instance: declared now, checked later with the type arguments.
    fn instance_member(&mut self, member: &ast::Member, owner: Type, env: &HashMap<String, Type>) {
        match &member.kind {
            ast::MemberKind::Method(method) if !method.generics.is_empty() => {
                self.unsupported("generic methods are", 4, method.generics[0].name.span)
            }
            ast::MemberKind::Method(method) => {
                let receiver = Receiver {
                    owner,
                    mutable: method.is_mut,
                };
                if let Some(id) = self.declare_fn(method, Some(receiver)) {
                    self.pending.push(Pending {
                        id,
                        decl: method.clone(),
                        env: env.clone(),
                    });
                }
            }
            ast::MemberKind::Init { .. } => {
                self.unsupported("`init` is", 5, member.span);
            }
            ast::MemberKind::Deinit(_) => {
                self.unsupported("`deinit` is", 5, member.span);
            }
            ast::MemberKind::Field(_) => {}
        }
    }

    /// `max[int]`: the function made from the generic `max`.
    fn instantiate_fn(&mut self, name: &str, targs: Vec<Type>, span: Span) -> Option<usize> {
        let key = (name.to_string(), targs.clone());
        if let Some(&id) = self.fn_instances.get(&key) {
            return Some(id);
        }
        let decl = self.generic_fns[name].clone();
        if decl.generics.len() != targs.len() {
            let wanted = decl.generics.len();
            let plural = if wanted == 1 { "" } else { "s" };
            self.report(Diagnostic::error(
                "E0235",
                format!(
                    "`{name}` takes {wanted} type argument{plural}, but {} were given",
                    targs.len()
                ),
                span,
            ));
            return None;
        }
        let mut bounds_ok = true;
        for (generic, &ty) in decl.generics.iter().zip(&targs) {
            bounds_ok &= self.check_bound(ty, generic, span);
        }
        if !bounds_ok {
            return None;
        }
        let env: HashMap<String, Type> = decl
            .generics
            .iter()
            .map(|g| g.name.name.clone())
            .zip(targs.iter().copied())
            .collect();
        let shown: Vec<String> = targs.iter().map(|&t| self.tn(t)).collect();
        let full_name = format!("{name}[{}]", shown.join(", "));
        let saved = std::mem::replace(&mut self.type_env, env.clone());
        let id = self.declare_fn_as(&decl, None, Some(&full_name));
        self.type_env = saved;
        let id = id?;
        self.fn_instances.insert(key, id);
        self.pending.push(Pending { id, decl, env });
        Some(id)
    }

    /// Learns what the type parameters are from a value of type `arg` passed
    /// where `pattern` is written.
    fn unify(
        &mut self,
        pattern: &ast::TypeExpr,
        arg: Type,
        generics: &[ast::GenericParam],
        bindings: &mut HashMap<String, Type>,
    ) {
        match &pattern.kind {
            ast::TypeKind::Named { path, args }
                if path.len() == 1 && matches!(path[0].name.as_str(), "map" | "set") =>
            {
                match (arg, args.as_slice()) {
                    (Type::Map(id), [key, value]) => {
                        let (k, v) = self.maps[id];
                        self.unify(key, k, generics, bindings);
                        self.unify(value, v, generics, bindings);
                    }
                    (Type::Set(id), [elem]) => {
                        let e = self.sets[id];
                        self.unify(elem, e, generics, bindings);
                    }
                    _ => {}
                }
            }
            ast::TypeKind::Named { path, args } if path.len() == 1 => {
                let name = &path[0].name;
                if args.is_empty() && generics.iter().any(|g| &g.name.name == name) {
                    if arg.has_value() {
                        bindings.entry(name.clone()).or_insert(arg);
                    }
                } else if !args.is_empty()
                    && let Some((generic, targs)) = self.instance_args.get(&arg).cloned()
                    && &generic == name
                    && targs.len() == args.len()
                {
                    for (pattern, targ) in args.iter().zip(targs) {
                        self.unify(pattern, targ, generics, bindings);
                    }
                }
            }
            ast::TypeKind::List(inner) => {
                if let Type::List(id) = arg {
                    let elem = self.lists[id];
                    self.unify(inner, elem, generics, bindings);
                }
            }
            ast::TypeKind::Optional(inner) => match arg {
                Type::Optional(id) => {
                    let inner_ty = self.optionals[id];
                    self.unify(inner, inner_ty, generics, bindings);
                }
                Type::NoneLit | Type::Error => {}
                other => self.unify(inner, other, generics, bindings),
            },
            ast::TypeKind::Fallible(inner) => match arg {
                Type::Result(id) => {
                    let inner_ty = self.results[id];
                    self.unify(inner, inner_ty, generics, bindings);
                }
                Type::Failure | Type::Error => {}
                other => self.unify(inner, other, generics, bindings),
            },
            _ => {}
        }
    }

    /// The type arguments learned from the arguments of a call, or `None` after
    /// reporting the parameters that stay unknown.
    fn infer(
        &mut self,
        what: &str,
        generics: &[ast::GenericParam],
        params: &[(&ast::TypeExpr, &str)],
        args: &[ast::Arg],
        values: &[Expr],
        span: Span,
    ) -> Option<Vec<Type>> {
        let mut bindings = HashMap::new();
        let mut positional = 0;
        for (arg, value) in args.iter().zip(values) {
            let index = match &arg.name {
                None => {
                    positional += 1;
                    positional - 1
                }
                Some(name) => params
                    .iter()
                    .position(|p| p.1 == name.name)
                    .unwrap_or(usize::MAX),
            };
            if let Some((pattern, _)) = params.get(index) {
                self.unify(pattern, value.ty, generics, &mut bindings);
            }
        }
        let missing: Vec<&str> = generics
            .iter()
            .map(|g| g.name.name.as_str())
            .filter(|name| !bindings.contains_key(*name))
            .collect();
        if !missing.is_empty() {
            let list: Vec<String> = missing.iter().map(|m| format!("`{m}`")).collect();
            let all: Vec<&str> = generics.iter().map(|g| g.name.name.as_str()).collect();
            self.report(
                Diagnostic::error(
                    "E0236",
                    format!(
                        "cannot tell what {} stand{} for in this use of `{what}`",
                        list.join(" and "),
                        if list.len() == 1 { "s" } else { "" }
                    ),
                    span,
                )
                .with_help(format!(
                    "write the types: `{what}[{}]`",
                    all.iter().map(|_| "...").collect::<Vec<_>>().join(", ")
                )),
            );
            return None;
        }
        Some(generics.iter().map(|g| bindings[&g.name.name]).collect())
    }

    /// `max(a, b)` with a generic `max`; `explicit` holds the types of `max[int](a, b)`.
    fn generic_call(
        &mut self,
        name: &str,
        explicit: Option<Vec<Type>>,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let decl = self.generic_fns[name].clone();
        let values: Vec<Expr> = args.iter().map(|a| self.expr(&a.value)).collect();
        let targs = match explicit {
            Some(targs) => targs,
            None => {
                let params: Vec<(&ast::TypeExpr, &str)> = decl
                    .params
                    .iter()
                    .map(|p| (&p.ty, p.name.name.as_str()))
                    .collect();
                match self.infer(name, &decl.generics, &params, args, &values, span) {
                    Some(targs) => targs,
                    None => return error_expr(span),
                }
            }
        };
        let Some(func) = self.instantiate_fn(name, targs, span) else {
            return error_expr(span);
        };
        let sig = self.functions[func].clone();
        match self.match_args_with(
            &sig.name,
            &sig.params,
            args,
            Some(values),
            span,
            ArgsOf::Function,
        ) {
            Some((args, order)) => Expr {
                kind: ExprKind::Call { func, args, order },
                ty: sig.ret,
                span,
            },
            None => error_expr(span),
        }
    }

    /// `Pair(first: 1, second: "a")` with a generic `Pair`, or `Pair[int, string](...)`.
    fn generic_construct(
        &mut self,
        name: &str,
        explicit: Option<Vec<Type>>,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let GenericType::Struct(decl) = self.generic_types[name].clone() else {
            return self.generic_variant_infer(name, None, explicit, args, span);
        };
        let values: Vec<Expr> = args.iter().map(|a| self.expr(&a.value)).collect();
        let targs = match explicit {
            Some(targs) => targs,
            None => {
                let fields: Vec<(&ast::TypeExpr, &str)> = decl
                    .members
                    .iter()
                    .filter_map(|m| match &m.kind {
                        ast::MemberKind::Field(f) => Some((&f.ty, f.name.name.as_str())),
                        _ => None,
                    })
                    .collect();
                match self.infer(name, &decl.generics, &fields, args, &values, span) {
                    Some(targs) => targs,
                    None => return error_expr(span),
                }
            }
        };
        match self.instantiate_type(name, targs, span) {
            Type::Struct(id) => self.construct_with(id, args, Some(values), span),
            _ => error_expr(span),
        }
    }

    /// `Maybe.Just(5)` or `Maybe[int].Nothing` with a generic enum. `variant` is
    /// `None` when the variant comes from `callee`; used for construction of enums
    /// by name only to report a clear error.
    fn generic_variant_infer(
        &mut self,
        name: &str,
        variant: Option<&ast::Ident>,
        explicit: Option<Vec<Type>>,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let Some(variant) = variant else {
            self.report(
                Diagnostic::error(
                    "E0209",
                    format!("`{name}` is an enum, not a function"),
                    span,
                )
                .with_help(format!("use one of its variants: `{name}.Variant(...)`")),
            );
            return error_expr(span);
        };
        let GenericType::Enum(decl) = self.generic_types[name].clone() else {
            return error_expr(span);
        };
        let values: Vec<Expr> = args.iter().map(|a| self.expr(&a.value)).collect();
        let targs = match explicit {
            Some(targs) => targs,
            None => {
                let Some(found) = decl.variants.iter().find(|v| v.name.name == variant.name) else {
                    let names: Vec<String> = decl
                        .variants
                        .iter()
                        .map(|v| format!("`{}`", v.name.name))
                        .collect();
                    self.report(
                        Diagnostic::error(
                            "E0222",
                            format!("the enum `{name}` has no variant named `{}`", variant.name),
                            variant.span,
                        )
                        .with_help(format!("its variants are {}", names.join(", "))),
                    );
                    return error_expr(span);
                };
                let params: Vec<(&ast::TypeExpr, &str)> = found
                    .fields
                    .iter()
                    .map(|f| (&f.ty, f.name.name.as_str()))
                    .collect();
                match self.infer(name, &decl.generics, &params, args, &values, span) {
                    Some(targs) => targs,
                    None => return error_expr(span),
                }
            }
        };
        match self.instantiate_type(name, targs, span) {
            Type::Enum(id) => self.variant_expr_with(id, variant, Some(args), Some(values), span),
            _ => error_expr(span),
        }
    }

    /// `Maybe` in `Maybe.Just(5)` or `Maybe[int]` in `Maybe[int].Nothing`.
    fn generic_enum_base(&mut self, base: &ast::Expr) -> Option<(String, Option<Vec<Type>>)> {
        let (name, items) = match &base.kind {
            ast::ExprKind::Name(name) => (name, None),
            ast::ExprKind::Index { expr, items } => match &expr.kind {
                ast::ExprKind::Name(name) => (name, Some(items)),
                _ => return None,
            },
            _ => return None,
        };
        if self.lookup(name).is_some()
            || !matches!(self.generic_types.get(name), Some(GenericType::Enum(_)))
        {
            return None;
        }
        let name = name.clone();
        let explicit = match items {
            None => None,
            Some(items) => Some(self.type_args_of(items)?),
        };
        Some((name, explicit))
    }

    /// The types written between brackets in an expression: `[int, string]`.
    fn type_args_of(&mut self, items: &[ast::Expr]) -> Option<Vec<Type>> {
        let mut types = Vec::with_capacity(items.len());
        for item in items {
            let Some(type_expr) = expr_as_type(item) else {
                self.report(Diagnostic::error("E0204", "this is not a type", item.span));
                return None;
            };
            let ty = self.resolve_type(&type_expr);
            if ty == Type::Error {
                return None;
            }
            types.push(ty);
        }
        Some(types)
    }

    /// `f[int](x)`, `Pair[int, string](...)`: a call with its type arguments written out.
    fn call_with_type_args(
        &mut self,
        base: &ast::Expr,
        items: &[ast::Expr],
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let ast::ExprKind::Name(name) = &base.kind else {
            self.report(Diagnostic::error(
                "E0209",
                "this cannot be called",
                base.span,
            ));
            return error_expr(span);
        };
        if matches!(name.as_str(), "map" | "set") {
            // `map[string, int]()` and `set[int]()`: an empty one.
            for arg in args {
                self.expr(&arg.value);
            }
            let ty = self.resolve_type(&ast::TypeExpr {
                kind: ast::TypeKind::Named {
                    path: vec![ast::Ident {
                        name: name.clone(),
                        span: base.span,
                    }],
                    args: items.iter().filter_map(expr_as_type).collect(),
                },
                span,
            });
            if items.iter().any(|i| expr_as_type(i).is_none()) {
                self.report(Diagnostic::error("E0204", "this is not a type", span));
                return error_expr(span);
            }
            if !args.is_empty() {
                self.report(Diagnostic::error(
                    "E0215",
                    format!("`{name}[...]()` takes no arguments"),
                    span,
                ));
            }
            return if ty == Type::Error {
                error_expr(span)
            } else {
                Expr {
                    kind: ExprKind::Map(Vec::new()),
                    ty,
                    span,
                }
            };
        }
        let is_fn = self.generic_fns.contains_key(name);
        let is_type = self.generic_types.contains_key(name);
        if !is_fn && !is_type {
            let message = if self.function_ids.contains_key(name)
                || self.struct_ids.contains_key(name)
                || self.enum_ids.contains_key(name)
            {
                format!("`{name}` is not generic")
            } else {
                format!("unknown name `{name}`")
            };
            self.report(Diagnostic::error("E0235", message, base.span));
            for arg in args {
                self.expr(&arg.value);
            }
            return error_expr(span);
        }
        let Some(targs) = self.type_args_of(items) else {
            for arg in args {
                self.expr(&arg.value);
            }
            return error_expr(span);
        };
        if is_fn {
            self.generic_call(name, Some(targs), args, span)
        } else {
            self.generic_construct(name, Some(targs), args, span)
        }
    }

    fn int_too_large(&mut self, text: &str, span: Span) -> Expr {
        self.report(
            Diagnostic::error(
                "E0210",
                format!("the number `{text}` is too large for `int`"),
                span,
            )
            .with_help(format!("`int` holds values up to {}", i64::MAX)),
        );
        error_expr(span)
    }

    fn string(&mut self, segments: &[ast::StrSegment], span: Span) -> Expr {
        if let [] | [ast::StrSegment::Lit(_)] = segments {
            let text = match segments {
                [ast::StrSegment::Lit(text)] => text.clone(),
                _ => String::new(),
            };
            return Expr {
                kind: ExprKind::Str(text),
                ty: Type::Str,
                span,
            };
        }
        let mut parts = Vec::new();
        for segment in segments {
            match segment {
                ast::StrSegment::Lit(text) => parts.push(Expr {
                    kind: ExprKind::Str(text.clone()),
                    ty: Type::Str,
                    span,
                }),
                ast::StrSegment::Interp(expr) => {
                    let value = self.expr(expr);
                    if self.expect_value(&value) && !self.printable(value.ty) {
                        if self.holds_secret(value.ty) {
                            let diagnostic = self.secret_shown("a string", value.ty, value.span);
                            self.report(diagnostic);
                        } else {
                            self.report(Diagnostic::error(
                                "E0202",
                                format!("a `{}` cannot be shown in a string", self.tn(value.ty)),
                                value.span,
                            ));
                        }
                    }
                    parts.push(value);
                }
                ast::StrSegment::Spec(spec, spec_span) => {
                    let value = parts.pop().expect("a format follows a value");
                    parts.push(self.formatted(value, spec, *spec_span));
                }
            }
        }
        Expr {
            kind: ExprKind::Builtin(Builtin::Interpolate(parts)),
            ty: Type::Str,
            span,
        }
    }

    /// `recur(args)`: the arguments of a call to the current function.
    fn recur_call(&mut self, args: &[ast::Arg], span: Span) -> Expr {
        if !self.frames.is_empty() {
            self.report(
                Diagnostic::error("E0332", "`recur` cannot be used in a lambda", span)
                    .with_help("a lambda has no name to start again; write a function"),
            );
            for arg in args {
                self.expr(&arg.value);
            }
            return error_expr(span);
        }
        let sig = self.functions[self.current_fn].clone();
        match self.match_args(&sig.name, &sig.params, args, span, ArgsOf::Function) {
            Some((args, order)) => {
                self.recurs.push(span);
                Expr {
                    kind: ExprKind::Recur { args, order },
                    ty: Type::Never,
                    span,
                }
            }
            None => error_expr(span),
        }
    }

    /// Every `recur` must be in tail position (E0255), with nothing left to clean
    /// up when it jumps (E0256). Walks the places that are tail positions; a
    /// `recur` found anywhere else is reported.
    fn check_recurs(&mut self, body: &Block, params: &[LocalId]) {
        if self.recurs.is_empty() {
            return;
        }
        let mut walk = RecurWalk {
            ok: Vec::new(),
            problems: Vec::new(),
            defers: 0,
            counted: Vec::new(),
        };
        for &p in params {
            if self.counted(self.locals[p].ty) {
                walk.counted.push(self.locals[p].name.clone());
            }
        }
        self.recur_block(&mut walk, body, true);
        for (span, problem, help) in walk.problems {
            self.report(Diagnostic::error("E0256", problem, span).with_help(help));
        }
        for span in std::mem::take(&mut self.recurs) {
            if !walk.ok.contains(&span) {
                self.report(
                    Diagnostic::error("E0255", "`recur` must be the last thing the function does", span)
                        .with_help("nothing may use its value and no loop may hold it; carry the result in an extra parameter (an accumulator): `recur(n - 1, acc * n)`"),
                );
            }
        }
    }

    /// Types whose values hold counted references, which `recur` would have to release.
    fn counted(&self, ty: Type) -> bool {
        holds_reference(
            &TypeTables {
                structs: &self.structs,
                enums: &self.enums,
                optionals: &self.optionals,
                results: &self.results,
                lists: &self.lists,
                maps: &self.maps,
            },
            ty,
        )
    }

    fn recur_block(&mut self, walk: &mut RecurWalk, block: &Block, tail: bool) {
        let (defers, counted) = (walk.defers, walk.counted.len());
        let last = block.stmts.len();
        for (i, stmt) in block.stmts.iter().enumerate() {
            let is_last = tail && block.value.is_none() && i + 1 == last;
            match stmt {
                Stmt::Let { local, value } => {
                    self.recur_expr(walk, value, false);
                    if self.counted(self.locals[*local].ty) {
                        walk.counted.push(self.locals[*local].name.clone());
                    }
                }
                Stmt::Assign { value, .. } => self.recur_expr(walk, value, false),
                Stmt::Expr(value) => self.recur_expr(walk, value, is_last),
                Stmt::Return(Some(value)) => self.recur_expr(walk, value, true),
                Stmt::Defer(_) => walk.defers += 1,
                // A `recur` in a loop, a `break` value or a `defer` is never in tail position.
                _ => {}
            }
        }
        if let Some(value) = &block.value {
            self.recur_expr(walk, value, tail);
        }
        walk.defers = defers;
        walk.counted.truncate(counted);
    }

    fn recur_expr(&mut self, walk: &mut RecurWalk, expr: &Expr, tail: bool) {
        match &expr.kind {
            ExprKind::Recur { .. } if tail => {
                walk.ok.push(expr.span);
                if walk.defers > 0 {
                    walk.problems.push((
                        expr.span,
                        "`recur` cannot jump past a pending `defer`".into(),
                        "the deferred code would run once per call; move the `defer` to the caller, or use an ordinary call",
                    ));
                } else if let Some(name) = walk.counted.first() {
                    walk.problems.push((
                        expr.span,
                        format!("`recur` cannot be used while `{name}` holds an object"),
                        "objects are not counted across a `recur` yet; use an ordinary call",
                    ));
                }
            }
            ExprKind::If {
                then_block,
                else_branch,
                ..
            } => {
                self.recur_block(walk, then_block, tail);
                if let Some(other) = else_branch {
                    self.recur_expr(walk, other, tail);
                }
            }
            ExprKind::Block(block) => self.recur_block(walk, block, tail),
            ExprKind::Match { arms, .. } => {
                for arm in arms {
                    self.recur_expr(walk, &arm.body, tail);
                }
            }
            _ => {}
        }
    }

    /// `{value:spec}`: the value as text, as the format says. A bad format is E0254.
    fn formatted(&mut self, value: Expr, spec: &str, span: Span) -> Expr {
        if value.ty == Type::Error {
            return value;
        }
        let format = match parse_format(spec) {
            Ok(format) => format,
            Err(problem) => {
                self.report(
                    Diagnostic::error("E0254", format!("invalid format `{spec}`: {problem}"), span)
                        .with_help("a format is [[fill]align][0][width][.precision][x|X|o|b], like `{x:.2}`, `{n:>5}` or `{n:08b}`"),
                );
                return error_expr(value.span);
            }
        };
        let vspan = value.span;
        let int = |n: usize| Expr {
            kind: ExprKind::Int(n as i64),
            ty: Type::Int,
            span,
        };
        let std = |name: &'static str, args: Vec<Expr>| Expr {
            kind: ExprKind::Builtin(Builtin::Std { name, args }),
            ty: Type::Str,
            span: vspan,
        };
        let numeric = matches!(value.ty, Type::Int | Type::Float);
        let wrong = |c: &mut Self, what: &str, wants: &str| {
            c.report(Diagnostic::error(
                "E0254",
                format!("{what} needs {wants}, but this is {}", c.a_type(value.ty)),
                span,
            ));
        };
        let text = if let Some(precision) = format.precision {
            if value.ty != Type::Float {
                wrong(self, &format!("the precision `.{precision}`"), "a `float`");
                return error_expr(vspan);
            }
            std("fmt_fixed", vec![value, int(precision)])
        } else if let Some(kind) = format.kind {
            if value.ty != Type::Int {
                wrong(self, &format!("the format `{kind}`"), "an `int`");
                return error_expr(vspan);
            }
            let base = match kind {
                'x' | 'X' => 16,
                'o' => 8,
                _ => 2,
            };
            let upper = Expr {
                kind: ExprKind::Bool(kind == 'X'),
                ty: Type::Bool,
                span,
            };
            std("fmt_radix", vec![value, int(base), upper])
        } else {
            Expr {
                kind: ExprKind::Builtin(Builtin::Interpolate(vec![value])),
                ty: Type::Str,
                span: vspan,
            }
        };
        let Some(width) = format.width else {
            return text;
        };
        if format.zero {
            if !numeric {
                self.report(Diagnostic::error(
                    "E0254",
                    "padding with zeros needs a number",
                    span,
                ));
                return error_expr(vspan);
            }
            return std("fmt_zero", vec![text, int(width)]);
        }
        let align = match format.align {
            Some('<') => 0,
            Some('^') => 2,
            Some(_) => 1,
            None if numeric => 1,
            None => 0,
        };
        let fill = Expr {
            kind: ExprKind::Str(format.fill.to_string()),
            ty: Type::Str,
            span,
        };
        std("fmt_pad", vec![text, int(width), int(align), fill])
    }

    /// An `import std.x` that no `x.name` uses. With other mistakes in the program, a use may have been missed.
    fn report_unused_imports(&mut self) {
        if !self.diagnostics.is_empty() {
            return;
        }
        let used = self.modules_used.borrow().clone();
        for (module, span) in std::mem::take(&mut self.module_imports) {
            if !used.contains(&module) {
                self.report(
                    Diagnostic::error(
                        "E0334",
                        format!("the import `std.{module}` is never used"),
                        span,
                    )
                    .with_help(format!("use `{module}.name`, or remove the import")),
                );
            }
        }
    }

    /// `import std.math`: the module becomes a name (`math`) for `math.sqrt(x)`.
    fn import(&mut self, import: &ast::Import) {
        let path = import.path.as_str();
        let Some(module) = path.strip_prefix("std.") else {
            if crate::modules::is_local_import(path) {
                // `modules::load` finds the files and `modules::link` takes these imports away.
                self.report(
                    Diagnostic::error(
                        "E0259",
                        format!("the module `{path}` was not loaded"),
                        import.span,
                    )
                    .with_help("run the file with `harpia`, which reads the files it imports"),
                );
            } else {
                self.unsupported("importing packages is", 6, import.span);
            }
            return;
        };
        if crate::modules::embedded_names().any(|n| n == module) {
            // `modules::load` brings in its text and `modules::link` takes this import away.
            self.report(
                Diagnostic::error(
                    "E0259",
                    format!("the module `{path}` was not loaded"),
                    import.span,
                )
                .with_help("run the file with `harpia`, which reads the files it imports"),
            );
        } else if STD_MODULES.contains(&module) {
            self.modules.insert(module.to_string());
            self.module_imports.push((module.to_string(), import.span));
        } else if STD_LATER.contains(&module) {
            self.unsupported(&format!("`std.{module}` is"), 6, import.span);
        } else {
            let mut diagnostic = Diagnostic::error(
                "E0252",
                format!("there is no standard library module `{path}`"),
                import.span,
            );
            let all = STD_MODULES.iter().chain(STD_LATER.iter()).copied();
            if let Some(similar) = closest(module, all) {
                diagnostic = diagnostic.with_help(format!("did you mean `std.{similar}`?"));
            }
            self.report(diagnostic);
        }
    }

    /// `math` in `math.sqrt`, when it is an imported module and not a variable.
    fn module_of(&self, base: &ast::Expr) -> Option<String> {
        match &base.kind {
            ast::ExprKind::Name(n) if self.lookup(n).is_none() && self.modules.contains(n) => {
                self.modules_used.borrow_mut().insert(n.clone());
                Some(n.clone())
            }
            _ => None,
        }
    }

    /// The functions of `std.io` and `std.fs`, whose results are compound types;
    /// `std.math` for the rest.
    fn std_signatures(&mut self, module: &str, name: &str) -> Option<Vec<StdSignature>> {
        use Type::{Bool, Str, Void};
        let s = Str;
        let sig = |params: Vec<Type>, ret: Type, c: &'static str| Some(vec![(params, ret, c)]);
        match (module, name) {
            ("io", "stdout.write") => sig(vec![s], Void, "io_stdout_write"),
            ("io", "stdout.flush") => sig(vec![], Void, "io_stdout_flush"),
            ("io", "stderr.write") => sig(vec![s], Void, "io_stderr_write"),
            ("io", "stdin.read_line") => {
                let ret = self.optional_of(Str);
                sig(vec![], ret, "io_stdin_read_line")
            }
            ("io", "stdin.read_all") => sig(vec![], Str, "io_stdin_read_all"),
            ("fs", "read") => {
                let ret = self.result_of(Str);
                sig(vec![s], ret, "fs_read")
            }
            ("fs", "write" | "append") => {
                let ret = self.result_of(Void);
                let c = if name == "write" {
                    "fs_write"
                } else {
                    "fs_append"
                };
                sig(vec![s, s], ret, c)
            }
            ("fs", "remove" | "mkdir") => {
                let ret = self.result_of(Void);
                let c = if name == "remove" {
                    "fs_remove"
                } else {
                    "fs_mkdir"
                };
                sig(vec![s], ret, c)
            }
            ("fs", "exists") => sig(vec![s], Bool, "fs_exists"),
            ("secrets", "get") => {
                let ret = self.result_of(Type::Secret);
                sig(vec![s], ret, "secrets_get")
            }
            ("env", "get") => {
                let ret = self.optional_of(Str);
                sig(vec![s], ret, "env_get")
            }
            ("strings", "parse_int") => {
                let ret = self.optional_of(Type::Int);
                sig(vec![s], ret, "strings_parse_int")
            }
            ("strings", "parse_float") => {
                let ret = self.optional_of(Type::Float);
                sig(vec![s], ret, "strings_parse_float")
            }
            ("strings", "from_code") => {
                let ret = self.optional_of(Str);
                sig(vec![Type::Int], ret, "strings_from_code")
            }
            ("strings", "code") => {
                let ret = self.optional_of(Type::Int);
                sig(vec![s], ret, "strings_code")
            }
            ("env", "has") => sig(vec![s], Bool, "env_has"),
            ("env", "set") => sig(vec![s, s], Void, "env_set"),
            ("env", "args") => {
                let ret = self.list_of(Str);
                sig(vec![], ret, "env_args")
            }
            ("secrets", "wrap") => sig(vec![s], Type::Secret, "secrets_wrap"),
            ("secrets", "equal") => sig(vec![Type::Secret, Type::Secret], Bool, "secrets_equal"),
            ("time", "clock") => sig(vec![], Type::Duration, "time_clock"),
            ("time", "sleep") => sig(vec![Type::Duration], Void, "time_sleep"),
            ("time", "unix") => sig(vec![], Type::Int, "time_unix"),
            ("time", "unix_ms") => sig(vec![], Type::Int, "time_unix_ms"),
            ("fs", "list") => {
                let list = self.list_of(Str);
                let ret = self.result_of(list);
                sig(vec![s], ret, "fs_list")
            }
            _ => math_signatures(module, name),
        }
    }

    /// `math.PI`
    fn module_constant(&mut self, module: &str, name: &ast::Ident, span: Span) -> Expr {
        let value = match (module, name.name.as_str()) {
            ("math", "PI") => std::f64::consts::PI,
            ("math", "E") => std::f64::consts::E,
            ("math", "TAU") => std::f64::consts::TAU,
            ("math", "INF") => f64::INFINITY,
            _ => {
                let prefix = format!("{}.", name.name);
                let what = if std_names(module).iter().any(|n| n.starts_with(&prefix)) {
                    let methods: Vec<String> = std_names(module)
                        .iter()
                        .filter_map(|n| n.strip_prefix(&prefix).map(|m| format!("`{m}`")))
                        .collect();
                    format!(
                        "`{module}.{}` is a stream; use its methods: {}",
                        name.name,
                        methods.join(", ")
                    )
                } else if self.std_signatures(module, &name.name).is_some() {
                    format!(
                        "`{module}.{}` is a function; call it with `(...)`",
                        name.name
                    )
                } else {
                    format!("`{module}` has no `{}`", name.name)
                };
                self.report(Diagnostic::error("E0253", what, name.span));
                return error_expr(span);
            }
        };
        Expr {
            kind: ExprKind::Float(value),
            ty: Type::Float,
            span,
        }
    }

    /// `math.sqrt(x)`: pick the signature that fits the arguments.
    fn module_call(
        &mut self,
        module: &str,
        name: &ast::Ident,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let Some(signatures) = self.std_signatures(module, &name.name) else {
            let message = match name.name.split_once('.') {
                Some((stream, method)) => {
                    format!("`{module}.{stream}` has no method named `{method}`")
                }
                None => format!("`{module}` has no function named `{}`", name.name),
            };
            let mut diagnostic = Diagnostic::error("E0253", message, name.span);
            if let Some(similar) = closest(&name.name, std_names(module).into_iter()) {
                diagnostic = diagnostic.with_help(format!("did you mean `{similar}`?"));
            }
            self.report(diagnostic);
            for arg in args {
                self.expr(&arg.value);
            }
            return error_expr(span);
        };
        let values: Vec<Expr> = args.iter().map(|a| self.expr(&a.value)).collect();
        let arity = signatures[0].0.len();
        if values.len() != arity || args.iter().any(|a| a.name.is_some()) {
            let plural = if arity == 1 { "" } else { "s" };
            self.report(Diagnostic::error(
                "E0215",
                format!(
                    "`{module}.{}` takes {arity} argument{plural}, but {} were given",
                    name.name,
                    values.len()
                ),
                span,
            ));
            return error_expr(span);
        }
        if values.iter().any(|v| v.ty == Type::Error) {
            return error_expr(span);
        }
        let types: Vec<Type> = values.iter().map(|v| v.ty).collect();
        let Some((params, ret, cname)) = signatures.iter().find(|(p, _, _)| *p == types) else {
            let wants: Vec<String> = signatures
                .iter()
                .map(|(p, _, _)| p.iter().map(|&t| self.tn(t)).collect::<Vec<_>>().join(", "))
                .collect();
            let given: Vec<String> = types.iter().map(|&t| self.tn(t)).collect();
            let mut diagnostic = Diagnostic::error(
                "E0202",
                format!(
                    "`{module}.{}` does not take ({}), it takes ({})",
                    name.name,
                    given.join(", "),
                    wants.join(") or (")
                ),
                span,
            );
            if types.contains(&Type::Int)
                && signatures
                    .iter()
                    .all(|(p, _, _)| !p.contains(&Type::Int) && p.contains(&Type::Float))
            {
                diagnostic = diagnostic.with_help("convert an `int` with `float(x)`");
            }
            if types.contains(&Type::Int)
                && signatures
                    .iter()
                    .all(|(p, _, _)| p.contains(&Type::Duration))
            {
                diagnostic = diagnostic
                    .with_help("write a duration with its unit: `5s`, `100ms`, or `n * 1s`");
            }
            self.report(diagnostic);
            return error_expr(span);
        };
        let _ = params;
        Expr {
            kind: ExprKind::Builtin(Builtin::Std {
                name: cname,
                args: values,
            }),
            ty: *ret,
            span,
        }
    }

    fn unknown_name(&mut self, name: &str, span: Span) {
        if self.unsupported_names.contains(name) {
            return;
        }
        if STD_MODULES.contains(&name)
            || STD_LATER.contains(&name)
            || crate::modules::embedded_names().any(|n| n == name)
        {
            self.report(
                Diagnostic::error("E0203", format!("unknown name `{name}`"), span).with_help(
                    format!("to use the standard library module, write `import std.{name}`"),
                ),
            );
            return;
        }
        let mut candidates = self.visible_names();
        candidates.extend(self.function_ids.keys().cloned());
        candidates.extend(BUILTINS.iter().map(|b| b.to_string()));
        candidates.extend(self.struct_ids.keys().cloned());
        candidates.extend(self.enum_ids.keys().cloned());
        let mut diagnostic = Diagnostic::error("E0203", format!("unknown name `{name}`"), span);
        if self.nested_names.iter().any(|n| n == name) {
            diagnostic = diagnostic.with_help(
                "a function inside a function cannot call itself: its name exists after its declaration; \
                 for recursion, declare the function at the top level",
            );
        } else if let Some(self_local) = self.self_local
            && let Type::Struct(id) | Type::Class(id) = self.locals[self_local].ty
            && (self.structs[id].fields.iter().any(|f| f.name == name)
                || self.struct_info[id].methods.contains_key(name))
        {
            diagnostic = diagnostic.with_help(format!("inside a method, write `self.{name}`"));
        } else if let Some(similar) = closest(name, candidates.iter().map(String::as_str)) {
            diagnostic = diagnostic.with_help(format!("did you mean `{similar}`?"));
        }
        self.report(diagnostic);
    }

    fn name(&mut self, name: &str, span: Span) -> Expr {
        let binding = match self.lookup(name) {
            Some(Binding::Outer) => self.capture(name).map(Binding::Local),
            other => other,
        };
        match binding {
            Some(Binding::Outer) => unreachable!("a captured variable is a local of the lambda"),
            Some(Binding::Local(local)) => {
                self.read.insert(local);
                if let Some((def, detail)) = self.local_defs.get(&local) {
                    self.symbols.push(Symbol {
                        span,
                        def: *def,
                        detail: detail.clone(),
                    });
                }
                Expr {
                    kind: ExprKind::Local(local),
                    ty: self.locals[local].ty,
                    span,
                }
            }
            Some(Binding::Const(literal)) => Expr { span, ..literal },
            None if self.struct_ids.contains_key(name) => {
                self.report(
                    Diagnostic::error("E0209", format!("`{name}` is a struct, not a value"), span)
                        .with_help(format!("create one with `{name}(field: value, ...)`")),
                );
                error_expr(span)
            }
            None if self.generic_types.contains_key(name)
                || self.generic_fns.contains_key(name) =>
            {
                let what = match self.generic_types.get(name) {
                    Some(GenericType::Struct(_)) => "a generic struct",
                    Some(GenericType::Enum(_)) => "a generic enum",
                    None => "a generic function",
                };
                self.report(
                    Diagnostic::error("E0209", format!("`{name}` is {what}, not a value"), span)
                        .with_help("generics are used by calling them or writing their types"),
                );
                error_expr(span)
            }
            None if self.interface_ids.contains_key(name) => {
                self.report(Diagnostic::error(
                    "E0209",
                    format!("`{name}` is an interface, not a value"),
                    span,
                ));
                error_expr(span)
            }
            None if self.enum_ids.contains_key(name) => {
                self.report(
                    Diagnostic::error("E0209", format!("`{name}` is an enum, not a value"), span)
                        .with_help(format!("use one of its variants: `{name}.Variant`")),
                );
                error_expr(span)
            }
            None if self.function_ids.contains_key(name) => self.function_value(name, span),
            None if BUILTINS.contains(&name) => {
                self.report(
                    Diagnostic::error("E0209", format!("`{name}` is a function"), span)
                        .with_help(format!("call it with `{name}(...)`")),
                );
                error_expr(span)
            }
            None => {
                self.unknown_name(name, span);
                error_expr(span)
            }
        }
    }

    fn unary(&mut self, op: UnaryOp, operand: &ast::Expr, span: Span) -> Expr {
        // `-9223372036854775808` is a valid literal even though its digits alone are not.
        if op == UnaryOp::Neg
            && let ast::ExprKind::Int(text) = &operand.kind
        {
            return match parse_int(text) {
                Some(value) if value <= 1u64 << 63 => Expr {
                    kind: ExprKind::Int((value as i128).wrapping_neg() as i64),
                    ty: Type::Int,
                    span,
                },
                _ => self.int_too_large(&format!("-{text}"), span),
            };
        }
        let operand = self.expr(operand);
        let ty = match (op, operand.ty) {
            (_, Type::Error) => Type::Error,
            (UnaryOp::Neg, Type::Int | Type::Float | Type::Duration) => operand.ty,
            (UnaryOp::Not, Type::Bool) => Type::Bool,
            (UnaryOp::BitNot, Type::Int) => Type::Int,
            (op, ty) => {
                let mut diagnostic = Diagnostic::error(
                    "E0201",
                    format!("cannot apply `{}` to `{}`", op.as_str(), self.tn(ty)),
                    span,
                );
                if op == UnaryOp::Not {
                    diagnostic = diagnostic.with_help("`not` works on `bool` values");
                }
                self.report(diagnostic);
                Type::Error
            }
        };
        Expr {
            kind: ExprKind::Unary {
                op,
                expr: Box::new(operand),
            },
            ty,
            span,
        }
    }

    fn binary(&mut self, op: BinaryOp, lhs: Expr, rhs: Expr, span: Span) -> Expr {
        use BinaryOp::*;
        let (lhs, rhs) = if matches!(op, Eq | NotEq) {
            self.align_optionals(lhs, rhs)
        } else {
            (lhs, rhs)
        };
        let (lt, rt) = (lhs.ty, rhs.ty);
        let unsupported = match op {
            Range | RangeInclusive => Some(("ranges outside a `for` loop are", 5)),
            In | NotIn => Some(("`in` is", 5)),
            Is => Some(("`is` is", 4)),
            _ => None,
        };
        if let Some((what, phase)) = unsupported {
            return self.unsupported_expr(what, phase, span);
        }
        if lt == Type::Never || rt == Type::Never {
            let never = if lt == Type::Never { &lhs } else { &rhs };
            self.expect_value(never);
            return error_expr(span);
        }
        if matches!(op, Eq | NotEq | Lt | LtEq | Gt | GtEq)
            && (self.holds_secret(lt) || self.holds_secret(rt))
        {
            let secret = if self.holds_secret(lt) { lt } else { rt };
            self.report(
                Diagnostic::error(
                    "E0321",
                    format!("a `{}` cannot be compared with `{}`", self.tn(secret), op.as_str()),
                    span,
                )
                .with_help(
                    "compare two secrets with `secrets.equal(a, b)`, which takes the same time whatever they hold",
                ),
            );
            return error_expr(span);
        }

        if op == Coalesce {
            return self.coalesce(lhs, rhs, span);
        }
        let comparable = self.comparable(lt);
        let numeric = |t: Type| matches!(t, Type::Int | Type::Float);
        let ty = if lt == Type::Error || rt == Type::Error {
            Some(Type::Error)
        } else {
            match op {
                Add if lt == Type::Str && rt == Type::Str => Some(Type::Str),
                Add | Sub | Mul | Div | Rem | Pow if lt == rt && numeric(lt) => Some(lt),
                Add | Sub if lt == Type::Duration && rt == Type::Duration => Some(Type::Duration),
                Mul if matches!(
                    (lt, rt),
                    (Type::Duration, Type::Int) | (Type::Int, Type::Duration)
                ) =>
                {
                    Some(Type::Duration)
                }
                Div if lt == Type::Duration && rt == Type::Int => Some(Type::Duration),
                Div if lt == Type::Duration && rt == Type::Duration => Some(Type::Int),
                BitAnd | BitOr | BitXor | Shl | Shr if lt == Type::Int && rt == Type::Int => {
                    Some(Type::Int)
                }
                Eq | NotEq if lt == rt && comparable => Some(Type::Bool),
                Lt | LtEq | Gt | GtEq
                    if lt == rt && (numeric(lt) || lt == Type::Str || lt == Type::Duration) =>
                {
                    Some(Type::Bool)
                }
                And | Or if lt == Type::Bool && rt == Type::Bool => Some(Type::Bool),
                _ => None,
            }
        };

        let ty = ty.unwrap_or_else(|| {
            let (lname, rname) = (self.tn(lt), self.tn(rt));
            let message = match op {
                Add => format!("cannot add `{lname}` and `{rname}`"),
                Sub => format!("cannot subtract `{rname}` from `{lname}`"),
                Mul => format!("cannot multiply `{lname}` by `{rname}`"),
                Div => format!("cannot divide `{lname}` by `{rname}`"),
                Eq | NotEq | Lt | LtEq | Gt | GtEq => {
                    format!("cannot compare `{lname}` with `{rname}`")
                }
                _ => format!("cannot use `{}` on `{lname}` and `{rname}`", op.as_str()),
            };
            let help = if lt == Type::Duration || rt == Type::Duration {
                Some("durations add and subtract with durations, and multiply or divide by an `int`: `n * 1s`, `d / 2`")
            } else if numeric(lt) && numeric(rt) {
                Some("convert one side so both match: `float(x)` or `int(x)`")
            } else if op == Add && (lt == Type::Str || rt == Type::Str) {
                Some("join text with interpolation instead: \"{a}{b}\"")
            } else if matches!(op, And | Or) {
                Some("`and` and `or` work on `bool` values")
            } else if lt == Type::Void || rt == Type::Void {
                Some("a function that returns nothing has no value to use here")
            } else if lt == rt && matches!(lt, Type::Struct(_) | Type::Class(_) | Type::Enum(_)) {
                Some("structs, classes and enums can be compared only with `==` and `!=`")
            } else {
                None
            };
            let mut diagnostic = Diagnostic::error("E0201", message, span);
            if let Some(help) = help {
                diagnostic = diagnostic.with_help(help);
            }
            self.report(diagnostic);
            Type::Error
        });
        Expr {
            kind: ExprKind::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            ty,
            span,
        }
    }

    // -----------------------------------------------------------------------
    // Calls
    // -----------------------------------------------------------------------

    fn call(&mut self, callee: &ast::Expr, args: &[ast::Arg], span: Span) -> Expr {
        let name = match &callee.kind {
            ast::ExprKind::Name(name) => name,
            ast::ExprKind::Field {
                expr: base,
                name,
                optional,
            } => {
                if !*optional && let Some(module) = self.module_of(base) {
                    return self.module_call(&module, name, args, span);
                }
                // `io.stdout.write(...)`: a stream of a module, then its method.
                if !*optional
                    && let ast::ExprKind::Field {
                        expr: inner,
                        name: stream,
                        optional: false,
                    } = &base.kind
                    && let Some(module) = self.module_of(inner)
                {
                    let joined = ast::Ident {
                        name: format!("{}.{}", stream.name, name.name),
                        span: Span::new(stream.span.start, name.span.end),
                    };
                    return self.module_call(&module, &joined, args, span);
                }
                if !*optional && let Some(id) = self.enum_path(base) {
                    self.access(name, Type::Enum(id));
                    return self.variant_expr(id, name, Some(args), span);
                }
                if !*optional && let Some((generic, explicit)) = self.generic_enum_base(base) {
                    return self.generic_variant_infer(&generic, Some(name), explicit, args, span);
                }
                return self.method_call(base, name, *optional, args, span);
            }
            ast::ExprKind::Index { expr: base, items }
                if matches!(&base.kind, ast::ExprKind::Name(n)
                    if self.lookup(n).is_none()
                        && (self.name_is_generic_or_interface(n) || n == "map" || n == "set")) =>
            {
                return self.call_with_type_args(base, items, args, span);
            }
            // `print[int](1)`: indexing something that is not a variable.
            ast::ExprKind::Index { expr: base, .. } if matches!(&base.kind, ast::ExprKind::Name(n) if self.lookup(n).is_none()) =>
            {
                self.report(Diagnostic::error(
                    "E0209",
                    "this cannot be called",
                    callee.span,
                ));
                return error_expr(span);
            }
            // `fs[0](x)`, `make()(x)`: a value that is a function.
            _ => {
                let value = self.expr(callee);
                return self.call_value(value, args, span);
            }
        };
        if matches!(
            self.lookup(name),
            Some(Binding::Local(_) | Binding::Outer | Binding::Const(_))
        ) {
            let value = self.name(name, callee.span);
            return self.call_value(value, args, span);
        }

        match name.as_str() {
            "print" => return self.print(args, span),
            "recur" => return self.recur_call(args, span),
            "assert" => return self.assert(args, span),
            "assert_eq" => return self.assert_eq(args, span),
            "input" => {
                let params = [ParamSig {
                    name: "prompt".into(),
                    ty: Type::Str,
                    default: Some(Expr {
                        kind: ExprKind::Str(String::new()),
                        ty: Type::Str,
                        span,
                    }),
                }];
                let Some((mut args, _)) =
                    self.match_args("input", &params, args, span, ArgsOf::Function)
                else {
                    return error_expr(span);
                };
                let prompt = Box::new(args.remove(0));
                return Expr {
                    kind: ExprKind::Builtin(Builtin::Input { prompt }),
                    ty: Type::Str,
                    span,
                };
            }
            "string" | "int" | "float" => return self.conversion(name, args, span),
            "c_string" => return self.c_string(args, span),
            "c_new_string" => return self.c_new_string(args, span),
            "c_free" => return self.c_free(args, span),
            "is_null" => return self.is_null(args, span),
            name if CType::from_name(name).is_some_and(|c| c != CType::Void) => {
                return self.c_conversion(name, args, span);
            }
            "error" => {
                let params = [ParamSig {
                    name: "message".into(),
                    ty: Type::Str,
                    default: None,
                }];
                let Some((mut args, _)) =
                    self.match_args("error", &params, args, span, ArgsOf::Function)
                else {
                    return error_expr(span);
                };
                return Expr {
                    kind: ExprKind::Builtin(Builtin::Error(Box::new(args.remove(0)))),
                    ty: Type::Failure,
                    span,
                };
            }
            _ => {}
        }
        if let Some(&id) = self.struct_ids.get(name) {
            return self.construct(id, args, span);
        }
        if self.generic_fns.contains_key(name) {
            return self.generic_call(name, None, args, span);
        }
        if self.generic_types.contains_key(name) {
            return self.generic_construct(name, None, args, span);
        }

        let Some(&func) = self.function_ids.get(name) else {
            self.unknown_name(name, callee.span);
            // Still check the arguments, to report their own errors.
            for arg in args {
                self.expr(&arg.value);
            }
            return error_expr(span);
        };
        let sig = self.functions[func].clone();
        let is_extern = self.extern_names.contains_key(&func);
        if is_extern {
            self.needs_unsafe(&format!("calling the C function `{name}`"), span);
        }
        // A `string` is accepted where a `*c_char` is wanted: those arguments are looked at by hand.
        let mut params = sig.params.clone();
        if is_extern {
            for param in &mut params {
                if param.ty == Type::CPtr(CType::Char) {
                    param.ty = Type::Error;
                }
            }
        }
        match self.match_args(&sig.name, &params, args, span, ArgsOf::Function) {
            Some((mut args, order)) => {
                if is_extern {
                    for (arg, param) in args.iter_mut().zip(&sig.params) {
                        if param.ty == Type::CPtr(CType::Char) {
                            let value = std::mem::replace(arg, error_expr(span));
                            *arg = self.c_string_argument(value, &param.name);
                        } else if matches!(param.ty, Type::Fn(_)) {
                            let value = std::mem::replace(arg, error_expr(span));
                            *arg = self.callback_argument(value, &param.name);
                        }
                    }
                }
                Expr {
                    kind: ExprKind::Call { func, args, order },
                    ty: sig.ret,
                    span,
                }
            }
            None => error_expr(span),
        }
    }

    /// Reports `what` when it is not inside `unsafe { }`.
    fn needs_unsafe(&mut self, what: &str, span: Span) {
        if self.unsafe_depth == 0 {
            self.report(
                Diagnostic::error("E0310", format!("{what} needs `unsafe`"), span).with_help(
                    "C does not check what it is given: write the call inside `unsafe { ... }`",
                ),
            );
        }
    }

    /// Whether `ty` is a function type that C can call: it takes and gives only C types.
    fn is_c_callback_type(&self, ty: Type) -> bool {
        let Type::Fn(id) = ty else {
            return false;
        };
        let fn_type = &self.fn_types[id];
        let is_c = |t: &Type| matches!(t, Type::C(_) | Type::CPtr(_) | Type::CStructPtr(_));
        fn_type.params.iter().all(is_c) && (fn_type.ret == Type::Void || is_c(&fn_type.ret))
    }

    /// The argument for a callback parameter of a C function: a function written by name or a lambda that captures
    /// nothing. C holds a plain function pointer, which has nowhere to keep a captured variable.
    fn callback_argument(&mut self, value: Expr, param: &str) -> Expr {
        let span = value.span;
        match value.kind {
            ExprKind::Lambda { func, captures } if captures.is_empty() => {
                self.callbacks.push(func);
                Expr {
                    kind: ExprKind::CCallback { func },
                    ty: value.ty,
                    span,
                }
            }
            ExprKind::Lambda { .. } => {
                self.report(
                    Diagnostic::error(
                        "E0340",
                        format!("the callback `{param}` cannot use variables from around it"),
                        span,
                    )
                    .with_help(
                        "C holds a plain function pointer, with nowhere to keep them: pass a function that needs nothing from outside",
                    ),
                );
                Expr {
                    kind: ExprKind::Error,
                    ..value
                }
            }
            ExprKind::Error => value,
            // A function declared inside a function that uses nothing from around it is as good as a name.
            ExprKind::Local(local) if self.nested_fns.get(&local).is_some_and(|f| f.1) => {
                let func = self.nested_fns[&local].0;
                self.callbacks.push(func);
                Expr {
                    kind: ExprKind::CCallback { func },
                    ty: value.ty,
                    span,
                }
            }
            ExprKind::Local(local) if self.nested_fns.contains_key(&local) => {
                self.report(
                    Diagnostic::error(
                        "E0340",
                        format!("the callback `{param}` cannot use variables from around it"),
                        span,
                    )
                    .with_help(
                        "C holds a plain function pointer, with nowhere to keep them: pass a function that needs nothing from outside",
                    ),
                );
                Expr {
                    kind: ExprKind::Error,
                    ..value
                }
            }
            _ => {
                self.report(
                    Diagnostic::error(
                        "E0341",
                        format!("the callback `{param}` must be a function or a lambda written here"),
                        span,
                    )
                    .with_help(
                        "write the name of a function (`compare`) or a lambda (`(a: c_int) => ...`), not a variable that holds one",
                    ),
                );
                Expr {
                    kind: ExprKind::Error,
                    ..value
                }
            }
        }
    }

    /// The argument for a `*c_char` parameter of a C function: a pointer, `none`, or a `string`, which is lent
    /// to C for the call.
    fn c_string_argument(&mut self, value: Expr, param: &str) -> Expr {
        let span = value.span;
        match value.ty {
            Type::Str => Expr {
                kind: ExprKind::Builtin(Builtin::LendC(Box::new(value))),
                ty: Type::CPtr(CType::Char),
                span,
            },
            Type::CPtr(CType::Char) | Type::Error => value,
            Type::NoneLit => Expr {
                kind: ExprKind::None,
                ty: Type::CPtr(CType::Char),
                span,
            },
            _ => {
                self.report(Diagnostic::error(
                    "E0202",
                    format!(
                        "the argument `{param}` should be `*c_char` or a `string`, but this is `{}`",
                        self.tn(value.ty)
                    ),
                    span,
                ));
                value
            }
        }
    }

    /// `c_int(n)`, `c_double(x)`, ...: a number made into a C type.
    fn c_conversion(&mut self, name: &str, args: &[ast::Arg], span: Span) -> Expr {
        let c = CType::from_name(name).expect("a C type name");
        let params = [ParamSig {
            name: "value".into(),
            ty: Type::Error,
            default: None,
        }];
        let Some((mut args, _)) = self.match_args(name, &params, args, span, ArgsOf::Function)
        else {
            return error_expr(span);
        };
        let value = args.remove(0);
        if !self.expect_value(&value) {
            return error_expr(span);
        }
        let ok = match value.ty {
            Type::Int | Type::Error => true,
            Type::Float => c.is_floating(),
            Type::C(_) => true,
            _ => false,
        };
        if !ok {
            let help = match value.ty {
                Type::Float => {
                    "a `float` becomes `c_float` or `c_double`; for a C integer, convert it with `int(x)` first"
                }
                _ => "it converts an `int`, a `float` or another C type",
            };
            self.report(
                Diagnostic::error(
                    "E0202",
                    format!("`{name}` cannot convert a `{}`", self.tn(value.ty)),
                    value.span,
                )
                .with_help(help),
            );
            return error_expr(span);
        }
        Expr {
            kind: ExprKind::Builtin(Builtin::ToC(c, Box::new(value))),
            ty: Type::C(c),
            span,
        }
    }

    /// `c_string(p)`: the text a `*c_char` points to, copied into a `string`.
    fn c_string(&mut self, args: &[ast::Arg], span: Span) -> Expr {
        self.needs_unsafe("reading what a pointer points to", span);
        let params = [ParamSig {
            name: "pointer".into(),
            ty: Type::CPtr(CType::Char),
            default: None,
        }];
        let Some((mut args, _)) =
            self.match_args("c_string", &params, args, span, ArgsOf::Function)
        else {
            return error_expr(span);
        };
        Expr {
            kind: ExprKind::Builtin(Builtin::FromC(Box::new(args.remove(0)))),
            ty: Type::Str,
            span,
        }
    }

    /// `c_new_string(s)`: a `*c_char` with a copy of `s`, to give to C, which frees it (`harpia_free`).
    fn c_new_string(&mut self, args: &[ast::Arg], span: Span) -> Expr {
        let params = [ParamSig {
            name: "text".into(),
            ty: Type::Str,
            default: None,
        }];
        let Some((mut args, _)) =
            self.match_args("c_new_string", &params, args, span, ArgsOf::Function)
        else {
            return error_expr(span);
        };
        Expr {
            kind: ExprKind::Builtin(Builtin::NewCString(Box::new(args.remove(0)))),
            ty: Type::CPtr(CType::Char),
            span,
        }
    }

    /// `c_free(p)`: gives back what C allocated, or `c_new_string` made.
    fn c_free(&mut self, args: &[ast::Arg], span: Span) -> Expr {
        self.needs_unsafe("freeing a pointer", span);
        let params = [ParamSig {
            name: "pointer".into(),
            ty: Type::Error,
            default: None,
        }];
        let Some((mut args, _)) = self.match_args("c_free", &params, args, span, ArgsOf::Function)
        else {
            return error_expr(span);
        };
        let pointer = args.remove(0);
        if !matches!(
            pointer.ty,
            Type::CPtr(_) | Type::CStructPtr(_) | Type::Error
        ) {
            self.report(
                Diagnostic::error(
                    "E0202",
                    format!(
                        "`c_free` takes a pointer, but this is `{}`",
                        self.tn(pointer.ty)
                    ),
                    pointer.span,
                )
                .with_help("only the pointers of C (`*c_char`, `*c_void`, ...) can be freed"),
            );
            return error_expr(span);
        }
        Expr {
            kind: ExprKind::Builtin(Builtin::CFree(Box::new(pointer))),
            ty: Type::Void,
            span,
        }
    }

    /// `is_null(p)`: whether a pointer is the null pointer.
    fn is_null(&mut self, args: &[ast::Arg], span: Span) -> Expr {
        let params = [ParamSig {
            name: "pointer".into(),
            ty: Type::Error,
            default: None,
        }];
        let Some((mut args, _)) = self.match_args("is_null", &params, args, span, ArgsOf::Function)
        else {
            return error_expr(span);
        };
        let pointer = args.remove(0);
        if !matches!(
            pointer.ty,
            Type::CPtr(_) | Type::CStructPtr(_) | Type::Error
        ) {
            self.report(
                Diagnostic::error(
                    "E0202",
                    format!(
                        "`is_null` takes a pointer, but this is `{}`",
                        self.tn(pointer.ty)
                    ),
                    pointer.span,
                )
                .with_help("only the pointers of C (`*c_char`, `*c_void`, ...) can be null"),
            );
            return error_expr(span);
        }
        Expr {
            kind: ExprKind::Builtin(Builtin::IsNull(Box::new(pointer))),
            ty: Type::Bool,
            span,
        }
    }

    /// Puts arguments in parameter order, filling defaults. `None` after errors.
    fn match_args(
        &mut self,
        fn_name: &str,
        params: &[ParamSig],
        args: &[ast::Arg],
        span: Span,
        of: ArgsOf,
    ) -> Option<(Vec<Expr>, Vec<usize>)> {
        self.match_args_with(fn_name, params, args, None, span, of)
    }

    /// `match_args` with the arguments already checked (`values`), when the
    /// caller had to look at them first, as a call to a generic does.
    fn match_args_with(
        &mut self,
        fn_name: &str,
        params: &[ParamSig],
        args: &[ast::Arg],
        values: Option<Vec<Expr>>,
        span: Span,
        of: ArgsOf,
    ) -> Option<(Vec<Expr>, Vec<usize>)> {
        let mut values: Vec<Option<Expr>> = match values {
            Some(values) => values.into_iter().map(Some).collect(),
            None => args.iter().map(|_| None).collect(),
        };
        let (arg_word, param_word) = match of {
            ArgsOf::Function => ("argument", "parameter"),
            ArgsOf::Struct => ("field", "field"),
        };
        let mut slots: Vec<Option<Expr>> = vec![None; params.len()];
        let mut order = Vec::with_capacity(params.len());
        let mut ok = true;
        let mut positional = 0;
        for (arg_index, arg) in args.iter().enumerate() {
            let value = match values[arg_index].take() {
                Some(value) => value,
                None => {
                    // A lambda takes the types of its parameters from the one it is given for.
                    let hint = match &arg.name {
                        None => params.get(positional).map(|p| p.ty),
                        Some(name) => params.iter().find(|p| p.name == name.name).map(|p| p.ty),
                    };
                    self.expr_expecting(&arg.value, hint)
                }
            };
            let index = match &arg.name {
                None => {
                    if positional >= params.len() {
                        let count = params.len();
                        let plural = if count == 1 { "" } else { "s" };
                        let message = match of {
                            ArgsOf::Function => format!(
                                "`{fn_name}` takes {count} argument{plural}, but more were given"
                            ),
                            ArgsOf::Struct => format!(
                                "`{fn_name}` has {count} field{plural}, but more values were given"
                            ),
                        };
                        self.report(Diagnostic::error("E0205", message, value.span));
                        ok = false;
                        continue;
                    }
                    positional += 1;
                    positional - 1
                }
                Some(name) => match params.iter().position(|p| p.name == name.name) {
                    Some(index) if slots[index].is_some() => {
                        self.report(Diagnostic::error(
                            "E0215",
                            format!("the {arg_word} `{}` is given twice", name.name),
                            name.span,
                        ));
                        ok = false;
                        continue;
                    }
                    Some(index) => index,
                    None => {
                        let names: Vec<String> =
                            params.iter().map(|p| format!("`{}`", p.name)).collect();
                        let help = if names.is_empty() {
                            format!("it takes no {arg_word}s")
                        } else {
                            format!("its {param_word}s are {}", names.join(", "))
                        };
                        let similar = closest(&name.name, params.iter().map(|p| p.name.as_str()));
                        let help = match similar {
                            Some(similar) => format!("did you mean `{similar}`?"),
                            None => help,
                        };
                        self.report(
                            Diagnostic::error(
                                "E0215",
                                format!("`{fn_name}` has no {param_word} named `{}`", name.name),
                                name.span,
                            )
                            .with_help(help),
                        );
                        ok = false;
                        continue;
                    }
                },
            };
            let param = &params[index];
            let value = if matches!(value.ty, Type::NoneLit | Type::EmptyList | Type::EmptyMap)
                || self.expect_value(&value)
            {
                self.coerce(value, param.ty, &format!("the {arg_word} `{}`", param.name))
            } else {
                value
            };
            slots[index] = Some(value);
            order.push(index);
        }

        let mut result = Vec::with_capacity(params.len());
        for (param, slot) in params.iter().zip(slots) {
            if slot.is_none() {
                order.push(result.len());
            }
            match slot.or_else(|| param.default.clone().map(|d| Expr { span, ..d })) {
                Some(value) => result.push(value),
                None => {
                    let message = match of {
                        ArgsOf::Function => format!(
                            "missing the argument `{}` in this call to `{fn_name}`",
                            param.name
                        ),
                        ArgsOf::Struct => {
                            format!("missing the field `{}` of `{fn_name}`", param.name)
                        }
                    };
                    let mut diagnostic = Diagnostic::error("E0205", message, span);
                    if of == ArgsOf::Struct {
                        diagnostic = diagnostic.with_help(format!(
                            "give it a value, `{}: ...`, or a default in the struct: `{}: {} = ...`",
                            param.name,
                            param.name,
                            self.tn(param.ty)
                        ));
                    }
                    self.report(diagnostic);
                    ok = false;
                }
            }
        }
        ok.then_some((result, order))
    }

    /// The source of `span`, for the message of a failed assertion.
    fn source_text(&self, span: Span) -> String {
        self.source
            .as_ref()
            .and_then(|f| f.text.get(span.start..span.end))
            .unwrap_or("")
            .to_string()
    }

    /// `\n  --> file:line:col`, or nothing when the source is not known.
    fn source_location(&self, span: Span) -> String {
        match &self.source {
            Some(file) => {
                let (line, col) = file.line_col(span.start);
                format!("\n  --> {}:{line}:{col}", file.name_at(span.start))
            }
            None => String::new(),
        }
    }

    fn str_expr(text: impl Into<String>, span: Span) -> Expr {
        Expr {
            kind: ExprKind::Str(text.into()),
            ty: Type::Str,
            span,
        }
    }

    /// `if not cond { <fail with message> }`
    fn fail_unless(cond: Expr, message: Expr, span: Span) -> Expr {
        let fail = Expr {
            kind: ExprKind::Builtin(Builtin::AssertFailed(Box::new(message))),
            ty: Type::Never,
            span,
        };
        Expr {
            kind: ExprKind::If {
                cond: Box::new(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(cond),
                    },
                    ty: Type::Bool,
                    span,
                }),
                then_block: Block {
                    stmts: vec![Stmt::Expr(fail)],
                    value: None,
                },
                else_branch: None,
            },
            ty: Type::Void,
            span,
        }
    }

    /// The parameters of `assert` and `assert_eq`: `message` is optional.
    fn assert_params(values: &[&str], value_ty: Type, span: Span) -> Vec<ParamSig> {
        let mut params: Vec<ParamSig> = values
            .iter()
            .map(|name| ParamSig {
                name: (*name).into(),
                ty: value_ty,
                default: None,
            })
            .collect();
        params.push(ParamSig {
            name: "message".into(),
            ty: Type::Str,
            default: Some(Self::str_expr("", span)),
        });
        params
    }

    /// The first line of a failure: the message if one was given (an empty
    /// literal means none), else what the source says.
    fn assert_header(&self, message: Expr, quoted: String) -> Expr {
        let given = !matches!(&message.kind, ExprKind::Str(text) if text.is_empty());
        if given {
            message
        } else {
            Self::str_expr(quoted, message.span)
        }
    }

    /// `assert(cond)` or `assert(cond, "message")`: stops the program when `cond` is
    /// false. The message is computed only then.
    fn assert(&mut self, args: &[ast::Arg], span: Span) -> Expr {
        let params = Self::assert_params(&["condition"], Type::Bool, span);
        let Some((mut values, _)) =
            self.match_args("assert", &params, args, span, ArgsOf::Function)
        else {
            return error_expr(span);
        };
        let message = values.pop().unwrap();
        let cond = values.pop().unwrap();
        if cond.ty == Type::Error {
            return error_expr(span);
        }
        let header = self.assert_header(message, self.source_text(cond.span));
        let location = Self::str_expr(self.source_location(span), span);
        let message = Expr {
            kind: ExprKind::Builtin(Builtin::Interpolate(vec![header, location])),
            ty: Type::Str,
            span,
        };
        Self::fail_unless(cond, message, span)
    }

    /// `assert_eq(left, right)`: stops the program, showing both values, when they
    /// differ. They are compared as `==` compares them, and computed once.
    fn assert_eq(&mut self, args: &[ast::Arg], span: Span) -> Expr {
        let params = Self::assert_params(&["left", "right"], Type::Error, span);
        let Some((mut values, order)) =
            self.match_args("assert_eq", &params, args, span, ArgsOf::Function)
        else {
            return error_expr(span);
        };
        let message = values.pop().unwrap();
        let right = values.pop().unwrap();
        let left = values.pop().unwrap();
        let quoted = format!(
            "{} == {}",
            self.source_text(left.span),
            self.source_text(right.span)
        );
        // `==` decides whether the two can be compared, and makes `none` a `?T`.
        let compared = self.binary(BinaryOp::Eq, left, right, span);
        let ExprKind::Binary { lhs, rhs, .. } = compared.kind else {
            return error_expr(span);
        };
        if compared.ty == Type::Error {
            return error_expr(span);
        }

        self.push_scope();
        let mut stmts = Vec::new();
        let mut locals = [0, 0];
        let mut operands = [Some(*lhs), Some(*rhs)];
        // In the order the source wrote them, which is the order they run in.
        for &i in order.iter().filter(|&&i| i < 2) {
            let value = operands[i].take().unwrap();
            let name = if i == 0 { "_left" } else { "_right" };
            locals[i] = self.new_local(name, value.ty, false);
            stmts.push(Stmt::Let {
                local: locals[i],
                value,
            });
        }
        self.pop_scope();
        let read = |this: &Self, i: usize| Expr {
            kind: ExprKind::Local(locals[i]),
            ty: this.locals[locals[i]].ty,
            span,
        };
        let ty = self.locals[locals[0]].ty;
        let cond = Expr {
            kind: ExprKind::Binary {
                op: BinaryOp::Eq,
                lhs: Box::new(read(self, 0)),
                rhs: Box::new(read(self, 1)),
            },
            ty: Type::Bool,
            span,
        };
        let mut parts = vec![self.assert_header(message, quoted)];
        if self.printable(ty) {
            // Strings are quoted, so a stray space shows.
            let quote = if ty == Type::Str { "\"" } else { "" };
            parts.push(Self::str_expr(format!("\n  left:  {quote}"), span));
            parts.push(read(self, 0));
            parts.push(Self::str_expr(format!("{quote}\n  right: {quote}"), span));
            parts.push(read(self, 1));
            if !quote.is_empty() {
                parts.push(Self::str_expr(quote, span));
            }
        }
        parts.push(Self::str_expr(self.source_location(span), span));
        let message = Expr {
            kind: ExprKind::Builtin(Builtin::Interpolate(parts)),
            ty: Type::Str,
            span,
        };
        stmts.push(Stmt::Expr(Self::fail_unless(cond, message, span)));
        Expr {
            kind: ExprKind::Block(Block { stmts, value: None }),
            ty: Type::Void,
            span,
        }
    }

    fn print(&mut self, args: &[ast::Arg], span: Span) -> Expr {
        let str_default = |text: &str| Expr {
            kind: ExprKind::Str(text.into()),
            ty: Type::Str,
            span,
        };
        let mut values = Vec::new();
        let mut sep = str_default(" ");
        let mut end = str_default("\n");
        for arg in args {
            let value = self.expr(&arg.value);
            match arg.name.as_ref().map(|n| n.name.as_str()) {
                None => {
                    let has_value = self.expect_value(&value);
                    if has_value && self.holds_secret(value.ty) {
                        let diagnostic = self.secret_shown("`print`", value.ty, value.span);
                        self.report(diagnostic);
                    } else if has_value && !value.ty.is_printable() {
                        let mut diagnostic = Diagnostic::error(
                            "E0202",
                            format!("`print` cannot show a `{}`", self.tn(value.ty)),
                            value.span,
                        );
                        if matches!(value.ty, Type::C(_)) {
                            diagnostic = diagnostic.with_help(
                                "convert it first: `int(x)` for a C integer, `float(x)` for a C float",
                            );
                        } else if matches!(value.ty, Type::CPtr(CType::Char)) {
                            diagnostic = diagnostic.with_help(
                                "turn it into a `string` with `c_string(p)`, inside `unsafe`",
                            );
                        }
                        self.report(diagnostic);
                    }
                    values.push(value);
                }
                Some("sep") => {
                    self.expect_type(&value, Type::Str, "the argument `sep`");
                    sep = value;
                }
                Some("end") => {
                    self.expect_type(&value, Type::Str, "the argument `end`");
                    end = value;
                }
                Some(other) => {
                    let name = arg.name.as_ref().unwrap();
                    self.report(
                        Diagnostic::error(
                            "E0215",
                            format!("`print` has no parameter named `{other}`"),
                            name.span,
                        )
                        .with_help("`print` takes values to show, plus `sep:` and `end:`"),
                    );
                }
            }
        }
        Expr {
            kind: ExprKind::Builtin(Builtin::Print {
                args: values,
                sep: Box::new(sep),
                end: Box::new(end),
            }),
            ty: Type::Void,
            span,
        }
    }

    fn conversion(&mut self, name: &str, args: &[ast::Arg], span: Span) -> Expr {
        let params = [ParamSig {
            name: "value".into(),
            ty: Type::Error,
            default: None,
        }];
        let Some((mut args, _)) = self.match_args(name, &params, args, span, ArgsOf::Function)
        else {
            return error_expr(span);
        };
        let value = args.remove(0);
        if !self.expect_value(&value) {
            return error_expr(span);
        }
        let (builtin, ty, accepted) = match name {
            "string" => (
                Builtin::ToString(Box::new(value.clone())),
                Type::Str,
                self.printable(value.ty),
            ),
            "int" => (
                Builtin::ToInt(Box::new(value.clone())),
                Type::Int,
                matches!(value.ty, Type::Int | Type::Float | Type::C(_) | Type::Error),
            ),
            _ => (
                Builtin::ToFloat(Box::new(value.clone())),
                Type::Float,
                matches!(value.ty, Type::Int | Type::Float | Type::C(_) | Type::Error),
            ),
        };
        if !accepted && name == "string" && self.holds_secret(value.ty) {
            let diagnostic = self.secret_shown("`string`", value.ty, value.span);
            self.report(diagnostic);
            return error_expr(span);
        }
        if !accepted {
            let mut diagnostic = Diagnostic::error(
                "E0202",
                format!("`{name}` cannot convert a `{}`", self.tn(value.ty)),
                value.span,
            );
            if value.ty == Type::Str {
                diagnostic = diagnostic.with_help(
                    "to read a number from text, use `strings.parse_int` or `strings.parse_float` \
                     from `std.strings`",
                );
            }
            self.report(diagnostic);
            return error_expr(span);
        }
        Expr {
            kind: ExprKind::Builtin(builtin),
            ty,
            span,
        }
    }

    // -----------------------------------------------------------------------
    // Constants
    // -----------------------------------------------------------------------

    /// Computes a constant at compile time; reports and returns `None` if it cannot.
    fn const_value(&mut self, expr: &Expr) -> Option<Expr> {
        match fold(expr) {
            Ok(literal) => Some(literal),
            Err(Some(diagnostic)) => {
                self.report(diagnostic);
                None
            }
            Err(None) => None,
        }
    }
}

/// An expression that is written like a type: `int`, `Pair[int, string]`.
fn expr_as_type(expr: &ast::Expr) -> Option<ast::TypeExpr> {
    let span = expr.span;
    match &expr.kind {
        ast::ExprKind::Name(name) => Some(ast::TypeExpr {
            kind: ast::TypeKind::Named {
                path: vec![ast::Ident {
                    name: name.clone(),
                    span,
                }],
                args: Vec::new(),
            },
            span,
        }),
        ast::ExprKind::Index { expr: base, items } => {
            let ast::ExprKind::Name(name) = &base.kind else {
                return None;
            };
            let args = items.iter().map(expr_as_type).collect::<Option<Vec<_>>>()?;
            Some(ast::TypeExpr {
                kind: ast::TypeKind::Named {
                    path: vec![ast::Ident {
                        name: name.clone(),
                        span: base.span,
                    }],
                    args,
                },
                span,
            })
        }
        _ => None,
    }
}

/// Rows with every `a | b` in the first column split into one row each.
fn expand_or(rows: Vec<Vec<Pat>>) -> Vec<Vec<Pat>> {
    let mut out = Vec::new();
    for row in rows {
        if let Some(Pat::Or(alts)) = row.first() {
            let expanded = alts
                .iter()
                .map(|alt| {
                    let mut copy = vec![alt.clone()];
                    copy.extend(row[1..].iter().cloned());
                    copy
                })
                .collect();
            out.extend(expand_or(expanded));
        } else {
            out.push(row);
        }
    }
    out
}

/// Folds a constant expression into a literal. `Err(None)` means the error was
/// already reported where the expression was checked.
fn fold(expr: &Expr) -> Result<Expr, Option<Diagnostic>> {
    let span = expr.span;
    let make = |kind, ty| Ok(Expr { kind, ty, span });
    let fail = |message: &str| Err(Some(Diagnostic::error("E0211", message.to_string(), span)));
    match &expr.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::None => Ok(expr.clone()),
        ExprKind::ToInterface(_) => fail("a value of an interface type is not a constant"),
        ExprKind::Recur { .. } => Err(None),
        ExprKind::Some(inner) => Ok(Expr {
            kind: ExprKind::Some(Box::new(fold(inner)?)),
            ty: expr.ty,
            span,
        }),
        ExprKind::List(items) => Ok(Expr {
            kind: ExprKind::List(items.iter().map(fold).collect::<Result<_, _>>()?),
            ty: expr.ty,
            span,
        }),
        ExprKind::Map(entries) => Ok(Expr {
            kind: ExprKind::Map(
                entries
                    .iter()
                    .map(|(k, v)| Ok::<_, Option<Diagnostic>>((fold(k)?, fold(v)?)))
                    .collect::<Result<_, _>>()?,
            ),
            ty: expr.ty,
            span,
        }),
        ExprKind::Error => Err(None),
        ExprKind::Unary { op, expr: operand } => match (op, fold(operand)?.kind) {
            (UnaryOp::Neg, ExprKind::Int(v)) => match v.checked_neg() {
                Some(v) => make(ExprKind::Int(v), expr.ty),
                None => fail("this constant overflows `int`"),
            },
            (UnaryOp::Neg, ExprKind::Float(v)) => make(ExprKind::Float(-v), Type::Float),
            (UnaryOp::Not, ExprKind::Bool(v)) => make(ExprKind::Bool(!v), Type::Bool),
            (UnaryOp::BitNot, ExprKind::Int(v)) => make(ExprKind::Int(!v), Type::Int),
            _ => Err(None),
        },
        ExprKind::Binary { op, lhs, rhs } => {
            use BinaryOp::*;
            let (l, r) = (fold(lhs)?.kind, fold(rhs)?.kind);
            let int = |v: Option<i64>| match v {
                Some(v) => make(ExprKind::Int(v), Type::Int),
                None => fail("this constant overflows `int`"),
            };
            let boolean = |v: bool| make(ExprKind::Bool(v), Type::Bool);
            let float = |v: f64| make(ExprKind::Float(v), Type::Float);
            match (l, r) {
                (ExprKind::Int(a), ExprKind::Int(b)) => match op {
                    Add => int(a.checked_add(b)),
                    Sub => int(a.checked_sub(b)),
                    Mul => int(a.checked_mul(b)),
                    Div | Rem if b == 0 => fail("division by zero in a constant"),
                    Div => int(a.checked_div(b)),
                    Rem => int(Some(a.checked_rem(b).unwrap_or(0))),
                    Pow if b < 0 => fail("negative exponent in a constant `**`"),
                    Pow => int(u32::try_from(b).ok().and_then(|b| a.checked_pow(b))),
                    Shl | Shr if !(0..64).contains(&b) => {
                        fail("shift amount must be between 0 and 63")
                    }
                    Shl => int(Some(((a as u64) << b) as i64)),
                    Shr => int(Some(a >> b)),
                    BitAnd => int(Some(a & b)),
                    BitOr => int(Some(a | b)),
                    BitXor => int(Some(a ^ b)),
                    Eq => boolean(a == b),
                    NotEq => boolean(a != b),
                    Lt => boolean(a < b),
                    LtEq => boolean(a <= b),
                    Gt => boolean(a > b),
                    GtEq => boolean(a >= b),
                    _ => Err(None),
                },
                (ExprKind::Float(a), ExprKind::Float(b)) => match op {
                    Add => float(a + b),
                    Sub => float(a - b),
                    Mul => float(a * b),
                    Div => float(a / b),
                    Rem => float(a % b),
                    Pow => float(a.powf(b)),
                    Eq => boolean(a == b),
                    NotEq => boolean(a != b),
                    Lt => boolean(a < b),
                    LtEq => boolean(a <= b),
                    Gt => boolean(a > b),
                    GtEq => boolean(a >= b),
                    _ => Err(None),
                },
                (ExprKind::Bool(a), ExprKind::Bool(b)) => match op {
                    And => boolean(a && b),
                    Or => boolean(a || b),
                    Eq => boolean(a == b),
                    NotEq => boolean(a != b),
                    _ => Err(None),
                },
                (ExprKind::Str(a), ExprKind::Str(b)) => match op {
                    Add => make(ExprKind::Str(a + &b), Type::Str),
                    Eq => boolean(a == b),
                    NotEq => boolean(a != b),
                    Lt => boolean(a < b),
                    LtEq => boolean(a <= b),
                    Gt => boolean(a > b),
                    GtEq => boolean(a >= b),
                    _ => Err(None),
                },
                _ => Err(None),
            }
        }
        _ => Err(Some(
            Diagnostic::error("E0211", "a `const` must be known at compile time", span)
                .with_help("use `let` for values computed while the program runs"),
        )),
    }
}
