# 0019: Tuples and destructuring, for returning several values

Date: 2026-12-07. Status: proposed (the owner asked for the proposal; nothing is built yet).

## Context

A function that has to give back two things (a minimum and a maximum, a status and a body) needs a `struct` today,
with a name and fields declared far from the use. The parser already reads tuple types, tuple expressions and
destructuring, and the checker answers E0299 ("Not scheduled" in the roadmap). The owner also asked about returning
an error together with a value. That one exists: `!T`, with `?` and `match` on `Ok` and `Err`.

## Decision

- **Errors stay `!T`.** A function does not return `(value, error)` as Go does: nothing would force the caller to
  look at the error. A value and an error together is `!(A, B)`: a pair, or an error.
- **Tuples are small and unnamed**: `(int, string)`, written `(a, b)`. From two to four elements; more than that is a
  `struct` with names (E0299-style error that says so).
- **They are taken apart by destructuring, not by position**: `let (lo, hi) = min_max(xs)`, `let (_, body) = get(url)?`,
  and in `for k, v in map`. There is no `t.0`. A tuple used whole (passed, returned, stored in a list or a field) is
  allowed; its fields cannot be read one by one without destructuring.
- **The rules of 0017 apply**: every name bound by a tuple pattern must be read or written `_`.
- **Value semantics, like a struct.** A tuple is copied when read as a value (with the counted fields counted), compared
  with `==` field by field when every element can be compared, and printed as `(1, "a")`.
- **Not in the first version**: tuples nested in tuples, tuples as map keys, destructuring in function parameters,
  assigning several values at once (`a, b = b, a`).
- **In the compiler**: a `Tuple` type in `hir.rs` and `hir_print.rs`, checked in `sema.rs`, one generated C struct per
  distinct tuple type in `cgen.rs`, like optionals and results. The parser changes only if it reads something wrongly.

## Alternatives

- **Only structs** (today): clear, but heavy for a pair, and every library that returns `(status, body)` would
  declare a type for it.
- **Named tuples** (`(lo: int, hi: int)`): they are structs written inline; not worth a second way.
- **Multiple returns as a separate feature** (Go style): it is a tuple that cannot be stored, which is harder to
  explain than the tuple.

## Consequences

- Roadmap order: after callbacks from C and before `std.json` and HTTP, which return pairs all the time.
- `docs/language/` gets a section, and E0299 for tuples and destructuring leaves "Not scheduled".
