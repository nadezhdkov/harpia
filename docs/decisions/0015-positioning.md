# 0015: Who Harpia is for, and what comes first

Date: 2026-12-07. Status: accepted.

## Context

Harpia is meant for real projects, not only for learning. A language that is only "simpler" is not adopted: people
adopt one that has a clear reason, that already has what their project needs, and that is cheap to bet on. The
question came up again when looking at other young languages (Kof, which targets the JVM): should Harpia run on a
virtual machine to get a large library for free?

## Decision

- **Stay on C.** Harpia compiles to readable C and a native executable, with no virtual machine and no garbage
  collector. A JVM backend is not planned. It would trade the differences below for a problem Java already solves,
  and it has no equivalent for `unsafe`, `extern "c"` or the wiping of `Secret`. It can be reconsidered if a
  concrete need appears.
- **The pitch**: a small, predictable language for the code that must not surprise: tools, services and libraries
  that become one binary and talk to C without ceremony.
- **What sets it apart**, all of it already in the compiler: `?T` and `!T` instead of `null` and exceptions;
  predictable memory without a collector; C in both directions (calling C libraries, and building a library with a
  C header that C, C++, Python or Rust can use); `Secret[string]`, which keeps a credential out of logs by type;
  built-in `test`, `fmt` and `lsp`.
- **Two audiences, in this order.** First **libraries with a C ABI**: they are served by what exists. Then
  **tools and services**.
- **Order of the work**, each item its own pull request:
  1. Finish the C boundary: callbacks from C into Harpia, and structs across it.
  2. `std.json` and a base for HTTP (client first, then server).
  3. Concurrency (phase 9), without which a server cannot serve two connections at once.
  4. Packages: `[dependencies]` and a lock file.
  5. A 1.0 with a compatibility promise.
  6. A static site (English) built from `docs/`, with a table that says what works and what does not.
- **No claim without a measure.** Nothing says "faster than X" or "smaller than X" until a benchmark in the repository
  shows it.

## Consequences

- The roadmap lists this order under "Direction", and the README says who the language is for and what it is not
  yet.
- There is no playground in the browser for now: it would need an interpreter, and Harpia compiles. The site says so.
- A feature that does not serve the two audiences waits, even when it is easy.
