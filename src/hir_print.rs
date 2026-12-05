//! Prints the HIR for `whope inspect --hir`.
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
    for (i, func) in program.functions.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        function_node(program, func).render(0, &mut out);
    }
    out
}

fn function_node(program: &Program, func: &Function) -> Node {
    let params: Vec<String> = func
        .params
        .iter()
        .map(|&id| format!("{}: {}", func.locals[id].name, func.locals[id].ty.name()))
        .collect();
    let mut label = format!("Fn {}({})", func.name, params.join(", "));
    if func.ret != Type::Void {
        label.push_str(&format!(" -> {}", func.ret.name()));
    }
    let body = func
        .body
        .iter()
        .map(|stmt| stmt_node(program, func, stmt))
        .collect();
    Node::block(label, body)
}

fn stmt_node(program: &Program, func: &Function, stmt: &Stmt) -> Node {
    match stmt {
        Stmt::Let { local, value } => {
            let local = &func.locals[*local];
            let keyword = if local.mutable { "Var" } else { "Let" };
            Node::new(
                format!("{keyword} {}: {}", local.name, local.ty.name()),
                vec![expr_node(program, func, value)],
            )
        }
        Stmt::Assign { local, value } => Node::new(
            format!("Assign {}", func.locals[*local].name),
            vec![expr_node(program, func, value)],
        ),
        Stmt::Expr(expr) => expr_node(program, func, expr),
        Stmt::Return(None) => Node::leaf("Return"),
        Stmt::Return(Some(value)) => Node::new("Return", vec![expr_node(program, func, value)]),
    }
}

fn typed(label: impl std::fmt::Display, ty: Type) -> String {
    format!("{label}:{}", ty.name())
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
            Node::new(typed(op.as_str(), expr.ty), children(&[operand]))
        }
        ExprKind::Binary { op, lhs, rhs } => {
            Node::new(typed(op.as_str(), expr.ty), children(&[lhs, rhs]))
        }
        ExprKind::Call {
            func: callee, args, ..
        } => Node::new(
            typed(format!("call {}", program.functions[*callee].name), expr.ty),
            args.iter().map(|a| expr_node(program, func, a)).collect(),
        ),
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
            Builtin::ToInt(value) => Node::new("int", children(&[value])),
            Builtin::ToFloat(value) => Node::new("float", children(&[value])),
            Builtin::Interpolate(parts) => Node::new(
                "interpolate",
                parts.iter().map(|p| expr_node(program, func, p)).collect(),
            ),
        },
        ExprKind::Error => Node::leaf("{error}"),
    }
}
