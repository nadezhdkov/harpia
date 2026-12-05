//! Semantic analysis: resolves names, checks types and builds the HIR.
//!
//! Roadmap phase 2 covers `int`, `float`, `bool` and `string`, functions,
//! `let` / `var` / `const`, operators, string interpolation and the built-in
//! functions `print`, `input`, `string`, `int` and `float`. Everything else the
//! parser accepts is reported as "not supported yet" with the phase that adds it.

use std::collections::HashMap;

use crate::ast::{self, BinaryOp, LetKind, UnaryOp};
use crate::diagnostic::Diagnostic;
use crate::hir::{self, Builtin, Expr, ExprKind, Function, Local, LocalId, Stmt, Type};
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
        3 => "control flow",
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

    /// Reports a `void` value used where a value is needed.
    fn expect_value(&mut self, expr: &Expr) -> bool {
        if expr.ty == Type::Void {
            self.report(Diagnostic::error("E0214", "this has no value", expr.span).with_help(
                "the function returns nothing; give it a return type with `-> Type` to use its result",
            ));
            return false;
        }
        true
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

        let params = sig
            .params
            .iter()
            .map(|p| self.new_local(&p.name, p.ty, false))
            .collect();

        let body = match &decl.body {
            Some(ast::FnBody::Block(block)) => {
                let stmts: Vec<Stmt> = block.stmts.iter().filter_map(|s| self.stmt(s)).collect();
                let returns = stmts.iter().any(|s| matches!(s, Stmt::Return(_)));
                if sig.ret != Type::Void && sig.ret != Type::Error && !returns {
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
                        .with_help("end the function with `return <value>`"),
                    );
                }
                stmts
            }
            Some(ast::FnBody::Expr(expr)) => {
                let value = self.expr(expr);
                if sig.ret == Type::Void {
                    vec![Stmt::Expr(value)]
                } else {
                    self.expect_type(&value, sig.ret, "the return value");
                    vec![Stmt::Return(Some(value))]
                }
            }
            None => Vec::new(),
        };

        Function {
            name: sig.name,
            params,
            ret: sig.ret,
            locals: std::mem::take(&mut self.locals),
            body,
        }
    }

    fn stmt(&mut self, stmt: &ast::Stmt) -> Option<Stmt> {
        match &stmt.kind {
            ast::StmtKind::Let(decl) => self.let_stmt(decl),
            ast::StmtKind::Assign { target, op, value } => self.assign(target, *op, value),
            ast::StmtKind::Expr(expr) => Some(Stmt::Expr(self.expr(expr))),
            ast::StmtKind::Return(value) => Some(self.return_stmt(value.as_ref(), stmt.span)),
            ast::StmtKind::While { .. } => {
                self.unsupported("`while` loops are", 3, stmt.span);
                None
            }
            ast::StmtKind::For { .. } => {
                self.unsupported("`for` loops are", 3, stmt.span);
                None
            }
            ast::StmtKind::Break(_) | ast::StmtKind::Continue => {
                self.unsupported("`break` and `continue` are", 3, stmt.span);
                None
            }
            ast::StmtKind::Defer(_) => {
                self.unsupported("`defer` is", 3, stmt.span);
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
            if value.ty != Type::Void && value.ty != Type::Error {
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

    fn expr(&mut self, expr: &ast::Expr) -> Expr {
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
            ast::ExprKind::If { .. } => self.unsupported_expr("`if` is", 3, span),
            ast::ExprKind::Match { .. } => self.unsupported_expr("`match` is", 4, span),
            ast::ExprKind::Lambda { .. } => self.unsupported_expr("lambdas are", 4, span),
            ast::ExprKind::Block(_) => self.unsupported_expr("block expressions are", 3, span),
            ast::ExprKind::Loop(_) => self.unsupported_expr("`loop` is", 3, span),
            ast::ExprKind::Scope(_) | ast::ExprKind::Spawn(_) | ast::ExprKind::Await(_) => {
                self.unsupported_expr("concurrency is", 9, span)
            }
            ast::ExprKind::Unsafe(_) => self.unsupported_expr("`unsafe` is", 8, span),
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
            Range | RangeInclusive => Some(("ranges are", 3)),
            In | NotIn => Some(("`in` is", 5)),
            Is => Some(("`is` is", 4)),
            _ => None,
        };
        if let Some((what, phase)) = unsupported {
            return self.unsupported_expr(what, phase, span);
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
