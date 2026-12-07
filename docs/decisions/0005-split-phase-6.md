# 0005: Split phase 6 into pull requests

Date: 2026-12-06. Status: accepted.

## Context

Phase 6 of the roadmap is the standard library: strings, math, I/O, files, time, JSON, formatting. It also needs
the module system (`import std.math`), which no earlier phase built. Like phases 4 and 5, it is too big for one
pull request.

## Decision

| Part | Content | Status |
| ---- | ------- | ------ |
| 6a | string methods: `contains`, `split`, `join`, `trim`, `replace`, ... | merged (#15) |
| 6b | `import std.x` and module paths; `std.math` | merged (#17) |
| 6c | `std.io` and `std.fs` (streams, files, `!T` errors) | merged (#20) |
| 6d | string indexing, slicing and iteration; formats in interpolation (`{x:.2}`) | merged (#21) |
| 6e | `std.time`: a `Duration` type for literals like `5s`, clocks, `sleep` | done (pull request open) |

String methods come first because they need no modules: they are built-in methods like the list and map ones.

### Amendment (6d)

`std.time` moved from 6d to a part of its own, 6e: it needs a new built-in type for durations, which the other
items do not. Formatting is built into interpolation (`"{x:.2}"`) rather than a `std.fmt.format` function with a
template: the format sits next to its value, the checker can match each format with the type of its value, and
it adds no variadic function. A `std.fmt` module is not scheduled.

## Consequences

- Each part leaves the compiler working and tested; `E0299` keeps naming phase 6 for what is still missing.
- Methods that belong to a built-in type are implemented in the checker and the runtime, not in Harpia code,
  until the standard library can be written in Harpia itself.
