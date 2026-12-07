//! Compiler errors: a code, a message, where it happened, and a hint.

use crate::span::{SourceFile, Span};

#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub help: Option<String>,
}

impl Diagnostic {
    pub fn error(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            help: None,
        }
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Renders the error the way the design doc shows it:
    ///
    /// ```text
    /// error[E0101]: unterminated string
    ///  --> main.wh:3:9
    ///   |
    /// 3 | let s = "abc
    ///   |         ^^^^
    ///   = help: close it with `"` on the same line
    /// ```
    pub fn render(&self, file: &SourceFile) -> String {
        let (line, col) = file.line_col(self.span.start);
        let text = file.line_text_at(self.span.start);
        let (end_line, end_col) = file.line_col(self.span.end.max(self.span.start));
        let width = if end_line == line {
            end_col.saturating_sub(col)
        } else {
            (text.chars().count() + 1).saturating_sub(col)
        }
        .max(1);

        let pad = " ".repeat(line.to_string().len());
        let mut out = format!(
            "error[{code}]: {message}\n{pad}--> {name}:{line}:{col}\n{pad} |\n{line} | {text}\n{pad} | {indent}{carets}\n",
            code = self.code,
            message = self.message,
            name = file.name_at(self.span.start),
            indent = " ".repeat(col - 1),
            carets = "^".repeat(width),
        );
        if let Some(help) = &self.help {
            out.push_str(&format!("{pad} = help: {help}\n"));
        }
        out
    }
}
