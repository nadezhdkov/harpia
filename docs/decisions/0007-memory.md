# 0007: Memory: reference counting for everything

Date: 2026-12-07. Status: accepted.

## Context

Classes were reference counted since phase 5c, but strings, lists and maps were never freed: a program that
builds text in a loop grew without limit (a loop of 200 000 iterations reached 540 MB). Objects inside structs,
enums, lists and maps were not released either. The language promises no garbage collector.

## Decision

Everything with memory of its own is reference counted, with one model:

- Strings, lists, maps and sets keep their contents in counted buffers: a header (`hp_hdr`) with the count, then
  the data. A `hp_str` is `(pointer, length, count pointer)`; a literal has no count and is never freed, and a
  substring (`trim`, `split`, `s[a:b]`) shares its parent's buffer.
- A struct, enum, optional or result is counted through what it holds: the compiler writes `hp_retain_X` and
  `hp_release_X` for each such type; for a list or map they count the buffer, and the last release lets go of the
  elements and frees it.
- In generated code every value is either borrowed (a variable, a literal) or owned by a temporary released at
  the end of its statement. Storing a value takes a count; leaving a scope, overwriting, `clear`, `remove` and
  `pop` give one back.
- Lists and maps keep value semantics by copying when a variable is read as a value, as before, so a buffer is
  only ever changed through the one variable that owns it. The runtime checks this (`hp_unique`) and panics
  with an internal error otherwise, instead of corrupting memory.
- Text for `print`, interpolation and `string(x)` is built in one buffer (`hp_buf`, `hp_put_*`) instead of
  nested concatenations.
- A `panic` leaves at once (`_Exit`): nothing is released, no `deinit` runs.
- CI runs every run test under AddressSanitizer, UBSan and LeakSanitizer (`HARPIA_CFLAGS`), so a leak or a memory
  error fails the build.

## Consequences

- Memory stays flat in long-running loops (the same 200 000-iteration program: 12.5 MB) and programs got
  faster, since nothing piles up.
- Cycles of strong object references are still never freed; `weak` is the answer, as before.
- Copying a list on every read is still the price of value semantics. Copy-on-write (share the buffer, copy on
  the first change) would remove most copies and fits this model: the count is already there. It is an
  optimisation for later, not a change to the language.
- `recur` makes the function own its parameters (a count for each, released on the way out), so it works with
  strings, lists and maps; objects remain excluded (E0256) to keep the order of `deinit` the same as with a call.
