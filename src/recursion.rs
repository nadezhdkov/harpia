//! `harpia inspect --recursion`: which functions recurse, how, and what is left
//! to do after each recursive call.
//!
//! Reads the checked program (HIR). Builds the call graph, finds the groups of
//! functions that call each other (strongly connected components), and walks
//! each recursive function to see, for every call into its group, whether the
//! call is in tail position and, if not, what is still pending when it returns.
//! The notion of tail position is the checker's, the one `recur` must meet.

use std::fmt::Write;

use crate::hir::{
    Block, Builtin, Expr, ExprKind, FuncId, Function, Place, Program, Step, Stmt, Type, TypeTables,
    holds_reference,
};
use crate::span::{SourceFile, Span};

/// A call from one function to others: several targets for a method of an interface.
struct Site {
    span: Span,
    /// The function called as written: for a method of an interface, the interface's.
    callee: FuncId,
    /// The functions that can run: for a method of an interface, each class's.
    targets: Vec<FuncId>,
    /// `recur(...)`: a jump to the start of the current function, not a call.
    recur: bool,
    /// What still runs after the call returns, innermost first; empty in tail position.
    pending: Vec<String>,
    /// Inside a loop, where `recur` is not allowed even in tail position.
    in_loop: bool,
    /// A method called on another object than `self`, which `recur` keeps.
    other_object: bool,
}

/// What kind of transfer a site is.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Call,
    /// A method called on another object than `self`.
    CallOnOther,
    Recur,
}

/// How many calls into the function's own group one run of an expression can make:
/// `done` on the paths that leave it (`return`), `open` on the paths that go on.
#[derive(Clone, Copy)]
struct Paths {
    done: usize,
    open: Option<usize>,
}

impl Paths {
    const ZERO: Paths = Paths {
        done: 0,
        open: Some(0),
    };

    /// `self`, then `next`.
    fn then(self, next: Paths) -> Paths {
        match self.open {
            Some(open) => Paths {
                done: self.done.max(open + next.done),
                open: next.open.map(|n| open + n),
            },
            None => self,
        }
    }

    /// One of `self` or `other`.
    fn or(self, other: Paths) -> Paths {
        Paths {
            done: self.done.max(other.done),
            open: match (self.open, other.open) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            },
        }
    }

    fn most(self) -> usize {
        self.done.max(self.open.unwrap_or(0))
    }
}

/// Walks one function body, collecting its call sites.
struct Walk<'a> {
    program: &'a Program,
    id: FuncId,
    func: &'a Function,
    /// Which functions count as recursive calls for `Paths`; empty on the first pass.
    group: &'a [bool],
    sites: Vec<Site>,
    /// Why the current expression is not in tail position, outermost first.
    reasons: Vec<String>,
    loops: usize,
    defers: usize,
    /// Variables in scope that hold counted references, released after a call.
    counted: Vec<String>,
}

