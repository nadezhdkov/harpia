# 0013: Exporting to C

Date: 2026-12-07. Status: accepted.

## Context

The second half of phase 8: C calls Harpia. [Decision 0012](0012-calling-c.md) made the types that cross, who owns a
string and how the C side is kept apart from the system headers. The owner chose, for the contract at the boundary,
"only C types", the same as in the other direction.

## Decision

- **An exported function is an `extern "c" fn` with a body.** Same keyword as the calls to C, so the same types,
  the same errors (E0312) and the same formatter; the body is what tells the direction. No attribute is needed, and
  none exists yet (phase 10).
- **Only C types cross**, and strings are `*c_char`. A parameter belongs to the caller: the function reads it with
  `c_string`, which copies. A returned string is made by `c_new_string(s)` with `malloc`, and the caller gives it back
  with `harpia_free`, which the header declares and the library defines. `malloc` and `free` live in the same library,
  so a program built with another C runtime (Windows) cannot free it with its own `free`: that is why the library
  has its own function for it. `c_free` is the same in Harpia code.
- **The name is the name in C.** Two exports cannot share one (E0313), and `harpia_free` is reserved. A prefix is the
  author's job, as in any C library; the compiler adds none.
- **One translation unit holds the functions, another the C names.** An exported function is `hp_fn_<name>` in the
  program's unit (not `static`); the unit with no system header defines the C name as a wrapper. A program can then
  export `abs` or `time` without clashing with the headers the runtime includes, the same reason as in 0012. The
  wrapper calls `hp_lib_ready()` first, which runs `hp_init()` once (the console set-up on Windows), so a library
  needs no `init` call. The cost is a call through a wrapper.
- **`harpia build --lib`** compiles both units with `-fPIC` and archives them (`ar rcs`, `libname.a`), or links them
  with `-shared` (`libname.so`, `.dylib`, `.dll`) with the libraries of `[link]`. It writes the header beside the
  library, `name.h`, with include guards and `extern "C"`. In a project the files go to `target/`, named after the
  package. `--header` and `-o` change where.
- **A library has no `main`.** `harpia check` and the language server accept a file that exports, `harpia run` and
  `harpia build` say to use `--lib` (E0212), and a library that exports nothing is E0314. A program with a `main` can
  also export, and still runs.

## Consequences

- Lists, structs, callbacks and a `{pointer, length}` string do not cross. Each is a contract of its own (who frees,
  what a list of structs looks like in C) and waits for a reason.
- The library holds the runtime and starts it lazily and **not thread-safely**: two threads calling for the first time
  at once is a race. Threads are not in the language yet.
- Reference counting inside a library is as in a program: what Harpia makes it frees. What it hands out with
  `c_new_string` is the caller's.
- `harpia bind` (bindings for other languages) can read the header the compiler already writes.
