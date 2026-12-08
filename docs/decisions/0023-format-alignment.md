# 0023: `harpia fmt` aligns what repeats on consecutive lines

Date: 2026-12-07. Status: accepted.

## Context

The formatter of 7b fixed spacing and indentation and left columns alone (decision 0009 listed the alignment of
`match` arrows and trailing comments as not done). The owner asked for what `gofmt` does after a save: consecutive
lines with the same shape line up, because code that is a table is easier to read as one.

## Decision

- **Three things are aligned**, each with the lines next to it:
  - the `=>` of the arms of a `match`;
  - the `=` (and `+=`, `-=`, ...) of `let`, `var`, `const`, `pub const`, `if let`, `while let` and of an assignment;
  - a `//` comment after code.
- **A group** is consecutive lines at the same indentation that have the same kind of anchor. A blank line, a comment
  on its own line, a line without an anchor (a `print`, a call) or a line inside brackets that are still open ends it.
  The owner's example had a `print` between two `let`s; the two `let`s are two groups, as in `gofmt`.
- **A long name does not stretch a block**: a line that would need more than 24 columns of padding starts a group of
  its own.
- **Only spaces are added, before the anchor.** The padding is not part of the style the author writes: the formatter
  works on tokens and recomputes it every time, so it is idempotent and an author never aligns by hand. Lines the
  formatter does not understand (a function `fn f() = ...`, a call, a condition) are not anchors.
- **Not aligned**: the fields of a `struct` and their types, the values of a map literal, the arguments of a call. They
  can follow the same way later.
- **A cost the owner accepted**: changing the length of a name changes the lines next to it, so a diff of a block can
  be larger than the change. Go lives with the same cost for comments and fields.

## Consequences

- `src/align.rs` is a second pass over the formatter's text; `format` still lexes its output and refuses to write it if
  the tokens differ, so alignment cannot change what a program does.
- Files formatted before this decision change once, the first time they are formatted again.
- The known limit of 7b about arrows and comments is lifted; the wrapping at 100 columns is still not done.
