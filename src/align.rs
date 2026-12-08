//! Alignment for `harpia fmt`, a second pass over text the formatter has already written.
//!
//! On consecutive lines that have the same thing in the same place, the formatter pads the text before it so that
//! the things line up, as `gofmt` does:
//!
//! - the `=>` of the arms of a `match`;
//! - the `=` of `let`, `var` and `const`, of an assignment and of `if let` / `while let`;
//! - a comment after code.
//!
//! A group is made of lines at the same indentation, one after the other: a blank line, a comment on its own, a line
//! without that thing or inside brackets that stay open ends it. A line that would need more than 24 columns of
//! padding starts a group of its own, so one long name does not stretch a whole block.
//!
//! Only spaces are added, and only before the aligned token, so the tokens of the file do not change; the formatter
//! checks that anyway before it writes anything.

use crate::lexer;
use crate::token::{Keyword, Punct, Token, TokenKind};

/// The most columns of padding that one group may hold between its shortest and its longest line.
const MAX_SPREAD: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Equals,
    Arrow,
    Comment,
}

struct Line {
    start: usize,
    end: usize,
    indent: usize,
    /// What the line can be aligned by, and where it is (a byte offset in the text).
    anchor: Option<(Kind, usize)>,
}

enum Open {
    Paren,
    Brace { is_match: bool },
}

/// Aligns the `=>`, the `=` and the trailing comments of formatted text.
pub fn align(text: &str) -> String {
    let text = apply(text, false);
    apply(&text, true)
}

fn apply(text: &str, comments: bool) -> String {
    let tokens = lexer::lex(text).tokens;
    let mut lines = split_lines(text);
    let per_line = tokens_by_line(&lines, &tokens);
    if comments {
        comment_anchors(text, &mut lines, &per_line);
    } else {
        code_anchors(&mut lines, &per_line);
    }

    let width = |line: &Line| match line.anchor {
        Some((_, at)) => text[line.start..at].trim_end().chars().count(),
        None => 0,
    };
    let mut out: Vec<String> = lines
        .iter()
        .map(|l| text[l.start..l.end].to_string())
        .collect();
    let mut i = 0;
    while i < lines.len() {
        let Some((kind, _)) = lines[i].anchor else {
            i += 1;
            continue;
        };
        let (mut min, mut max) = (width(&lines[i]), width(&lines[i]));
        let mut j = i + 1;
        while j < lines.len()
            && lines[j].anchor.map(|a| a.0) == Some(kind)
            && lines[j].indent == lines[i].indent
        {
            let w = width(&lines[j]);
            if max.max(w) - min.min(w) > MAX_SPREAD {
                break;
            }
            min = min.min(w);
            max = max.max(w);
            j += 1;
        }
        if j - i > 1 {
            for k in i..j {
                let line = &lines[k];
                let (_, at) = line.anchor.expect("a line of the group has its anchor");
                let left = text[line.start..at].trim_end();
                let pad = max - left.chars().count();
                out[k] = format!("{left}{} {}", " ".repeat(pad), &text[at..line.end]);
            }
        }
        i = j;
    }
    out.join("\n")
}

fn split_lines(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut start = 0;
    for piece in text.split('\n') {
        let end = start + piece.len();
        let indent = piece.len() - piece.trim_start_matches(' ').len();
        lines.push(Line {
            start,
            end,
            indent,
            anchor: None,
        });
        start = end + 1;
    }
    lines
}

/// The tokens that start on each line.
fn tokens_by_line<'a>(lines: &[Line], tokens: &'a [Token]) -> Vec<Vec<&'a Token>> {
    let mut per_line: Vec<Vec<&Token>> = vec![Vec::new(); lines.len()];
    for token in tokens {
        if matches!(token.kind, TokenKind::Newline | TokenKind::Eof) {
            continue;
        }
        let line = lines
            .partition_point(|l| l.start <= token.span.start)
            .saturating_sub(1);
        per_line[line].push(token);
    }
    per_line
}

fn is_assign(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Punct(
            Punct::Assign
                | Punct::PlusEq
                | Punct::MinusEq
                | Punct::StarEq
                | Punct::SlashEq
                | Punct::PercentEq
        )
    )
}

/// Whether a line starts like a declaration or an assignment (`let`, `var`, `const`, `if let`, `name = ...`), as
/// opposed to `fn f() = ...`, a call or a condition.
fn starts_like_assignment(tokens: &[&Token]) -> bool {
    let kind = |i: usize| tokens.get(i).map(|t| &t.kind);
    match kind(0) {
        Some(TokenKind::Keyword(Keyword::Let | Keyword::Var | Keyword::Const)) => true,
        Some(TokenKind::Keyword(Keyword::Pub)) => {
            matches!(kind(1), Some(TokenKind::Keyword(Keyword::Const)))
        }
        Some(TokenKind::Keyword(Keyword::If | Keyword::While)) => {
            matches!(kind(1), Some(TokenKind::Keyword(Keyword::Let)))
        }
        Some(TokenKind::Ident(_) | TokenKind::Keyword(Keyword::SelfValue)) => true,
        _ => false,
    }
}

/// The `=>` of `match` arms and the `=` of declarations and assignments.
fn code_anchors(lines: &mut [Line], per_line: &[Vec<&Token>]) {
    let mut stack: Vec<Open> = Vec::new();
    for (line, tokens) in lines.iter_mut().zip(per_line) {
        let base = stack.len();
        let inside_parens = matches!(stack.last(), Some(Open::Paren));
        let in_match = matches!(stack.last(), Some(Open::Brace { is_match: true }));
        let can_assign = starts_like_assignment(tokens);
        let mut seen_match = false;
        for token in tokens {
            if line.anchor.is_none() && !inside_parens && stack.len() == base {
                if in_match && token.kind == TokenKind::Punct(Punct::FatArrow) {
                    line.anchor = Some((Kind::Arrow, token.span.start));
                } else if !in_match && can_assign && is_assign(token) {
                    line.anchor = Some((Kind::Equals, token.span.start));
                }
            }
            match token.kind {
                TokenKind::Keyword(Keyword::Match) => seen_match = true,
                TokenKind::Punct(Punct::LParen | Punct::LBracket) => stack.push(Open::Paren),
                TokenKind::Punct(Punct::LBrace) => stack.push(Open::Brace {
                    is_match: seen_match,
                }),
                TokenKind::Punct(Punct::RParen | Punct::RBracket | Punct::RBrace) => {
                    stack.pop();
                }
                _ => {}
            }
        }
    }
}

/// A `//` comment after code on the same line.
fn comment_anchors(text: &str, lines: &mut [Line], per_line: &[Vec<&Token>]) {
    for (line, tokens) in lines.iter_mut().zip(per_line) {
        let Some(last) = tokens.last() else {
            continue;
        };
        if last.span.end > line.end {
            continue;
        }
        let rest = &text[last.span.end..line.end];
        let comment = rest.trim_start();
        if comment.starts_with("//") {
            line.anchor = Some((Kind::Comment, last.span.end + rest.len() - comment.len()));
        }
    }
}
