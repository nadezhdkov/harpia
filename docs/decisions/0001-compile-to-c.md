# 0001: Compile to C

Date: 2026-12-05. Status: accepted.

## Context

Harpia needs to produce fast native executables and, later, talk to C, Rust, Go, Python, Java and Kotlin through
the C ABI. Writing a native back end (code generation, optimisation, linking for each platform) would take far
longer than the language itself.

## Decision

The compiler emits one C11 file and calls the system C compiler. The runtime is a C header pasted at the top of
the output.

## Consequences

- Optimisation, linking and every supported platform come from `clang` or `gcc`.
- Interop with C is natural; the C ABI is already the target.
- A C compiler must be installed to build Harpia programs.
- The generated C must be readable (`harpia inspect --emit-c`) and must never trigger undefined behaviour:
  overflow, division by zero and evaluation order are handled in the emitter and the runtime.
- Source locations in C compiler errors do not map back to `.hp` files, so the checker has to catch every
  mistake first.