impl Walk<'_> {
    fn new<'a>(program: &'a Program, id: FuncId, group: &'a [bool]) -> Walk<'a> {
        let func = &program.functions[id];
        let mut walk = Walk {
            program,
            id,
            func,
            group,
            sites: Vec::new(),
            reasons: Vec::new(),
            loops: 0,
            defers: 0,
            counted: Vec::new(),
        };
        for &p in &func.params {
            if walk.holds_object(func.locals[p].ty) {
                walk.counted.push(func.locals[p].name.clone());
            }
        }
        walk
    }

    fn holds_object(&self, ty: Type) -> bool {
        let p = self.program;
        holds_reference(
            &TypeTables {
                structs: &p.structs,
                enums: &p.enums,
                optionals: &p.optionals,
                results: &p.results,
                lists: &p.lists,
                maps: &p.maps,
            },
            ty,
        )
    }

    fn type_name(&self, ty: Type) -> String {
        ty.name(&self.program.names())
    }

    /// Walks `expr` with one more reason it is not in tail position.
    fn under(&mut self, reason: impl Into<String>, expr: &Expr) -> Paths {
        self.reasons.push(reason.into());
        let paths = self.expr(expr);
        self.reasons.pop();
        paths
    }

    fn under_all<'e>(&mut self, reason: &str, exprs: impl IntoIterator<Item = &'e Expr>) -> Paths {
        let mut paths = Paths::ZERO;
        for expr in exprs {
            paths = paths.then(self.under(reason, expr));
        }
        paths
    }

    /// Arguments in the order they are evaluated, then the call itself.
    fn call(
        &mut self,
        span: Span,
        callee: FuncId,
        reason: &str,
        args: &[Expr],
        order: &[usize],
    ) -> Paths {
        let paths = self.under_all(reason, order.iter().map(|&i| &args[i]));
        self.site(span, callee, Kind::Call, paths)
    }

    fn site(&mut self, span: Span, callee: FuncId, kind: Kind, before: Paths) -> Paths {
        let recur = kind == Kind::Recur;
        let mut pending: Vec<String> = self.reasons.iter().rev().cloned().collect();
        // `a + f() + b` and nested loops would repeat themselves.
        pending.dedup();
        if self.defers > 0 {
            pending.push("the `defer`".into());
        }
        if let Some(name) = self.counted.last() {
            pending.push(format!("releasing `{name}`"));
        }
        // A `recur` is a jump: it adds no frame, so it is not a call on the path.
        let recursive = !recur && self.group.get(callee) == Some(&true);
        let targets = match &self.program.functions[callee].dispatch {
            Some(table) => table.iter().map(|&(_, f)| f).collect(),
            None => vec![callee],
        };
        self.sites.push(Site {
            span,
            callee,
            targets,
            recur,
            pending,
            in_loop: self.loops > 0,
            other_object: kind == Kind::CallOnOther,
        });
        let paths = before.then(Paths {
            done: 0,
            open: Some(usize::from(recursive)),
        });
        if recur {
            Paths {
                done: paths.most(),
                open: None,
            }
        } else {
            paths
        }
    }

    fn block(&mut self, block: &Block) -> Paths {
        let (defers, counted) = (self.defers, self.counted.len());
        let mut paths = Paths::ZERO;
        let last = block.stmts.len();
        for (i, stmt) in block.stmts.iter().enumerate() {
            let is_last = block.value.is_none() && i + 1 == last;
            paths = paths.then(self.stmt(stmt, is_last));
        }
        if let Some(value) = &block.value {
            paths = paths.then(self.expr(value));
        }
        self.defers = defers;
        self.counted.truncate(counted);
        paths
    }

    fn stmt(&mut self, stmt: &Stmt, is_last: bool) -> Paths {
        match stmt {
            Stmt::Let { local, value } => {
                let local = &self.func.locals[*local];
                let paths = self.under(format!("storing in `{}`", local.name), value);
                if self.holds_object(local.ty) {
                    self.counted.push(local.name.clone());
                }
                paths
            }
            Stmt::Assign { place, value } => {
                let name = self.func.locals[place.local].name.clone();
                let paths = self.under(format!("assigning to `{name}`"), value);
                paths.then(self.place(place))
            }
            Stmt::Expr(value) if is_last => self.expr(value),
            Stmt::Expr(value) => self.under("the statements after it", value),
            Stmt::Return(value) => {
                // The value of a `return` is the function's, wherever it is written.
                let reasons = std::mem::take(&mut self.reasons);
                let paths = value.as_ref().map_or(Paths::ZERO, |v| self.expr(v));
                self.reasons = reasons;
                Paths {
                    done: paths.most(),
                    open: None,
                }
            }
            Stmt::While { cond, body } => {
                let paths = self.under("the loop", cond);
                self.in_loop(paths, |w| w.block(body))
            }
            Stmt::For {
                start, end, body, ..
            } => {
                let paths = self
                    .under("the loop", start)
                    .then(self.under("the loop", end));
                self.in_loop(paths, |w| w.block(body))
            }
            Stmt::ForEach { list, body, .. } => {
                let paths = self.under("the loop", list);
                self.in_loop(paths, |w| w.block(body))
            }
            Stmt::Break(value) => {
                let paths = value.as_ref().map_or(Paths::ZERO, |v| self.expr(v));
                Paths {
                    done: paths.most(),
                    open: None,
                }
            }
            Stmt::Continue => Paths {
                done: 0,
                open: None,
            },
            Stmt::Defer(body) => {
                self.reasons.push("a `defer`".into());
                self.block(body);
                self.reasons.pop();
                self.defers += 1;
                Paths::ZERO
            }
        }
    }

    /// A loop body runs any number of times: one recursive call on a path that goes
    /// round again may be many. A call followed by `return` happens once.
    fn in_loop(&mut self, before: Paths, body: impl FnOnce(&mut Self) -> Paths) -> Paths {
        self.loops += 1;
        self.reasons.push("the loop".into());
        let inside = body(self);
        self.reasons.pop();
        self.loops -= 1;
        let many = if inside.open.unwrap_or(0) > 0 { 2 } else { 0 };
        before.then(Paths {
            done: inside.done,
            open: Some(many),
        })
    }

    fn place(&mut self, place: &Place) -> Paths {
        let mut paths = Paths::ZERO;
        for step in &place.steps {
            if let Step::Index(index) = step {
                paths = paths.then(self.under("indexing", index));
            }
        }
        paths
    }

    fn field_name(&self, ty: Type, field: usize) -> Option<&str> {
        match ty {
            Type::Struct(id) | Type::Class(id) => self.program.structs[id]
                .fields
                .get(field)
                .map(|f| f.name.as_str()),
            _ => None,
        }
    }

    fn expr(&mut self, expr: &Expr) -> Paths {
        match &expr.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Local(_)
            | ExprKind::None
            | ExprKind::CCallback { .. }
            | ExprKind::Error => Paths::ZERO,
            ExprKind::Unary { op, expr } => self.under(format!("`{}`", op.as_str()), expr),
            ExprKind::Binary { op, lhs, rhs } => {
                let reason = format!("`{}`", op.as_str());
                self.under(&reason, lhs).then(self.under(&reason, rhs))
            }
            ExprKind::Coalesce { lhs, rhs } => {
                let left = self.under("`??`", lhs);
                left.then(self.under("`??`", rhs).or(Paths::ZERO))
            }
            ExprKind::Call { func, args, order } => {
                let name = function_name(self.program, *func);
                self.call(
                    expr.span,
                    *func,
                    &format!("argument of `{name}`"),
                    args,
                    order,
                )
            }
            // What a closure does when it runs is not known here: the call of a value is not a recursion.
            ExprKind::Lambda { captures, .. } => self.under_all("captured value", captures),
            ExprKind::CallValue { callee, args } => {
                let paths = self.under("callee", callee);
                paths.then(self.under_all("argument of a function value", args))
            }
            ExprKind::MethodCall {
                func,
                receiver,
                args,
                order,
            } => {
                let name = method_name(self.program, *func);
                let reason = format!("call of `.{name}`");
                let paths = self.under(&reason, receiver);
                let arg = format!("argument of `.{name}`");
                let paths = paths.then(self.under_all(&arg, order.iter().map(|&i| &args[i])));
                // `self` is local 0 of a method.
                let on_self = self.func.receiver.is_some() && receiver.kind == ExprKind::Local(0);
                let kind = if on_self {
                    Kind::Call
                } else {
                    Kind::CallOnOther
                };
                self.site(expr.span, *func, kind, paths)
            }
            ExprKind::Construct { id, args, order } => {
                let def = &self.program.structs[*id];
                let reason = format!("making a `{}`", def.name);
                match def.init {
                    // A class with an `init` runs it: that is a call.
                    Some(init) => self.call(expr.span, init, &reason, args, order),
                    None => self.under_all(&reason, order.iter().map(|&i| &args[i])),
                }
            }
            ExprKind::Variant {
                id,
                variant,
                args,
                order,
            } => {
                let def = &self.program.enums[*id];
                let reason = format!("making a `{}.{}`", def.name, def.variants[*variant].name);
                self.under_all(&reason, order.iter().map(|&i| &args[i]))
            }
            ExprKind::Match { scrutinee, arms } => {
                let mut paths = self.under("the `match` subject", scrutinee);
                let mut branches: Option<Paths> = None;
                for arm in arms {
                    let guard = match &arm.guard {
                        Some(guard) => self.under("a `match` guard", guard),
                        None => Paths::ZERO,
                    };
                    let arm_paths = guard.then(self.expr(&arm.body));
                    branches = Some(branches.map_or(arm_paths, |b| b.or(arm_paths)));
                }
                if let Some(branches) = branches {
                    paths = paths.then(branches);
                }
                paths
            }
            ExprKind::ToInterface(inner)
            | ExprKind::Some(inner)
            | ExprKind::Ok(Some(inner))
            | ExprKind::Fail(inner) => {
                let reason = format!("making a `{}`", self.type_name(expr.ty));
                self.under(reason, inner)
            }
            ExprKind::Ok(None) => Paths::ZERO,
            ExprKind::Try(inner) => self.under("`?`", inner),
            ExprKind::List(items) => self.under_all("making a list", items),
            ExprKind::Map(entries) => {
                self.under_all("making a map", entries.iter().flat_map(|(k, v)| [k, v]))
            }
            ExprKind::Index { list, index } => {
                self.under_all("indexing", [list.as_ref(), index.as_ref()])
            }
            ExprKind::Slice { list, start, end } => {
                let parts = [Some(list), start.as_ref(), end.as_ref()];
                self.under_all("slicing", parts.into_iter().flatten().map(|e| e.as_ref()))
            }
            ExprKind::Field { expr: inner, field } => {
                let reason = match self.field_name(inner.ty, *field) {
                    Some(name) => format!("reading `.{name}`"),
                    None => "reading a field".into(),
                };
                self.under(reason, inner)
            }
            ExprKind::Builtin(builtin) => self.builtin(builtin),
            ExprKind::Recur { args, order } => {
                let paths = self.under_all("argument of `recur`", order.iter().map(|&i| &args[i]));
                self.site(expr.span, self.id, Kind::Recur, paths)
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let paths = self.under("the `if` condition", cond);
                let then = self.block(then_block);
                let other = else_branch.as_ref().map_or(Paths::ZERO, |e| self.expr(e));
                paths.then(then.or(other))
            }
            ExprKind::Block(block) => self.block(block),
            ExprKind::Loop(body) => self.in_loop(Paths::ZERO, |w| w.block(body)),
        }
    }

    fn builtin(&mut self, builtin: &Builtin) -> Paths {
        match builtin {
            Builtin::Print { args, sep, end } => self.under_all(
                "argument of `print`",
                args.iter().chain([sep.as_ref(), end.as_ref()]),
            ),
            Builtin::Input { prompt } => self.under("argument of `input`", prompt),
            Builtin::ToString(e) => self.under("argument of `string`", e),
            Builtin::ToInt(e) => self.under("argument of `int`", e),
            Builtin::ToFloat(e) => self.under("argument of `float`", e),
            Builtin::ToC(c, e) => self.under(format!("argument of `{}`", c.name()), e),
            Builtin::LendC(e) => self.under("argument lent to C", e),
            Builtin::FromC(e) => self.under("argument of `c_string`", e),
            Builtin::IsNull(e) => self.under("argument of `is_null`", e),
            Builtin::Expose(e) => self.under("receiver of `expose`", e),
            Builtin::NewCString(e) => self.under("argument of `c_new_string`", e),
            Builtin::CFree(e) => self.under("argument of `c_free`", e),
            Builtin::PtrRead(e) => self.under("receiver of `read`", e),
            Builtin::PtrWrite { ptr, value } => self
                .under("receiver of `write`", ptr)
                .then(self.under("argument of `write`", value)),
            Builtin::PtrOffset { ptr, count } => self
                .under("receiver of `offset`", ptr)
                .then(self.under("argument of `offset`", count)),
            Builtin::PtrCast(_, e) | Builtin::PtrCastStruct(_, e) => {
                self.under("receiver of a pointer conversion", e)
            }
            Builtin::PtrElemSize(_, e) => self.under("receiver of `elem_size`", e),
            Builtin::Interpolate(parts) => self.under_all("string interpolation", parts),
            Builtin::Error(e) => self.under("argument of `error`", e),
            Builtin::ErrorMessage(e) => self.under("reading `.message`", e),
            Builtin::StrOp { op, recv, args } => {
                let reason = format!("call of `.{op}`");
                self.under_all(&reason, std::iter::once(recv.as_ref()).chain(args))
            }
            Builtin::Std { name, args } => self.under_all(&format!("argument of `{name}`"), args),
            Builtin::Len(e) => self.under("reading `.len`", e),
            Builtin::MapGet { map, key } => {
                self.under_all("call of `.get`", [map.as_ref(), key.as_ref()])
            }
            Builtin::Has { coll, key } => {
                self.under_all("call of `.has`", [coll.as_ref(), key.as_ref()])
            }
            Builtin::Remove { coll, key } => {
                self.under_all("call of `.remove`", [coll.as_ref(), key.as_ref()])
            }
            Builtin::SetAdd { set, value } => {
                self.under_all("call of `.add`", [set.as_ref(), value.as_ref()])
            }
            Builtin::Push { list, value } => {
                self.under_all("call of `.push`", [list.as_ref(), value.as_ref()])
            }
            Builtin::Pop(e) => self.under("call of `.pop`", e),
            Builtin::Clear(e) => self.under("call of `.clear`", e),
            Builtin::AssertFailed(e) => self.under("a failed assertion", e),
        }
    }
}

