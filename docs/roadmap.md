# Roadmap

Harpia is built in phases. A phase, or a part of one, is one pull request (see
[how we work](development/workflow.md)). Each part leaves the compiler working and tested, and anything the compiler
does not support yet is reported as `E0299`, naming the phase that adds it.

The phases follow the design document (section 22, "Roadmap: from creation to production"). Phases 4, 5 and 6 are
split into parts by decisions [0003](decisions/0003-split-phase-4.md), [0004](decisions/0004-split-phase-5.md),
[0005](decisions/0005-split-phase-6.md) and [0009](decisions/0009-split-phase-7.md).

## Where we are

**Phase 6 is done**: string methods, modules with `std.math`, `std.io` with `std.fs`, string indexing with formats,
and durations with `std.time`. Structured recursion: `recur` (R1) and `harpia inspect --recursion` (R2) are done;
R3 (`@tailrec`) waits for attributes in phase 10. **Phase 7, the tools, has started**: `harpia test` (7a) and
`harpia fmt` (7b), the manifest with `harpia new` / `init` (7c), importing files (7c2) and the language server (7d,
7e) are done: **phase 7 is complete**. **Phase 8, interop, has started**: calling C (8a) and exporting
Harpia functions to C (8b) are done; bindings (`harpia bind`) are next. The **secrets** track has started: the type
and `std.secrets` (S1) are done.

## Phases

| Phase | Delivery | Status |
| ----- | -------- | ------ |
| 1 | Foundations: grammar, lexer, parser, AST | done |
| 2 | Minimal compiler: variables, functions, arithmetic, `print`, C output, executable | done |
| 3 | Control flow: `if`, `while`, `for`, `loop`, `break`, `continue`, `defer` | done |
| 4 | Composite types: structs, enums and `match`, optionals and errors, interfaces and generics | done |
| 5 | Runtime: lists, maps and sets, classes with ARC, interfaces as values | done |
| 6 | Standard library: strings, `std.math`, `std.io`, `std.fs`, `std.time`, formats | done |
| 7 | Tools: test runner, formatter, manifest and lock file, language server | done |
| 8 | Interop: C ABI, generated headers, first bindings | in progress |
| 9 | Concurrency: scheduler, channels, `scope`, `Sendable` | planned |
| 10 | Metaprogramming: attributes, derives, decorators, `comptime` | planned |
| 11 | Production: fuzzing, sanitizers, audit, benchmarks, compatibility, distribution | planned |

