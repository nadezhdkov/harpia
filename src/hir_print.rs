//! Prints the HIR for `harpia inspect --hir`.
//!
//! Names are resolved and every expression shows its type:
//!
//! ```text
//! Fn add(a: int, b: int) -> int
//!   Return(+:int(a, b))
//! ```

use crate::hir::*;
use crate::tree::Node;

pub fn print_program(program: &Program) -> String {
    let mut out = String::new();
    for def in &program.structs {
        let fields = def
            .fields
            .iter()
            .map(|f| Node::leaf(format!("{}: {}", f.name, f.ty.name(&program.names()))))
            .collect();
        Node::block(format!("Struct {}", def.name), fields).render(0, &mut out);
        out.push('\n');
    }
    for def in &program.enums {
        let variants = def
            .variants
            .iter()
            .map(|v| {
                let fields: Vec<String> = v
                    .fields
                    .iter()
                    .map(|f| format!("{}: {}", f.name, f.ty.name(&program.names())))
                    .collect();
                if fields.is_empty() {
                    Node::leaf(v.name.clone())
                } else {
                    Node::leaf(format!("{}({})", v.name, fields.join(", ")))
                }
            })
            .collect();
        Node::block(format!("Enum {}", def.name), variants).render(0, &mut out);
        out.push('\n');
    }
    for (i, func) in program.functions.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if program.tests.iter().any(|t| t.func == i) {
            out.push_str("@test\n");
        }
        function_node(program, func).render(0, &mut out);
    }
    out
}

/// `p.pos.x`
fn place_text(program: &Program, func: &Function, place: &Place) -> String {
    let mut text = func.locals[place.local].name.clone();
    let mut ty = func.locals[place.local].ty;
    for step in &place.steps {
        match step {
            Step::Field(field) => {
                let (Type::Struct(id) | Type::Class(id)) = ty else {
                    break;
                };
                let def = &program.structs[id].fields[*field];
                text.push('.');
                text.push_str(&def.name);
                ty = def.ty;
            }
            Step::Index(index) => {
                let shown = expr_node(program, func, index)
                    .inline()
                    .unwrap_or_else(|| "..".into());
                text.push_str(&format!("[{shown}]"));
                ty = match ty {
                    Type::List(id) => program.lists[id],
                    Type::Map(id) => program.maps[id].1,
                    _ => break,
                };
            }
        }
    }
    text
}

fn function_node(program: &Program, func: &Function) -> Node {
    let mut params: Vec<String> = func
        .params
        .iter()
        .map(|&id| {
            format!(
                "{}: {}",
                func.locals[id].name,
                func.locals[id].ty.name(&program.names())
            )
        })
        .collect();
    match func.receiver {
        Some(r) if r.mutable => params.insert(0, "mut self".into()),
        Some(_) => params.insert(0, "self".into()),
        None => {}
    }
    let mut label = format!("Fn {}({})", func.name, params.join(", "));
    if func.ret != Type::Void {
        label.push_str(&format!(" -> {}", func.ret.name(&program.names())));
    }
    block_node(program, func, label, &func.body)
}

/// A block: its statements, then its value as `Value(...)`.
fn block_node(program: &Program, func: &Function, label: impl Into<String>, block: &Block) -> Node {
    let mut nodes: Vec<Node> = block
        .stmts
        .iter()
        .map(|stmt| stmt_node(program, func, stmt))
        .collect();
    if let Some(value) = &block.value {
        nodes.push(Node::new("Value", vec![expr_node(program, func, value)]));
    }
    Node::block(label, nodes)
}

