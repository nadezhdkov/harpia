# 0006: Structured recursion: `recur` first, annotations later

Date: 2026-12-06. Status: accepted.

Source: the RFC "Harpia — Structured Recursion v0.3" (a design note kept outside the repository). This record keeps
the parts we will build and says why the rest waits.

## Context

Plain recursion works today. Tail calls happen to be eliminated by `cc -O2`, which is luck, not a language
guarantee: a build without optimisation, or a function with a pending `defer` or a class local to release, would
grow the stack. The RFC proposes explicit strategies the compiler can verify.

## Decision

Build, in this order, after phase 6:

| Part | Content |
| ---- | ------- |
| R1 | `recur(...)`: restarts the current function with new arguments; the compiler checks it and emits a loop |
| R2 | `harpia inspect <file> --recursion`: recursion kind, tail position, pending operations |
| R3 | `@tailrec`: every recursive call of the function must be a tail call; arrives with attributes (phase 10) |

Rules for `recur`:

- Only in tail position: the call's value is the value of the function and nothing is left to do after it. Anything
  else is an error with a help that suggests an accumulator (`E0401`, invalid recursive position).
- Arguments are evaluated first, in the order written, then assigned to the parameters at once (through
  temporaries). Named arguments and defaults work as in a call; arity and types are checked.
- Only the current function. Mutual recursion is not covered.
- The emitted C is an explicit loop, so the guarantee does not depend on the C compiler.
- `recur` is rejected when something would still have to run before the function returns: a pending `defer` or a
  class value held by a local that must be released. This keeps the order of cleanup the same as with a call.
- `recur` does not promise termination or constant memory overall, only constant stack for the recursion.

Questions of the RFC that this record answers:

- `recur` and `@tailrec` do not both need to exist; `recur` is built first and `@tailrec` reuses its tail-position
  check later.
- `when` does not replace `match`; the language already has `match` and `if` as expressions, so no new keyword.
- `rec` (declarative recursion) is not built.

## Amendment (2026-12-07, R1)

The two errors follow the checker's numbering instead of `E0401`: `E0255` for a `recur` outside tail position and
`E0256` for a `recur` past a pending `defer` or while a variable holds an object. Objects made while computing
the arguments are released before the jump, so they are not a reason to reject `recur`. `recur` is a built-in
name, like `print`: a function cannot be called `recur`, a variable can.

## Not now

`@pure`, `@memoize` (need effect analysis, key hashing and a cache policy), `@stackless`, `@bottom_up` and
`@parallel` (need concurrency and attributes, or are research). They stay in the RFC; each would get its own record
when its prerequisites exist.

## Consequences

- Deep recursion becomes something a program can rely on, and it is testable (a run test with a depth no stack
  survives).
- The checker gets a tail-position analysis that `@tailrec` reuses.
- Phase 6 continues first (6b: modules and `std.math`).
