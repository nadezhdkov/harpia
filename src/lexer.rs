//! The lexer: turns source text into tokens.
//!
//! # When a line break ends a statement
//!
//! A line break becomes a `NEWLINE` token (a statement terminator) unless:
//!
//! - it is inside `( )` or `[ ]` (but not directly inside `{ }`, so a lambda
//!   block passed as an argument keeps its statements apart);
//! - the line ends with a token that cannot end an expression: `(`, `[`, `{`,
//!   `,`, `.`, `:`, `=`, `->`, `=>`, a binary operator, `and` or `or`;
//! - the next non-blank line starts with `.` or `?.` (a method chain);
//! - the previous token is already a `NEWLINE` (blank lines collapse).
//!
//! Postfix `?` does end a line: `let f = fs.open(path)?` is a full statement.

use crate::diagnostic::Diagnostic;
use crate::span::Span;
use crate::token::{Keyword, Punct, StrPart, Token, TokenKind};

/// Suffixes that turn an integer into a `Duration` literal.
const DURATION_UNITS: &[&str] = &["ns", "us", "ms", "s", "min", "h"];

const ESCAPES_HELP: &str = r#"valid escapes are \n \t \r \0 \\ \" \' \{ \} and \u{...}"#;

pub struct LexResult {
    pub tokens: Vec<Token>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Lexes a whole file. The token list always ends with `EOF`.
pub fn lex(src: &str) -> LexResult {
    let mut lexer = Lexer::new(src, 0, src.len(), false);
    lexer.run();
    LexResult {
        tokens: lexer.tokens,
        diagnostics: lexer.diagnostics,
    }
}

/// Lexes `src[start..end]` as a whole file, with spans that are offsets into all of `src`: one file of a program
/// that is the texts of several files one after the other.
pub fn lex_range(src: &str, start: usize, end: usize) -> LexResult {
    let mut lexer = Lexer::new(src, start, end, false);
    lexer.run();
    LexResult {
        tokens: lexer.tokens,
        diagnostics: lexer.diagnostics,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Paren,
    Bracket,
    Brace,
}

impl Group {
    fn open(self) -> &'static str {
        match self {
            Group::Paren => "(",
            Group::Bracket => "[",
            Group::Brace => "{",
        }
    }

    fn close(self) -> &'static str {
        match self {
            Group::Paren => ")",
            Group::Bracket => "]",
            Group::Brace => "}",
        }
    }
}

