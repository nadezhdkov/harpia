//! Text output for `whope inspect`.

use std::fmt::Write;

use crate::ast_print;
use crate::diagnostic::Diagnostic;
use crate::lexer;
use crate::parser;
use crate::span::SourceFile;
use crate::token::Token;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Tokens,
    Ast,
}

impl Stage {
    pub fn from_flag(flag: &str) -> Option<Self> {
        match flag {
            "--tokens" => Some(Stage::Tokens),
            "--ast" => Some(Stage::Ast),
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
            let result = lexer::lex(&file.text);
            Inspection {
                output: token_lines(file, &result.tokens),
                diagnostics: result.diagnostics,
            }
        }
        Stage::Ast => {
            let result = parser::parse(&file.text);
            Inspection {
                output: ast_print::print_program(&result.program),
                diagnostics: result.diagnostics,
            }
        }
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
    for diagnostic in &inspection.diagnostics {
        out.push('\n');
        out.push_str(&diagnostic.render(file));
    }
    out
}
