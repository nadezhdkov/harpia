# 0011: The language server

Date: 2026-12-07. Status: accepted.

## Context

Phase 7d is `harpia lsp`: errors as the file is typed, the type of a name on hover, and go to definition. The owner
chose to do the core first and to add formatting and completion after (7e). [Decision 0009](0009-split-phase-7.md)
allows `serde_json` for the JSON-RPC; the protocol itself is written by hand.

## Decision

- **One program per file.** For a file in a project the program is read from the project's `main.hp`; for a file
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

## 7e: members, completion and formatting

- **The checker says who owns a name after a dot.** It records, for every `value.name`, `value.name(...)` and
  `Enum.Variant`, the span of the name and the type that owns it (`Point`, `api.Item`). The server finds the member
  in the declarations it read from the source (with their places), so the checker keeps no member tables for it.
- **Scopes by extent.** Each variable the checker declares says where its scope ends (where the furthest expression
  checked was when the scope closed), so completion offers what a place can see, not what the function has.
- **A name is put where the cursor is.** The checker reads programs, and `value.` is not one. When no name is being
  typed, the server analyses the text with `__w` at the cursor, so `value.__w` is an access the checker can resolve.
  The text the editor has is not changed.
- **Names are read from each file on its own**, so a module's names are there when the program does not link (for
  instance while the entry file has a syntax error).
- **Formatting** returns one edit for the whole file; a file with errors has none.

## Consequences

- Hover and definition work for variables, parameters, functions, types, constants and `module.name`, and (7e) for
  fields, methods and variants. They do not work for the standard library's names or the built-in types' methods.
- Every change analyses the whole program again. Fine for the programs Harpia has; an incremental analysis is for when
  it is not.
- Completion offers no members for built-in types (strings, lists, maps), which have no table to read them from, and
  nothing inside a string or a comment.
