//! What the language server knows about one program: its errors, and for a place in a file what is there, where it
//! is declared and what could be written. The program is the entry file and the files it imports, as `harpia check`
//! reads them.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::ast::{self, FnBody, ItemKind, MemberKind};
use crate::diagnostic::Diagnostic;
use crate::lexer;
use crate::modules;
use crate::parser;
use crate::sema::{self, Access, Declaration, Purpose, Symbol};
use crate::span::{SourceFile, Span};
use crate::token::{Keyword, Punct, Token, TokenKind};

/// A field, method or variant of a type.
struct Member {
    name: String,
    kind: Kind,
    def: Span,
    detail: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Function,
    Method,
    Field,
    Variant,
    Type,
    Constant,
    Variable,
    Module,
    Keyword,
}

impl Kind {
    /// The number the protocol gives this kind of completion.
    pub fn lsp(self) -> u32 {
        match self {
            Kind::Function => 3,
            Kind::Method => 2,
            Kind::Field => 5,
            Kind::Variant => 20,
            Kind::Type => 7,
            Kind::Constant => 21,
            Kind::Variable => 6,
            Kind::Module => 9,
            Kind::Keyword => 14,
        }
    }
}

/// A top-level declaration a name can refer to.
struct Declared {
    kind: Kind,
    is_pub: bool,
    /// Where the name is written in the declaration.
    def: Span,
    /// What to show on hover: `fn add(a: int, b: int) -> int`.
    detail: String,
    /// The fields, methods and variants, for a type.
    members: Vec<Member>,
}

/// What is under the cursor.
pub struct Found {
    /// The name as written.
    pub span: Span,
    pub detail: String,
    /// Where it is declared.
    pub def: Span,
}

/// One thing that can be written at a place.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub label: String,
    pub kind: Kind,
    pub detail: String,
}

/// What a file brings in by name.
#[derive(Default)]
struct Scope {
    /// The prefix of the names the file declares: empty for the entry file, `api.` for a file of the module `api`.
    prefix: String,
    /// The modules of the project it imports, by the name written, with the module's name.
    modules: Vec<(String, String)>,
    /// The standard library modules it imports.
    std: Vec<String>,
}

pub struct Analysis {
    pub file: SourceFile,
    pub diagnostics: Vec<Diagnostic>,
    symbols: Vec<Symbol>,
    declarations: Vec<Declaration>,
    accesses: Vec<Access>,
    items: HashMap<String, Declared>,
    /// For each file of the program, from where it starts: what it imports.
    scopes: Vec<(usize, Scope)>,
}

impl Analysis {
    /// Analyses the program whose entry file is `path` with text `text`. `open` has the text of the other files an
    /// editor has open and has not saved.
    pub fn new(path: &str, text: String, open: HashMap<PathBuf, String>) -> Analysis {
        let loaded = modules::load_with(path, text, open);
        let file = loaded.file;
        let mut diagnostics = loaded.diagnostics;
        let mut symbols = Vec::new();
        let mut declarations = Vec::new();
        let mut accesses = Vec::new();
        if diagnostics.is_empty() {
            match modules::link(&file) {
                Ok(program) => {
                    // A missing `main` is not a mistake while typing, so the program is checked as for tests.
                    let result = sema::check_for(&program, Some(&file), Purpose::Test);
                    diagnostics = result.diagnostics;
                    symbols = result.symbols;
                    declarations = result.declarations;
                    accesses = result.accesses;
                }
                Err(errors) => diagnostics = errors,
            }
        }
        // The names come from each file read on its own, so they are there when the program does not link.
        let (items, scopes) = read_files(&file);
        Analysis {
            file,
            diagnostics,
            symbols,
            declarations,
            accesses,
            items,
            scopes,
        }
    }

