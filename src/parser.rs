//! The parser: turns tokens into a syntax tree.
//!
//! Declarations and statements use recursive descent; expressions use a Pratt
//! parser driven by the binding powers in [`Parser::infix_op`].
//!
//! # Precedence, loosest first
//!
//! | Level | Operators | Associativity |
//! | --- | --- | --- |
//! | 1 | `or` | left |
//! | 2 | `and` | left |
//! | 3 | `not` (prefix) | |
//! | 4 | `==` `!=` `<` `<=` `>` `>=` `in` `not in` `is` | no chaining |
//! | 5 | `??` | right |
//! | 6 | `..` `..=` | left |
//! | 7 | `\|` | left |
//! | 8 | `^` | left |
//! | 9 | `&` | left |
//! | 10 | `<<` `>>` | left |
//! | 11 | `+` `-` | left |
//! | 12 | `*` `/` `%` | left |
//! | 13 | `-` `~` (prefix), `await`, `spawn` | |
//! | 14 | `**` | right |
//! | 15 | calls, `.field`, `?.field`, `[index]`, postfix `?` | left |
//!
//! # `{` in expressions
//!
//! After `=>` (a match arm or a lambda) and after `spawn` or `defer`, `{` starts
//! a block. Anywhere else an expression starts, `{` starts a map literal.
//!
//! # Error recovery
//!
//! After an error the parser skips to the end of the statement (or of the
//! declaration, at top level) and carries on, so one run reports every error.

use crate::ast::*;
use crate::diagnostic::Diagnostic;
use crate::lexer;
use crate::span::Span;
use crate::token::{Keyword, Punct, StrPart, Token, TokenKind};

pub struct ParseResult {
    pub program: Program,
    /// Lexer and parser errors, in source order.
    pub diagnostics: Vec<Diagnostic>,
}

pub fn parse(src: &str) -> ParseResult {
    parse_range(src, 0, src.len())
}

/// Parses `src[start..end]` as a file; the spans are offsets into all of `src`.
pub fn parse_range(src: &str, start: usize, end: usize) -> ParseResult {
    let lexed = lexer::lex_range(src, start, end);
    let mut parser = Parser::new(src, lexed.tokens);
    let program = parser.program();
    let mut diagnostics = lexed.diagnostics;
    diagnostics.append(&mut parser.diagnostics);
    diagnostics.sort_by_key(|d| d.span.start);
    ParseResult {
        program,
        diagnostics,
    }
}

/// An error was already reported; the caller recovers.
struct Reported;

type PResult<T> = Result<T, Reported>;

struct Parser<'a> {
    src: &'a str,
    /// Always ends with an `Eof` token.
    tokens: Vec<Token>,
    pos: usize,
    diagnostics: Vec<Diagnostic>,
    /// Parsing the `if` guard of a match arm: its `=>` ends the guard, so
    /// `x if n > limit => ...` has no lambda `limit => ...`.
    in_guard: bool,
}

