//! What the language server knows about one program: its errors, and for a name under the cursor what it is and
//! where it is declared. The program is the entry file and the files it imports, as `whope check` reads them.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::ast::{self, FnBody, ItemKind};
use crate::diagnostic::Diagnostic;
use crate::lexer;
use crate::modules;
use crate::parser;
use crate::sema::{self, Purpose, Symbol};
use crate::span::{SourceFile, Span};
use crate::token::{Punct, TokenKind};

/// A top-level declaration a name can refer to.
struct Declared {
    /// Where the name is written in the declaration.
    def: Span,
    /// What to show on hover: `fn add(a: int, b: int) -> int`.
    detail: String,
}

/// What is under the cursor.
pub struct Found {
    /// The name as written.
    pub span: Span,
    pub detail: String,
    /// Where it is declared.
    pub def: Span,
}

pub struct Analysis {
    pub file: SourceFile,
    pub diagnostics: Vec<Diagnostic>,
    symbols: Vec<Symbol>,
    items: HashMap<String, Declared>,
}

impl Analysis {
    /// Analyses the program whose entry file is `path` with text `text`. `open` has the text of the other files an
    /// editor has open and has not saved.
    pub fn new(path: &str, text: String, open: HashMap<PathBuf, String>) -> Analysis {
        let loaded = modules::load_with(path, text, open);
        let file = loaded.file;
        let mut diagnostics = loaded.diagnostics;
        let mut symbols = Vec::new();
        let mut items = HashMap::new();
        if diagnostics.is_empty() {
            match modules::link(&file) {
                Ok(program) => {
                    items = declared(&program, &file);
                    // A missing `main` is not a mistake while typing, so the program is checked as for tests.
                    let result = sema::check_for(&program, Some(&file), Purpose::Test);
                    diagnostics = result.diagnostics;
                    symbols = result.symbols;
                }
                Err(errors) => diagnostics = errors,
            }
        }
        if items.is_empty() {
            // The program does not link, but the entry file may still say what its own names are.
            let program = parser::parse(file.text_at(0)).program;
            items = declared(&program, &file);
        }
        Analysis {
            file,
            diagnostics,
            symbols,
            items,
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

        let (start, end) = self.part_range(offset);
        let tokens = lexer::lex_range(&self.file.text, start, end).tokens;
        let at = tokens
            .iter()
            .position(|t| t.span.start <= offset && offset < t.span.end)
            .or_else(|| tokens.iter().position(|t| t.span.end == offset))?;
        let TokenKind::Ident(name) = &tokens[at].kind else {
            return None;
        };
        let mut key = name.clone();
        let mut span = tokens[at].span;
        let after_dot = at >= 2 && tokens[at - 1].kind == TokenKind::Punct(Punct::Dot);
        if after_dot {
            // Only `module.name` is a name of the program; `value.field` is not.
            let TokenKind::Ident(qualifier) = &tokens[at - 2].kind else {
                return None;
            };
            let module = self
                .file
                .part_at(offset)?
                .imports
                .iter()
                .find(|(alias, _)| alias == qualifier)
                .map(|(_, module)| module.clone())?;
            key = format!("{module}.{name}");
            span = Span::new(tokens[at - 2].span.start, span.end);
        } else if at >= 1 && tokens[at - 1].kind == TokenKind::Punct(Punct::Dot) {
            return None;
        }
        let declared = self.items.get(&key)?;
        Some(Found {
            span,
            detail: declared.detail.clone(),
            def: declared.def,
        })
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

/// The top-level names of a program, with what to show for each.
fn declared(program: &ast::Program, file: &SourceFile) -> HashMap<String, Declared> {
    let text = &file.text;
    let slice = |from: usize, to: usize| -> String {
        let to = to.min(text.len());
        let from = from.min(to);
        let shown = text.get(from..to).unwrap_or("").trim();
        let shown = shown.trim_end_matches(['{', '=']).trim();
        shown.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let mut items = HashMap::new();
    for item in &program.items {
        let (name, def, detail) = match &item.kind {
            ItemKind::Fn(decl) | ItemKind::ExternFn { decl, .. } => {
                let end = match &decl.body {
                    Some(FnBody::Block(block)) => block.span.start,
                    Some(FnBody::Expr(expr)) => expr.span.start,
                    None => decl.span.end,
                };
                let detail = slice(decl.span.start, end);
                (decl.name.name.clone(), decl.name.span, detail)
            }
            ItemKind::Struct(decl) => (
                decl.name.name.clone(),
                decl.name.span,
                format!("struct {}", base_name(&decl.name.name)),
            ),
            ItemKind::Class(decl) => (
                decl.name.name.clone(),
                decl.name.span,
                format!("class {}", base_name(&decl.name.name)),
            ),
            ItemKind::Enum(decl) => (
                decl.name.name.clone(),
                decl.name.span,
                format!("enum {}", base_name(&decl.name.name)),
            ),
            ItemKind::Interface(decl) => (
                decl.name.name.clone(),
                decl.name.span,
                format!("interface {}", base_name(&decl.name.name)),
            ),
            ItemKind::Const(decl) => {
                let ast::PatternKind::Name(name) = &decl.pattern.kind else {
                    continue;
                };
                let detail = format!(
                    "const {}",
                    slice(decl.pattern.span.start, decl.value.span.start)
                );
                (name.clone(), decl.pattern.span, detail)
            }
            ItemKind::Import(_) => continue,
        };
        items.insert(name, Declared { def, detail });
    }
    items
}

/// `api.Client` is shown as `Client`: the module is the file the user is already looking at.
fn base_name(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(_, last)| last)
}