    /// The name at `offset` (an offset into the merged text), if it is one the program declares.
    pub fn find(&self, offset: usize) -> Option<Found> {
        let best = self
            .symbols
            .iter()
            .filter(|s| s.span.start <= offset && offset <= s.span.end)
            .min_by_key(|s| s.span.end - s.span.start);
        if let Some(symbol) = best {
            return Some(Found {
                span: symbol.span,
                detail: symbol.detail.clone(),
                def: symbol.def,
            });
        }

        // `value.name`, `Enum.Variant`: the checker said which type owns the name.
        if let Some(access) = self
            .accesses
            .iter()
            .find(|a| a.span.start <= offset && offset <= a.span.end)
            && let Some(member) = self.items.get(&access.owner).and_then(|owner| {
                owner
                    .members
                    .iter()
                    .find(|m| self.text(access.span) == m.name)
            })
        {
            return Some(Found {
                span: access.span,
                detail: member.detail.clone(),
                def: member.def,
            });
        }

        let tokens = self.tokens(offset);
        let at = token_at(&tokens, offset)?;
        let TokenKind::Ident(name) = &tokens[at].kind else {
            return None;
        };
        let mut key = name.clone();
        let mut span = tokens[at].span;
        if at >= 1 && tokens[at - 1].kind == TokenKind::Punct(Punct::Dot) {
            // Only `module.name` is a name of the program; `value.field` is not.
            let TokenKind::Ident(qualifier) = &tokens.get(at.checked_sub(2)?)?.kind else {
                return None;
            };
            let scope = self.scope_at(offset);
            let module = scope
                .modules
                .iter()
                .find(|(alias, _)| alias == qualifier)
                .map(|(_, module)| module.clone())?;
            key = format!("{module}.{name}");
            span = Span::new(tokens[at - 2].span.start, span.end);
        } else {
            let prefix = &self.scope_at(offset).prefix;
            key = format!("{prefix}{key}");
        }
        let declared = self.items.get(&key)?;
        Some(Found {
            span,
            detail: declared.detail.clone(),
            def: declared.def,
        })
    }

    /// What can be written at `offset`: after a dot, the members of what is before it; else the names in scope.
    /// `offset` is where the name being typed ends.
    pub fn complete(&self, offset: usize) -> Vec<Candidate> {
        let tokens = self.tokens(offset);
        // The word being typed, if any, and the token before it.
        let word = tokens.iter().position(|t| {
            matches!(t.kind, TokenKind::Ident(_)) && t.span.start <= offset && offset <= t.span.end
        });
        let before = match word {
            Some(i) => i.checked_sub(1),
            None => tokens.iter().rposition(|t| t.span.end <= offset),
        };
        let after_dot = before.is_some_and(|i| tokens[i].kind == TokenKind::Punct(Punct::Dot));
        let mut out = Vec::new();
        if after_dot {
            let dot = before.unwrap();
            self.members_of(offset, &tokens, dot, &mut out);
        } else {
            self.names_at(offset, &mut out);
        }
        let mut seen = HashSet::new();
        out.retain(|c| seen.insert((c.label.clone(), c.kind.lsp())));
        out.sort_by(|a, b| a.label.cmp(&b.label));
        out
    }

    /// The members of what is written before the dot at `tokens[dot]`.
    fn members_of(&self, offset: usize, tokens: &[Token], dot: usize, out: &mut Vec<Candidate>) {
        // `module.`: a module of the project, or of the standard library.
        if dot >= 1
            && let TokenKind::Ident(qualifier) = &tokens[dot - 1].kind
            && !(dot >= 2 && tokens[dot - 2].kind == TokenKind::Punct(Punct::Dot))
        {
            let scope = self.scope_at(offset);
            if let Some((_, module)) = scope.modules.iter().find(|(alias, _)| alias == qualifier) {
                let prefix = format!("{module}.");
                for (key, declared) in &self.items {
                    if let Some(rest) = key.strip_prefix(&prefix)
                        && declared.is_pub
                        && !rest.contains('.')
                    {
                        out.push(Candidate {
                            label: rest.to_string(),
                            kind: declared.kind,
                            detail: declared.detail.clone(),
                        });
                    }
                }
                return;
            }
            if scope.std.contains(qualifier) {
                for (name, detail) in sema::std_members(qualifier) {
                    // `stdout.write` is a member of `stdout`, not of the module.
                    if !name.contains('.') {
                        out.push(Candidate {
                            label: name,
                            kind: Kind::Function,
                            detail,
                        });
                    }
                }
                if qualifier == "io" {
                    for stream in ["stdout", "stderr", "stdin"] {
                        out.push(Candidate {
                            label: stream.to_string(),
                            kind: Kind::Variable,
                            detail: stream.to_string(),
                        });
                    }
                }
                return;
            }
        }
        // `value.` and `Enum.`: the checker has said which type owns the name written here.
        let Some(access) = self
            .accesses
            .iter()
            .find(|a| a.span.start <= offset && offset <= a.span.end)
        else {
            return;
        };
        let Some(owner) = self.items.get(&access.owner) else {
            return;
        };
        for member in &owner.members {
            out.push(Candidate {
                label: member.name.clone(),
                kind: member.kind,
                detail: member.detail.clone(),
            });
        }
    }