/// A function's name; a method's is already `Type.name`.
fn function_name(program: &Program, id: FuncId) -> &str {
    &program.functions[id].name
}

/// `name` of a method `Type.name`, as it is written after the dot.
fn method_name(program: &Program, id: FuncId) -> &str {
    let name = function_name(program, id);
    name.rsplit('.').next().unwrap_or(name)
}

/// The groups of functions that can reach each other (Tarjan's algorithm), as a group index per function.
fn components(edges: &[Vec<FuncId>]) -> Vec<usize> {
    struct State<'a> {
        edges: &'a [Vec<FuncId>],
        index: Vec<Option<usize>>,
        low: Vec<usize>,
        stack: Vec<FuncId>,
        on_stack: Vec<bool>,
        group: Vec<usize>,
        next: usize,
        groups: usize,
    }
    fn visit(s: &mut State, v: FuncId) {
        s.index[v] = Some(s.next);
        s.low[v] = s.next;
        s.next += 1;
        s.stack.push(v);
        s.on_stack[v] = true;
        for i in 0..s.edges[v].len() {
            let w = s.edges[v][i];
            match s.index[w] {
                None => {
                    visit(s, w);
                    s.low[v] = s.low[v].min(s.low[w]);
                }
                Some(index) if s.on_stack[w] => s.low[v] = s.low[v].min(index),
                Some(_) => {}
            }
        }
        if Some(s.low[v]) == s.index[v] {
            while let Some(w) = s.stack.pop() {
                s.on_stack[w] = false;
                s.group[w] = s.groups;
                if w == v {
                    break;
                }
            }
            s.groups += 1;
        }
    }
    let n = edges.len();
    let mut s = State {
        edges,
        index: vec![None; n],
        low: vec![0; n],
        stack: Vec::new(),
        on_stack: vec![false; n],
        group: vec![0; n],
        next: 0,
        groups: 0,
    };
    for v in 0..n {
        if s.index[v].is_none() {
            visit(&mut s, v);
        }
    }
    s.group
}

