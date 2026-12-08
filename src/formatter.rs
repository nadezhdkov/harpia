//! The formatter behind `harpia fmt`.
//!
//! It works on tokens, not on the syntax tree: the tree forgets comments, parentheses, escapes and number
//! separators, and a formatter must not. Every token is written back as it appears in the source. What the
//! formatter decides is what is *between* tokens:
//!
//! - indentation: 4 spaces for each open `{`, `(` or `[` that ends its line, plus one more level for a line that
//!   continues a statement (a method chain, or a line after an operator);
//! - spacing: one space around binary operators, after `,` and `:`, none inside brackets or before a call;
//! - blank lines: at most one in a row, none after an opening bracket or before a closing one;
//! - comments: kept where they are, a trailing comment after one space, a comment alone on its line at the
//!   indentation of the code that follows.
//!
//! Afterwards `align` pads consecutive lines so that their `=>`, `=` and trailing comments line up.
//!
//! The author's line breaks stay. The formatter never joins lines and never splits one: wrapping at 100 columns
//! is not done yet (see the roadmap).
//!
//! Before it returns, the formatter lexes its own output and compares the tokens with the input's. If they
//! differ it reports an internal error instead of text, so a bug here can never change a program.

use crate::diagnostic::Diagnostic;
use crate::lexer;
use crate::parser;
use crate::token::{Keyword, Punct, Token, TokenKind};

const INDENT: &str = "    ";

#[derive(Debug)]
pub enum FormatError {
    /// The file has syntax errors; only a file that parses is formatted.
    Invalid(Vec<Diagnostic>),
    /// A bug in the formatter: its output would not mean the same program.
    Internal(String),
}

/// Formats a whole file. The result ends with one line break, or is empty for a file with nothing in it.
pub fn format(src: &str) -> Result<String, FormatError> {
    let lexed = lexer::lex(src);
    // The parser's diagnostics include the lexer's.
    let diagnostics = parser::parse(src).diagnostics;
    if !diagnostics.is_empty() {
        return Err(FormatError::Invalid(diagnostics));
    }

    let output = crate::align::align(&Formatter::new(src, &lexed.tokens).run());

    if shape(&lexer::lex(&output).tokens) != shape(&lexed.tokens) {
        return Err(FormatError::Internal(
            "the formatted text does not have the same tokens as the source".to_string(),
        ));
    }
    Ok(output)
}

/// The tokens without their positions, to compare two texts.
fn shape(tokens: &[Token]) -> Vec<String> {
    tokens.iter().map(|t| t.kind.to_string()).collect()
}

/// What the token before the cursor does to the spacing of the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Ends an operand: a name, a literal, `)`, `]`, `}`, a postfix `?`.
    Operand,
    /// A binary operator: spaces on both sides.
    Infix,
    /// `**`, `..`, `..=`: written with or without spaces, as the author did.
    Loose,
    /// A prefix operator, `@`, `.` or `?.`: nothing after it.
    Glue,
    /// `(` or `[`.
    Open,
    /// `{`.
    OpenBrace,
    /// `,`, `;` and `:`.
    Separator,
    /// A keyword that is not a value.
    Word,
}

#[derive(Clone, Copy)]
struct Prev<'a> {
    token: &'a Token,
    role: Role,
}

struct Group {
    /// The bracket ends its line, so what is inside is indented one level.
    indents: bool,
    is_bracket: bool,
    is_paren_or_bracket: bool,
    /// A `{` that holds statements, as opposed to a map literal.
    is_block: bool,
}

struct Item<'a> {
    token: &'a Token,
    /// The lexer put a statement terminator right before it.
    after_terminator: bool,
}

struct Formatter<'a> {
    src: &'a str,
    items: Vec<Item<'a>>,
    text: String,
    line_empty: bool,
    after_opener: bool,
    prev: Option<Prev<'a>>,
    groups: Vec<Group>,
    /// Whether the last `}` closed a block.
    closed_block: bool,
}

