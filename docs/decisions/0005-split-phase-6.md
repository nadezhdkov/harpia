# 0005: Split phase 6 into pull requests

Date: 2026-12-06. Status: accepted.

## Context

Phase 6 of the roadmap is the standard library: strings, math, I/O, files, time, JSON, formatting. It also needs
the module system (`import std.math`), which no earlier phase built. Like phases 4 and 5, it is too big for one
pull request.

## Decision

| Part | Content | Status |
| ---- | ------- | ------ |
| 6a | string methods: `contains`, `split`, `join`, `trim`, `replace`, ... | done (pull request open) |
| 6b | `import std.x` and module paths; `std.math` | done (pull request open) |
| 6c | `std.io` and `std.fs` (streams, files, `!T` errors) | planned |
| 6d | `std.time` durations, string indexing and iteration, `std.fmt` | planned |

String methods come first because they need no modules: they are built-in methods like the list and map ones.

## Consequences

- Each part leaves the compiler working and tested; `E0299` keeps naming phase 6 for what is still missing.
- Methods that belong to a built-in type are implemented in the checker and the runtime, not in whope code,
  until the standard library can be written in whope itself.
