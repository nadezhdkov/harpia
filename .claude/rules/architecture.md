# Architecture

Pipeline: lexer, parser, checker (`sema.rs`), HIR, C emitter (`cgen.rs`). Details in `docs/architecture/overview.md`.

- Change the parser only when it cannot read the syntax or reads it wrongly. It already accepts the whole language.
- A new feature goes through the HIR: add it to `hir.rs` and `hir_print.rs`, check it in `sema.rs`, emit it in
  `cgen.rs`. `cgen.rs` may assume the HIR is valid.
- Unsupported features are errors: `unsupported(what, phase, span)` with the roadmap phase, never a panic.
- Every error has a code (see `docs/language/error-codes.md`), a span and, when possible, a `help`.
- Keep the generated C readable and free of undefined behaviour: overflow, division by zero, evaluation order.
- Do not add dependencies without asking.