Structured recursion (`recur`) is a separate track, described [below](#structured-recursion).

### Phase 4: composite types

| Part | Content | Status |
| ---- | ------- | ------ |
| 4a | structs and methods | done |
| 4b | enums and `match` | done |
| 4c | optionals and errors: `?T`, `!T`, `?`, `if let` | done |
| 4d | interfaces and generics | done |

### Phase 5: runtime

| Part | Content | Status |
| ---- | ------- | ------ |
| 5a | lists: `[]T`, indexing, slices, `for` over lists | done |
| 5b | maps and sets | done |
| 5c | classes with ARC: `init`, `deinit`, `weak`, shared references | done |
| 5d | interfaces as the type of a value | done |

Known limits, to be lifted later: cycles of strong references are not collected (use `weak`), and generic classes
report `E0299`.

### Phase 6: standard library

| Part | Content | Status |
| ---- | ------- | ------ |
| 6a | string methods: `contains`, `split`, `join`, `trim`, `replace`, `reverse`, ... | done |
| 6b | `import std.x` and `std.math` | done |
| 6c | `std.io` and `std.fs`: streams, files, errors as `!T` | done |
| 6d | string indexing, slicing and iteration; formats in interpolation (`{x:.2}`) | done |
| 6e | `std.time`: a `Duration` type for literals like `5s`, clocks, `sleep` | done |

After these, the design also lists `std.collections`, `std.net`, `std.http` and `std.sync`; they are
not scheduled yet. `std.json` was added later, with `std.strings`.

### Phase 7: tools

| Part | Content | Status |
| ---- | ------- | ------ |
| 7a | `harpia test`: `@test fn`, `assert`, `assert_eq`, each test in a process of its own | done |
| 7b | `harpia fmt` and `harpia fmt --check`, keeping comments | done |
| 7c | `harpia.toml`, `harpia new` / `init`, and the commands on the project when given no file | done |
| 7c2 | projects of several files: `import ./api`, qualified (`api.fetch`, `api.Client`); a folder is a module | done |
| 7d | language server `harpia lsp`: errors as you type, hover with types, go to definition | done |
| 7e | language server: formatting (`harpia fmt` on the open file), completion, hover and definition for members | done |

### Phase 8: interop

| Part | Content | Status |
| ---- | ------- | ------ |
| 8a | calling C: `extern "c" fn`, C types and pointers, `unsafe`, strings lent to C, `[link]` | done |
| 8b | exporting: `extern "c" fn` with a body, `harpia build --lib` for a `.a` / `.so`, a generated `.h`, `c_new_string` | done |
| 8c | callbacks: a function or a lambda that captures nothing, given to C as a function pointer | done |
| 8d | pointers you can read and write: `read`, `write`, `offset`, `elem_size`, `cast_*` | done |
| 8e | C structs across the boundary: `extern "c" struct`, by value and by pointer | done |

Bindings for other languages (`harpia bind`) come after, as the design says.

Known limits of 8a to 8e: no varargs, no callbacks with state and none that C gives to Harpia, no arrays, unions or bit
fields in C structs, and nothing but C types and C structs across the boundary in either direction: a list needs a
contract of its own.

Known limit of 7b, to be lifted later: lines are not wrapped at 100 columns (the formatter keeps the author's line
breaks). The alignment of `match` arrows, `=` and trailing comments was added by decision 0023.

## Structured recursion

A separate track, planned for after phase 6 ([decision 0006](decisions/0006-structured-recursion.md)):

| Part | Content | Status |
| ---- | ------- | ------ |
| R1 | `recur(...)`: restart the current function with new arguments, as a checked loop in the generated C | done |
| R2 | `harpia inspect <file> --recursion`: recursion kind, tail position, pending operations | done |
| R3 | `@tailrec`, with attributes (phase 10) | planned |

`@pure`, `@memoize`, `@stackless`, `@bottom_up`, `@parallel` and `rec` are not planned; the decision says why.

## Secrets

A separate track ([decision 0008](decisions/0008-secrets.md)): credentials as a protected type that cannot be
printed or written by accident.

| Part | Content | Status |
| ---- | ------- | ------ |
| S1 | `Secret[string]` and `std.secrets` (environment variables): no printing, interpolation or `==`, `.expose()`, wiped on release | done |
| S2 | `harpia secrets` CLI, an encrypted vault (`age`), `harpia run --env <name>`; after the manifest (phase 7) | planned |
| S3 | `@secret` and `@env` on struct fields, generating `load()`; with attributes (phase 10) | planned |
| S4 | `harpia secrets scan` and a lint for literals that look like keys; with the tools (phase 7) | planned |

Teams, rotation, audit, OS keyrings and cloud providers are not planned; the decision says why.

## Direction

Who the language is for and why is in [decision 0015](decisions/0015-positioning.md): libraries with a C ABI first,
then tools and services. The order of the work, each item its own pull request:

1. The C boundary: callbacks (done, 8c), readable pointers (done, 8d), structs across it (done, 8e). Tuples (decision 0019) are done. Nested named functions (0018) are done. `std.env` is done. `std.json` (with `std.strings`) is done. Next: HTTP.
2. A base for HTTP (client, then server); `std.json` is done.
3. Concurrency (phase 9).
4. Packages: `[dependencies]` and a lock file.
5. Version 1.0 with a compatibility promise.
6. A static site built from `docs/`, in English, with a table of what works and what does not.

Ideas taken from the owner's earlier libraries, and what was left out, are in
[decision 0016](decisions/0016-ideas-from-earlier-libraries.md).

A backend for the JVM is not planned.

## Not scheduled

Features the parser reads but no phase has delivered. The compiler reports each as `E0299` and says it is not
scheduled yet.

- `char` and the sized number types (`i32`, `u8`, `f32`, ...).
- Destructuring: `let ... else`, patterns in `for`, assigning several values at once, nested tuples and names in `|`
  patterns. (`let (a, b) = ...` and tuple patterns in `match` are done: decision 0019.)
- Dependencies on other packages (`[dependencies]` in `harpia.toml`) and a lock file.
- Generic methods, generic classes, generic interfaces and default methods in interfaces.
- `init` and `deinit` outside classes.
- Unicode-aware `upper` and `lower`.
- `std.collections`, `std.net`, `std.http`, `std.sync`, and a `std.fmt` module (formats live in
  interpolation since 6d).
- Hiding fields and methods with `pub` (items of a module are checked, the members of a struct are not), and module
  paths for the standard library's types.
- A step in slices (`xs[::-1]`), `+` on lists, fixed-size arrays `[N]T`.