impl<'a> Formatter<'a> {
    fn new(src: &'a str, tokens: &'a [Token]) -> Self {
        let mut items = Vec::new();
        let mut after_terminator = false;
        for token in tokens {
            match token.kind {
                TokenKind::Newline => after_terminator = true,
                TokenKind::Eof => {}
                _ => {
                    items.push(Item {
                        token,
                        after_terminator,
                    });
                    after_terminator = false;
                }
            }
        }
        Self {
            src,
            items,
            text: String::new(),
            line_empty: true,
            after_opener: false,
            prev: None,
            groups: Vec::new(),
            closed_block: false,
        }
    }

    fn run(mut self) -> String {
        let mut prev_end = 0;
        let mut i = 0;
        while i < self.items.len() {
            let token = self.items[i].token;
            let gap = &self.src[prev_end..token.span.start];
            self.token(i, gap);
            prev_end = token.span.end;
            i += 1;
            // The path of an import (`./api`, `../shared/util`, `github.com/ana/json`) is written as it is.
            if token.kind == TokenKind::Keyword(Keyword::Import) {
                let first = i;
                while i < self.items.len() && !self.items[i].after_terminator {
                    i += 1;
                }
                if i > first {
                    prev_end = self.raw(first, i);
                }
            }
        }
        let tail = &self.src[prev_end..];
        self.comments(tail, None);

        let trimmed = self.text.trim_end_matches('\n').len();
        self.text.truncate(trimmed);
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        self.text
    }

    // -- writing ----------------------------------------------------------------------------

    fn break_line(&mut self) {
        if !self.line_empty {
            self.text.push('\n');
            self.line_empty = true;
        }
    }

    fn blank_line(&mut self) {
        self.break_line();
        if !self.text.is_empty() && !self.text.ends_with("\n\n") {
            self.text.push('\n');
        }
    }

    fn write_indent(&mut self, levels: usize) {
        for _ in 0..levels {
            self.text.push_str(INDENT);
        }
        self.line_empty = false;
    }

    fn level(&self) -> usize {
        self.groups.iter().filter(|g| g.indents).count()
    }

    /// Writes the tokens `first..last` as the source has them, after one space; returns where they end.
    fn raw(&mut self, first: usize, last: usize) -> usize {
        let start = self.items[first].token.span.start;
        let end = self.items[last - 1].token.span.end;
        self.text.push(' ');
        self.text.push_str(&self.src[start..end]);
        self.line_empty = false;
        self.after_opener = false;
        self.prev = Some(Prev {
            token: self.items[last - 1].token,
            role: Role::Operand,
        });
        end
    }

    // -- comments ---------------------------------------------------------------------------

    /// Writes the comments in `gap`, and returns how many line breaks come after the last one (or after the
    /// start of the gap, with no comment).
    ///
    /// `next` is the token that follows the gap; the indentation of a comment on its own line comes from it.
    fn comments(&mut self, gap: &str, next: Option<usize>) -> usize {
        let mut newlines = 0;
        let mut at = 0;
        while at < gap.len() {
            let rest = &gap[at..];
            if rest.starts_with('\n') {
                newlines += 1;
                at += 1;
            } else if rest.starts_with("//") {
                let end = rest.find('\n').unwrap_or(rest.len());
                self.comment(rest[..end].trim_end(), newlines, next);
                newlines = 0;
                at += end;
            } else if rest.starts_with("/*") {
                let end = block_comment_end(rest);
                self.comment(&rest[..end], newlines, next);
                newlines = 0;
                at += end;
            } else {
                at += rest.chars().next().map_or(1, char::len_utf8);
            }
        }
        newlines
    }

    fn comment(&mut self, text: &str, newlines: usize, next: Option<usize>) {
        if newlines == 0 && !self.line_empty {
            self.text.push(' ');
        } else {
            self.break_line();
            if newlines >= 2 && !self.after_opener && !self.text.is_empty() {
                self.blank_line();
            }
            let levels = self.comment_levels(next);
            self.write_indent(levels);
        }
        self.text.push_str(text);
        self.line_empty = false;
        self.after_opener = false;
    }

    /// A comment on its own line sits at the indentation of the line it comes before.
    fn comment_levels(&self, next: Option<usize>) -> usize {
        let Some(next) = next else { return 0 };
        let token = self.items[next].token;
        if is_closer(token) {
            self.level()
        } else {
            self.level() + usize::from(self.continues(next))
        }
    }

    // -- tokens -----------------------------------------------------------------------------

