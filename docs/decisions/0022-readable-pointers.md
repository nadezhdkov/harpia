# 0022: Pointers that can be read, written and moved

Date: 2026-12-07. Status: accepted.

## Context

Until now a C pointer was something to give back to C: no dereference, no arithmetic (0012). That is enough for a
handle, and not for a callback such as the comparator of `qsort`, whose arguments are pointers to the elements, or
for a buffer from `malloc`. Reading memory is where C code loses safety, so it stays behind `unsafe`.

## Decision

- **Methods on the pointer, in `unsafe`**: `p.read()` gives the C value, `p.write(v)` stores one, and `p.offset(n)`
  is the pointer `n` elements further (negative goes back). They exist for `*c_char`, `*c_int`, `*c_double` and the
  other typed pointers; the element is the C type, with the arithmetic rules of C numbers (`int(x)` to compute).
  No operator: `*p` and `p + 1` would look like safe code, and the method names say what happens.
- **`*c_void` points to nothing in particular**, so it has none of them (E0342): it is converted first with
  `p.cast_int()`, `p.cast_char()`, `p.cast_double()`, ... , one for each C type, including `cast_void()`. The
  conversion needs `unsafe` because it says what the memory holds, which C cannot check. The other way is implicit,
  as in C: a `*c_int` is accepted where a `*c_void` is wanted.
- **`p.elem_size()`** is the size in bytes of what the pointer points to (`size_t`), so a program never writes `4`
  for an `int` that C may make a different size. It needs no `unsafe`: it reads nothing.
- **A null pointer stops the program**: `read` and `write` check it and panic (exit code 101), instead of the
  crash C gives. Everything else about the memory is C's: the bounds are not known, and reading past a buffer is
  undefined behaviour inside `unsafe`, as in any FFI.
- **In the generated C**: a cast and a dereference (`(*(int *)hp_nn(p))`), with `hp_nn` the null check of the runtime;
  `offset` is pointer arithmetic on the typed pointer. No new C types.

## Alternatives

- **Operators** (`*p`, `p[i]`, `p + 1`): shorter, but they read as ordinary code, and the unsafe parts of a program
  should be easy to see.
- **Slices of C memory** (`{pointer, length}`): the right thing for lists across the boundary, with a contract of who
  owns the memory; that is a decision of its own.
- **Reading structs** (`p.read()` on `*Point`): needs C structs, the next part (8e).

## Consequences

- A callback that receives pointers can now do something with them: `qsort` with a comparator written in Harpia works.
- Roadmap: 8d (this) is done; 8e, structs across the boundary, is next.
