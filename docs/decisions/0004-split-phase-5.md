# 0004: Split phase 5 into four pull requests

Date: 2026-12-06. Status: accepted.

## Context

Phase 5 of the roadmap is the runtime: lists, maps, classes with ARC and `weak`, and values of interface type.
It touches memory management, which every earlier phase left out. One pull request would be too big to review.

## Decision

| Part | Content | Status |
| ---- | ------- | ------ |
| 5a | lists: `[]T`, indexing, slices, `for` over lists, `push` / `pop` / `len` | merged (#10) |
| 5b | maps and sets: `map[K, V]`, `set[T]` | done |
| 5c | classes with ARC: `init`, `deinit`, `weak`, shared references | merged (#12) |
| 5d | interfaces as the type of a value, over classes | done (pull request open) |

Lists come first and have value semantics: the emitter copies a list when a variable is read as a value. This needs
no reference counting, so it can land before ARC; once classes exist (5c), lists can move to copy-on-write.

## Consequences

- Each part leaves the compiler working and tested.
- Until 5c nothing is freed; the programs the tests run are short-lived.
- `E0299` keeps naming the phase of each feature that is still missing.
