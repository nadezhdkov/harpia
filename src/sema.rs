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
use crate::hir::{self, Block, Builtin, Expr, ExprKind, Function, Local, LocalId, Stmt, Type};
use crate::span::Span;

pub struct CheckResult {
    /// `None` when there were errors.
    pub program: Option<hir::Program>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn check(program: &ast::Program) -> CheckResult {
    let mut checker = Checker::default();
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
    }
}

const BUILTINS: &[&str] = &["print", "input", "string", "int", "float"];

fn phase_name(phase: u8) -> &'static str {
    match phase {
        4 => "structs, enums, optionals and errors",
        5 => "runtime: classes, lists and maps",
        6 => "standard library",
        8 => "interop",
        9 => "concurrency",
        10 => "attributes",
        _ => "a later phase",
    }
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
    name: String,
    /// The function name, where errors about the signature point.
    span: Span,
    params: Vec<ParamSig>,
    ret: Type,
}

#[derive(Debug, Clone)]
enum Binding {
    Local(LocalId),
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

#[derive(Default)]
struct Checker {
    diagnostics: Vec<Diagnostic>,
    functions: Vec<Signature>,
    function_ids: HashMap<String, usize>,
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
    /// Locals that are the variable of a `for` loop.
    for_vars: std::collections::HashSet<LocalId>,
}

/// "a `string`", "an `int`".
fn a_type(ty: Type) -> String {
    let article = if ty.name().starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    format!("{article} `{}`", ty.name())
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

fn closest<'n>(name: &str, candidates: impl Iterator<Item = &'n str>) -> Option<&'n str> {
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

