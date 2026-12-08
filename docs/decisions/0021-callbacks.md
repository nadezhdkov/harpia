# 0021: Harpia functions given to C as callbacks

Date: 2026-12-07. Status: accepted.

## Context

C libraries ask for functions: `signal` takes a handler, `atexit` a function to run at the end, and most APIs have a
`void (*callback)(...)`. Lambdas (0014) made a function a value, but a value of a function type is a closure, a
function pointer with a counted environment, which C cannot call. The boundary of 0012 lets only C types cross.

## Decision

- **A callback is written as a function type of C types**: `fn(c_int)`, `fn(c_int, *c_char) -> c_int`. In an
  `extern "c" fn` declaration, a parameter of such a type is a C function pointer. A function type with any other
  type in it is E0312, as any other type that does not cross.
- **What can be given**: the name of a function (`signal(2, on_signal)`) or a lambda written in the call
  (`signal(2, (s: c_int) => ...)`), when it **captures nothing**. A lambda that uses a variable of the function around
  it is E0340: a C function pointer has nowhere to keep it. A variable that holds a function is E0341: the checker has
  to see the function to know it captures nothing. The state of a callback lives where C keeps it, behind a pointer.
- **In the generated C**: the lambda is a function with a hidden environment parameter, so each callback gets a small
  `static` function with the signature C wants that calls it with a null environment (`hp_cb_on_signal`). The type is
  a `typedef` (`hp_cbt_0`) that both units of the file have, and the HIR has an expression of its own,
  `CCallback`, so a callback is never counted or copied as a closure.
- **A panic inside a callback ends the program**, as anywhere else (exit code 101): there is no unwinding through C
  frames.
- **Not in this decision**: a function that C gives to Harpia (a library that takes a callback, or a function pointer
  as the result of a C function, E0312 with a help that says so), and callbacks with state.

## Consequences

- Useful at once with callbacks of C numbers (`signal`, `atexit`, timers, handlers). A callback that receives a pointer
  can only pass it on until pointers can be read: **8d** adds `read`, `write` and `offset` on typed pointers in
  `unsafe`, and structs across the boundary. Until then the type of a `void *user_data` is `*c_void` and can be given
  back to C only.
- Roadmap: 8c (this) is done; 8d is next in the C boundary.
