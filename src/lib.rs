//! The Harpia compiler.
//!
//! Roadmap phase 2: a minimal compiler, from source text to C to a binary.

pub mod align;
pub mod ast;
pub mod ast_print;
pub mod cgen;
pub mod diagnostic;
pub mod driver;
pub mod formatter;
pub mod hir;
pub mod hir_print;
pub mod inspect;
pub mod lexer;
pub mod lsp;
pub mod modules;
pub mod parser;
pub mod project;
pub mod recursion;
pub mod sema;
pub mod span;
pub mod token;
mod tree;