    /// True when the line of item `i` continues the statement of the line before it.
    fn continues(&self, i: usize) -> bool {
        if self.items[i].after_terminator {
            return false;
        }
        let Some(prev) = self.prev else { return false };
        if matches!(
            prev.token.kind,
            TokenKind::Punct(Punct::LBrace | Punct::LParen | Punct::LBracket | Punct::Comma)
        ) {
            return false;
        }
        !matches!(self.groups.last(), Some(g) if g.indents && g.is_paren_or_bracket)
    }

    fn token(&mut self, i: usize, gap: &str) {
        let token = self.items[i].token;
        let closer = is_closer(token);

        let newlines = self.comments(gap, Some(i));
        if newlines >= 1 {
            self.break_line();
            if newlines >= 2 && !self.after_opener && !closer && !self.text.is_empty() {
                self.blank_line();
            }
        }

        if closer {
            self.closed_block = self.groups.pop().is_some_and(|g| g.is_block);
        }
        let role = self.role_of(i);

        if self.line_empty {
            let extra = !closer && self.continues(i);
            self.write_indent(self.level() + usize::from(extra));
        } else {
            let adjacent = gap.is_empty();
            let commented = gap.contains("/*");
            if commented || self.space_between(i, role, adjacent) {
                self.text.push(' ');
            }
        }
        self.text
            .push_str(&self.src[token.span.start..token.span.end]);
        self.line_empty = false;

        if is_opener(token) {
            let end = token.span.end;
            let next_start = self
                .items
                .get(i + 1)
                .map_or(self.src.len(), |n| n.token.span.start);
            self.groups.push(Group {
                indents: self.src[end..next_start].contains('\n'),
                is_bracket: matches!(token.kind, TokenKind::Punct(Punct::LBracket)),
                is_paren_or_bracket: !matches!(token.kind, TokenKind::Punct(Punct::LBrace)),
                is_block: self.opens_block(token),
            });
        }
        self.after_opener = is_opener(token);
        self.prev = Some(Prev { token, role });
    }

    /// Whether the `{` token (not yet recorded as `prev`) starts a block of statements rather than a map
    /// literal: a map is written where a value is expected, after `=`, `(`, `,`, `:`, `return` and the like.
    fn opens_block(&self, token: &Token) -> bool {
        if token.kind != TokenKind::Punct(Punct::LBrace) {
            return false;
        }
        let Some(prev) = self.prev else { return true };
        match prev.token.kind {
            TokenKind::Punct(Punct::FatArrow | Punct::Arrow) => true,
            TokenKind::Keyword(Keyword::Return | Keyword::Break) => false,
            _ => !matches!(
                prev.role,
                Role::Infix
                    | Role::Loose
                    | Role::Separator
                    | Role::Open
                    | Role::OpenBrace
                    | Role::Glue
            ),
        }
    }

    /// What this token is, for the spacing of the one after it.
    fn role_of(&self, i: usize) -> Role {
        let token = self.items[i].token;
        let after_operand = matches!(self.prev, Some(p) if p.role == Role::Operand);
        match &token.kind {
            TokenKind::Ident(_)
            | TokenKind::Int(_)
            | TokenKind::Float(_)
            | TokenKind::Duration(_)
            | TokenKind::Str(_)
            | TokenKind::Char(_) => Role::Operand,
            TokenKind::Keyword(k) => match k {
                Keyword::True | Keyword::False | Keyword::NoneValue | Keyword::SelfValue => {
                    Role::Operand
                }
                Keyword::And | Keyword::Or | Keyword::In | Keyword::Is => Role::Infix,
                _ => Role::Word,
            },
            TokenKind::Punct(p) => match p {
                Punct::RParen | Punct::RBrace => Role::Operand,
                // `[]` is the start of a type (`[]int`, `[]?int`), not an operand.
                Punct::RBracket => match self.prev {
                    Some(prev) if prev.token.kind == TokenKind::Punct(Punct::LBracket) => {
                        Role::Glue
                    }
                    _ => Role::Operand,
                },
                Punct::LParen | Punct::LBracket => Role::Open,
                Punct::LBrace => Role::OpenBrace,
                Punct::Comma | Punct::Semicolon | Punct::Colon => Role::Separator,
                Punct::Dot | Punct::QuestionDot | Punct::At | Punct::Tilde | Punct::Bang => {
                    Role::Glue
                }
                Punct::Question if after_operand => Role::Operand,
                Punct::Question => Role::Glue,
                Punct::Minus | Punct::Star | Punct::Amp => {
                    if after_operand {
                        Role::Infix
                    } else {
                        Role::Glue
                    }
                }
                Punct::StarStar | Punct::DotDot | Punct::DotDotEq => Role::Loose,
                _ => Role::Infix,
            },
            TokenKind::Newline | TokenKind::Eof => Role::Word,
        }
    }

