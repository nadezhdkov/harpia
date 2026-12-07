# 0012: Calling C

Date: 2026-12-07. Status: accepted.

## Context

Phase 8 is the C ABI: Harpia calls C, and C calls Harpia. The owner chose to split it: 8a calls C, 8b exports (a library
and a header). The design asks for C-compatible types to cross directly, strings and lists to need a pointer and
a length with a contract of who owns the memory, and FFI to stay behind explicit `unsafe`. The parser already read
`extern "c" fn`, `*T` and `unsafe { }`; the checker answered E0299 to all three.

## Decision

- **C types are types of their own**: `c_char`, `c_int`, `c_uint`, `c_long`, `c_ulong`, `c_size`, `c_float`,
  `c_double` and pointers to them (`*c_char`, `*c_void`). `int` is always 64 bits and `float` a `double`, so neither
  can stand for a C `int` or a `float`: the sizes C has differ by machine (`long`), and a silent conversion at the
  boundary is where FFI loses data. A C number has no arithmetic; `int(x)` and `c_int(n)` convert, and a number
  written in the program is accepted where a C number is wanted, so `abs(-5)` reads as C does. Pointers point to
  C types only: no pointers to structs, no pointers to pointers, no arithmetic, no dereference.
- **A `string` is lent, not passed.** A `*c_char` parameter takes a `string`: C gets a copy with a NUL at its end,
  a counted temporary of the statement like any other string the emitter makes, so it is released at the statement's
  end, `return` and `break` included. C must not keep the pointer. The other way, `c_string(p)` copies what a
  `*c_char` points to. This is the contract the design asks for with the simplest owner there is: Harpia owns what
  Harpia makes, C owns what C makes. Lists and structs do not cross.
- **`unsafe` is lexical and on the call.** Calling an `extern` function or `c_string` outside `unsafe { }` is
  E0310. A safe function can wrap the unsafe call: that is the point of the block, and how a binding is made.
- **The C functions are declared in a unit of their own.** The runtime includes system headers, so a program that
  declares `strlen` as `size_t strlen(char *)` would clash with `const char *` of `<string.h>`; asking the user for
  the header (as Nim does) or for `const` is a worse language. The generated file holds two units: compiled with
  `-DHARPIA_EXTERN_UNIT` it has only `stddef.h`, the C functions as the program declared them and a wrapper for each
  (`hp_fn_strlen`); compiled normally it calls the wrappers, whose names clash with nothing. The driver builds the
  object of the first and links it into the second. `--emit-c` still shows one file. The cost is a call through a
  wrapper that the C compiler is free to inline within the unit, not across them.
- **Libraries are in the manifest**: `[link] libs` and `paths` (relative to the project), turned into `-l` and `-L`.
  A file outside a project uses `$HARPIA_LDFLAGS`, as `$HARPIA_CFLAGS` already works. A failed link says where
  libraries are asked for. Finding libraries (`pkg-config`) is for a later decision.
- **Names**: an `extern` function in a module is a name of the module (`native.abs`), and C still knows it by its own.

## Consequences

- Varargs (`printf`), callbacks, C structs and unions, and `const`-ness are not expressed. Each needs a
  decision of its own.
- `unsafe` blocks also exist for 8b and for what raw pointers will need later.
- Declaring a C function with the wrong types is undefined behaviour, as in any FFI; the `unsafe` is where that is
  accepted.