fn stmt_node(program: &Program, func: &Function, stmt: &Stmt) -> Node {
    match stmt {
        Stmt::Let { local, value } => {
            let local = &func.locals[*local];
            let keyword = if local.mutable { "Var" } else { "Let" };
            Node::new(
                format!(
                    "{keyword} {}: {}",
                    local.name,
                    local.ty.name(&program.names())
                ),
                vec![expr_node(program, func, value)],
            )
        }
        Stmt::Assign { place, value } => Node::new(
            format!("Assign {}", place_text(program, func, place)),
            vec![expr_node(program, func, value)],
        ),
        Stmt::Expr(expr) => expr_node(program, func, expr),
        Stmt::Return(None) => Node::leaf("Return"),
        Stmt::Return(Some(value)) => Node::new("Return", vec![expr_node(program, func, value)]),
        Stmt::While { cond, body } => {
            let mut node = block_node(program, func, "While", body);
            node.children
                .insert(0, Node::new("Cond", vec![expr_node(program, func, cond)]));
            node
        }
        Stmt::For {
            var,
            start,
            end,
            inclusive,
            body,
        } => {
            let name = var.map_or("_", |id| func.locals[id].name.as_str());
            let mut node = block_node(program, func, format!("For {name}"), body);
            let range = if *inclusive { "..=" } else { ".." };
            node.children.insert(
                0,
                Node::new(
                    range,
                    vec![
                        expr_node(program, func, start),
                        expr_node(program, func, end),
                    ],
                ),
            );
            node
        }
        Stmt::ForEach {
            index,
            var,
            list,
            body,
        } => {
            let name = |id: &Option<LocalId>| id.map_or("_", |id| func.locals[id].name.as_str());
            let label = match index {
                Some(_) => format!("ForEach {}, {}", name(index), name(var)),
                None => format!("ForEach {}", name(var)),
            };
            let mut node = block_node(program, func, label, body);
            node.children
                .insert(0, Node::new("In", vec![expr_node(program, func, list)]));
            node
        }
        Stmt::Break(None) => Node::leaf("Break"),
        Stmt::Break(Some(value)) => Node::new("Break", vec![expr_node(program, func, value)]),
        Stmt::Continue => Node::leaf("Continue"),
        Stmt::Defer(body) => block_node(program, func, "Defer", body),
    }
}

/// A pattern as written: `Shape.Circle(r)`, `1..=9`, `_`.
fn pat_text(program: &Program, func: &Function, pat: &Pat, ty: Type) -> String {
    match pat {
        Pat::Wild => "_".into(),
        Pat::Bind(local) => func.locals[*local].name.clone(),
        Pat::Int(value) => value.to_string(),
        Pat::Bool(value) => value.to_string(),
        Pat::Str(text) => format!("{text:?}"),
        Pat::Range {
            start,
            end,
            inclusive,
        } => format!("{start}{}{end}", if *inclusive { "..=" } else { ".." }),
        Pat::Variant { variant, fields } => {
            let Type::Enum(id) = ty else { unreachable!() };
            let def = &program.enums[id];
            let variant_def = &def.variants[*variant];
            let name = format!("{}.{}", def.name, variant_def.name);
            if fields.is_empty() {
                return name;
            }
            let subs: Vec<String> = fields
                .iter()
                .zip(&variant_def.fields)
                .map(|(p, f)| pat_text(program, func, p, f.ty))
                .collect();
            format!("{name}({})", subs.join(", "))
        }
        Pat::Tuple(items) => {
            let Type::Struct(id) = ty else { unreachable!() };
            let subs: Vec<String> = items
                .iter()
                .zip(&program.structs[id].fields)
                .map(|(p, f)| pat_text(program, func, p, f.ty))
                .collect();
            format!("({})", subs.join(", "))
        }
        Pat::Some(sub) => {
            let Type::Optional(id) = ty else {
                unreachable!()
            };
            format!(
                "Some({})",
                pat_text(program, func, sub, program.optionals[id])
            )
        }
        Pat::None => "none".into(),
        Pat::Ok(None) => "Ok".into(),
        Pat::Ok(Some(sub)) => {
            let Type::Result(id) = ty else { unreachable!() };
            format!("Ok({})", pat_text(program, func, sub, program.results[id]))
        }
        Pat::Err(sub) => format!("Err({})", pat_text(program, func, sub, Type::Failure)),
        Pat::Or(alts) => alts
            .iter()
            .map(|alt| pat_text(program, func, alt, ty))
            .collect::<Vec<_>>()
            .join(" | "),
    }
}

