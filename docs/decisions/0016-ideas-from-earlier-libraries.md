# 0016: Ideas taken from earlier libraries

Date: 2026-12-07. Status: accepted as a list of candidates, nothing is built by this decision.

## Context

The owner wrote four libraries before whope: JToolBox and Obsidian (Java), Axiom (Java, born from an audit of the first
two) and Arkhe (Python). Their READMEs and Axiom's architecture document were read to find ideas for whope. They are
ideas, not code to port: whope compiles to C and has no JVM, no reflection and no garbage collector.

## Decision

Candidates, each one its own pull request when its turn comes, and where it fits in the order of
[decision 0015](0015-positioning.md):

| Idea | Origin | Where it fits |
| ---- | ------ | ------------- |
| Typed environment and `.env`: `env.get_int("PORT")`, `env.require("DB_URL")` returning `!T`, `${key:default}` inside values | Obsidian `@Env`, Axiom dotenv, Arkhe `env` | with `std.json` and HTTP; it is the loader that `@secret` (phase 10) will use |
| Explicit overflow: `checked_`, `wrapping_` and `saturating_` arithmetic, and reading and writing bytes with endianness | Axiom numeric | with the C boundary and `std.json` |
| `retry` with backoff and `timeout` over a function that returns `!T`; cooperative cancellation | Obsidian Promise (`RetryPolicy`, `CancellationToken`) | `std.http`; cancellation shapes `scope` in phase 9 |
| Console input that returns `!T` instead of failing, with a source that a test can replace | Obsidian `Scan` | `std.io`, with `whope test` |
| Time-ordered identifiers (UUIDv7, ULID) and CSV (RFC 4180) | Axiom id, csv | after `std.json` |
| Derives and decorators: `@derive(Eq, Hash, Debug)`, `@builder`, a copy with changed fields | Arkhe Komodo | phase 10, generated at compile time |
| `@memo` for pure functions | Axiom `Memoized` | phase 10 |

Rules kept from Axiom's audit:

- A module sits in a graph with no cycles, and depends on another only on purpose.
- The language says when to use `?T` (absence) and when `!T` (a failure with a cause). It goes in
  `docs/language/`, not left implicit.
- A dependency is added only with a use that is confirmed, and listed in the pull request.

Left out on purpose: a dependency-injection container, an HTTP server or ORM inside the standard library beyond what
0015 plans, runtime reflection (`comptime` replaces it), persistent collections (not before a benchmark), a game
engine, a database toolkit and money types (these are packages, not the standard library). The audit named the
scope of JToolBox (its own container, server, JDBC template and test runner) as its largest mistake.

## Consequences

- The standard library stays small, and each item above is justified by a use in a tool or a service.
- Nothing here changes the compiler or the language today; each item gets its own decision when it starts.
