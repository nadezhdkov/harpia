# 0009: Split phase 7 (tools) into pull requests

Date: 2026-12-07. Status: accepted.

## Context

Phase 7 of the roadmap is the tooling: a test runner, a formatter, the project manifest and lock file, and a
language server. Each is a program of its own inside `harpia`, and some need choices the language had not made: how
a test is written, and whether the compiler may have dependencies (it had none).

## Decision

| Part | Content |
| ---- | ------- |
| 7a | `harpia test`: `@test fn`, `assert`, `assert_eq`; each test in a process of its own |
| 7b | `harpia fmt` and `harpia fmt --check`, keeping comments |
| 7c | `harpia.toml`, `harpia new` / `init`, projects of several files (`import ./api`); split in two by [0010](0010-projects-and-imports.md) |
| 7d | language server: errors as you type, hover with types, go to definition |

Decisions of the owner:

- **Tests are `@test fn`.** The parser already reads attributes, so `@test` is brought forward from phase 10 as the
  only attribute before it; a test's name is its function's name. A `test "name" { ... }` block was the other
  option; it needs new syntax and gives free-form names, which `@test fn` does not.
- **Small, well-known dependencies are allowed** where writing them would be a project of its own: `toml` for the
  manifest (7c) and `serde` / `serde_json` for the language server's JSON-RPC (7d). Each is named in the pull
  request that adds it. The test runner, the formatter and the protocol layer of the language server are written
  here.
- **Order: test, fmt, project, language server.** Tests first, because every later tool is easier to build with
  them. Importing files is brought forward from phase 8 into 7c, because a manifest is of little use for a project
  of one file. The lock file arrives with dependencies on other packages (from Git), which 7c does not include.

## Consequences

- `@test` is the one attribute the checker knows until phase 10; any other one is still E0299.
- `Program::main` becomes optional: a file of tests needs none.
- Phase 8 keeps the C ABI and packages from elsewhere; importing files of the same project moves to 7c.