    /// Whether there is a space between the previous token and item `i`, which has role `role` and was
    /// `adjacent` to it in the source.
    fn space_between(&self, i: usize, role: Role, adjacent: bool) -> bool {
        let token = self.items[i].token;
        let Some(prev) = self.prev else { return false };
        let punct = match token.kind {
            TokenKind::Punct(p) => Some(p),
            _ => None,
        };
        let prev_punct = match prev.token.kind {
            TokenKind::Punct(p) => Some(p),
            _ => None,
        };

        // A closing bracket or a separator hugs what comes before.
        if matches!(
            punct,
            Some(
                Punct::Comma
                    | Punct::Semicolon
                    | Punct::Colon
                    | Punct::RParen
                    | Punct::RBracket
                    | Punct::Dot
                    | Punct::QuestionDot
            )
        ) {
            return false;
        }
        // A postfix `?`.
        if role == Role::Operand && punct == Some(Punct::Question) {
            return false;
        }

        // Inside braces: `{}` is empty, `{ x }` and `{x}` stay as written.
        let in_block = matches!(self.groups.last(), Some(g) if g.is_block);
        if prev.role == Role::OpenBrace {
            return punct != Some(Punct::RBrace) && (in_block || !adjacent);
        }
        if punct == Some(Punct::RBrace) {
            return self.closed_block || !adjacent;
        }

        match prev.role {
            Role::Open | Role::Glue => return false,
            Role::Infix => return true,
            Role::Loose => return !adjacent,
            _ => {}
        }
        if role == Role::Infix {
            return true;
        }
        if role == Role::Loose {
            return !adjacent;
        }

        // `x: int`, but `xs[1:2]`.
        if prev_punct == Some(Punct::Colon) {
            return !matches!(self.groups.last(), Some(g) if g.is_bracket);
        }
        if prev.role == Role::Separator {
            return true;
        }

        match punct {
            Some(Punct::LBrace) => return true,
            Some(Punct::LParen) => {
                return match prev.token.kind {
                    TokenKind::Keyword(Keyword::Fn | Keyword::Init | Keyword::Deinit) => false,
                    TokenKind::Keyword(_) => prev.role == Role::Word,
                    _ => prev.role != Role::Operand,
                };
            }
            Some(Punct::LBracket) => return prev.role == Role::Word,
            _ => {}
        }

        // `[3]int`: an array type keeps its spacing.
        if prev_punct == Some(Punct::RBracket) && matches!(token.kind, TokenKind::Ident(_)) {
            return !adjacent;
        }
        true
    }
}

fn is_opener(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Punct(Punct::LParen | Punct::LBracket | Punct::LBrace)
    )
}

fn is_closer(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Punct(Punct::RParen | Punct::RBracket | Punct::RBrace)
    )
}

