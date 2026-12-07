//! Text output for `harpia inspect`.

use std::fmt::Write;

use crate::ast_print;
use crate::diagnostic::Diagnostic;
use crate::driver;
use crate::hir_print;
use crate::lexer;
use crate::parser;
use crate::recursion;
use crate::span::SourceFile;
use crate::token::Token;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Tokens,
    Ast,
    Hir,
    C,
    /// Which functions recurse, and what is pending after each recursive call.
    Recursion,
}

impl Stage {
    pub fn from_flag(flag: &str) -> Option<Self> {
        match flag {
            "--tokens" => Some(Stage::Tokens),
            "--ast" => Some(Stage::Ast),
            "--hir" => Some(Stage::Hir),
            "--emit-c" => Some(Stage::C),
            "--recursion" => Some(Stage::Recursion),
            _ => None,
        }
    }
}

pub struct Inspection {
    pub output: String,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn inspect(file: &SourceFile, stage: Stage) -> Inspection {
    match stage {
        Stage::Tokens => {
            let result = lexer::lex(file.text_at(0));
            Inspection {
                output: token_lines(file, &result.tokens),
                diagnostics: result.diagnostics,
            }
        }
        Stage::Ast => {
            let result = parser::parse(file.text_at(0));
            Inspection {
                output: ast_print::print_program(&result.program),
                diagnostics: result.diagnostics,
            }
        }
        Stage::Hir => match driver::check(file) {
            Ok(program) => Inspection {
                output: hir_print::print_program(&program),
                diagnostics: vec![],
            },
            Err(diagnostics) => Inspection {
                output: String::new(),
                diagnostics,
            },
        },
        Stage::Recursion => match driver::check(file) {
            Ok(program) => Inspection {
                output: recursion::report(&program, file),
                diagnostics: vec![],
            },
            Err(diagnostics) => Inspection {
                output: String::new(),
                diagnostics,
            },
        },
        Stage::C => match driver::compile_to_c(file) {
            Ok(output) => Inspection {
                output,
                diagnostics: vec![],
            },
            Err(diagnostics) => Inspection {
                output: String::new(),
                diagnostics,
            },
        },
    }
}

/// One token per line: `line:col  KIND`.
pub fn token_lines(file: &SourceFile, tokens: &[Token]) -> String {
    let mut out = String::new();
    for token in tokens {
        let (line, col) = file.line_col(token.span.start);
        let _ = writeln!(out, "{:<8}{}", format!("{line}:{col}"), token.kind);
    }
    out
}

/// The output followed by any errors: the format of the golden test files.
pub fn report(file: &SourceFile, stage: Stage) -> String {
    let inspection = inspect(file, stage);
    let mut out = inspection.output;
    for (i, diagnostic) in inspection.diagnostics.iter().enumerate() {
        if i > 0 || !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&diagnostic.render(file));
    }
    out
}
