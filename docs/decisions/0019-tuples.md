# 0019: Tuples and destructuring, for returning several values

Date: 2026-12-07. Status: accepted, built in 0.0.41 (the owner asked for the proposal and then for the work to go on).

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
- **Taken apart in three places**: `let (a, b) = value` (and `var`), and tuple patterns in `match` and `if let`
  (`Ok((n, s))`, `(1, top)`), where the exhaustiveness check treats a tuple as one constructor.
- **Not in the first version**: tuples nested in tuples, tuples as map keys, destructuring in function parameters or
  in `for` (`for (a, b) in pairs` cannot be told from `for i, x in list`: write `for p in pairs { let (a, b) = p }`),
  `const (a, b) = ...`, assigning several values at once (`a, b = b, a`), and the empty tuple.
- **In the compiler**: a tuple is an anonymous struct. The checker makes one `StructDef` for each distinct list of
  element types (`is_tuple`, fields `_0`, `_1`, ..., named `(int, string)` in messages), so copying, counting,
  `==`, `print` and the generated C come from what structs already have; only the text `(1, "a")` is its own.
  `let (a, b) = v` becomes a hidden temporary and a `let` for each name (`Pat::Tuple` for patterns). The parser does
  not change: it already read all of it.

## Alternatives

- **Only structs** (today): clear, but heavy for a pair, and every library that returns `(status, body)` would
  declare a type for it.
- **Named tuples** (`(lo: int, hi: int)`): they are structs written inline; not worth a second way.
- **Multiple returns as a separate feature** (Go style): it is a tuple that cannot be stored, which is harder to
  explain than the tuple.

## Consequences

- Roadmap order: after callbacks from C and before `std.json` and HTTP, which return pairs all the time.
- `docs/language/` gets a section, and E0299 for tuples and destructuring leaves "Not scheduled".
