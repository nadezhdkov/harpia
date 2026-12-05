//! Prints the syntax tree for `whope inspect --ast`.
//!
//! Small expressions print on one line (`Binary(+, Name(x), Int(1))`); anything
//! holding a block, or too long for one line, prints as an indented tree.

use crate::ast::*;

const WIDTH: usize = 100;

pub fn print_program(program: &Program) -> String {
    let mut out = String::new();
    for (i, item) in program.items.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        item_node(item).render(0, &mut out);
    }
    out
}

struct Node {
    label: String,
    children: Vec<Node>,
    /// Blocks always print over several lines, and so do their parents.
    is_block: bool,
}

impl Node {
    fn leaf(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            children: Vec::new(),
            is_block: false,
        }
    }

    fn new(label: impl Into<String>, children: Vec<Node>) -> Self {
        Self {
            label: label.into(),
            children,
            is_block: false,
        }
    }

    fn inline(&self) -> Option<String> {
        if self.is_block {
            return None;
        }
        if self.children.is_empty() {
            return Some(self.label.clone());
        }
        let parts: Option<Vec<String>> = self.children.iter().map(Node::inline).collect();
        Some(format!("{}({})", self.label, parts?.join(", ")))
    }

    fn render(&self, indent: usize, out: &mut String) {
        if let Some(text) = self.inline()
            && indent + text.len() <= WIDTH
        {
            out.push_str(&" ".repeat(indent));
            out.push_str(&text);
            out.push('\n');
            return;
        }
        out.push_str(&" ".repeat(indent));
        out.push_str(&self.label);
        out.push('\n');
        for child in &self.children {
            child.render(indent + 2, out);
        }
    }
}

/// An expression as one line of text, for parameter defaults and the like.
fn expr_text(expr: &Expr) -> String {
    expr_node(expr)
        .inline()
        .unwrap_or_else(|| "{...}".to_string())
}

// ---------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------

fn item_node(item: &Item) -> Node {
    let prefix = if item.is_pub { "pub " } else { "" };
    let mut node = match &item.kind {
        ItemKind::Fn(decl) => fn_node(decl, prefix),
        ItemKind::ExternFn { abi, decl } => fn_node(decl, &format!("{prefix}extern {abi:?} ")),
        ItemKind::Struct(decl) => type_node(&format!("{prefix}Struct"), decl),
        ItemKind::Class(decl) => type_node(&format!("{prefix}Class"), decl),
        ItemKind::Enum(decl) => enum_node(decl, prefix),
        ItemKind::Interface(decl) => interface_node(decl, prefix),
        ItemKind::Import(import) => Node::leaf(format!("{prefix}Import({})", import.path)),
        ItemKind::Const(decl) => {
            let mut node = let_node(decl);
            node.label = format!("{prefix}{}", node.label);
            node
        }
    };
    prepend_attrs(&mut node, &item.attrs);
    node
}

fn prepend_attrs(node: &mut Node, attrs: &[Attribute]) {
    let attr_nodes = attrs.iter().map(|attr| {
        Node::new(
            format!("@{}", attr.name.name),
            attr.args.iter().map(arg_node).collect(),
        )
    });
    node.children.splice(0..0, attr_nodes);
}

fn generics_text(generics: &[GenericParam]) -> String {
    let parts: Vec<String> = generics
        .iter()
        .map(|g| match &g.bound {
            Some(bound) => format!("{}: {}", g.name.name, type_text(bound)),
            None => g.name.name.clone(),
        })
        .collect();
    format!("Generics({})", parts.join(", "))
}

fn params_text(params: &[Param]) -> String {
    let parts: Vec<String> = params
        .iter()
        .map(|p| {
            let mut text = format!("{}: {}", p.name.name, type_text(&p.ty));
            if let Some(default) = &p.default {
                text.push_str(&format!(" = {}", expr_text(default)));
            }
            text
        })
        .collect();
    format!("Params({})", parts.join(", "))
}

fn fn_node(decl: &FnDecl, prefix: &str) -> Node {
    let mutability = if decl.is_mut { "mut " } else { "" };
    let mut children = Vec::new();
    if !decl.generics.is_empty() {
        children.push(Node::leaf(generics_text(&decl.generics)));
    }
    if !decl.params.is_empty() {
        children.push(Node::leaf(params_text(&decl.params)));
    }
    if let Some(ret) = &decl.ret {
        children.push(Node::leaf(format!("Returns({})", type_text(ret))));
    }
    match &decl.body {
        Some(FnBody::Block(block)) => children.push(block_node(block)),
        Some(FnBody::Expr(expr)) => children.push(Node::new("Body", vec![expr_node(expr)])),
        None => {}
    }
    Node::new(
        format!("{prefix}{mutability}Fn {}", decl.name.name),
        children,
    )
}