/// How a token reads in an error message.
fn describe(kind: &TokenKind) -> String {
    match kind {
        TokenKind::Ident(name) => format!("`{name}`"),
        TokenKind::Int(text) | TokenKind::Float(text) | TokenKind::Duration(text) => {
            format!("`{text}`")
        }
        TokenKind::Str(_) => "a string".to_string(),
        TokenKind::Char(_) => "a character".to_string(),
        TokenKind::Keyword(keyword) => format!("`{}`", keyword.as_str()),
        TokenKind::Punct(punct) => format!("`{}`", punct.text()),
        TokenKind::Newline => "end of line".to_string(),
        TokenKind::Eof => "end of file".to_string(),
    }
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, tokens: Vec<Token>) -> Self {
        Self {
            src,
            tokens,
            pos: 0,
            diagnostics: Vec::new(),
            in_guard: false,
        }
    }

    // -----------------------------------------------------------------------
    // Token helpers
    // -----------------------------------------------------------------------

    fn peek(&self) -> &TokenKind {
        &self.tokens[self.pos].kind
    }

    fn peek_at(&self, n: usize) -> &TokenKind {
        let index = (self.pos + n).min(self.tokens.len() - 1);
        &self.tokens[index].kind
    }

    fn span(&self) -> Span {
        self.tokens[self.pos].span
    }

    fn start(&self) -> usize {
        self.span().start
    }

    fn prev_end(&self) -> usize {
        match self.pos {
            0 => 0,
            n => self.tokens[n - 1].span.end,
        }
    }

    fn span_from(&self, start: usize) -> Span {
        Span::new(start, self.prev_end().max(start))
    }

    fn bump(&mut self) -> Token {
        let token = self.tokens[self.pos].clone();
        if token.kind != TokenKind::Eof {
            self.pos += 1;
        }
        token
    }

    fn at(&self, punct: Punct) -> bool {
        *self.peek() == TokenKind::Punct(punct)
    }

    fn at_kw(&self, keyword: Keyword) -> bool {
        *self.peek() == TokenKind::Keyword(keyword)
    }

    fn at_eof(&self) -> bool {
        *self.peek() == TokenKind::Eof
    }

    fn eat(&mut self, punct: Punct) -> bool {
        let found = self.at(punct);
        if found {
            self.bump();
        }
        found
    }

    fn eat_kw(&mut self, keyword: Keyword) -> bool {
        let found = self.at_kw(keyword);
        if found {
            self.bump();
        }
        found
    }

    fn skip_newlines(&mut self) {
        while *self.peek() == TokenKind::Newline {
            self.bump();
        }
    }

    /// Skips line breaks and `;` between statements or members.
    fn skip_separators(&mut self) {
        while matches!(
            self.peek(),
            TokenKind::Newline | TokenKind::Punct(Punct::Semicolon)
        ) {
            self.bump();
        }
    }

    fn at_statement_end(&self) -> bool {
        matches!(
            self.peek(),
            TokenKind::Newline
                | TokenKind::Eof
                | TokenKind::Punct(Punct::Semicolon)
                | TokenKind::Punct(Punct::RBrace)
        )
    }

    // -----------------------------------------------------------------------
    // Errors
    // -----------------------------------------------------------------------

    fn error(&mut self, diagnostic: Diagnostic) -> Reported {
        self.diagnostics.push(diagnostic);
        Reported
    }

    /// Where to point at the current token: the end of the previous token for
    /// end of file, so the caret lands on the last line of code.
    fn error_span(&self) -> Span {
        if self.at_eof() {
            let end = self.prev_end();
            Span::new(end, end)
        } else {
            self.span()
        }
    }

    fn expected(&mut self, what: &str) -> Diagnostic {
        Diagnostic::error(
            "E0110",
            format!("expected {what}, found {}", describe(self.peek())),
            self.error_span(),
        )
    }

    fn error_expected(&mut self, what: &str) -> Reported {
        let diagnostic = self.expected(what);
        self.error(diagnostic)
    }

    fn expect(&mut self, punct: Punct) -> PResult<Span> {
        if self.at(punct) {
            Ok(self.bump().span)
        } else {
            Err(self.error_expected(&format!("`{}`", punct.text())))
        }
    }

    fn expect_with_help(&mut self, punct: Punct, help: &str) -> PResult<Span> {
        if self.at(punct) {
            Ok(self.bump().span)
        } else {
            let diagnostic = self
                .expected(&format!("`{}`", punct.text()))
                .with_help(help);
            Err(self.error(diagnostic))
        }
    }

    fn expect_kw(&mut self, keyword: Keyword) -> PResult<Span> {
        if self.at_kw(keyword) {
            Ok(self.bump().span)
        } else {
            Err(self.error_expected(&format!("`{}`", keyword.as_str())))
        }
    }

    fn ident(&mut self, what: &str) -> PResult<Ident> {
        match self.peek().clone() {
            TokenKind::Ident(name) => {
                let span = self.bump().span;
                Ok(Ident { name, span })
            }
            TokenKind::Keyword(keyword) => {
                let word = keyword.as_str();
                let diagnostic = Diagnostic::error(
                    "E0110",
                    format!("expected {what}, found keyword `{word}`"),
                    self.span(),
                )
                .with_help(format!("`{word}` is a reserved word; choose another name"));
                Err(self.error(diagnostic))
            }
            _ => Err(self.error_expected(what)),
        }
    }

    /// Ends a statement: a line break, `;`, or the `}` that closes the block.
    fn end_statement(&mut self) -> PResult<()> {
        match self.peek() {
            TokenKind::Newline | TokenKind::Punct(Punct::Semicolon) => {
                self.bump();
                Ok(())
            }
            TokenKind::Punct(Punct::RBrace) | TokenKind::Eof => Ok(()),
            _ => {
                let diagnostic = Diagnostic::error(
                    "E0115",
                    format!("expected end of statement, found {}", describe(self.peek())),
                    self.span(),
                )
                .with_help("put each statement on its own line, or separate them with `;`");
                Err(self.error(diagnostic))
            }
        }
    }

    /// Skips to the end of the current statement, leaving a closing `}` in place.
    fn sync_statement(&mut self) {
        let mut depth = 0usize;
        loop {
            match self.peek() {
                TokenKind::Eof => return,
                TokenKind::Newline | TokenKind::Punct(Punct::Semicolon) if depth == 0 => {
                    self.bump();
                    return;
                }
                TokenKind::Punct(Punct::RBrace) if depth == 0 => return,
                TokenKind::Punct(Punct::LParen | Punct::LBracket | Punct::LBrace) => depth += 1,
                TokenKind::Punct(Punct::RParen | Punct::RBracket | Punct::RBrace) => {
                    depth = depth.saturating_sub(1)
                }
                _ => {}
            }
            self.bump();
        }
    }

    fn at_item_start(&self) -> bool {
        matches!(
            self.peek(),
            TokenKind::Keyword(
                Keyword::Fn
                    | Keyword::Struct
                    | Keyword::Class
                    | Keyword::Enum
                    | Keyword::Interface
                    | Keyword::Import
                    | Keyword::Extern
                    | Keyword::Const
                    | Keyword::Pub
            ) | TokenKind::Punct(Punct::At)
        )
    }

    /// Skips to the next line that starts a declaration.
    fn sync_item(&mut self) {
        let mut depth = 0usize;
        loop {
            match self.peek() {
                TokenKind::Eof => return,
                TokenKind::Newline if depth == 0 => {
                    self.bump();
                    if self.at_item_start() {
                        return;
                    }
                    continue;
                }
                TokenKind::Punct(Punct::LParen | Punct::LBracket | Punct::LBrace) => depth += 1,
                TokenKind::Punct(Punct::RParen | Punct::RBracket | Punct::RBrace) => {
                    depth = depth.saturating_sub(1)
                }
                _ => {}
            }
            self.bump();
        }
    }

    // -----------------------------------------------------------------------
    // Declarations
    // -----------------------------------------------------------------------

    fn program(&mut self) -> Program {
        let mut items = Vec::new();
        loop {
            self.skip_separators();
            if self.at_eof() {
                break;
            }
            let before = self.pos;
            match self.item() {
                Ok(item) => {
                    items.push(item);
                    if self.end_statement().is_err() {
                        self.sync_item();
                    }
                }
                Err(Reported) => self.sync_item(),
            }
            if self.pos == before {
                self.bump();
            }
        }
        Program { items }
    }

    fn item(&mut self) -> PResult<Item> {
        let start = self.start();
        let attrs = self.attributes()?;
        let is_pub = self.eat_kw(Keyword::Pub);
        let kind = match self.peek() {
            TokenKind::Keyword(Keyword::Fn) => ItemKind::Fn(self.fn_decl(false, true)?),
            TokenKind::Keyword(Keyword::Struct) => {
                self.bump();
                ItemKind::Struct(self.type_decl()?)
            }
            TokenKind::Keyword(Keyword::Class) => {
                self.bump();
                ItemKind::Class(self.type_decl()?)
            }
            TokenKind::Keyword(Keyword::Enum) => ItemKind::Enum(self.enum_decl()?),
            TokenKind::Keyword(Keyword::Interface) => ItemKind::Interface(self.interface_decl()?),
            TokenKind::Keyword(Keyword::Import) => ItemKind::Import(self.import()?),
            TokenKind::Keyword(Keyword::Extern) => self.extern_fn()?,
            TokenKind::Keyword(Keyword::Const) => ItemKind::Const(self.let_decl()?),
            TokenKind::Keyword(Keyword::Let | Keyword::Var) => {
                let diagnostic = Diagnostic::error(
                    "E0114",
                    "variables cannot be declared at the top level",
                    self.span(),
                )
                .with_help("use `const` for a value known at compile time, or declare it inside a function");
                return Err(self.error(diagnostic));
            }
            _ => {
                let diagnostic = Diagnostic::error(
                    "E0114",
                    format!("expected a declaration, found {}", describe(self.peek())),
                    self.error_span(),
                )
                .with_help(
                    "code runs inside functions; the top level holds fn, struct, class, enum, \
                     interface, import and const",
                );
                return Err(self.error(diagnostic));
            }
        };
        Ok(Item {
            attrs,
            is_pub,
            kind,
            span: self.span_from(start),
        })
    }

    fn attributes(&mut self) -> PResult<Vec<Attribute>> {
        let mut attrs = Vec::new();
        while self.at(Punct::At) {
            let start = self.start();
            self.bump();
            let name = self.ident("an attribute name")?;
            let args = if self.at(Punct::LParen) {
                self.call_args()?
            } else {
                Vec::new()
            };
            attrs.push(Attribute {
                name,
                args,
                span: self.span_from(start),
            });
            self.skip_newlines();
        }
        Ok(attrs)
    }

    fn import(&mut self) -> PResult<Import> {
        let start = self.start();
        self.bump();
        let first = self.pos;
        while !self.at_statement_end() {
            self.bump();
        }
        if self.pos == first {
            let diagnostic = self
                .expected("a module path")
                .with_help("for example `import std.io` or `import github.com/ana/json`");
            return Err(self.error(diagnostic));
        }
        let path_span = Span::new(self.tokens[first].span.start, self.prev_end());
        let path = self.src[path_span.start..path_span.end].to_string();
        Ok(Import {
            path,
            span: self.span_from(start),
        })
    }

    fn extern_fn(&mut self) -> PResult<ItemKind> {
        self.bump();
        let abi = match self.peek().clone() {
            TokenKind::Str(parts) => match parts.as_slice() {
                [StrPart::Lit(text)] => {
                    self.bump();
                    text.clone()
                }
                _ => return Err(self.error_expected("a plain ABI string such as \"c\"")),
            },
            _ => return Err(self.error_expected("an ABI string such as \"c\"")),
        };
        if self.at_kw(Keyword::Struct) {
            // `extern "c" struct Name { x: c_int }`: the layout of a struct C defines.
            if abi != "c" {
                let diagnostic = Diagnostic::error(
                    "E0311",
                    format!("the ABI \"{abi}\" is not supported"),
                    self.span(),
                )
                .with_help("write `extern \"c\" struct ...`: C is the only ABI");
                return Err(self.error(diagnostic));
            }
            self.bump();
            let mut decl = self.type_decl()?;
            decl.is_extern = true;
            return Ok(ItemKind::Struct(decl));
        }
        let decl = self.fn_decl(false, false)?;
        Ok(ItemKind::ExternFn { abi, decl })
    }

    fn fn_decl(&mut self, is_mut: bool, body_required: bool) -> PResult<FnDecl> {
        let start = self.start();
        self.expect_kw(Keyword::Fn)?;
        let name = self.ident("a function name")?;
        let generics = self.generic_params()?;
        let params = self.params()?;
        let ret = if self.eat(Punct::Arrow) {
            Some(self.ty()?)
        } else {
            None
        };
        let body = if self.at(Punct::LBrace) {
            Some(FnBody::Block(self.block()?))
        } else if self.eat(Punct::Assign) {
            Some(FnBody::Expr(self.expr()?))
        } else if body_required {
            let diagnostic = self
                .expected("`{` or `=` to start the function body")
                .with_help("write `{ ... }`, or `= expression` for a one-line body");
            return Err(self.error(diagnostic));
        } else {
            None
        };
        Ok(FnDecl {
            name,
            is_mut,
            generics,
            params,
            ret,
            body,
            span: self.span_from(start),
        })
    }

    fn generic_params(&mut self) -> PResult<Vec<GenericParam>> {
        let mut generics = Vec::new();
        if !self.eat(Punct::LBracket) {
            return Ok(generics);
        }
        while !self.at(Punct::RBracket) {
            let name = self.ident("a type parameter name")?;
            let bound = if self.eat(Punct::Colon) {
                Some(self.ty()?)
            } else {
                None
            };
            generics.push(GenericParam { name, bound });
            if !self.eat(Punct::Comma) {
                break;
            }
        }
        self.expect(Punct::RBracket)?;
        Ok(generics)
    }

    fn params(&mut self) -> PResult<Vec<Param>> {
        self.expect(Punct::LParen)?;
        let mut params = Vec::new();
        while !self.at(Punct::RParen) {
            let name = self.ident("a parameter name")?;
            self.expect_with_help(Punct::Colon, "parameters need a type: `name: Type`")?;
            let ty = self.ty()?;
            let default = if self.eat(Punct::Assign) {
                Some(self.expr()?)
            } else {
                None
            };
            params.push(Param { name, ty, default });
            if !self.eat(Punct::Comma) {
                break;
            }
        }
        self.expect(Punct::RParen)?;
        Ok(params)
    }

    /// After `struct` or `class`.
    fn type_decl(&mut self) -> PResult<TypeDecl> {
        let name = self.ident("a type name")?;
        let generics = self.generic_params()?;
        let mut implements = Vec::new();
        if self.eat_kw(Keyword::Implements) {
            loop {
                implements.push(self.ty()?);
                if !self.eat(Punct::Comma) {
                    break;
                }
            }
        }
        self.expect(Punct::LBrace)?;
        let mut members = Vec::new();
        loop {
            self.skip_separators();
            if self.eat(Punct::RBrace) {
                break;
            }
            if self.at_eof() {
                return Err(self.error_expected("`}`"));
            }
            match self.member() {
                Ok(member) => {
                    members.push(member);
                    if self.end_statement().is_err() {
                        self.sync_statement();
                    }
                }
                Err(Reported) => self.sync_statement(),
            }
        }
        Ok(TypeDecl {
            name,
            generics,
            implements,
            members,
            is_extern: false,
        })
    }

    fn member(&mut self) -> PResult<Member> {
        let start = self.start();
        let attrs = self.attributes()?;
        let is_pub = self.eat_kw(Keyword::Pub);
        let kind = match self.peek() {
            TokenKind::Keyword(Keyword::Fn) => MemberKind::Method(self.fn_decl(false, true)?),
            TokenKind::Keyword(Keyword::Mut) => {
                self.bump();
                MemberKind::Method(self.fn_decl(true, true)?)
            }
            TokenKind::Keyword(Keyword::Init) => {
                self.bump();
                let params = self.params()?;
                let body = self.block()?;
                MemberKind::Init { params, body }
            }
            TokenKind::Keyword(Keyword::Deinit) => {
                self.bump();
                MemberKind::Deinit(self.block()?)
            }
            TokenKind::Keyword(Keyword::Weak) => {
                self.bump();
                MemberKind::Field(self.field(true)?)
            }
            TokenKind::Ident(_) => MemberKind::Field(self.field(false)?),
            _ => return Err(self.error_expected("a field, a method, `init` or `deinit`")),
        };
        Ok(Member {
            attrs,
            is_pub,
            kind,
            span: self.span_from(start),
        })
    }

    fn field(&mut self, is_weak: bool) -> PResult<Field> {
        let name = self.ident("a field name")?;
        self.expect_with_help(Punct::Colon, "fields need a type: `name: Type`")?;
        let ty = self.ty()?;
        let default = if self.eat(Punct::Assign) {
            Some(self.expr()?)
        } else {
            None
        };
        Ok(Field {
            name,
            is_weak,
            ty,
            default,
        })
    }

    fn enum_decl(&mut self) -> PResult<EnumDecl> {
        self.bump();
        let name = self.ident("an enum name")?;
        let generics = self.generic_params()?;
        self.expect(Punct::LBrace)?;
        let mut variants = Vec::new();
        let mut methods = Vec::new();
        loop {
            while matches!(
                self.peek(),
                TokenKind::Newline | TokenKind::Punct(Punct::Semicolon | Punct::Comma)
            ) {
                self.bump();
            }
            if self.eat(Punct::RBrace) {
                break;
            }
            if self.at_eof() {
                return Err(self.error_expected("`}`"));
            }
            let result = if matches!(self.peek(), TokenKind::Ident(_)) {
                self.variant().map(|variant| variants.push(variant))
            } else {
                self.member().map(|member| methods.push(member))
            };
            let ended = result.is_ok() && (self.eat(Punct::Comma) || self.end_statement().is_ok());
            if !ended {
                self.sync_statement();
            }
        }
        Ok(EnumDecl {
            name,
            generics,
            variants,
            methods,
        })
    }

    fn variant(&mut self) -> PResult<Variant> {
        let start = self.start();
        let name = self.ident("a variant name")?;
        let fields = if self.at(Punct::LParen) {
            self.params()?
        } else {
            Vec::new()
        };
        Ok(Variant {
            name,
            fields,
            span: self.span_from(start),
        })
    }

    fn interface_decl(&mut self) -> PResult<InterfaceDecl> {
        self.bump();
        let name = self.ident("an interface name")?;
        let generics = self.generic_params()?;
        self.expect(Punct::LBrace)?;
        let mut methods = Vec::new();
        loop {
            self.skip_separators();
            if self.eat(Punct::RBrace) {
                break;
            }
            if self.at_eof() {
                return Err(self.error_expected("`}`"));
            }
            let is_mut = self.eat_kw(Keyword::Mut);
            match self.fn_decl(is_mut, false) {
                Ok(method) => {
                    methods.push(method);
                    if self.end_statement().is_err() {
                        self.sync_statement();
                    }
                }
                Err(Reported) => self.sync_statement(),
            }
        }
        Ok(InterfaceDecl {
            name,
            generics,
            methods,
        })
    }

    // -----------------------------------------------------------------------
    // Types
    // -----------------------------------------------------------------------

    fn ty(&mut self) -> PResult<TypeExpr> {
        let start = self.start();
        let kind = match self.peek().clone() {
            TokenKind::Punct(Punct::Question) => {
                self.bump();
                TypeKind::Optional(Box::new(self.ty()?))
            }
            TokenKind::Punct(Punct::Bang) => {
                self.bump();
                TypeKind::Fallible(Box::new(self.ty()?))
            }
            TokenKind::Punct(Punct::Star) => {
                self.bump();
                TypeKind::Pointer(Box::new(self.ty()?))
            }
            TokenKind::Punct(Punct::LBracket) => {
                self.bump();
                if self.eat(Punct::RBracket) {
                    TypeKind::List(Box::new(self.ty()?))
                } else {
                    let TokenKind::Int(len) = self.peek().clone() else {
                        return Err(self.error_expected("`]` or an array length"));
                    };
                    self.bump();
                    self.expect(Punct::RBracket)?;
                    TypeKind::Array {
                        len,
                        elem: Box::new(self.ty()?),
                    }
                }
            }
            TokenKind::Punct(Punct::LParen) => {
                self.bump();
                let mut items = Vec::new();
                let mut trailing_comma = false;
                while !self.at(Punct::RParen) {
                    items.push(self.ty()?);
                    trailing_comma = self.eat(Punct::Comma);
                    if !trailing_comma {
                        break;
                    }
                }
                self.expect(Punct::RParen)?;
                if items.len() == 1 && !trailing_comma {
                    let inner = items.pop().unwrap();
                    return Ok(TypeExpr {
                        kind: inner.kind,
                        span: self.span_from(start),
                    });
                }
                TypeKind::Tuple(items)
            }
            TokenKind::Keyword(Keyword::Fn) => {
                self.bump();
                self.expect(Punct::LParen)?;
                let mut params = Vec::new();
                while !self.at(Punct::RParen) {
                    params.push(self.ty()?);
                    if !self.eat(Punct::Comma) {
                        break;
                    }
                }
                self.expect(Punct::RParen)?;
                let ret = if self.eat(Punct::Arrow) {
                    Some(Box::new(self.ty()?))
                } else {
                    None
                };
                TypeKind::Fn { params, ret }
            }
            TokenKind::Ident(_) => {
                let mut path = vec![self.ident("a type")?];
                while self.at(Punct::Dot) && matches!(self.peek_at(1), TokenKind::Ident(_)) {
                    self.bump();
                    path.push(self.ident("a type")?);
                }
                let mut args = Vec::new();
                if self.eat(Punct::LBracket) {
                    while !self.at(Punct::RBracket) {
                        args.push(self.ty()?);
                        if !self.eat(Punct::Comma) {
                            break;
                        }
                    }
                    self.expect(Punct::RBracket)?;
                }
                TypeKind::Named { path, args }
            }
            _ => {
                let diagnostic = Diagnostic::error(
                    "E0112",
                    format!("expected a type, found {}", describe(self.peek())),
                    self.error_span(),
                )
                .with_help("for example `int`, `string`, `?User`, `[]int` or `map[string, int]`");
                return Err(self.error(diagnostic));
            }
        };
        Ok(TypeExpr {
            kind,
            span: self.span_from(start),
        })
    }

    // -----------------------------------------------------------------------
    // Statements
    // -----------------------------------------------------------------------

    fn block(&mut self) -> PResult<Block> {
        let start = self.start();
        if !self.at(Punct::LBrace) {
            let mut diagnostic = self.expected("`{`");
            if self.at(Punct::Assign) {
                diagnostic = diagnostic.with_help("to compare values use `==`");
            }
            return Err(self.error(diagnostic));
        }
        self.bump();
        let mut stmts = Vec::new();
        loop {
            self.skip_separators();
            if self.eat(Punct::RBrace) {
                break;
            }
            if self.at_eof() {
                // The lexer already reported the unclosed `{`.
                return Err(Reported);
            }
            match self.statement() {
                Ok(stmt) => {
                    stmts.push(stmt);
                    if self.end_statement().is_err() {
                        self.sync_statement();
                    }
                }
                Err(Reported) => self.sync_statement(),
            }
        }
        Ok(Block {
            stmts,
            span: self.span_from(start),
        })
    }

    fn block_expr(&mut self) -> PResult<Expr> {
        let start = self.start();
        let block = self.block()?;
        Ok(Expr {
            kind: ExprKind::Block(block),
            span: self.span_from(start),
        })
    }

    fn statement(&mut self) -> PResult<Stmt> {
        let start = self.start();
        let kind = match self.peek() {
            TokenKind::Keyword(Keyword::Let | Keyword::Var | Keyword::Const) => {
                StmtKind::Let(self.let_decl()?)
            }
            // `fn name(` starts a nested function; `fn(` is a function type in an expression.
            TokenKind::Keyword(Keyword::Fn) if matches!(self.peek_at(1), TokenKind::Ident(_)) => {
                StmtKind::Fn(self.fn_decl(false, true)?)
            }
            TokenKind::Keyword(Keyword::Return) => {
                self.bump();
                StmtKind::Return(self.optional_value()?)
            }
            TokenKind::Keyword(Keyword::Break) => {
                self.bump();
                StmtKind::Break(self.optional_value()?)
            }
            TokenKind::Keyword(Keyword::Continue) => {
                self.bump();
                StmtKind::Continue
            }
            TokenKind::Keyword(Keyword::Defer) => {
                self.bump();
                let action = if self.at(Punct::LBrace) {
                    self.block_expr()?
                } else {
                    self.expr()?
                };
                StmtKind::Defer(action)
            }
            TokenKind::Keyword(Keyword::While) => {
                self.bump();
                let cond = self.expr()?;
                let body = self.block()?;
                StmtKind::While { cond, body }
            }
            TokenKind::Keyword(Keyword::For) => {
                self.bump();
                let pattern = self.pattern_list()?;
                self.expect_kw(Keyword::In)?;
                let iter = self.expr()?;
                let body = self.block()?;
                StmtKind::For {
                    pattern,
                    iter,
                    body,
                }
            }
            _ => {
                let expr = self.expr_list()?;
                match self.assign_op() {
                    Some(op) => {
                        self.bump();
                        self.check_assign_target(&expr)?;
                        let value = self.expr_list()?;
                        StmtKind::Assign {
                            target: expr,
                            op,
                            value,
                        }
                    }
                    None => StmtKind::Expr(expr),
                }
            }
        };
        Ok(Stmt {
            kind,
            span: self.span_from(start),
        })
    }

    fn optional_value(&mut self) -> PResult<Option<Expr>> {
        if self.at_statement_end() {
            Ok(None)
        } else {
            Ok(Some(self.expr()?))
        }
    }

    fn let_decl(&mut self) -> PResult<LetDecl> {
        let kind = match self.bump().kind {
            TokenKind::Keyword(Keyword::Var) => LetKind::Var,
            TokenKind::Keyword(Keyword::Const) => LetKind::Const,
            _ => LetKind::Let,
        };
        let pattern = self.pattern_list()?;
        let ty = if self.eat(Punct::Colon) {
            Some(self.ty()?)
        } else {
            None
        };
        self.expect_with_help(
            Punct::Assign,
            "every variable starts with a value: `let x = 0`",
        )?;
        let value = self.expr_list()?;
        let else_block = if self.eat_kw(Keyword::Else) {
            Some(self.block()?)
        } else {
            None
        };
        Ok(LetDecl {
            kind,
            pattern,
            ty,
            value,
            else_block,
        })
    }

    fn assign_op(&self) -> Option<AssignOp> {
        match self.peek() {
            TokenKind::Punct(Punct::Assign) => Some(AssignOp::Assign),
            TokenKind::Punct(Punct::PlusEq) => Some(AssignOp::Add),
            TokenKind::Punct(Punct::MinusEq) => Some(AssignOp::Sub),
            TokenKind::Punct(Punct::StarEq) => Some(AssignOp::Mul),
            TokenKind::Punct(Punct::SlashEq) => Some(AssignOp::Div),
            TokenKind::Punct(Punct::PercentEq) => Some(AssignOp::Rem),
            _ => None,
        }
    }

    fn check_assign_target(&mut self, target: &Expr) -> PResult<()> {
        match &target.kind {
            ExprKind::Name(_) | ExprKind::Index { .. } => Ok(()),
            ExprKind::Field {
                optional: false, ..
            } => Ok(()),
            ExprKind::Tuple(items) => items
                .iter()
                .try_for_each(|item| self.check_assign_target(item)),
            _ => {
                let diagnostic =
                    Diagnostic::error("E0116", "cannot assign to this expression", target.span)
                        .with_help(
                            "only variables, fields and list or map elements can be assigned",
                        );
                Err(self.error(diagnostic))
            }
        }
    }

    // -----------------------------------------------------------------------
    // Patterns
    // -----------------------------------------------------------------------

    /// `a` or `a, b` (in `let` and `for`).
    fn pattern_list(&mut self) -> PResult<Pattern> {
        let start = self.start();
        let first = self.pattern()?;
        if !self.at(Punct::Comma) {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.eat(Punct::Comma) {
            items.push(self.pattern()?);
        }
        Ok(Pattern {
            kind: PatternKind::Tuple(items),
            span: self.span_from(start),
        })
    }

    fn pattern(&mut self) -> PResult<Pattern> {
        let start = self.start();
        let first = self.pattern_single()?;
        if !self.at(Punct::Pipe) {
            return Ok(first);
        }
        let mut alternatives = vec![first];
        while self.eat(Punct::Pipe) {
            alternatives.push(self.pattern_single()?);
        }
        Ok(Pattern {
            kind: PatternKind::Or(alternatives),
            span: self.span_from(start),
        })
    }

    fn pattern_single(&mut self) -> PResult<Pattern> {
        let start = self.start();
        let kind = match self.peek().clone() {
            TokenKind::Ident(name) if name == "_" => {
                self.bump();
                PatternKind::Wildcard
            }
            TokenKind::Ident(_) => {
                let mut path = vec![self.ident("a pattern")?];
                while self.at(Punct::Dot) && matches!(self.peek_at(1), TokenKind::Ident(_)) {
                    self.bump();
                    path.push(self.ident("a variant name")?);
                }
                if self.eat(Punct::LParen) {
                    let mut fields = Vec::new();
                    while !self.at(Punct::RParen) {
                        fields.push(self.pattern()?);
                        if !self.eat(Punct::Comma) {
                            break;
                        }
                    }
                    self.expect(Punct::RParen)?;
                    PatternKind::Variant { path, fields }
                } else if path.len() == 1 {
                    PatternKind::Name(path.pop().unwrap().name)
                } else {
                    PatternKind::Path(path)
                }
            }
            TokenKind::Punct(Punct::LParen) => {
                self.bump();
                let mut items = Vec::new();
                let mut trailing_comma = false;
                while !self.at(Punct::RParen) {
                    items.push(self.pattern()?);
                    trailing_comma = self.eat(Punct::Comma);
                    if !trailing_comma {
                        break;
                    }
                }
                self.expect(Punct::RParen)?;
                if items.len() == 1 && !trailing_comma {
                    return Ok(items.pop().unwrap());
                }
                PatternKind::Tuple(items)
            }
            TokenKind::Punct(Punct::Minus)
            | TokenKind::Int(_)
            | TokenKind::Float(_)
            | TokenKind::Str(_)
            | TokenKind::Char(_)
            | TokenKind::Keyword(Keyword::True | Keyword::False | Keyword::NoneValue) => {
                let literal = self.literal_pattern()?;
                if self.at(Punct::DotDot) || self.at(Punct::DotDotEq) {
                    let inclusive = self.bump().kind == TokenKind::Punct(Punct::DotDotEq);
                    let end = self.literal_pattern()?;
                    PatternKind::Range {
                        start: Box::new(literal),
                        end: Box::new(end),
                        inclusive,
                    }
                } else {
                    PatternKind::Literal(Box::new(literal))
                }
            }
            _ => {
                let diagnostic = Diagnostic::error(
                    "E0113",
                    format!("expected a pattern, found {}", describe(self.peek())),
                    self.error_span(),
                )
                .with_help("patterns are names, literals, ranges like `1..=9`, tuples or variants like `Circle(r)`");
                return Err(self.error(diagnostic));
            }
        };
        Ok(Pattern {
            kind,
            span: self.span_from(start),
        })
    }

    fn literal_pattern(&mut self) -> PResult<Expr> {
        let start = self.start();
        if self.eat(Punct::Minus) {
            if !matches!(self.peek(), TokenKind::Int(_) | TokenKind::Float(_)) {
                return Err(self.error_expected("a number after `-`"));
            }
            let number = self.primary()?;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(number),
                },
                span: self.span_from(start),
            });
        }
        let literal = self.primary()?;
        let ok = match &literal.kind {
            ExprKind::Str(segments) => segments.iter().all(|s| matches!(s, StrSegment::Lit(_))),
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::None => true,
            _ => false,
        };
        if !ok {
            let diagnostic =
                Diagnostic::error("E0113", "patterns cannot use interpolation", literal.span)
                    .with_help("compare with a guard instead: `x if x == \"{name}\" => ...`");
            return Err(self.error(diagnostic));
        }
        Ok(literal)
    }

    // -----------------------------------------------------------------------
    // Expressions
    // -----------------------------------------------------------------------

    /// `a` or `a, b` (the sides of an assignment, or `let` values).
    fn expr_list(&mut self) -> PResult<Expr> {
        let start = self.start();
        let first = self.expr()?;
        if !self.at(Punct::Comma) {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.eat(Punct::Comma) {
            items.push(self.expr()?);
        }
        Ok(Expr {
            kind: ExprKind::Tuple(items),
            span: self.span_from(start),
        })
    }

    fn expr(&mut self) -> PResult<Expr> {
        self.expr_bp(0)
    }

    /// Binding powers `(left, right)` of the infix operator at the cursor and
    /// the number of tokens it spans. Higher binds tighter; `left > right`
    /// makes an operator right-associative.
    fn infix_op(&self) -> Option<(BinaryOp, u8, u8, usize)> {
        use BinaryOp as B;
        let found = match self.peek() {
            TokenKind::Keyword(Keyword::Or) => (B::Or, 2, 3),
            TokenKind::Keyword(Keyword::And) => (B::And, 4, 5),
            TokenKind::Keyword(Keyword::Not)
                if *self.peek_at(1) == TokenKind::Keyword(Keyword::In) =>
            {
                return Some((B::NotIn, 8, 9, 2));
            }
            TokenKind::Keyword(Keyword::In) => (B::In, 8, 9),
            TokenKind::Keyword(Keyword::Is) => (B::Is, 8, 9),
            TokenKind::Punct(punct) => match punct {
                Punct::EqEq => (B::Eq, 8, 9),
                Punct::BangEq => (B::NotEq, 8, 9),
                Punct::Lt => (B::Lt, 8, 9),
                Punct::LtEq => (B::LtEq, 8, 9),
                Punct::Gt => (B::Gt, 8, 9),
                Punct::GtEq => (B::GtEq, 8, 9),
                Punct::QuestionQuestion => (B::Coalesce, 11, 10),
                Punct::DotDot => (B::Range, 12, 13),
                Punct::DotDotEq => (B::RangeInclusive, 12, 13),
                Punct::Pipe => (B::BitOr, 14, 15),
                Punct::Caret => (B::BitXor, 16, 17),
                Punct::Amp => (B::BitAnd, 18, 19),
                Punct::Shl => (B::Shl, 20, 21),
                Punct::Shr => (B::Shr, 20, 21),
                Punct::Plus => (B::Add, 22, 23),
                Punct::Minus => (B::Sub, 22, 23),
                Punct::Star => (B::Mul, 24, 25),
                Punct::Slash => (B::Div, 24, 25),
                Punct::Percent => (B::Rem, 24, 25),
                Punct::StarStar => (B::Pow, 29, 28),
                _ => return None,
            },
            _ => return None,
        };
        Some((found.0, found.1, found.2, 1))
    }

    fn expr_bp(&mut self, min_bp: u8) -> PResult<Expr> {
        let start = self.start();
        let mut lhs = self.prefix()?;
        let mut compared = false;
        while let Some((op, left_bp, right_bp, len)) = self.infix_op() {
            if left_bp < min_bp {
                break;
            }
            let op_span = self.span();
            for _ in 0..len {
                self.bump();
            }
            let rhs = self.expr_bp(right_bp)?;
            if op.is_comparison() {
                if compared {
                    let diagnostic =
                        Diagnostic::error("E0117", "comparisons cannot be chained", op_span)
                            .with_help("join them with `and`: `a < b and b < c`");
                    self.error(diagnostic);
                }
                compared = true;
            }
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: self.span_from(start),
            };
        }
        Ok(lhs)
    }

    fn prefix(&mut self) -> PResult<Expr> {
        let start = self.start();
        let kind = match self.peek() {
            TokenKind::Punct(Punct::Minus) => {
                self.bump();
                ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(self.expr_bp(26)?),
                }
            }
            TokenKind::Punct(Punct::Tilde) => {
                self.bump();
                ExprKind::Unary {
                    op: UnaryOp::BitNot,
                    expr: Box::new(self.expr_bp(26)?),
                }
            }
            TokenKind::Keyword(Keyword::Not) => {
                self.bump();
                ExprKind::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(self.expr_bp(7)?),
                }
            }
            TokenKind::Keyword(Keyword::Await) => {
                // `await task?` means `(await task)?`: await takes the operand
                // and its postfix operators except `?`.
                self.bump();
                let operand_start = self.start();
                let operand = self.primary()?;
                let operand = self.postfix(operand, operand_start, false)?;
                let awaited = Expr {
                    kind: ExprKind::Await(Box::new(operand)),
                    span: self.span_from(start),
                };
                return self.postfix(awaited, start, true);
            }
            TokenKind::Keyword(Keyword::Spawn) => {
                self.bump();
                let task = if self.at(Punct::LBrace) {
                    self.block_expr()?
                } else {
                    self.expr_bp(26)?
                };
                ExprKind::Spawn(Box::new(task))
            }
            _ => {
                let primary = self.primary()?;
                return self.postfix(primary, start, true);
            }
        };
        Ok(Expr {
            kind,
            span: self.span_from(start),
        })
    }

    fn postfix(&mut self, mut expr: Expr, start: usize, allow_try: bool) -> PResult<Expr> {
        loop {
            let kind = match self.peek() {
                TokenKind::Punct(Punct::LParen) => {
                    let args = self.call_args()?;
                    ExprKind::Call {
                        callee: Box::new(expr),
                        args,
                    }
                }
                TokenKind::Punct(Punct::Dot) => {
                    self.bump();
                    let name = match self.peek().clone() {
                        // Tuple fields: `pair.0`
                        TokenKind::Int(index) => {
                            let span = self.bump().span;
                            Ident { name: index, span }
                        }
                        _ => self.ident("a field or method name after `.`")?,
                    };
                    ExprKind::Field {
                        expr: Box::new(expr),
                        name,
                        optional: false,
                    }
                }
                TokenKind::Punct(Punct::QuestionDot) => {
                    self.bump();
                    let name = self.ident("a field or method name after `?.`")?;
                    ExprKind::Field {
                        expr: Box::new(expr),
                        name,
                        optional: true,
                    }
                }
                TokenKind::Punct(Punct::LBracket) => self.index_or_slice(expr)?,
                TokenKind::Punct(Punct::Question) if allow_try => {
                    self.bump();
                    ExprKind::Try(Box::new(expr))
                }
                _ => return Ok(expr),
            };
            expr = Expr {
                kind,
                span: self.span_from(start),
            };
        }
    }

    fn index_or_slice(&mut self, expr: Expr) -> PResult<ExprKind> {
        self.bump();
        let expr = Box::new(expr);
        let start = if self.at(Punct::Colon) {
            None
        } else {
            Some(self.expr()?)
        };
        if self.eat(Punct::Colon) {
            let end = if self.at(Punct::RBracket) {
                None
            } else {
                Some(Box::new(self.expr()?))
            };
            self.expect(Punct::RBracket)?;
            return Ok(ExprKind::Slice {
                expr,
                start: start.map(Box::new),
                end,
            });
        }
        let mut items: Vec<Expr> = start.into_iter().collect();
        while self.eat(Punct::Comma) {
            if self.at(Punct::RBracket) {
                break;
            }
            items.push(self.expr()?);
        }
        self.expect(Punct::RBracket)?;
        Ok(ExprKind::Index { expr, items })
    }

    fn call_args(&mut self) -> PResult<Vec<Arg>> {
        self.expect(Punct::LParen)?;
        let mut args = Vec::new();
        let mut named_seen = false;
        while !self.at(Punct::RParen) {
            let name = if matches!(self.peek(), TokenKind::Ident(_))
                && *self.peek_at(1) == TokenKind::Punct(Punct::Colon)
            {
                let name = self.ident("an argument name")?;
                self.bump();
                Some(name)
            } else {
                None
            };
            let value = self.expr()?;
            if name.is_some() {
                named_seen = true;
            } else if named_seen {
                let diagnostic = Diagnostic::error(
                    "E0118",
                    "positional argument after a named argument",
                    value.span,
                )
                .with_help(
                    "put positional arguments first: `connect(\"localhost\", secure: true)`",
                );
                self.error(diagnostic);
            }
            args.push(Arg { name, value });
            if !self.eat(Punct::Comma) {
                break;
            }
        }
        self.expect(Punct::RParen)?;
        Ok(args)
    }

    fn primary(&mut self) -> PResult<Expr> {
        let start = self.start();
        let kind = match self.peek().clone() {
            TokenKind::Int(text) => {
                self.bump();
                ExprKind::Int(text)
            }
            TokenKind::Float(text) => {
                self.bump();
                ExprKind::Float(text)
            }
            TokenKind::Duration(text) => {
                self.bump();
                ExprKind::Duration(text)
            }
            TokenKind::Char(c) => {
                self.bump();
                ExprKind::Char(c)
            }
            TokenKind::Str(parts) => {
                self.bump();
                ExprKind::Str(self.string_segments(parts))
            }
            TokenKind::Keyword(Keyword::True) => {
                self.bump();
                ExprKind::Bool(true)
            }
            TokenKind::Keyword(Keyword::False) => {
                self.bump();
                ExprKind::Bool(false)
            }
            TokenKind::Keyword(Keyword::NoneValue) => {
                self.bump();
                ExprKind::None
            }
            TokenKind::Keyword(Keyword::SelfValue) => {
                self.bump();
                ExprKind::SelfValue
            }
            TokenKind::Ident(name) => {
                if !self.in_guard && *self.peek_at(1) == TokenKind::Punct(Punct::FatArrow) {
                    return self.lambda();
                }
                self.bump();
                ExprKind::Name(name)
            }
            TokenKind::Punct(Punct::LParen) => {
                if !self.in_guard && self.lambda_ahead() {
                    return self.lambda();
                }
                return self.paren_or_tuple();
            }
            TokenKind::Punct(Punct::LBracket) => {
                self.bump();
                let mut items = Vec::new();
                while !self.at(Punct::RBracket) {
                    items.push(self.expr()?);
                    if !self.eat(Punct::Comma) {
                        break;
                    }
                }
                self.expect(Punct::RBracket)?;
                ExprKind::List(items)
            }
            TokenKind::Punct(Punct::LBrace) => self.map_literal()?,
            TokenKind::Keyword(Keyword::If) => return self.if_expr(),
            TokenKind::Keyword(Keyword::Match) => return self.match_expr(),
            TokenKind::Keyword(Keyword::Loop) => {
                self.bump();
                ExprKind::Loop(self.block()?)
            }
            TokenKind::Keyword(Keyword::Scope) => {
                self.bump();
                ExprKind::Scope(self.block()?)
            }
            TokenKind::Keyword(Keyword::Unsafe) => {
                self.bump();
                ExprKind::Unsafe(self.block()?)
            }
            _ => {
                let diagnostic = Diagnostic::error(
                    "E0111",
                    format!("expected an expression, found {}", describe(self.peek())),
                    self.error_span(),
                );
                return Err(self.error(diagnostic));
            }
        };
        Ok(Expr {
            kind,
            span: self.span_from(start),
        })
    }

    /// Parses the `{expression}` parts of a string with a parser of their own.
    fn string_segments(&mut self, parts: Vec<StrPart>) -> Vec<StrSegment> {
        let mut segments = Vec::new();
        for part in parts {
            match part {
                StrPart::Lit(text) => segments.push(StrSegment::Lit(text)),
                StrPart::Spec(spec, span) => {
                    // Only after an expression that parsed.
                    if matches!(segments.last(), Some(StrSegment::Interp(_))) {
                        segments.push(StrSegment::Spec(spec, span));
                    }
                }
                StrPart::Interp(mut tokens) => {
                    // An empty interpolation was reported by the lexer.
                    let Some(last) = tokens.last() else { continue };
                    let end = last.span.end;
                    tokens.push(Token {
                        kind: TokenKind::Eof,
                        span: Span::new(end, end),
                    });
                    let mut inner = Parser::new(self.src, tokens);
                    if let Ok(expr) = inner.expr() {
                        if inner.at_eof() {
                            segments.push(StrSegment::Interp(expr));
                        } else {
                            inner.error_expected("`}` to close the interpolation");
                        }
                    }
                    self.diagnostics.append(&mut inner.diagnostics);
                }
            }
        }
        segments
    }

    /// True when the `(` at the cursor opens lambda parameters: `(x, y) => ...`.
    fn lambda_ahead(&self) -> bool {
        let mut depth = 0usize;
        for (offset, token) in self.tokens[self.pos..].iter().enumerate() {
            match &token.kind {
                TokenKind::Punct(Punct::LParen) => depth += 1,
                TokenKind::Punct(Punct::RParen) => {
                    depth -= 1;
                    if depth == 0 {
                        return *self.peek_at(offset + 1) == TokenKind::Punct(Punct::FatArrow);
                    }
                }
                TokenKind::Newline | TokenKind::Eof => return false,
                _ => {}
            }
        }
        false
    }

    /// `x => body` or `(x: int, y) => body`.
    fn lambda(&mut self) -> PResult<Expr> {
        let start = self.start();
        let mut params = Vec::new();
        if self.eat(Punct::LParen) {
            while !self.at(Punct::RParen) {
                let name = self.ident("a parameter name")?;
                let ty = if self.eat(Punct::Colon) {
                    Some(self.ty()?)
                } else {
                    None
                };
                params.push(LambdaParam { name, ty });
                if !self.eat(Punct::Comma) {
                    break;
                }
            }
            self.expect(Punct::RParen)?;
        } else {
            let name = self.ident("a parameter name")?;
            params.push(LambdaParam { name, ty: None });
        }
        self.expect(Punct::FatArrow)?;
        let body = if self.at(Punct::LBrace) {
            self.block_expr()?
        } else {
            self.expr()?
        };
        Ok(Expr {
            kind: ExprKind::Lambda {
                params,
                body: Box::new(body),
            },
            span: self.span_from(start),
        })
    }

    fn paren_or_tuple(&mut self) -> PResult<Expr> {
        let start = self.start();
        self.bump();
        if self.eat(Punct::RParen) {
            return Ok(Expr {
                kind: ExprKind::Tuple(Vec::new()),
                span: self.span_from(start),
            });
        }
        let first = self.expr()?;
        if !self.at(Punct::Comma) {
            self.expect(Punct::RParen)?;
            return Ok(Expr {
                span: self.span_from(start),
                ..first
            });
        }
        let mut items = vec![first];
        while self.eat(Punct::Comma) {
            if self.at(Punct::RParen) {
                break;
            }
            items.push(self.expr()?);
        }
        self.expect(Punct::RParen)?;
        Ok(Expr {
            kind: ExprKind::Tuple(items),
            span: self.span_from(start),
        })
    }

    /// `{}` or `{key: value, ...}`, possibly over several lines.
    fn map_literal(&mut self) -> PResult<ExprKind> {
        self.bump();
        let mut entries = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(Punct::RBrace) {
                break;
            }
            let key = self.expr()?;
            self.expect_with_help(Punct::Colon, "map entries are written `key: value`")?;
            let value = self.expr()?;
            entries.push((key, value));
            self.skip_newlines();
            if !self.eat(Punct::Comma) {
                self.expect(Punct::RBrace)?;
                break;
            }
        }
        Ok(ExprKind::Map(entries))
    }

    fn if_expr(&mut self) -> PResult<Expr> {
        let start = self.start();
        self.bump();
        let cond = if self.eat_kw(Keyword::Let) {
            let pattern = self.pattern()?;
            self.expect(Punct::Assign)?;
            Condition::Let {
                pattern,
                value: Box::new(self.expr()?),
            }
        } else {
            Condition::Expr(Box::new(self.expr()?))
        };
        let then_block = self.block()?;

        // `else` may sit on the line after the closing `}`.
        let before_else = self.pos;
        self.skip_newlines();
        let else_branch = if self.eat_kw(Keyword::Else) {
            let branch = if self.at_kw(Keyword::If) {
                self.if_expr()?
            } else {
                self.block_expr()?
            };
            Some(Box::new(branch))
        } else {
            self.pos = before_else;
            None
        };
        Ok(Expr {
            kind: ExprKind::If {
                cond,
                then_block,
                else_branch,
            },
            span: self.span_from(start),
        })
    }

    fn match_expr(&mut self) -> PResult<Expr> {
        let start = self.start();
        self.bump();
        let scrutinee = self.expr()?;
        self.expect(Punct::LBrace)?;
        let mut arms = Vec::new();
        loop {
            while matches!(
                self.peek(),
                TokenKind::Newline | TokenKind::Punct(Punct::Comma | Punct::Semicolon)
            ) {
                self.bump();
            }
            if self.eat(Punct::RBrace) {
                break;
            }
            if self.at_eof() {
                return Err(self.error_expected("`}`"));
            }
            match self.match_arm() {
                Ok(arm) => {
                    arms.push(arm);
                    if !self.eat(Punct::Comma) && self.end_statement().is_err() {
                        self.sync_statement();
                    }
                }
                Err(Reported) => self.sync_statement(),
            }
        }
        Ok(Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span: self.span_from(start),
        })
    }

    fn match_arm(&mut self) -> PResult<MatchArm> {
        let start = self.start();
        let pattern = self.pattern()?;
        let guard = if self.eat_kw(Keyword::If) {
            let outer = std::mem::replace(&mut self.in_guard, true);
            let guard = self.expr();
            self.in_guard = outer;
            Some(guard?)
        } else {
            None
        };
        self.expect_with_help(Punct::FatArrow, "each arm is written `pattern => value`")?;
        let body = if self.at(Punct::LBrace) {
            self.block_expr()?
        } else {
            self.expr()?
        };
        Ok(MatchArm {
            pattern,
            guard,
            body,
            span: self.span_from(start),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(src: &str) -> Program {
        let result = parse(src);
        assert!(
            result.diagnostics.is_empty(),
            "unexpected errors: {:#?}",
            result.diagnostics
        );
        result.program
    }

    #[test]
    fn guard_ending_in_a_name_is_not_a_lambda() {
        let ExprKind::Match { arms, .. } =
            body_expr("match n {\n x if x > limit => 1\n _ => 2\n}").kind
        else {
            panic!("expected a match")
        };
        assert!(matches!(
            arms[0].guard.as_ref().map(|g| &g.kind),
            Some(ExprKind::Binary { .. })
        ));
        assert_eq!(arms.len(), 2);
    }

    fn body_expr(src: &str) -> Expr {
        let program = parse_ok(&format!("fn main() {{\n{src}\n}}\n"));
        let ItemKind::Fn(f) = &program.items[0].kind else {
            panic!("expected a function")
        };
        let Some(FnBody::Block(block)) = &f.body else {
            panic!("expected a block body")
        };
        let StmtKind::Expr(expr) = &block.stmts[0].kind else {
            panic!("expected an expression")
        };
        expr.clone()
    }

    fn codes(src: &str) -> Vec<&'static str> {
        parse(src).diagnostics.iter().map(|d| d.code).collect()
    }

    #[test]
    fn multiplication_binds_tighter_than_addition() {
        let ExprKind::Binary { op, rhs, .. } = body_expr("1 + 2 * 3").kind else {
            panic!()
        };
        assert_eq!(op, BinaryOp::Add);
        assert!(matches!(
            rhs.kind,
            ExprKind::Binary {
                op: BinaryOp::Mul,
                ..
            }
        ));
    }

    #[test]
    fn power_is_right_associative_and_binds_tighter_than_minus() {
        let ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } = body_expr("-2 ** 3 ** 2").kind
        else {
            panic!()
        };
        let ExprKind::Binary {
            op: BinaryOp::Pow,
            rhs,
            ..
        } = expr.kind
        else {
            panic!()
        };
        assert!(matches!(
            rhs.kind,
            ExprKind::Binary {
                op: BinaryOp::Pow,
                ..
            }
        ));
    }

    #[test]
    fn not_applies_to_the_whole_comparison() {
        let ExprKind::Unary {
            op: UnaryOp::Not,
            expr,
        } = body_expr("not a == b").kind
        else {
            panic!()
        };
        assert!(matches!(
            expr.kind,
            ExprKind::Binary {
                op: BinaryOp::Eq,
                ..
            }
        ));
    }

    #[test]
    fn coalesce_binds_tighter_than_comparison() {
        let ExprKind::Binary { op, lhs, .. } = body_expr("x ?? 0 > 5").kind else {
            panic!()
        };
        assert_eq!(op, BinaryOp::Gt);
        assert!(matches!(
            lhs.kind,
            ExprKind::Binary {
                op: BinaryOp::Coalesce,
                ..
            }
        ));
    }

    #[test]
    fn await_then_try() {
        let ExprKind::Try(inner) = body_expr("await task?").kind else {
            panic!()
        };
        assert!(matches!(inner.kind, ExprKind::Await(_)));
    }

    #[test]
    fn brace_after_fat_arrow_is_a_block() {
        let ExprKind::Lambda { body, .. } = body_expr("() => {}").kind else {
            panic!()
        };
        assert!(matches!(body.kind, ExprKind::Block(_)));
    }

    #[test]
    fn chained_comparison_is_an_error() {
        assert_eq!(codes("fn f() {\n    a < b < c\n}\n"), ["E0117"]);
    }

    #[test]
    fn two_statements_on_one_line_need_a_semicolon() {
        assert_eq!(codes("fn f() {\n    let a = 1 let b = 2\n}\n"), ["E0115"]);
        assert!(codes("fn f() {\n    let a = 1; let b = 2\n}\n").is_empty());
    }

    #[test]
    fn errors_recover_at_the_next_statement() {
        let src = "fn f() {\n    let = 1\n    let b = in\n    let c = 3\n}\n";
        let result = parse(src);
        assert_eq!(result.diagnostics.len(), 2, "{:#?}", result.diagnostics);
        let ItemKind::Fn(f) = &result.program.items[0].kind else {
            panic!()
        };
        let Some(FnBody::Block(block)) = &f.body else {
            panic!()
        };
        assert_eq!(block.stmts.len(), 1);
    }

    #[test]
    fn top_level_variables_are_rejected() {
        assert_eq!(codes("let x = 1\n"), ["E0114"]);
    }
}
