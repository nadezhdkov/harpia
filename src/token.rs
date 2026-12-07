//! The tokens the lexer produces.

use std::fmt;

use crate::span::Span;

macro_rules! keywords {
    ($($variant:ident => $text:literal),* $(,)?) => {
        /// Reserved words. They can never be used as names.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Keyword {
            $($variant),*
        }

        impl Keyword {
            pub const ALL: &'static [Keyword] = &[$(Keyword::$variant),*];

            pub fn from_word(word: &str) -> Option<Self> {
                match word {
                    $($text => Some(Keyword::$variant),)*
                    _ => None,
                }
            }

            pub fn as_str(self) -> &'static str {
                match self {
                    $(Keyword::$variant => $text),*
                }
            }
        }
    };
}

keywords! {
    And => "and",
    Await => "await",
    Break => "break",
    Class => "class",
    Const => "const",
    Continue => "continue",
    Defer => "defer",
    Deinit => "deinit",
    Else => "else",
    Enum => "enum",
    Extern => "extern",
    False => "false",
    Fn => "fn",
    For => "for",
    If => "if",
    Implements => "implements",
    Import => "import",
    In => "in",
    Init => "init",
    Interface => "interface",
    Is => "is",
    Let => "let",
    Loop => "loop",
    Match => "match",
    Mut => "mut",
    NoneValue => "none",
    Not => "not",
    Or => "or",
    Pub => "pub",
    Return => "return",
    Scope => "scope",
    SelfValue => "self",
    Spawn => "spawn",
    Struct => "struct",
    True => "true",
    Unsafe => "unsafe",
    Var => "var",
    Weak => "weak",
    While => "while",
}

macro_rules! puncts {
    ($($variant:ident => $text:literal, $name:literal;)*) => {
        /// Operators and punctuation.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Punct {
            $($variant),*
        }

        impl Punct {
            pub const ALL: &'static [Punct] = &[$(Punct::$variant),*];

            /// How it is written in source.
            pub fn text(self) -> &'static str {
                match self {
                    $(Punct::$variant => $text),*
                }
            }

            /// The name shown by `harpia inspect --tokens`.
            pub fn name(self) -> &'static str {
                match self {
                    $(Punct::$variant => $name),*
                }
            }
        }
    };
}

puncts! {
    LParen => "(", "LPAREN";
    RParen => ")", "RPAREN";
    LBrace => "{", "LBRACE";
    RBrace => "}", "RBRACE";
    LBracket => "[", "LBRACKET";
    RBracket => "]", "RBRACKET";
    Comma => ",", "COMMA";
    Dot => ".", "DOT";
    DotDot => "..", "DOT_DOT";
    DotDotEq => "..=", "DOT_DOT_EQ";
    Colon => ":", "COLON";
    Semicolon => ";", "SEMICOLON";
    Arrow => "->", "ARROW";
    FatArrow => "=>", "FAT_ARROW";
    At => "@", "AT";
    Plus => "+", "PLUS";
    Minus => "-", "MINUS";
    Star => "*", "STAR";
    StarStar => "**", "STAR_STAR";
    Slash => "/", "SLASH";
    Percent => "%", "PERCENT";
    Assign => "=", "ASSIGN";
    PlusEq => "+=", "PLUS_EQ";
    MinusEq => "-=", "MINUS_EQ";
    StarEq => "*=", "STAR_EQ";
    SlashEq => "/=", "SLASH_EQ";
    PercentEq => "%=", "PERCENT_EQ";
    EqEq => "==", "EQ_EQ";
    BangEq => "!=", "BANG_EQ";
    Lt => "<", "LT";
    LtEq => "<=", "LT_EQ";
    Gt => ">", "GT";
    GtEq => ">=", "GT_EQ";
    Amp => "&", "AMP";
    Pipe => "|", "PIPE";
    Caret => "^", "CARET";
    Tilde => "~", "TILDE";
    Shl => "<<", "SHL";
    Shr => ">>", "SHR";
    Bang => "!", "BANG";
    Question => "?", "QUESTION";
    QuestionDot => "?.", "QUESTION_DOT";
    QuestionQuestion => "??", "QUESTION_QUESTION";
}

/// One piece of a string literal: plain text, or the tokens of a `{expression}`.
#[derive(Debug, Clone, PartialEq)]
pub enum StrPart {
    Lit(String),
    Interp(Vec<Token>),
    /// The format after `:` in `{value:spec}`, as written, and where it is.
    Spec(String, Span),
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Ident(String),
    /// Integer literal as written, without `_` separators (`0xFF`, `1000`).
    Int(String),
    /// Float literal as written, without `_` separators.
    Float(String),
    /// Duration literal such as `250ms` or `5s`.
    Duration(String),
    Str(Vec<StrPart>),
    Char(char),
    Keyword(Keyword),
    Punct(Punct),
    /// End of a statement. See `lexer` for when a line break produces one.
    Newline,
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenKind::Ident(name) => write!(f, "IDENT({name})"),
            TokenKind::Int(text) => write!(f, "INT({text})"),
            TokenKind::Float(text) => write!(f, "FLOAT({text})"),
            TokenKind::Duration(text) => write!(f, "DURATION({text})"),
            TokenKind::Char(c) => write!(f, "CHAR({c:?})"),
            TokenKind::Str(parts) => {
                write!(f, "STRING(")?;
                for (i, part) in parts.iter().enumerate() {
                    if i > 0 {
                        write!(f, " ")?;
                    }
                    match part {
                        StrPart::Lit(text) => write!(f, "{text:?}")?,
                        StrPart::Spec(spec, _) => write!(f, ":{spec}")?,
                        StrPart::Interp(tokens) => {
                            write!(f, "{{")?;
                            for (j, token) in tokens.iter().enumerate() {
                                if j > 0 {
                                    write!(f, " ")?;
                                }
                                write!(f, "{}", token.kind)?;
                            }
                            write!(f, "}}")?;
                        }
                    }
                }
                write!(f, ")")
            }
            TokenKind::Keyword(keyword) => write!(f, "{}", keyword.as_str().to_uppercase()),
            TokenKind::Punct(punct) => write!(f, "{}", punct.name()),
            TokenKind::Newline => write!(f, "NEWLINE"),
            TokenKind::Eof => write!(f, "EOF"),
        }
    }
}
