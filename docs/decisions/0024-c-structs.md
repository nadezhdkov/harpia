# 0024: C structs across the boundary

Date: 2026-12-07. Status: accepted.

## Context

With callbacks (0021) and readable pointers (0022) the missing piece of the C boundary was the struct: `div` gives
back a `div_t`, `gmtime` a `struct tm *`, `qsort` sorts an array of them. A Harpia `struct` cannot cross, because its
layout is the compiler's and C does not know it.

## Decision

- **`extern "c" struct Name { x: c_int, ... }` declares the layout of a struct C defines.** The fields are written in
  the order C has them. Harpia emits the same `typedef` in the unit that talks to C and in its own, so the compiler
  never includes the library's header: the program says what it needs, as it does for functions.
- **Fields are C types, pointers (`*c_char`, `*Other`) and other `extern "c"` structs.** Not `string`, lists, `int`:
  those have no layout in C (E0343, with the same message for a default value, generics, `implements` and methods).
- **It is a value.** It is built as any struct (`Point(x: c_int(1), y: c_int(2))`), copied on assignment, its fields are
  read and written with `.`, and it can be compared with `==` and shown by `print`, whose fields are shown as numbers
  (`print` still refuses a lone `c_int`: the struct has to be explicit about its fields, a bare C number is not).
- **It crosses by value** as a parameter or result of an `extern "c" fn`, and in a function exported to C.
- **`*Name` is a pointer to it** (`Type::CStructPtr`). `none`, `is_null`, `read`, `write`, `offset(n)` and `elem_size()`
  work as for `*c_int` (0022); `*Name` is accepted where `*c_void` is wanted. The other way is `p.cast_Name()`, in
  `unsafe`, as `cast_int()` is. Reading through a null pointer panics.
- **Not in this decision**: fields that are arrays (`char name[16]`), bit fields, unions, packed or aligned structs, and
  structs that contain themselves through a pointer to a name declared later. A layout the compiler cannot write
  as plain `typedef struct { ... }` is not supported (E0299 when it is met).

## Alternatives

- **Read the C header** (`import c "time.h"`): the exact layout, and the compiler would need a C parser or a C compiler
  at check time. Too heavy for this phase; the language server and the checker stay independent of a C toolchain.
- **A Harpia `struct` with an attribute** (`@c struct`): no new syntax, but the rules for a C struct differ enough (only C
  fields, no methods) that a reader should see it on the line.
- **Accessing fields through the pointer** (`p.x`): shorter, and hides a dereference. `p.read().x` shows the read, and
  `unsafe` stays where the memory is touched.

## Consequences

- `qsort` of an array of structs, `gmtime`, `div`: the C library can be used without a line of C.
- The header of a library (`build --lib`) has the typedefs of the structs, and `typedef hp_s_Name Name;` so that C code
  writes the name the program gave. A C struct whose name clashes with a type of the C user's own is their choice to avoid.
- A mistake in the layout (a wrong order or a missing field) is not seen by the compiler: it is the declaration's
  contract, as the signature of an `extern "c" fn` is.