fn type_node(label: &str, decl: &TypeDecl) -> Node {
    let mut children = Vec::new();
    if !decl.generics.is_empty() {
        children.push(Node::leaf(generics_text(&decl.generics)));
    }
    if !decl.implements.is_empty() {
        let names: Vec<String> = decl.implements.iter().map(type_text).collect();
        children.push(Node::leaf(format!("Implements({})", names.join(", "))));
    }
    children.extend(decl.members.iter().map(member_node));
    let mut node = Node::new(format!("{label} {}", decl.name.name), children);
    node.is_block = true;
    node
}

fn member_node(member: &Member) -> Node {
    let prefix = if member.is_pub { "pub " } else { "" };
    let mut node = match &member.kind {
        MemberKind::Field(field) => {
            let weak = if field.is_weak { "weak " } else { "" };
            let mut text = format!(
                "{prefix}{weak}{}: {}",
                field.name.name,
                type_text(&field.ty)
            );
            if let Some(default) = &field.default {
                text.push_str(&format!(" = {}", expr_text(default)));
            }
            Node::new("Field", vec![Node::leaf(text)])
        }
        MemberKind::Method(decl) => fn_node(decl, prefix),
        MemberKind::Init { params, body } => {
            let mut children = Vec::new();
            if !params.is_empty() {
                children.push(Node::leaf(params_text(params)));
            }
            children.push(block_node(body));
            Node::new(format!("{prefix}Init"), children)
        }
        MemberKind::Deinit(body) => Node::new("Deinit", vec![block_node(body)]),
    };
    prepend_attrs(&mut node, &member.attrs);
    node
}

fn enum_node(decl: &EnumDecl, prefix: &str) -> Node {
    let mut children = Vec::new();
    if !decl.generics.is_empty() {
        children.push(Node::leaf(generics_text(&decl.generics)));
    }
    for variant in &decl.variants {
        let text = if variant.fields.is_empty() {
            variant.name.name.clone()
        } else {
            let fields = params_text(&variant.fields);
            format!("{}{}", variant.name.name, &fields["Params".len()..])
        };
        children.push(Node::leaf(format!("Variant({text})")));
    }
    children.extend(decl.methods.iter().map(member_node));
    let mut node = Node::new(format!("{prefix}Enum {}", decl.name.name), children);
    node.is_block = true;
    node
}

fn interface_node(decl: &InterfaceDecl, prefix: &str) -> Node {
    let mut children = Vec::new();
    if !decl.generics.is_empty() {
        children.push(Node::leaf(generics_text(&decl.generics)));
    }
    children.extend(decl.methods.iter().map(|method| fn_node(method, "")));
    let mut node = Node::new(format!("{prefix}Interface {}", decl.name.name), children);
    node.is_block = true;
    node
}

// ---------------------------------------------------------------------------
// Types and patterns, as source-like text
// ---------------------------------------------------------------------------

pub fn type_text(ty: &TypeExpr) -> String {
    match &ty.kind {
        TypeKind::Named { path, args } => {
            let names: Vec<&str> = path.iter().map(|p| p.name.as_str()).collect();
            let mut text = names.join(".");
            if !args.is_empty() {
                let args: Vec<String> = args.iter().map(type_text).collect();
                text.push_str(&format!("[{}]", args.join(", ")));
            }
            text
        }
        TypeKind::Optional(inner) => format!("?{}", type_text(inner)),
        TypeKind::Fallible(inner) => format!("!{}", type_text(inner)),
        TypeKind::List(inner) => format!("[]{}", type_text(inner)),
        TypeKind::Array { len, elem } => format!("[{len}]{}", type_text(elem)),
        TypeKind::Tuple(items) => {
            let items: Vec<String> = items.iter().map(type_text).collect();
            format!("({})", items.join(", "))
        }
        TypeKind::Fn { params, ret } => {
            let params: Vec<String> = params.iter().map(type_text).collect();
            match ret {
                Some(ret) => format!("fn({}) -> {}", params.join(", "), type_text(ret)),
                None => format!("fn({})", params.join(", ")),
            }
        }
        TypeKind::Pointer(inner) => format!("*{}", type_text(inner)),
    }
}