struct Lexer<'a> {
    /// The whole file; `pos` and `end` are byte offsets into it, so spans are
    /// file offsets even when lexing the inside of a `{interpolation}`.
    src: &'a str,
    pos: usize,
    end: usize,
    /// True when lexing an interpolation: no NEWLINE or EOF tokens.
    nested: bool,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
    groups: Vec<(Group, Span)>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str, start: usize, end: usize, nested: bool) -> Self {
        Self {
            src,
            pos: start,
            end,
            nested,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
            groups: Vec::new(),
        }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..self.end]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.rest().chars().nth(n)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn push(&mut self, kind: TokenKind, start: usize) {
        self.tokens.push(Token {
            kind,
            span: Span::new(start, self.pos),
        });
    }

    fn error(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    fn run(&mut self) {
        while let Some(c) = self.peek() {
            let start = self.pos;
            match c {
                ' ' | '\t' | '\r' => {
                    self.bump();
                }
                '\n' => {
                    self.bump();
                    self.newline(start);
                }
                '/' if self.peek_at(1) == Some('/') => self.line_comment(),
                '/' if self.peek_at(1) == Some('*') => self.block_comment(start),
                '"' => self.string(start),
                '\'' => self.char_literal(start),
                c if c.is_ascii_digit() => self.number(start),
                c if is_ident_start(c) => self.ident(start),
                c => self.punct(start, c),
            }
        }

        if !self.nested {
            // The last statement of a file needs a terminator too.
            let end = self.pos;
            self.newline(end);
        }
        for (group, span) in std::mem::take(&mut self.groups).into_iter().rev() {
            self.error(
                Diagnostic::error("E0107", format!("unclosed `{}`", group.open()), span)
                    .with_help(format!("add the matching `{}`", group.close())),
            );
        }
        if !self.nested {
            let end = self.pos;
            self.tokens.push(Token {
                kind: TokenKind::Eof,
                span: Span::new(end, end),
            });
        }
    }

    fn newline(&mut self, start: usize) {
        if matches!(self.groups.last(), Some((Group::Paren | Group::Bracket, _))) {
            return;
        }
        match self.tokens.last() {
            None => return,
            Some(token) if token.kind == TokenKind::Newline => return,
            Some(token) if continues_line(&token.kind) => return,
            Some(_) => {}
        }
        if self.next_line_starts_with_dot() {
            return;
        }
        self.tokens.push(Token {
            kind: TokenKind::Newline,
            span: Span::new(start, self.pos),
        });
    }

    /// True when the next non-blank line starts with `.` or `?.` (a method chain):
    ///
    /// ```text
    /// let total = shapes
    ///     .map(s => area(s))
    ///     .sum()
    /// ```
    fn next_line_starts_with_dot(&self) -> bool {
        let next = self.rest().trim_start_matches([' ', '\t', '\r', '\n']);
        (next.starts_with('.') && !next.starts_with("..")) || next.starts_with("?.")
    }

    fn line_comment(&mut self) {
        while let Some(c) = self.peek() {
            if c == '\n' {
                break;
            }
            self.bump();
        }
    }

    /// `/* ... */`, which may nest.
    fn block_comment(&mut self, start: usize) {
        self.bump();
        self.bump();
        let mut depth = 1;
        while depth > 0 {
            match (self.peek(), self.peek_at(1)) {
                (Some('/'), Some('*')) => {
                    self.bump();
                    self.bump();
                    depth += 1;
                }
                (Some('*'), Some('/')) => {
                    self.bump();
                    self.bump();
                    depth -= 1;
                }
                (Some(_), _) => {
                    self.bump();
                }
                (None, _) => {
                    self.error(
                        Diagnostic::error(
                            "E0106",
                            "unterminated block comment",
                            Span::new(start, start + 2),
                        )
                        .with_help("close it with `*/`"),
                    );
                    return;
                }
            }
        }
    }

    fn ident(&mut self, start: usize) {
        while self.peek().is_some_and(is_ident_continue) {
            self.bump();
        }
        let word = &self.src[start..self.pos];
        let kind = match Keyword::from_word(word) {
            Some(keyword) => TokenKind::Keyword(keyword),
            None => TokenKind::Ident(word.to_string()),
        };
        self.push(kind, start);
    }

    fn digits(&mut self, radix: u32) {
        while self.peek().is_some_and(|c| c == '_' || c.is_digit(radix)) {
            self.bump();
        }
    }

    fn number(&mut self, start: usize) {
        let radix = match (self.peek(), self.peek_at(1)) {
            (Some('0'), Some('x' | 'X')) => 16,
            (Some('0'), Some('b' | 'B')) => 2,
            (Some('0'), Some('o' | 'O')) => 8,
            _ => 10,
        };
        let mut is_float = false;

        if radix == 10 {
            self.digits(10);
            // `0..10` is a range, so a dot only starts a fraction when a digit follows.
            if self.peek() == Some('.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) {
                self.bump();
                self.digits(10);
                is_float = true;
            }
            if matches!(self.peek(), Some('e' | 'E')) {
                let digit_at = if matches!(self.peek_at(1), Some('+' | '-')) {
                    2
                } else {
                    1
                };
                if self.peek_at(digit_at).is_some_and(|c| c.is_ascii_digit()) {
                    for _ in 0..digit_at {
                        self.bump();
                    }
                    self.digits(10);
                    is_float = true;
                }
            }
        } else {
            self.bump();
            self.bump();
            let digits_start = self.pos;
            self.digits(radix);
            if !self.src[digits_start..self.pos].chars().any(|c| c != '_') {
                let prefix = &self.src[start..digits_start];
                self.error(Diagnostic::error(
                    "E0103",
                    format!("expected digits after `{prefix}`"),
                    Span::new(start, self.pos),
                ));
            }
        }

        let text: String = self.src[start..self.pos]
            .chars()
            .filter(|&c| c != '_')
            .collect();
        let number = if is_float {
            TokenKind::Float(text.clone())
        } else {
            TokenKind::Int(text.clone())
        };

        if !self.peek().is_some_and(is_ident_start) {
            self.push(number, start);
            return;
        }

        let suffix_start = self.pos;
        while self.peek().is_some_and(is_ident_continue) {
            self.bump();
        }
        let suffix = &self.src[suffix_start..self.pos];
        if !is_float && radix == 10 && DURATION_UNITS.contains(&suffix) {
            self.push(TokenKind::Duration(format!("{text}{suffix}")), start);
        } else {
            let suffix = suffix.to_string();
            self.error(
                Diagnostic::error(
                    "E0103",
                    format!("invalid suffix `{suffix}` on a number"),
                    Span::new(suffix_start, self.pos),
                )
                .with_help("durations use ns, us, ms, s, min or h; otherwise separate the number from the name"),
            );
            self.push(number, start);
        }
    }

    fn string(&mut self, start: usize) {
        self.bump();
        let mut parts = Vec::new();
        let mut lit = String::new();

        loop {
            let Some(c) = self.peek() else {
                self.unterminated_string(start);
                break;
            };
            match c {
                '\n' => {
                    self.unterminated_string(start);
                    break;
                }
                '"' => {
                    self.bump();
                    break;
                }
                '\\' => lit.push(self.escape()),
                '{' if self.peek_at(1) == Some('{') => {
                    self.bump();
                    self.bump();
                    lit.push('{');
                }
                '{' => {
                    if !lit.is_empty() {
                        parts.push(StrPart::Lit(std::mem::take(&mut lit)));
                    }
                    if !self.interpolation(&mut parts) {
                        break;
                    }
                }
                '}' if self.peek_at(1) == Some('}') => {
                    self.bump();
                    self.bump();
                    lit.push('}');
                }
                '}' => {
                    let brace = self.pos;
                    self.bump();
                    self.error(
                        Diagnostic::error(
                            "E0105",
                            "unmatched `}` in a string",
                            Span::new(brace, self.pos),
                        )
                        .with_help("write `}}` for a literal brace"),
                    );
                    lit.push('}');
                }
                c => {
                    self.bump();
                    lit.push(c);
                }
            }
        }

        if !lit.is_empty() || parts.is_empty() {
            parts.push(StrPart::Lit(lit));
        }
        self.push(TokenKind::Str(parts), start);
    }

    fn unterminated_string(&mut self, start: usize) {
        self.error(
            Diagnostic::error("E0101", "unterminated string", Span::new(start, self.pos))
                .with_help("close it with `\"` on the same line"),
        );
    }

    /// Reads `{expression}` inside a string and lexes the expression.
    /// Returns false when the interpolation never closes.
    fn interpolation(&mut self, parts: &mut Vec<StrPart>) -> bool {
        let open = self.pos;
        self.bump();
        let inner_start = self.pos;
        let mut depth = 0usize;
        // `(` and `[` open too: a `:` inside them is a named argument, not a format.
        let mut nested = 0usize;
        let mut colon = None;
        loop {
            match self.peek() {
                Some('(' | '[') => {
                    nested += 1;
                    self.bump();
                }
                Some(')' | ']') => {
                    nested = nested.saturating_sub(1);
                    self.bump();
                }
                Some(':') if depth == 0 && nested == 0 && colon.is_none() => {
                    colon = Some(self.pos);
                    self.bump();
                }
                Some('\'') if colon.is_none() => {
                    // A character literal, which may be `':'`.
                    self.bump();
                    if self.peek() == Some('\\') {
                        self.bump();
                    }
                    if !matches!(self.peek(), None | Some('\n')) {
                        self.bump();
                    }
                    if self.peek() == Some('\'') {
                        self.bump();
                    }
                }
                None | Some('\n') => {
                    self.error(
                        Diagnostic::error(
                            "E0109",
                            "unterminated interpolation",
                            Span::new(open, self.pos),
                        )
                        .with_help("close it with `}`, or write `{{` for a literal brace"),
                    );
                    return false;
                }
                Some('{') => {
                    depth += 1;
                    self.bump();
                }
                Some('}') if depth == 0 => break,
                Some('}') => {
                    depth -= 1;
                    self.bump();
                }
                Some('"') => self.skip_nested_string(),
                Some(_) => {
                    self.bump();
                }
            }
        }
        let close = self.pos;
        let inner_end = colon.unwrap_or(close);
        self.bump();

        let mut inner = Lexer::new(self.src, inner_start, inner_end, true);
        inner.run();
        self.diagnostics.append(&mut inner.diagnostics);
        if inner.tokens.is_empty() {
            self.error(
                Diagnostic::error("E0109", "empty interpolation", Span::new(open, self.pos))
                    .with_help("put an expression inside, or write `{{` for a literal brace"),
            );
        }
        parts.push(StrPart::Interp(inner.tokens));
        if let Some(colon) = colon {
            let spec = self.src[colon + 1..close].to_string();
            parts.push(StrPart::Spec(spec, Span::new(colon, close)));
        }
        true
    }

    /// Skips a string that sits inside an interpolation, e.g. `"{name ?? "guest"}"`.
    fn skip_nested_string(&mut self) {
        self.bump();
        while let Some(c) = self.peek() {
            match c {
                '\\' => {
                    self.bump();
                    self.bump();
                }
                '"' => {
                    self.bump();
                    return;
                }
                '\n' => return,
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// Reads an escape after `\`. Returns U+FFFD after reporting a bad escape.
    fn escape(&mut self) -> char {
        let start = self.pos;
        self.bump();
        let c = match self.peek() {
            // The string reports the missing quote.
            None | Some('\n') => return '\u{FFFD}',
            Some(c) => c,
        };
        self.bump();
        match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            '\\' => '\\',
            '"' => '"',
            '\'' => '\'',
            '{' => '{',
            '}' => '}',
            'u' => self.unicode_escape(start),
            other => {
                self.error(
                    Diagnostic::error(
                        "E0104",
                        format!("unknown escape `\\{other}`"),
                        Span::new(start, self.pos),
                    )
                    .with_help(ESCAPES_HELP),
                );
                '\u{FFFD}'
            }
        }
    }

    /// `\u{1F600}`: 1 to 6 hex digits naming a Unicode scalar value.
    fn unicode_escape(&mut self, start: usize) -> char {
        let mut value = None;
        if self.peek() == Some('{') {
            self.bump();
            let digits_start = self.pos;
            while self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                self.bump();
            }
            let digits = &self.src[digits_start..self.pos];
            if self.peek() == Some('}') && (1..=6).contains(&digits.len()) {
                self.bump();
                value = u32::from_str_radix(digits, 16)
                    .ok()
                    .and_then(char::from_u32);
            }
        }
        value.unwrap_or_else(|| {
            self.error(
                Diagnostic::error(
                    "E0104",
                    "invalid unicode escape",
                    Span::new(start, self.pos),
                )
                .with_help(r"write it as \u{...} with 1 to 6 hex digits, e.g. \u{2764}"),
            );
            '\u{FFFD}'
        })
    }

    fn char_literal(&mut self, start: usize) {
        self.bump();
        let value = match self.peek() {
            Some('\\') => Some(self.escape()),
            Some('\'') | Some('\n') | None => None,
            Some(c) => {
                self.bump();
                Some(c)
            }
        };

        if let (Some(value), Some('\'')) = (value, self.peek()) {
            self.bump();
            self.push(TokenKind::Char(value), start);
            return;
        }

        // Recover: skip to the closing quote on this line.
        while let Some(c) = self.peek() {
            if c == '\n' {
                break;
            }
            self.bump();
            if c == '\'' {
                break;
            }
        }
        let message = if value.is_none() {
            "empty character literal"
        } else {
            "a character literal holds exactly one character"
        };
        self.error(
            Diagnostic::error("E0108", message, Span::new(start, self.pos))
                .with_help("use double quotes for strings"),
        );
        // A placeholder keeps the statement intact for the parser.
        self.push(TokenKind::Char('\u{FFFD}'), start);
    }

    fn punct(&mut self, start: usize, c: char) {
        let rest = self.rest();
        let longest = Punct::ALL
            .iter()
            .copied()
            .filter(|p| rest.starts_with(p.text()))
            .max_by_key(|p| p.text().len());

        let Some(punct) = longest else {
            self.bump();
            self.error(Diagnostic::error(
                "E0102",
                format!("unexpected character `{c}`"),
                Span::new(start, self.pos),
            ));
            return;
        };

        self.pos += punct.text().len();
        let span = Span::new(start, self.pos);
        match punct {
            Punct::LParen => self.groups.push((Group::Paren, span)),
            Punct::LBracket => self.groups.push((Group::Bracket, span)),
            Punct::LBrace => self.groups.push((Group::Brace, span)),
            Punct::RParen => self.close_group(Group::Paren, span),
            Punct::RBracket => self.close_group(Group::Bracket, span),
            Punct::RBrace => self.close_group(Group::Brace, span),
            _ => {}
        }
        self.push(TokenKind::Punct(punct), start);
    }

    fn close_group(&mut self, group: Group, span: Span) {
        match self.groups.iter().rposition(|(open, _)| *open == group) {
            // Anything opened after the match was never closed.
            Some(index) => {
                for (open, open_span) in self.groups.split_off(index + 1).into_iter().rev() {
                    self.error(
                        Diagnostic::error(
                            "E0107",
                            format!("unclosed `{}`", open.open()),
                            open_span,
                        )
                        .with_help(format!("add the matching `{}`", open.close())),
                    );
                }
                self.groups.pop();
            }
            None => {
                self.error(
                    Diagnostic::error("E0107", format!("unmatched `{}`", group.close()), span)
                        .with_help(format!("there is no `{}` open here", group.open())),
                );
            }
        }
    }
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// Tokens that cannot end an expression, so a line break after them continues the statement.
fn continues_line(kind: &TokenKind) -> bool {
    use Punct::*;
    match kind {
        TokenKind::Punct(punct) => matches!(
            punct,
            LParen
                | LBracket
                | LBrace
                | Comma
                | Dot
                | Colon
                | Arrow
                | FatArrow
                | Assign
                | PlusEq
                | MinusEq
                | StarEq
                | SlashEq
                | PercentEq
                | Plus
                | Minus
                | Star
                | StarStar
                | Slash
                | Percent
                | EqEq
                | BangEq
                | Lt
                | LtEq
                | Gt
                | GtEq
                | Amp
                | Pipe
                | Caret
                | Shl
                | Shr
                | QuestionDot
                | QuestionQuestion
                | DotDot
                | DotDotEq
        ),
        TokenKind::Keyword(keyword) => matches!(keyword, Keyword::And | Keyword::Or),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<String> {
        let result = lex(src);
        assert!(
            result.diagnostics.is_empty(),
            "unexpected errors: {:?}",
            result.diagnostics
        );
        result.tokens.iter().map(|t| t.kind.to_string()).collect()
    }

    fn joined(src: &str) -> String {
        kinds(src).join(" ")
    }

    #[test]
    fn simple_statement() {
        assert_eq!(
            joined("let x = 10\n"),
            "LET IDENT(x) ASSIGN INT(10) NEWLINE EOF"
        );
    }

    #[test]
    fn last_line_without_line_break_still_ends() {
        assert_eq!(joined("x"), "IDENT(x) NEWLINE EOF");
    }

    #[test]
    fn blank_lines_collapse() {
        assert_eq!(
            joined("\n\na\n\n\nb\n"),
            "IDENT(a) NEWLINE IDENT(b) NEWLINE EOF"
        );
    }

    #[test]
    fn trailing_operator_continues_the_line() {
        assert_eq!(
            joined("let t = a +\n    b\n"),
            "LET IDENT(t) ASSIGN IDENT(a) PLUS IDENT(b) NEWLINE EOF"
        );
        assert_eq!(
            joined("ok = a and\n b\n"),
            "IDENT(ok) ASSIGN IDENT(a) AND IDENT(b) NEWLINE EOF"
        );
    }

    #[test]
    fn line_breaks_inside_parens_and_brackets_are_ignored() {
        assert_eq!(
            joined("f(\n  a,\n  b\n)\n"),
            "IDENT(f) LPAREN IDENT(a) COMMA IDENT(b) RPAREN NEWLINE EOF"
        );
        assert_eq!(joined("[\n 1\n]\n"), "LBRACKET INT(1) RBRACKET NEWLINE EOF");
    }

    #[test]
    fn braces_inside_parens_keep_statements_apart() {
        assert_eq!(
            joined("run(() => {\n  a()\n  b()\n})\n"),
            "IDENT(run) LPAREN LPAREN RPAREN FAT_ARROW LBRACE IDENT(a) LPAREN RPAREN NEWLINE \
             IDENT(b) LPAREN RPAREN NEWLINE RBRACE RPAREN NEWLINE EOF"
        );
    }

    #[test]
    fn leading_dot_continues_a_method_chain() {
        assert_eq!(
            joined("let t = xs\n    .map(f)\n    ?.sum()\n"),
            "LET IDENT(t) ASSIGN IDENT(xs) DOT IDENT(map) LPAREN IDENT(f) RPAREN QUESTION_DOT \
             IDENT(sum) LPAREN RPAREN NEWLINE EOF"
        );
        // A range on the next line is not a method chain.
        assert_eq!(
            joined("a\n..b\n"),
            "IDENT(a) NEWLINE DOT_DOT IDENT(b) NEWLINE EOF"
        );
    }

    #[test]
    fn postfix_question_mark_ends_the_line() {
        assert_eq!(
            joined("let f = open(p)?\nlet g = 1\n"),
            "LET IDENT(f) ASSIGN IDENT(open) LPAREN IDENT(p) RPAREN QUESTION NEWLINE \
             LET IDENT(g) ASSIGN INT(1) NEWLINE EOF"
        );
    }

    #[test]
    fn ranges_are_not_floats() {
        assert_eq!(joined("0..10"), "INT(0) DOT_DOT INT(10) NEWLINE EOF");
        assert_eq!(joined("1..=5"), "INT(1) DOT_DOT_EQ INT(5) NEWLINE EOF");
        assert_eq!(joined("1.5"), "FLOAT(1.5) NEWLINE EOF");
    }

    #[test]
    fn numbers() {
        assert_eq!(
            joined("1_000 0xFF 0b1010 1e10 2.5e-3"),
            "INT(1000) INT(0xFF) INT(0b1010) FLOAT(1e10) FLOAT(2.5e-3) NEWLINE EOF"
        );
        assert_eq!(
            joined("250ms 5s 2min"),
            "DURATION(250ms) DURATION(5s) DURATION(2min) NEWLINE EOF"
        );
    }

    #[test]
    fn longest_operator_wins() {
        assert_eq!(
            joined("a ?. b ?? c ** d ..= e -> f => g"),
            "IDENT(a) QUESTION_DOT IDENT(b) QUESTION_QUESTION IDENT(c) STAR_STAR IDENT(d) \
             DOT_DOT_EQ IDENT(e) ARROW IDENT(f) FAT_ARROW IDENT(g) NEWLINE EOF"
        );
    }

    #[test]
    fn string_interpolation() {
        assert_eq!(
            joined(r#""hi {name}!""#),
            r#"STRING("hi " {IDENT(name)} "!") NEWLINE EOF"#
        );
        assert_eq!(
            joined(r#""{a + b}""#),
            "STRING({IDENT(a) PLUS IDENT(b)}) NEWLINE EOF"
        );
        assert_eq!(
            joined(r#""{name ?? "guest"}""#),
            r#"STRING({IDENT(name) QUESTION_QUESTION STRING("guest")}) NEWLINE EOF"#
        );
        assert_eq!(joined(r#""{{x}}""#), r#"STRING("{x}") NEWLINE EOF"#);
    }

    #[test]
    fn interpolation_spans_point_into_the_file() {
        let result = lex(r#""ab{x}""#);
        let TokenKind::Str(parts) = &result.tokens[0].kind else {
            panic!("expected a string")
        };
        let StrPart::Interp(inner) = &parts[1] else {
            panic!("expected an interpolation")
        };
        assert_eq!(inner[0].span, Span::new(4, 5));
    }

    #[test]
    fn comments_are_skipped() {
        assert_eq!(
            joined("a // note\n/* x /* nested */ y */ b"),
            "IDENT(a) NEWLINE IDENT(b) NEWLINE EOF"
        );
    }

    #[test]
    fn errors_are_reported_and_lexing_continues() {
        let result = lex("let s = \"abc\nlet n = 10px\n");
        let codes: Vec<_> = result.diagnostics.iter().map(|d| d.code).collect();
        assert_eq!(codes, ["E0101", "E0103"]);
        assert_eq!(result.tokens.last().unwrap().kind, TokenKind::Eof);
    }
}
