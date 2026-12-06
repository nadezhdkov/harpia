# 0003: Split phase 4 into four pull requests

Date: 2026-12-05. Status: accepted.

## Context

Phase 4 of the roadmap is large: structs, enums and `match`, optionals and errors, interfaces and generics. One
pull request would be too big to review and would hide design mistakes.

## Decision

| Part | Content | Status |
| ---- | ------- | ------ |
| 4a | structs and methods | merged (#3) |
| 4b | enums and `match` | merged (#4) |
| 4c | optionals and errors: `?T`, `!T`, `?`, `if let` | done (pull request open) |
| 4d | interfaces and generics | done (pull request open) |

## Consequences

- Each part leaves the compiler working and tested.
- Features that need a later part (`if let` for optionals, generic enums) are reported as `E0299` with the phase
  that brings them, until that part lands.