/// Where the `/* ... */` that `text` starts with ends. Block comments nest.
fn block_comment_end(text: &str) -> usize {
    let mut depth = 0;
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if rest.starts_with("/*") {
            depth += 1;
            at += 2;
        } else if rest.starts_with("*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                break;
            }
        } else {
            at += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(src: &str) -> String {
        match format(src) {
            Ok(text) => text,
            Err(FormatError::Invalid(d)) => panic!("invalid source: {d:?}"),
            Err(FormatError::Internal(m)) => panic!("internal error: {m}"),
        }
    }

    #[test]
    fn spacing_around_operators_and_commas() {
        let body = |code: &str| format!("fn main() {{\n{code}\n}}\n");
        let want = |code: &str| format!("fn main() {{\n    {code}\n}}\n");
        assert_eq!(fmt(&body("let x=1+2*3")), want("let x = 1 + 2 * 3"));
        assert_eq!(fmt(&body("print( add(1,2) )")), want("print(add(1, 2))"));
        assert_eq!(fmt(&body("let x = -a + -(b)")), want("let x = -a + -(b)"));
        assert_eq!(fmt(&body("let a = x [1: 3]")), want("let a = x[1:3]"));
    }

    #[test]
    fn indentation_follows_braces() {
        let src = "fn main() {\nif true {\nprint(1)\n}\n}\n";
        assert_eq!(
            fmt(src),
            "fn main() {\n    if true {\n        print(1)\n    }\n}\n"
        );
    }

    #[test]
    fn method_chains_are_indented_once() {
        let src = "fn main() {\nlet t = xs\n.map(f)\n.sum()\nprint(t)\n}\n";
        assert_eq!(
            fmt(src),
            "fn main() {\n    let t = xs\n        .map(f)\n        .sum()\n    print(t)\n}\n"
        );
    }

    #[test]
    fn blank_lines_collapse_and_vanish_inside_brackets() {
        let src = "\n\nfn a() {\n\n\nprint(1)\n\n}\n\n\n\nfn b() {}\n\n";
        assert_eq!(fmt(src), "fn a() {\n    print(1)\n}\n\nfn b() {}\n");
    }

    #[test]
    fn comments_are_kept() {
        let src = "// top\nfn main() { // trailing\n// alone\nprint(1)   // after\n/* block */\n}\n// end\n";
        assert_eq!(
            fmt(src),
            "// top\nfn main() { // trailing\n    // alone\n    print(1) // after\n    /* block */\n}\n// end\n"
        );
    }

    #[test]
    fn comment_before_a_closing_brace_stays_inside() {
        assert_eq!(
            fmt("fn f() {\nprint(1)\n// last\n}\n"),
            "fn f() {\n    print(1)\n    // last\n}\n"
        );
    }

    #[test]
    fn a_file_of_comments_only() {
        assert_eq!(fmt("\n\n// a\n\n\n// b\n"), "// a\n\n// b\n");
        assert_eq!(fmt(""), "");
        assert_eq!(fmt("\n\n"), "");
    }

    #[test]
    fn strings_and_numbers_are_written_as_they_were() {
        let src = "fn f() {\n    let s = \"a   {x:.2}  \\n\"\n    let n = 1_000\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn types_and_postfix_operators() {
        let src = "fn f(a : ?int, b:[]string) -> !int {\nlet x = g()?\nreturn x\n}\n";
        assert_eq!(
            fmt(src),
            "fn f(a: ?int, b: []string) -> !int {\n    let x = g()?\n    return x\n}\n"
        );
    }

    #[test]
    fn ranges_keep_the_authors_spacing() {
        assert_eq!(
            fmt("fn f() {\nlet r = 0..10\n}\n"),
            "fn f() {\n    let r = 0..10\n}\n"
        );
        assert_eq!(
            fmt("fn f() {\nlet r = 0 .. 10\n}\n"),
            "fn f() {\n    let r = 0 .. 10\n}\n"
        );
    }

    #[test]
    fn import_paths_are_written_as_they_were() {
        let src = "import std.math\nimport ./api\nimport ../shared/util\nimport github.com/ana/json // a package\n\nfn main() {}\n";
        assert_eq!(fmt(src), src);
        assert_eq!(
            fmt("import   ./api   \nfn main(){}\n"),
            "import ./api\nfn main() {}\n"
        );
    }

    #[test]
    fn crlf_becomes_lf() {
        assert_eq!(
            fmt("fn f() {\r\n    print(1)\r\n}\r\n"),
            "fn f() {\n    print(1)\n}\n"
        );
    }

    #[test]
    fn a_file_with_errors_is_not_formatted() {
        assert!(matches!(format("fn main( {"), Err(FormatError::Invalid(_))));
    }

    #[test]
    fn formatting_twice_changes_nothing() {
        let src =
            "fn main() {\nlet t = xs\n.map(f)\n.sum()\n// c\nmatch x {\n1 => 2,\n_ => 3,\n}\n}\n";
        let once = fmt(src);
        assert_eq!(fmt(&once), once);
    }
}