fn literal_text(expr: &Expr) -> String {
    match &expr.kind {
        ExprKind::Int(text) | ExprKind::Float(text) => text.clone(),
        ExprKind::Str(segments) => {
            let text: String = segments
                .iter()
                .map(|s| match s {
                    StrSegment::Lit(text) => text.as_str(),
                    StrSegment::Interp(_) => "{...}",
                })
                .collect();
            format!("{text:?}")
        }
        ExprKind::Char(c) => format!("{c:?}"),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::None => "none".to_string(),
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => format!("-{}", literal_text(expr)),
        _ => expr_text(expr),
    }
}

pub fn pattern_text(pattern: &Pattern) -> String {
    let path_text = |path: &[Ident]| {
        let names: Vec<&str> = path.iter().map(|p| p.name.as_str()).collect();
        names.join(".")
    };
    match &pattern.kind {
        PatternKind::Wildcard => "_".to_string(),
        PatternKind::Name(name) => name.clone(),
        PatternKind::Path(path) => path_text(path),
        PatternKind::Variant { path, fields } => {
            let fields: Vec<String> = fields.iter().map(pattern_text).collect();
            format!("{}({})", path_text(path), fields.join(", "))
        }
        PatternKind::Literal(expr) => literal_text(expr),
        PatternKind::Range {
            start,
            end,
            inclusive,
        } => {
            let op = if *inclusive { "..=" } else { ".." };
            format!("{}{op}{}", literal_text(start), literal_text(end))
        }
        PatternKind::Tuple(items) => {
            let items: Vec<String> = items.iter().map(pattern_text).collect();
            format!("({})", items.join(", "))
        }
        PatternKind::Or(alternatives) => {
            let alternatives: Vec<String> = alternatives.iter().map(pattern_text).collect();
            alternatives.join(" | ")
        }
    }
}

// ---------------------------------------------------------------------------
// Statements
// ---------------------------------------------------------------------------

fn block_node(block: &Block) -> Node {
    let mut node = Node::new("Block", block.stmts.iter().map(stmt_node).collect());
    node.is_block = true;
    node
}

fn let_node(decl: &LetDecl) -> Node {
    let label = match decl.kind {
        LetKind::Let => "Let",
        LetKind::Var => "Var",
        LetKind::Const => "Const",
    };
    let mut binding = pattern_text(&decl.pattern);
    if let Some(ty) = &decl.ty {
        binding.push_str(&format!(": {}", type_text(ty)));
    }
    let mut children = vec![Node::leaf(binding), expr_node(&decl.value)];
    if let Some(else_block) = &decl.else_block {
        children.push(Node::new("Else", vec![block_node(else_block)]));
    }
    Node::new(label, children)
}

fn stmt_node(stmt: &Stmt) -> Node {
    match &stmt.kind {
        StmtKind::Let(decl) => let_node(decl),
        StmtKind::Assign { target, op, value } => Node::new(
            "Assign",
            vec![expr_node(target), Node::leaf(op.as_str()), expr_node(value)],
        ),
        StmtKind::Expr(expr) => expr_node(expr),
        StmtKind::Return(value) => Node::new("Return", value.iter().map(expr_node).collect()),
        StmtKind::Break(value) => Node::new("Break", value.iter().map(expr_node).collect()),
        StmtKind::Continue => Node::leaf("Continue"),
        StmtKind::Defer(action) => Node::new("Defer", vec![expr_node(action)]),
        StmtKind::While { cond, body } => {
            Node::new("While", vec![expr_node(cond), block_node(body)])
        }
        StmtKind::For {
            pattern,
            iter,
            body,
        } => Node::new(
            "For",
            vec![
                Node::leaf(pattern_text(pattern)),
                expr_node(iter),
                block_node(body),
            ],
        ),
    }
}

// ---------------------------------------------------------------------------
// Expressions
// ---------------------------------------------------------------------------

fn arg_node(arg: &Arg) -> Node {
    match &arg.name {
        Some(name) => Node::new("Named", vec![Node::leaf(&name.name), expr_node(&arg.value)]),
        None => expr_node(&arg.value),
    }
}