    fn report(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    fn unsupported(&mut self, what: &str, phase: u8, span: Span) {
        self.report(
            Diagnostic::error("E0299", format!("{what} not supported yet"), span).with_help(
                format!(
                    "this arrives in roadmap phase {phase} ({})",
                    phase_name(phase)
                ),
            ),
        );
    }

    fn unsupported_expr(&mut self, what: &str, phase: u8, span: Span) -> Expr {
        self.unsupported(what, phase, span);
        error_expr(span)
    }

    fn conversion_help(expected: Type, found: Type) -> Option<&'static str> {
        match (expected, found) {
            (Type::Float, Type::Int) => Some("convert it with `float(x)`"),
            (Type::Int, Type::Float) => Some("convert it with `int(x)`, which drops the fraction"),
            (Type::Str, Type::Int | Type::Float | Type::Bool) => {
                Some("convert it with `string(x)`, or use interpolation: \"{x}\"")
            }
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
                expected.name(),
                expr.ty.name()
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
        let mut bodies = Vec::new();
        for item in &program.items {
            if let Some(attr) = item.attrs.first() {
                self.unsupported("attributes are", 10, attr.span);
            }
            match &item.kind {
                ast::ItemKind::Fn(decl) => {
                    if let Some(id) = self.declare_fn(decl) {
                        bodies.push((id, decl));
                    }
                }
                ast::ItemKind::Const(decl) => self.global_const(decl),
                ast::ItemKind::Struct(decl) => {
                    self.unsupported("structs are", 4, decl.name.span);
                    self.unsupported_names.insert(decl.name.name.clone());
                }
                ast::ItemKind::Class(decl) => {
                    self.unsupported("classes are", 5, decl.name.span);
                    self.unsupported_names.insert(decl.name.name.clone());
                }
                ast::ItemKind::Enum(decl) => {
                    self.unsupported("enums are", 4, decl.name.span);
                    self.unsupported_names.insert(decl.name.name.clone());
                }
                ast::ItemKind::Interface(decl) => {
                    self.unsupported("interfaces are", 4, decl.name.span);
                    self.unsupported_names.insert(decl.name.name.clone());
                }
                ast::ItemKind::Import(import) => self.unsupported("imports are", 6, import.span),
                ast::ItemKind::ExternFn { decl, .. } => {
                    self.unsupported("extern functions are", 8, decl.name.span);
                    self.unsupported_names.insert(decl.name.name.clone());
                }
            }
        }

        let main = self.check_main();
        let mut functions = Vec::with_capacity(bodies.len());
        for (id, decl) in bodies {
            debug_assert_eq!(id, functions.len());
            functions.push(self.check_fn(id, decl));
        }
        Some(hir::Program {
            functions,
            main: main?,
        })
    }

    fn check_main(&mut self) -> Option<usize> {
        let Some(&id) = self.function_ids.get("main") else {
            self.report(
                Diagnostic::error(
                    "E0212",
                    "this program has no `main` function",
                    Span::new(0, 0),
                )
                .with_help("execution starts at `fn main() { ... }`"),
            );
            return None;
        };
        let sig = &self.functions[id];
        if !sig.params.is_empty() || sig.ret != Type::Void {
            let span = sig.span;
            self.report(
                Diagnostic::error(
                    "E0212",
                    "`main` must take no parameters and return nothing",
                    span,
                )
                .with_help("declare it as `fn main() { ... }`"),
            );
            return None;
        }
        Some(id)
    }

    fn resolve_type(&mut self, ty: &ast::TypeExpr) -> Type {
        match &ty.kind {
            ast::TypeKind::Named { path, args } if path.len() == 1 && args.is_empty() => {
                match path[0].name.as_str() {
                    "int" | "i64" => Type::Int,
                    "float" | "f64" => Type::Float,
                    "bool" => Type::Bool,
                    "string" => Type::Str,
                    "void" => Type::Void,
                    name @ ("i8" | "i16" | "i32" | "u8" | "u16" | "u32" | "u64" | "usize"
                    | "uint" | "byte" | "f32" | "char") => {
                        self.unsupported(&format!("the type `{name}` is"), 4, ty.span);
                        Type::Error
                    }
                    name if self.unsupported_names.contains(name) => Type::Error,
                    name => {
                        let mut diagnostic =
                            Diagnostic::error("E0204", format!("unknown type `{name}`"), ty.span);
                        let known = ["int", "float", "bool", "string", "void"];
                        if let Some(similar) = closest(name, known.into_iter()) {
                            diagnostic = diagnostic.with_help(format!("did you mean `{similar}`?"));
                        }
                        self.report(diagnostic);
                        Type::Error
                    }
                }
            }
            ast::TypeKind::Named { args, .. } if !args.is_empty() => {
                self.unsupported("generic types are", 4, ty.span);
                Type::Error
            }
            ast::TypeKind::Named { .. } => {
                self.unsupported("module paths in types are", 6, ty.span);
                Type::Error
            }
            ast::TypeKind::Optional(_) => {
                self.unsupported("optional types are", 4, ty.span);
                Type::Error
            }
            ast::TypeKind::Fallible(_) => {
                self.unsupported("error types are", 4, ty.span);
                Type::Error
            }
            ast::TypeKind::List(_) | ast::TypeKind::Array { .. } => {
                self.unsupported("lists and arrays are", 5, ty.span);
                Type::Error
            }
            ast::TypeKind::Tuple(_) => {
                self.unsupported("tuples are", 4, ty.span);
                Type::Error
            }
            ast::TypeKind::Fn { .. } => {
                self.unsupported("function types are", 4, ty.span);
                Type::Error
            }
            ast::TypeKind::Pointer(_) => {
                self.unsupported("pointers are", 8, ty.span);
                Type::Error
            }
        }
    }

    fn declare_fn(&mut self, decl: &ast::FnDecl) -> Option<usize> {
        let name = &decl.name.name;
        if self.function_ids.contains_key(name) || BUILTINS.contains(&name.as_str()) {
            let message = if BUILTINS.contains(&name.as_str()) {
                format!("`{name}` is a built-in function")
            } else {
                format!("the function `{name}` is defined twice")
            };
            self.report(
                Diagnostic::error("E0213", message, decl.name.span)
                    .with_help("choose another name for this function"),
            );
            return None;
        }
        if let Some(generic) = decl.generics.first() {
            self.unsupported("generic functions are", 4, generic.name.span);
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
                self.expect_type(&value, ty, "the default value");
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

        let id = self.functions.len();
        self.functions.push(Signature {
            name: name.clone(),
            span: decl.name.span,
            params,
            ret,
        });
        self.function_ids.insert(name.clone(), id);
        Some(id)
    }

    fn global_const(&mut self, decl: &ast::LetDecl) {
        let ast::PatternKind::Name(name) = &decl.pattern.kind else {
            self.unsupported("destructuring is", 4, decl.pattern.span);
            return;
        };
        let value = self.expr(&decl.value);
        if let Some(ty) = &decl.ty {
            let ty = self.resolve_type(ty);
            self.expect_type(&value, ty, "the value");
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

    fn lookup(&self, name: &str) -> Option<Binding> {
        for scope in self.scopes.iter().rev() {
            if let Some(binding) = scope.get(name) {
                return Some(binding.clone());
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

    fn check_fn(&mut self, id: usize, decl: &ast::FnDecl) -> Function {
        let sig = self.functions[id].clone();
        self.locals = Vec::new();
        self.scopes = vec![HashMap::new()];
        self.ret = sig.ret;
        self.param_count = sig.params.len();
        self.loops = Vec::new();
        self.defer_depth = 0;
        self.for_vars.clear();

        let params = sig
            .params
            .iter()
            .map(|p| self.new_local(&p.name, p.ty, false))
            .collect();

        let body = match &decl.body {
            Some(ast::FnBody::Block(block)) => {
                // Parameters and the body share one scope: a `let` cannot hide a parameter.
                let body = self.stmts(&block.stmts, false);
                if sig.ret != Type::Void && sig.ret != Type::Error && body.ty() != Type::Never {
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
                                sig.ret.name()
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
                let stmt = if sig.ret == Type::Void {
                    Stmt::Expr(value)
                } else {
                    self.expect_type(&value, sig.ret, "the return value");
                    Stmt::Return(Some(value))
                };
                Block {
                    stmts: vec![stmt],
                    value: None,
                }
            }
            None => Block::default(),
        };

        Function {
            name: sig.name,
            params,
            ret: sig.ret,
            locals: std::mem::take(&mut self.locals),
            body,
        }
    }

    /// Checks a block in a new scope. With `as_value`, an expression at its
    /// end is its value; otherwise it is one more statement.
    fn block(&mut self, block: &ast::Block, as_value: bool) -> Block {
        self.scopes.push(HashMap::new());
        let block = self.stmts(&block.stmts, as_value);
        self.scopes.pop();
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
            } else if let Some(stmt) = self.stmt(stmt) {
                block.stmts.push(stmt);
            }
        }
        block
    }

    fn stmt(&mut self, stmt: &ast::Stmt) -> Option<Stmt> {
        match &stmt.kind {
            ast::StmtKind::Let(decl) => self.let_stmt(decl),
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
                            a_type(t)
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
                let value = self.expr(iter);
                match value.ty {
                    Type::Error => {}
                    Type::Str => self.unsupported("looping over the characters of a string is", 5, iter.span),
                    ty => self.report(
                        Diagnostic::error("E0221", format!("cannot loop over `{}`", ty.name()), iter.span)
                            .with_help("loop over a range of numbers: `for i in 0..n`, or `0..=n` to include `n`"),
                    ),
                }
                // Still check the body, to report its own errors.
                self.scopes.push(HashMap::new());
                self.for_var(pattern);
                self.loop_body(LoopKind::For, false, |c| c.block(body, false));
                self.scopes.pop();
                return None;
            }
        };
        self.scopes.push(HashMap::new());
        let var = self.for_var(pattern);
        let body = self
            .loop_body(LoopKind::For, false, |c| c.block(body, false))
            .0;
        self.scopes.pop();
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
                let local = self.new_local(name, Type::Int, false);
                self.for_vars.insert(local);
                Some(local)
            }
            ast::PatternKind::Wildcard => None,
            ast::PatternKind::Tuple(_) => {
                self.unsupported("`for` with several variables is", 5, pattern.span);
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

    fn let_stmt(&mut self, decl: &ast::LetDecl) -> Option<Stmt> {
        if let Some(else_block) = &decl.else_block {
            self.unsupported("`let ... else` is", 4, else_block.span);
        }
        let ast::PatternKind::Name(name) = &decl.pattern.kind else {
            self.unsupported("destructuring is", 4, decl.pattern.span);
            self.expr(&decl.value);
            self.bind_unsupported(&decl.pattern);
            return None;
        };

        let value = self.expr(&decl.value);
        let has_value = self.expect_value(&value);
        let declared = decl.ty.as_ref().map(|ty| self.resolve_type(ty));
        if let Some(declared) = declared {
            self.expect_type(&value, declared, "the value");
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
        let local = self.new_local(name, ty, decl.kind == LetKind::Var);
        Some(Stmt::Let { local, value })
    }

    fn assign(&mut self, target: &ast::Expr, op: ast::AssignOp, value: &ast::Expr) -> Option<Stmt> {
        let name = match &target.kind {
            ast::ExprKind::Name(name) => name,
            ast::ExprKind::Tuple(_) => {
                self.unsupported("assigning several values at once is", 4, target.span);
                return None;
            }
            _ => {
                self.unsupported("assigning to fields and elements is", 4, target.span);
                return None;
            }
        };
        let value = self.expr(value);
        let local = match self.lookup(name) {
            Some(Binding::Local(local)) => local,
            Some(Binding::Const(_)) => {
                self.report(Diagnostic::error(
                    "E0206",
                    format!("cannot change the constant `{name}`"),
                    target.span,
                ));
                return None;
            }
            None if self.function_ids.contains_key(name) || BUILTINS.contains(&name.as_str()) => {
                self.report(Diagnostic::error(
                    "E0206",
                    format!("cannot assign to `{name}`, which is a function"),
                    target.span,
                ));
                return None;
            }
            None => {
                self.unknown_name(name, target.span);
                return None;
            }
        };

        let info = self.locals[local].clone();
        if !info.mutable {
            let is_param = local < self.param_count;
            let help = if is_param {
                format!("parameters cannot change; copy it first: `var {name} = {name}`")
            } else if self.for_vars.contains(&local) {
                format!(
                    "the variable of a `for` loop cannot change; copy it first: `var {name} = {name}`"
                )
            } else {
                format!("declare it with `var` to allow changes: `var {name} = ...`")
            };
            self.report(
                Diagnostic::error(
                    "E0206",
                    format!("cannot change `{name}`, declared with `let`"),
                    target.span,
                )
                .with_help(help),
            );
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
                let current = Expr {
                    kind: ExprKind::Local(local),
                    ty: info.ty,
                    span: target.span,
                };
                let span = Span::new(target.span.start, value.span.end);
                self.binary(op, current, value, span)
            }
        };
        self.expect_type(&value, info.ty, &format!("the new value of `{name}`"));
        Some(Stmt::Assign { local, value })
    }

    fn return_stmt(&mut self, value: Option<&ast::Expr>, span: Span) -> Stmt {
        if self.defer_depth > 0 {
            self.report(
                Diagnostic::error("E0220", "`return` cannot leave a `defer`", span)
                    .with_help("deferred code runs while a block ends, so it must run to its end"),
            );
        }
        let Some(value) = value else {
            if self.ret != Type::Void && self.ret != Type::Error {
                self.report(Diagnostic::error(
                    "E0202",
                    format!(
                        "this function returns `{}`, so `return` needs a value",
                        self.ret.name()
                    ),
                    span,
                ));
            }
            return Stmt::Return(None);
        };
        let value = self.expr(value);
        if self.ret == Type::Void {
            if !matches!(value.ty, Type::Void | Type::Error | Type::Never) {
                self.report(
                    Diagnostic::error("E0202", "this function does not return a value", value.span)
                        .with_help(format!(
                            "add `-> {}` after the parameters to return it",
                            value.ty.name()
                        )),
                );
            }
        } else {
            self.expect_type(&value, self.ret, "the return value");
        }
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
            ast::ExprKind::Duration(_) => self.unsupported_expr("durations are", 6, span),
            ast::ExprKind::Char(_) => self.unsupported_expr("the `char` type is", 4, span),
            ast::ExprKind::None => self.unsupported_expr("optionals are", 4, span),
            ast::ExprKind::SelfValue => self.unsupported_expr("`self` is", 4, span),
            ast::ExprKind::List(_) => self.unsupported_expr("lists are", 5, span),
            ast::ExprKind::Map(_) => self.unsupported_expr("maps are", 5, span),
            ast::ExprKind::Tuple(_) => self.unsupported_expr("tuples are", 4, span),
            ast::ExprKind::Field { .. } => self.unsupported_expr("fields and methods are", 4, span),
            ast::ExprKind::Index { .. } | ast::ExprKind::Slice { .. } => {
                self.unsupported_expr("indexing is", 5, span)
            }
            ast::ExprKind::Try(_) => self.unsupported_expr("`?` is", 4, span),
            ast::ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => self.if_expr(cond, then_block, else_branch.as_deref(), span, as_value),
            ast::ExprKind::Match { .. } => self.unsupported_expr("`match` is", 4, span),
            ast::ExprKind::Lambda { .. } => self.unsupported_expr("lambdas are", 4, span),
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
            ast::ExprKind::Unsafe(_) => self.unsupported_expr("`unsafe` is", 8, span),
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
        self.scopes.push(HashMap::new());
        let cond = match cond {
            ast::Condition::Expr(cond) => self.condition(cond),
            ast::Condition::Let { pattern, value } => {
                self.expr(value);
                self.bind_unsupported(pattern);
                self.unsupported_expr("`if let` is", 4, pattern.span)
            }
        };
        let then_block = self.block(then_block, as_value);
        self.scopes.pop();
        let else_branch = else_branch.map(|e| Box::new(self.expr_as(e, as_value)));

        let then_ty = then_block.ty();
        let ty = match &else_branch {
            None if as_value && then_ty.has_value() => {
                self.report(
                    Diagnostic::error(
                        "E0219",
                        "this `if` has no `else`, so it has no value when its condition is false",
                        span,
                    )
                    .with_help(format!(
                        "add `else {{ ... }}` ending with {}",
                        a_type(then_ty)
                    )),
                );
                Type::Error
            }
            None => Type::Void,
            Some(else_branch) => match (then_ty, else_branch.ty) {
                (Type::Error, _) | (_, Type::Error) => Type::Error,
                (Type::Never, other) | (other, Type::Never) => other,
                (a, b) if a == b => a,
                (a, b) => {
                    let at = else_branch.span;
                    let mut diagnostic = Diagnostic::error(
                        "E0218",
                        format!(
                            "the branches of this `if` have different types: `{}` and `{}`",
                            a.name(),
                            b.name()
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
                    if self.expect_value(&value) && !value.ty.is_printable() {
                        self.report(Diagnostic::error(
                            "E0202",
                            format!("a `{}` cannot be shown in a string", value.ty.name()),
                            value.span,
                        ));
                    }
                    parts.push(value);
                }
            }
        }
        Expr {
            kind: ExprKind::Builtin(Builtin::Interpolate(parts)),
            ty: Type::Str,
            span,
        }
    }

    fn unknown_name(&mut self, name: &str, span: Span) {
        if self.unsupported_names.contains(name) {
            return;
        }
        let mut candidates = self.visible_names();
        candidates.extend(self.function_ids.keys().cloned());
        candidates.extend(BUILTINS.iter().map(|b| b.to_string()));
        let mut diagnostic = Diagnostic::error("E0203", format!("unknown name `{name}`"), span);
        if let Some(similar) = closest(name, candidates.iter().map(String::as_str)) {
            diagnostic = diagnostic.with_help(format!("did you mean `{similar}`?"));
        }
        self.report(diagnostic);
    }

    fn name(&mut self, name: &str, span: Span) -> Expr {
        match self.lookup(name) {
            Some(Binding::Local(local)) => Expr {
                kind: ExprKind::Local(local),
                ty: self.locals[local].ty,
                span,
            },
            Some(Binding::Const(literal)) => Expr { span, ..literal },
            None if self.function_ids.contains_key(name) || BUILTINS.contains(&name) => {
                self.report(
                    Diagnostic::error("E0209", format!("`{name}` is a function"), span).with_help(
                        format!(
                            "call it with `{name}(...)`; functions as values arrive in phase 4"
                        ),
                    ),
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
            (UnaryOp::Neg, Type::Int | Type::Float) => operand.ty,
            (UnaryOp::Not, Type::Bool) => Type::Bool,
            (UnaryOp::BitNot, Type::Int) => Type::Int,
            (op, ty) => {
                let mut diagnostic = Diagnostic::error(
                    "E0201",
                    format!("cannot apply `{}` to `{}`", op.as_str(), ty.name()),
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
        let (lt, rt) = (lhs.ty, rhs.ty);
        let unsupported = match op {
            Coalesce => Some(("`??` is", 4)),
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

        let numeric = |t: Type| matches!(t, Type::Int | Type::Float);
        let ty = if lt == Type::Error || rt == Type::Error {
            Some(Type::Error)
        } else {
            match op {
                Add if lt == Type::Str && rt == Type::Str => Some(Type::Str),
                Add | Sub | Mul | Div | Rem | Pow if lt == rt && numeric(lt) => Some(lt),
                BitAnd | BitOr | BitXor | Shl | Shr if lt == Type::Int && rt == Type::Int => {
                    Some(Type::Int)
                }
                Eq | NotEq if lt == rt && lt != Type::Void => Some(Type::Bool),
                Lt | LtEq | Gt | GtEq if lt == rt && (numeric(lt) || lt == Type::Str) => {
                    Some(Type::Bool)
                }
                And | Or if lt == Type::Bool && rt == Type::Bool => Some(Type::Bool),
                _ => None,
            }
        };

        let ty = ty.unwrap_or_else(|| {
            let (lname, rname) = (lt.name(), rt.name());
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
            let help = if numeric(lt) && numeric(rt) {
                Some("convert one side so both match: `float(x)` or `int(x)`")
            } else if op == Add && (lt == Type::Str || rt == Type::Str) {
                Some("join text with interpolation instead: \"{a}{b}\"")
            } else if matches!(op, And | Or) {
                Some("`and` and `or` work on `bool` values")
            } else if lt == Type::Void || rt == Type::Void {
                Some("a function that returns nothing has no value to use here")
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
            ast::ExprKind::Field { .. } => return self.unsupported_expr("methods are", 4, span),
            _ => {
                self.report(Diagnostic::error(
                    "E0209",
                    "this cannot be called",
                    callee.span,
                ));
                return error_expr(span);
            }
        };
        if self.scopes.iter().any(|s| s.contains_key(name)) {
            self.report(Diagnostic::error(
                "E0209",
                format!("`{name}` is a variable, not a function"),
                callee.span,
            ));
            return error_expr(span);
        }

        match name.as_str() {
            "print" => return self.print(args, span),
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
                let Some((mut args, _)) = self.match_args("input", &params, args, span) else {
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
            _ => {}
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
        match self.match_args(&sig.name, &sig.params, args, span) {
            Some((args, order)) => Expr {
                kind: ExprKind::Call { func, args, order },
                ty: sig.ret,
                span,
            },
            None => error_expr(span),
        }
    }

    /// Puts arguments in parameter order, filling defaults. `None` after errors.
    fn match_args(
        &mut self,
        fn_name: &str,
        params: &[ParamSig],
        args: &[ast::Arg],
        span: Span,
    ) -> Option<(Vec<Expr>, Vec<usize>)> {
        let mut slots: Vec<Option<Expr>> = vec![None; params.len()];
        let mut order = Vec::with_capacity(params.len());
        let mut ok = true;
        let mut positional = 0;
        for arg in args {
            let value = self.expr(&arg.value);
            let index = match &arg.name {
                None => {
                    if positional >= params.len() {
                        let count = params.len();
                        let plural = if count == 1 { "" } else { "s" };
                        self.report(Diagnostic::error(
                            "E0205",
                            format!(
                                "`{fn_name}` takes {count} argument{plural}, but more were given"
                            ),
                            value.span,
                        ));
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
                            format!("the argument `{}` is given twice", name.name),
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
                            "it takes no arguments".to_string()
                        } else {
                            format!("its parameters are {}", names.join(", "))
                        };
                        self.report(
                            Diagnostic::error(
                                "E0215",
                                format!("`{fn_name}` has no parameter named `{}`", name.name),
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
            if self.expect_value(&value) {
                self.expect_type(&value, param.ty, &format!("the argument `{}`", param.name));
            }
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
                    self.report(Diagnostic::error(
                        "E0205",
                        format!(
                            "missing the argument `{}` in this call to `{fn_name}`",
                            param.name
                        ),
                        span,
                    ));
                    ok = false;
                }
            }
        }
        ok.then_some((result, order))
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
                    if self.expect_value(&value) && !value.ty.is_printable() {
                        self.report(Diagnostic::error(
                            "E0202",
                            format!("`print` cannot show a `{}`", value.ty.name()),
                            value.span,
                        ));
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
        let Some((mut args, _)) = self.match_args(name, &params, args, span) else {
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
                value.ty.is_printable(),
            ),
            "int" => (
                Builtin::ToInt(Box::new(value.clone())),
                Type::Int,
                matches!(value.ty, Type::Int | Type::Float | Type::Error),
            ),
            _ => (
                Builtin::ToFloat(Box::new(value.clone())),
                Type::Float,
                matches!(value.ty, Type::Int | Type::Float | Type::Error),
            ),
        };
        if !accepted {
            let mut diagnostic = Diagnostic::error(
                "E0202",
                format!("`{name}` cannot convert a `{}`", value.ty.name()),
                value.span,
            );
            if value.ty == Type::Str {
                diagnostic = diagnostic.with_help(
                    "reading numbers from text can fail; it arrives with error handling in phase 4",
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

/// Folds a constant expression into a literal. `Err(None)` means the error was
/// already reported where the expression was checked.
fn fold(expr: &Expr) -> Result<Expr, Option<Diagnostic>> {
    let span = expr.span;
    let make = |kind, ty| Ok(Expr { kind, ty, span });
    let fail = |message: &str| Err(Some(Diagnostic::error("E0211", message.to_string(), span)));
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) => {
            Ok(expr.clone())
        }
        ExprKind::Error => Err(None),
        ExprKind::Unary { op, expr: operand } => match (op, fold(operand)?.kind) {
            (UnaryOp::Neg, ExprKind::Int(v)) => match v.checked_neg() {
                Some(v) => make(ExprKind::Int(v), Type::Int),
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