/// The report: each recursive function, its kind, and each call into its group.
pub fn report(program: &Program, file: &SourceFile) -> String {
    let n = program.functions.len();
    let sites: Vec<Vec<Site>> = program
        .functions
        .iter()
        .enumerate()
        .map(|(id, func)| {
            let mut walk = Walk::new(program, id, &[]);
            walk.block(&func.body);
            walk.sites
        })
        .collect();
    let mut edges: Vec<Vec<FuncId>> = sites
        .iter()
        .map(|s| s.iter().filter(|s| !s.recur).map(|s| s.callee).collect())
        .collect();
    // A method of an interface has no body: it reaches every class's method.
    for (id, func) in program.functions.iter().enumerate() {
        if let Some(table) = &func.dispatch {
            edges[id].extend(table.iter().map(|&(_, f)| f));
        }
    }
    let group = components(&edges);

    let mut out = String::new();
    for (id, func) in program.functions.iter().enumerate() {
        if func.dispatch.is_some() {
            continue;
        }
        let members: Vec<FuncId> = (0..n).filter(|&f| group[f] == group[id]).collect();
        let in_group: Vec<bool> = (0..n).map(|f| group[f] == group[id]).collect();
        let calls: Vec<&Site> = sites[id]
            .iter()
            .filter(|s| s.recur || in_group[s.callee])
            .collect();
        if calls.is_empty() {
            continue;
        }
        // Again, now counting the calls into the group on each path.
        let mut walk = Walk::new(program, id, &in_group);
        let most = walk.block(&func.body).most();

        let named = |dispatch: bool| -> Vec<String> {
            members
                .iter()
                .filter(|&&f| f != id && program.functions[f].dispatch.is_some() == dispatch)
                .map(|&f| format!("`{}`", function_name(program, f)))
                .collect()
        };
        let (others, interfaces) = (named(false), named(true));
        let real_calls = calls.iter().filter(|s| !s.recur).count();
        let mut facts = Vec::new();
        if real_calls == 0 {
            facts.push("a loop with `recur`, constant stack".to_string());
        } else {
            facts.push(match (others.is_empty(), interfaces.is_empty()) {
                (true, true) => "direct recursion".to_string(),
                (true, false) => format!("recursion through {}", interfaces.join(", ")),
                (false, true) => format!("mutual recursion with {}", others.join(", ")),
                (false, false) => format!(
                    "mutual recursion with {}, through {}",
                    others.join(", "),
                    interfaces.join(", ")
                ),
            });
            facts.push(if most >= 2 {
                "branching (more than one call per step)".to_string()
            } else {
                "linear".to_string()
            });
            let tail = calls
                .iter()
                .filter(|s| !s.recur)
                .all(|s| s.pending.is_empty());
            facts.push(if tail {
                "tail recursive".to_string()
            } else {
                "not tail recursive".to_string()
            });
            if calls.iter().any(|s| s.recur) {
                facts.push("uses `recur`".to_string());
            }
        }
        let _ = writeln!(out, "{}: {}", function_name(program, id), facts.join(", "));
        for site in calls {
            let (line, col) = file.line_col(site.span.start);
            let _ = writeln!(
                out,
                "  {:<7}{}: {}",
                format!("{line}:{col}"),
                call_text(file, site.span),
                describe(site, id)
            );
        }
    }
    if out.is_empty() {
        out.push_str("no recursive functions\n");
    }
    out
}

fn describe(site: &Site, current: FuncId) -> String {
    if site.recur {
        return "jump to the start, no new stack frame".into();
    }
    if !site.pending.is_empty() {
        return format!("not a tail call; pending: {}", site.pending.join(", then "));
    }
    if site.targets.len() > 1 {
        return "tail call through an interface; `recur` cannot pick the class".into();
    }
    if site.targets != [current] {
        return "tail call; `recur` cannot restart another function".into();
    }
    if site.other_object {
        return "tail call on another object; `recur` keeps `self`".into();
    }
    if site.in_loop {
        return "tail call, inside a loop where `recur` is not allowed".into();
    }
    "tail call; `recur` would make it a loop".into()
}

/// The call as written, on one line.
fn call_text(file: &SourceFile, span: Span) -> String {
    let text = &file.text[span.start..span.end];
    let mut lines = text.lines();
    let first = lines.next().unwrap_or("").trim_end();
    if lines.next().is_some() {
        format!("{first} ...")
    } else {
        first.to_string()
    }
}