fn expr_node(expr: &Expr) -> Node {
    match &expr.kind {
        ExprKind::Int(text) => Node::leaf(format!("Int({text})")),
        ExprKind::Float(text) => Node::leaf(format!("Float({text})")),
        ExprKind::Duration(text) => Node::leaf(format!("Duration({text})")),
        ExprKind::Char(c) => Node::leaf(format!("Char({c:?})")),
        ExprKind::Bool(b) => Node::leaf(b.to_string()),
        ExprKind::None => Node::leaf("none"),
        ExprKind::SelfValue => Node::leaf("self"),
        ExprKind::Name(name) => Node::leaf(format!("Name({name})")),
        ExprKind::Str(segments) => Node::new(
            "Str",
            segments
                .iter()
                .map(|segment| match segment {
                    StrSegment::Lit(text) => Node::leaf(format!("{text:?}")),
                    StrSegment::Interp(expr) => expr_node(expr),
                })
                .collect(),
        ),
        ExprKind::List(items) => Node::new("List", items.iter().map(expr_node).collect()),
        ExprKind::Map(entries) => Node::new(
            "Map",
            entries
                .iter()
                .map(|(key, value)| Node::new("Entry", vec![expr_node(key), expr_node(value)]))
                .collect(),
        ),
        ExprKind::Tuple(items) => Node::new("Tuple", items.iter().map(expr_node).collect()),
        ExprKind::Unary { op, expr } => {
            Node::new("Unary", vec![Node::leaf(op.as_str()), expr_node(expr)])
        }
        ExprKind::Binary { op, lhs, rhs } => Node::new(
            "Binary",
            vec![Node::leaf(op.as_str()), expr_node(lhs), expr_node(rhs)],
        ),
        ExprKind::Call { callee, args } => {
            let mut children = vec![expr_node(callee)];
            children.extend(args.iter().map(arg_node));
            Node::new("Call", children)
        }
        ExprKind::Field {
            expr,
            name,
            optional,
        } => Node::new(
            if *optional { "OptField" } else { "Field" },
            vec![expr_node(expr), Node::leaf(&name.name)],
        ),
        ExprKind::Index { expr, items } => {
            let mut children = vec![expr_node(expr)];
            children.extend(items.iter().map(expr_node));
            Node::new("Index", children)
        }
        ExprKind::Slice { expr, start, end } => {
            let bound = |b: &Option<Box<Expr>>| match b {
                Some(e) => expr_node(e),
                None => Node::leaf("_"),
            };
            Node::new("Slice", vec![expr_node(expr), bound(start), bound(end)])
        }
        ExprKind::Try(inner) => Node::new("Try", vec![expr_node(inner)]),
        ExprKind::If {
            cond,
            then_block,
            else_branch,
        } => {
            let cond = match cond {
                Condition::Expr(expr) => expr_node(expr),
                Condition::Let { pattern, value } => Node::new(
                    "Let",
                    vec![Node::leaf(pattern_text(pattern)), expr_node(value)],
                ),
            };
            let mut children = vec![cond, block_node(then_block)];
            if let Some(branch) = else_branch {
                children.push(Node::new("Else", vec![expr_node(branch)]));
            }
            Node::new("If", children)
        }
        ExprKind::Match { scrutinee, arms } => {
            let mut children = vec![expr_node(scrutinee)];
            for arm in arms {
                let mut arm_children = vec![Node::leaf(pattern_text(&arm.pattern))];
                if let Some(guard) = &arm.guard {
                    arm_children.push(Node::new("If", vec![expr_node(guard)]));
                }
                arm_children.push(expr_node(&arm.body));
                children.push(Node::new("Arm", arm_children));
            }
            Node::new("Match", children)
        }
        ExprKind::Lambda { params, body } => {
            let params: Vec<String> = params
                .iter()
                .map(|p| match &p.ty {
                    Some(ty) => format!("{}: {}", p.name.name, type_text(ty)),
                    None => p.name.name.clone(),
                })
                .collect();
            Node::new(
                "Lambda",
                vec![
                    Node::leaf(format!("({})", params.join(", "))),
                    expr_node(body),
                ],
            )
        }
        ExprKind::Block(block) => block_node(block),
        ExprKind::Loop(block) => Node::new("Loop", vec![block_node(block)]),
        ExprKind::Scope(block) => Node::new("Scope", vec![block_node(block)]),
        ExprKind::Unsafe(block) => Node::new("Unsafe", vec![block_node(block)]),
        ExprKind::Spawn(task) => Node::new("Spawn", vec![expr_node(task)]),
        ExprKind::Await(task) => Node::new("Await", vec![expr_node(task)]),
    }
}