fn typed(program: &Program, label: impl std::fmt::Display, ty: Type) -> String {
    format!("{label}:{}", ty.name(&program.names()))
}

fn expr_node(program: &Program, func: &Function, expr: &Expr) -> Node {
    let children = |exprs: &[&Expr]| exprs.iter().map(|e| expr_node(program, func, e)).collect();
    match &expr.kind {
        ExprKind::Int(value) => Node::leaf(value.to_string()),
        ExprKind::Float(value) => Node::leaf(format!("{value:?}")),
        ExprKind::Bool(value) => Node::leaf(value.to_string()),
        ExprKind::Str(text) => Node::leaf(format!("{text:?}")),
        ExprKind::Local(id) => Node::leaf(func.locals[*id].name.clone()),
        ExprKind::Unary { op, expr: operand } => {
            Node::new(typed(program, op.as_str(), expr.ty), children(&[operand]))
        }
        ExprKind::Binary { op, lhs, rhs } => {
            Node::new(typed(program, op.as_str(), expr.ty), children(&[lhs, rhs]))
        }
        ExprKind::Call {
            func: callee, args, ..
        } => Node::new(
            typed(
                program,
                format!("call {}", program.functions[*callee].name),
                expr.ty,
            ),
            args.iter().map(|a| expr_node(program, func, a)).collect(),
        ),
        ExprKind::Lambda {
            func: lambda,
            captures,
        } => Node::new(
            typed(
                program,
                format!("lambda {}", program.functions[*lambda].name),
                expr.ty,
            ),
            captures
                .iter()
                .map(|c| expr_node(program, func, c))
                .collect(),
        ),
        ExprKind::CCallback { func: lambda } => Node::new(
            typed(
                program,
                format!("callback {}", program.functions[*lambda].name),
                expr.ty,
            ),
            Vec::new(),
        ),
        ExprKind::CallValue { callee, args } => {
            let mut nodes = vec![expr_node(program, func, callee)];
            nodes.extend(args.iter().map(|a| expr_node(program, func, a)));
            Node::new(typed(program, "call value", expr.ty), nodes)
        }
        ExprKind::MethodCall {
            func: callee,
            receiver,
            args,
            ..
        } => {
            let mut nodes = vec![expr_node(program, func, receiver)];
            nodes.extend(args.iter().map(|a| expr_node(program, func, a)));
            Node::new(
                typed(
                    program,
                    format!("method {}", program.functions[*callee].name),
                    expr.ty,
                ),
                nodes,
            )
        }
        ExprKind::Construct { id, args, .. } => Node::new(
            program.structs[*id].name.clone(),
            program.structs[*id]
                .fields
                .iter()
                .zip(args)
                .map(|(f, a)| {
                    let value = expr_node(program, func, a);
                    match value.inline() {
                        Some(text) => Node::leaf(format!("{}: {text}", f.name)),
                        None => Node::new(format!("{}:", f.name), vec![value]),
                    }
                })
                .collect(),
        ),
        ExprKind::Variant {
            id, variant, args, ..
        } => {
            let def = &program.enums[*id];
            let variant_def = &def.variants[*variant];
            let label = format!("{}.{}", def.name, variant_def.name);
            if args.is_empty() {
                return Node::leaf(label);
            }
            Node::new(
                label,
                variant_def
                    .fields
                    .iter()
                    .zip(args)
                    .map(|(f, a)| {
                        let value = expr_node(program, func, a);
                        match value.inline() {
                            Some(text) => Node::leaf(format!("{}: {text}", f.name)),
                            None => Node::new(format!("{}:", f.name), vec![value]),
                        }
                    })
                    .collect(),
            )
        }
        ExprKind::Match { scrutinee, arms } => {
            let mut nodes = vec![Node::new("On", vec![expr_node(program, func, scrutinee)])];
            for arm in arms {
                let mut label = format!(
                    "Arm {}",
                    pat_text(program, func, &arm.pattern, scrutinee.ty)
                );
                let mut children = Vec::new();
                if let Some(guard) = &arm.guard {
                    children.push(Node::new("If", vec![expr_node(program, func, guard)]));
                }
                children.push(expr_node(program, func, &arm.body));
                if children.len() == 1
                    && let Some(text) = children[0].inline()
                {
                    label.push_str(&format!(" => {text}"));
                    nodes.push(Node::leaf(label));
                } else {
                    nodes.push(Node::block(label, children));
                }
            }
            Node::block(typed(program, "Match", expr.ty), nodes)
        }
        ExprKind::ToInterface(value) => {
            Node::new(typed(program, "as-interface", expr.ty), children(&[value]))
        }
        ExprKind::Recur { args, .. } => {
            let all: Vec<&Expr> = args.iter().collect();
            Node::new("recur", children(&all))
        }
        ExprKind::None => Node::leaf(typed(program, "none", expr.ty)),
        ExprKind::Some(value) => Node::new(typed(program, "some", expr.ty), children(&[value])),
        ExprKind::Ok(None) => Node::leaf(typed(program, "ok", expr.ty)),
        ExprKind::Ok(Some(value)) => Node::new(typed(program, "ok", expr.ty), children(&[value])),
        ExprKind::Fail(error) => Node::new(typed(program, "fail", expr.ty), children(&[error])),
        ExprKind::Try(value) => Node::new(typed(program, "try", expr.ty), children(&[value])),
        ExprKind::Coalesce { lhs, rhs } => {
            Node::new(typed(program, "??", expr.ty), children(&[lhs, rhs]))
        }
        ExprKind::List(items) => Node::new(
            typed(program, "list", expr.ty),
            items.iter().map(|i| expr_node(program, func, i)).collect(),
        ),
        ExprKind::Index { list, index } => {
            Node::new(typed(program, "index", expr.ty), children(&[list, index]))
        }
        ExprKind::Map(entries) => Node::new(
            typed(program, "map", expr.ty),
            entries
                .iter()
                .map(|(k, v)| {
                    Node::new(
                        "entry",
                        vec![expr_node(program, func, k), expr_node(program, func, v)],
                    )
                })
                .collect(),
        ),
        ExprKind::Slice { list, start, end } => {
            let mut nodes = vec![expr_node(program, func, list)];
            for (label, bound) in [("From", start), ("To", end)] {
                if let Some(bound) = bound {
                    nodes.push(Node::new(label, vec![expr_node(program, func, bound)]));
                }
            }
            Node::new(typed(program, "slice", expr.ty), nodes)
        }
        ExprKind::Field { expr: base, field } => {
            let (Type::Struct(id) | Type::Class(id)) = base.ty else {
                unreachable!("fields are read from structs")
            };
            Node::new(
                typed(
                    program,
                    format!(".{}", program.structs[id].fields[*field].name),
                    expr.ty,
                ),
                vec![expr_node(program, func, base)],
            )
        }
        ExprKind::Builtin(builtin) => match builtin {
            Builtin::Print { args, sep, end } => {
                let mut nodes: Vec<Node> =
                    args.iter().map(|a| expr_node(program, func, a)).collect();
                nodes.push(Node::new("sep", vec![expr_node(program, func, sep)]));
                nodes.push(Node::new("end", vec![expr_node(program, func, end)]));
                Node::new("print", nodes)
            }
            Builtin::Input { prompt } => Node::new("input:string", children(&[prompt])),
            Builtin::ToString(value) => Node::new("string", children(&[value])),
            Builtin::Error(message) => Node::new("error:Error", children(&[message])),
            Builtin::ErrorMessage(error) => Node::new("message:string", children(&[error])),
            Builtin::StrOp { op, recv, args } => {
                let mut all = vec![&**recv];
                all.extend(args.iter());
                Node::new(typed(program, op, expr.ty), children(&all))
            }
            Builtin::Std { name, args } => {
                let all: Vec<&Expr> = args.iter().collect();
                Node::new(typed(program, name, expr.ty), children(&all))
            }
            Builtin::Len(list) => Node::new("len:int", children(&[list])),
            Builtin::MapGet { map, key } => {
                Node::new(typed(program, "get", expr.ty), children(&[map, key]))
            }
            Builtin::Has { coll, key } => Node::new("has:bool", children(&[coll, key])),
            Builtin::Remove { coll, key } => Node::new("remove:bool", children(&[coll, key])),
            Builtin::SetAdd { set, value } => Node::new("add", children(&[set, value])),
            Builtin::Push { list, value } => Node::new("push", children(&[list, value])),
            Builtin::Pop(list) => Node::new(typed(program, "pop", expr.ty), children(&[list])),
            Builtin::Clear(list) => Node::new("clear", children(&[list])),
            Builtin::AssertFailed(message) => Node::new("assert_failed", children(&[message])),
            Builtin::ToInt(value) => Node::new("int", children(&[value])),
            Builtin::ToFloat(value) => Node::new("float", children(&[value])),
            Builtin::ToC(c, value) => Node::new(c.name(), children(&[value])),
            Builtin::LendC(value) => Node::new("lend_c", children(&[value])),
            Builtin::FromC(value) => Node::new("c_string", children(&[value])),
            Builtin::IsNull(value) => Node::new("is_null", children(&[value])),
            Builtin::Expose(value) => Node::new("expose", children(&[value])),
            Builtin::NewCString(value) => Node::new("c_new_string", children(&[value])),
            Builtin::CFree(value) => Node::new("c_free", children(&[value])),
            Builtin::PtrRead(ptr) => Node::new("read", children(&[ptr])),
            Builtin::PtrWrite { ptr, value } => Node::new("write", children(&[ptr, value])),
            Builtin::PtrOffset { ptr, count } => Node::new("offset", children(&[ptr, count])),
            Builtin::PtrCast(c, ptr) => {
                Node::new(format!("cast_{}", &c.name()[2..]), children(&[ptr]))
            }
            Builtin::PtrCastStruct(id, ptr) => Node::new(
                format!("cast_{}", program.structs[*id].name),
                children(&[ptr]),
            ),
            Builtin::PtrElemSize(_, ptr) => Node::new("elem_size", children(&[ptr])),
            Builtin::Interpolate(parts) => Node::new(
                "interpolate",
                parts.iter().map(|p| expr_node(program, func, p)).collect(),
            ),
        },
        ExprKind::If {
            cond,
            then_block,
            else_branch,
        } => {
            let mut nodes = vec![
                Node::new("Cond", vec![expr_node(program, func, cond)]),
                block_node(program, func, "Then", then_block),
            ];
            match else_branch.as_deref() {
                Some(Expr {
                    kind: ExprKind::Block(block),
                    ..
                }) => nodes.push(block_node(program, func, "Else", block)),
                Some(other) => {
                    nodes.push(Node::block("Else", vec![expr_node(program, func, other)]))
                }
                None => {}
            }
            Node::block(typed(program, "If", expr.ty), nodes)
        }
        ExprKind::Block(block) => {
            block_node(program, func, typed(program, "Block", expr.ty), block)
        }
        ExprKind::Loop(body) => block_node(program, func, typed(program, "Loop", expr.ty), body),
        ExprKind::Error => Node::leaf("{error}"),
    }
}