    /// The names that mean something at `offset` in an expression.
    fn names_at(&self, offset: usize, out: &mut Vec<Candidate>) {
        for decl in &self.declarations {
            if decl.def.end <= offset && offset <= decl.scope_end {
                out.push(Candidate {
                    label: decl.name.clone(),
                    kind: Kind::Variable,
                    detail: decl.detail.clone(),
                });
            }
        }
        let scope = self.scope_at(offset);
        for (key, declared) in &self.items {
            // The names the file's own module declares.
            if let Some(name) = key.strip_prefix(&scope.prefix)
                && !name.contains('.')
            {
                out.push(Candidate {
                    label: name.to_string(),
                    kind: declared.kind,
                    detail: declared.detail.clone(),
                });
            }
        }
        for (alias, _) in &scope.modules {
            out.push(Candidate {
                label: alias.clone(),
                kind: Kind::Module,
                detail: format!("import ./{alias}"),
            });
        }
        for module in &scope.std {
            out.push(Candidate {
                label: module.clone(),
                kind: Kind::Module,
                detail: format!("import std.{module}"),
            });
        }
        for name in sema::BUILTINS {
            out.push(Candidate {
                label: (*name).to_string(),
                kind: Kind::Function,
                detail: format!("{name}(...)"),
            });
        }
        for keyword in Keyword::ALL {
            out.push(Candidate {
                label: keyword.as_str().to_string(),
                kind: Kind::Keyword,
                detail: String::new(),
            });
        }
    }

    fn text(&self, span: Span) -> &str {
        self.file.text.get(span.start..span.end).unwrap_or("")
    }

    /// The tokens of the file that holds `offset`, with their places in the merged text.
    fn tokens(&self, offset: usize) -> Vec<Token> {
        let (start, end) = self.part_range(offset);
        lexer::lex_range(&self.file.text, start, end).tokens
    }

    /// What the file that holds `offset` brings in.
    fn scope_at(&self, offset: usize) -> &Scope {
        static EMPTY: std::sync::LazyLock<Scope> = std::sync::LazyLock::new(Scope::default);
        let (start, _) = self.part_range(offset);
        self.scopes
            .iter()
            .find(|(from, _)| *from == start)
            .map_or(&EMPTY, |(_, scope)| scope)
    }

    /// The start and end of the file that holds `offset`, in the merged text.
    pub fn part_range(&self, offset: usize) -> (usize, usize) {
        match self.file.part_at(offset) {
            Some(part) => (part.start, part.end),
            None => (0, self.file.text.len()),
        }
    }

    /// The path of the file that holds `offset`.
    pub fn path_at(&self, offset: usize) -> &str {
        self.file.name_at(offset)
    }

    /// Where the file `path` starts in the merged text.
    pub fn start_of(&self, path: &str) -> Option<usize> {
        match self.file.parts.is_empty() {
            true => (self.file.name == path).then_some(0),
            false => self
                .file
                .parts
                .iter()
                .find(|p| p.name == path)
                .map(|p| p.start),
        }
    }

    /// The text of the file `path`.
    pub fn text_of(&self, path: &str) -> Option<&str> {
        let start = self.start_of(path)?;
        Some(self.file.text_at(start))
    }

    /// The paths of all the files of the program.
    pub fn paths(&self) -> Vec<String> {
        match self.file.parts.is_empty() {
            true => vec![self.file.name.clone()],
            false => self.file.parts.iter().map(|p| p.name.clone()).collect(),
        }
    }
}

/// The token that holds `offset`, or that ends there.
fn token_at(tokens: &[Token], offset: usize) -> Option<usize> {
    tokens
        .iter()
        .position(|t| t.span.start <= offset && offset < t.span.end)
        .or_else(|| tokens.iter().position(|t| t.span.end == offset))
}

/// Reads each file of the program on its own: the names it declares (as the linker will call them) and what it
/// imports.
fn read_files(file: &SourceFile) -> (HashMap<String, Declared>, Vec<(usize, Scope)>) {
    let mut items = HashMap::new();
    let mut scopes = Vec::new();
    if file.parts.is_empty() {
        let program = parser::parse(&file.text).program;
        scopes.push((0, scope_of(&program, "", &[])));
        declare(&program, "", file, &mut items);
        return (items, scopes);
    }
    for part in &file.parts {
        let program = parser::parse_range(&file.text, part.start, part.end).program;
        let prefix = match part.module.is_empty() {
            true => String::new(),
            false => format!("{}.", part.module),
        };
        scopes.push((part.start, scope_of(&program, &prefix, &part.imports)));
        declare(&program, &prefix, file, &mut items);
    }
    (items, scopes)
}

