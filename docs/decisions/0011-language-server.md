# 0011: The language server

Date: 2026-12-07. Status: accepted.

## Context

Phase 7d is `whope lsp`: errors as the file is typed, the type of a name on hover, and go to definition. The owner
chose to do the core first and to add formatting and completion after (7e). [Decision 0009](0009-split-phase-7.md)
allows `serde_json` for the JSON-RPC; the protocol itself is written by hand.

## Decision

- **One program per file.** For a file in a project the program is read from the project's `main.wh`; for a file
  that no import reaches, or outside a project, it is the file itself. The checker needs the whole program, so a
  module file cannot be checked alone (it uses the names of the files next to it).
- **The editor's text wins.** The loader can read some files from memory (`modules::load_with`), so the text of every
  open file is the text of the program, saved or not. Errors are published for each file of the program and cleared
  when they go.
- **Checked as for tests.** A file with no `main` is not a mistake while it is typed.
- **Local names come from the checker; top-level names from the tree.** The checker records where each variable and
  parameter is declared and used, with its type, and it does so when there are errors too (hover works on a file
  that does not compile). A function, struct, enum, interface or constant is found by its name in the tree, and
  `module.name` through the file's imports; `value.field` is never taken for a name.
- **Whole-text synchronisation.** The editor sends the full text on every change; incremental changes are not worth
  their code while analysing a file takes milliseconds.
- **Columns are UTF-16 units**, as the protocol says, converted from the byte offsets the compiler uses.

## Consequences

- Hover and definition work for variables, parameters, functions, types, constants and `module.name`. They do not
  work yet for fields, methods, enum variants and the standard library: that is what the checker would have to say
  for every expression, and it is the same information completion needs, so it is done with 7e.
- Every change analyses the whole program again. Fine for the programs whope has; an incremental analysis is for when
  it is not.
- The server does not format or complete (7e).