fn scope_of(program: &ast::Program, prefix: &str, imports: &[(String, String)]) -> Scope {
    let std = program
        .items
        .iter()
        .filter_map(|item| match &item.kind {
            ItemKind::Import(import) => import.path.strip_prefix("std.").map(str::to_string),
            _ => None,
        })
        .collect();
    Scope {
        prefix: prefix.to_string(),
        modules: imports.to_vec(),
        std,
    }
}

/// The top-level names of a program, with what to show for each.
fn declare(
    program: &ast::Program,
    prefix: &str,
    file: &SourceFile,
    items: &mut HashMap<String, Declared>,
) {
    let text = &file.text;
    // The source from `from` to `to`, in one line, without what ends a header (`{` and `=`).
    let slice = |from: usize, to: usize| -> String {
        let to = to.min(text.len());
        let from = from.min(to);
        let shown = text.get(from..to).unwrap_or("").trim();
        let shown = shown.trim_end_matches(['{', '=']).trim();
        shown.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let method = |decl: &ast::FnDecl| {
        let end = match &decl.body {
            Some(FnBody::Block(block)) => block.span.start,
            Some(FnBody::Expr(expr)) => expr.span.start,
            None => decl.span.end,
        };
        Member {
            name: decl.name.name.clone(),
            kind: Kind::Method,
            def: decl.name.span,
            detail: slice(decl.span.start, end),
        }
    };
    let members_of = |members: &[ast::Member]| -> Vec<Member> {
        let mut out = Vec::new();
        for member in members {
            match &member.kind {
                MemberKind::Field(field) => out.push(Member {
                    name: field.name.name.clone(),
                    kind: Kind::Field,
                    def: field.name.span,
                    detail: slice(field.name.span.start, field.ty.span.end),
                }),
                MemberKind::Method(decl) => out.push(method(decl)),
                MemberKind::Init { .. } | MemberKind::Deinit(_) => {}
            }
        }
        out
    };
    for item in &program.items {
        let (name, declared) = match &item.kind {
            ItemKind::Fn(decl) | ItemKind::ExternFn { decl, .. } => {
                let end = match &decl.body {
                    Some(FnBody::Block(block)) => block.span.start,
                    Some(FnBody::Expr(expr)) => expr.span.start,
                    None => decl.span.end,
                };
                (
                    decl.name.name.clone(),
                    Declared {
                        kind: Kind::Function,
                        is_pub: item.is_pub,
                        def: decl.name.span,
                        detail: slice(decl.span.start, end),
                        members: Vec::new(),
                    },
                )
            }
            ItemKind::Struct(decl) | ItemKind::Class(decl) => {
                let word = if matches!(item.kind, ItemKind::Class(_)) {
                    "class"
                } else {
                    "struct"
                };
                (
                    decl.name.name.clone(),
                    Declared {
                        kind: Kind::Type,
                        is_pub: item.is_pub,
                        def: decl.name.span,
                        detail: format!("{word} {}", decl.name.name),
                        members: members_of(&decl.members),
                    },
                )
            }
            ItemKind::Enum(decl) => {
                let mut members: Vec<Member> = decl
                    .variants
                    .iter()
                    .map(|v| Member {
                        name: v.name.name.clone(),
                        kind: Kind::Variant,
                        def: v.name.span,
                        detail: slice(v.span.start, v.span.end),
                    })
                    .collect();
                members.extend(members_of(&decl.methods));
                (
                    decl.name.name.clone(),
                    Declared {
                        kind: Kind::Type,
                        is_pub: item.is_pub,
                        def: decl.name.span,
                        detail: format!("enum {}", decl.name.name),
                        members,
                    },
                )
            }
            ItemKind::Interface(decl) => (
                decl.name.name.clone(),
                Declared {
                    kind: Kind::Type,
                    is_pub: item.is_pub,
                    def: decl.name.span,
                    detail: format!("interface {}", decl.name.name),
                    members: decl.methods.iter().map(method).collect(),
                },
            ),
            ItemKind::Const(decl) => {
                let ast::PatternKind::Name(name) = &decl.pattern.kind else {
                    continue;
                };
                (
                    name.clone(),
                    Declared {
                        kind: Kind::Constant,
                        is_pub: item.is_pub,
                        def: decl.pattern.span,
                        detail: format!(
                            "const {}",
                            slice(decl.pattern.span.start, decl.value.span.start)
                        ),
                        members: Vec::new(),
                    },
                )
            }
            ItemKind::Import(_) => continue,
        };
        items.insert(format!("{prefix}{name}"), declared);
    }
}
