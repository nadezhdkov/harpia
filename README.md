<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/banner-light.svg">
    <img src="docs/assets/banner-dark.svg" alt="whope: a statically typed language that compiles to native code through C" width="960">
  </picture>
</p>

<h3 align="center">As easy to learn as Go, with Swift-style memory management and Rust-style enums and errors.<br>Write <code>.wh</code>, get a native executable.</h3>

<p align="center">
  <a href="#quick-start">Quick start</a>&nbsp;·&nbsp;
  <a href="#the-language">The language</a>&nbsp;·&nbsp;
  <a href="#the-compiler">The compiler</a>&nbsp;·&nbsp;
  <a href="docs/roadmap.md">Roadmap</a>&nbsp;·&nbsp;
  <a href="docs/decisions/">Decisions</a>
</p>

<p align="center">
  <a href="https://github.com/nadezhdkov/whope/actions/workflows/ci.yml"><img src="https://github.com/nadezhdkov/whope/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/status-phase%206%20done-38bdf8" alt="Status: phase 6 done">
  <img src="https://img.shields.io/badge/rust-%E2%89%A5%201.85-dea584?logo=rust&logoColor=white" alt="Rust 1.85 or later">
  <img src="https://img.shields.io/badge/backend-C11-64748b" alt="Backend: C11">
  <img src="https://img.shields.io/badge/ARC-no%20GC-34d399" alt="Reference counted, no garbage collector">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-a78bfa" alt="License: MIT"></a>
</p>

whope is a **statically typed, compiled language** written as a Rust compiler: `.wh` source goes to C, and the
system C compiler makes the executable. It has a small syntax, no garbage collector (classes are reference counted),
enums with `match`, optionals and errors as types (`?T`, `!T`), generics, interfaces, and a C ABI planned for
working with C, Rust, Go, Python, Java and Kotlin.

> [!NOTE]
> **Status: roadmap phases 1 to 6 done.** The compiler handles real programs today: variables, functions,
> control flow, structs, enums and `match`, optionals and errors, generics and interfaces, lists, maps and sets,
> classes with reference counting, interfaces as value types, string methods, indexing and formats, durations, and the `std.math`, `std.io`, `std.fs` and `std.time` modules. The parser already reads the
> whole language; what the compiler does not support yet is reported as `E0299`, naming the roadmap phase that
> brings it. Details: [language reference](docs/language/reference.md).

## Quick start

```sh
cargo build --release
./target/release/whope run examples/hello.wh
```

```whope
fn main() {
    let name = input("What's your name? ")
    print("Hello, {name}!")
}
```

Needs Rust 1.85 or newer (edition 2024) and a C compiler: clang or gcc on Linux and macOS, MinGW-w64 gcc or clang
on Windows (MSVC's `cl` is not supported). CI runs the tests on all three systems. `make help` lists the common tasks;
`make check` runs formatting, lints and tests.

## The language

A taste of what compiles today ([`examples/tour.wh`](examples/tour.wh)):

```whope
enum Shape {
    Circle(radius: float)
    Rect(w: float, h: float)
}

fn area(s: Shape) -> float = match s {
    Circle(r) => 3.14159 * r ** 2.0
    Rect(w, h) => w * h
}

class Counter {
    count: int = 0
    mut fn bump() { self.count += 1 }
    deinit { print("counter freed at {self.count}") }
}

fn main() {
    print(area(Shape.Circle(radius: 2.0)), area(Shape.Rect(w: 3.0, h: 4.0)))
    let c = Counter()
    c.bump()
    c.bump()
    let words = "ana,bia,carol".split(",")
    print(words.join(" | "), "hope".reverse())
    var ages = {"Ana": 20}
    ages["Bia"] = 30
    if let age = ages.get("Bia") { print(age) }
}
```

- **Values and references.** Structs, enums, lists and maps are values, copied on assignment. Classes are
  references to heap objects counted by ARC: `init`, `deinit`, and `weak` fields for back links.
- **Errors are types.** `?T` for a value that may be missing, `!T` for one that may fail, `?` to pass either up.
- **Safe by default.** Integer overflow, division by zero and out-of-range indexes stop the program with a
  `panic:` message, and the compiler keeps the generated C free of undefined behaviour.
- **Helpful errors.** Every error has a code, a location and, when possible, a hint.

```text
error[E0201]: cannot add `int` and `float`
 --> bad.wh:2:17
  |
2 |     let total = 1 + 2.5
  |                 ^^^^^^^
  = help: convert one side so both match: `float(x)` or `int(x)`
```

## The compiler

```text
whope run <file.wh> [args...]         compile and run a program
whope build <file.wh> [-o <output>]   compile a program to an executable
whope check <file.wh>                 report errors without compiling
whope test <file.wh> [filter]         run the `@test` functions
whope inspect <file.wh> --tokens      print the tokens
whope inspect <file.wh> --ast         print the syntax tree
whope inspect <file.wh> --hir         print the checked program, with types
whope inspect <file.wh> --emit-c      print the generated C
whope inspect <file.wh> --recursion   print which functions recurse, and what each recursive call leaves pending
whope --version
```

The C compiler is `$WHOPE_CC`, else `$CC`, else the first of `cc`, `clang` and `gcc` found; `$WHOPE_CFLAGS` adds
flags to it (`WHOPE_CFLAGS="-fsanitize=address" whope run x.wh`). The pipeline is
lexer, parser, checker, HIR, C emitter; see [how the compiler is built](docs/architecture/overview.md).

<details>
<summary><b>What <code>inspect</code> prints</b></summary>

`--tokens` output:

```text
1:1     FN
1:4     IDENT(main)
1:8     LPAREN
...
3:11    STRING("Hello, " {IDENT(name)} "!")
```

`--ast` output:

```text
Fn main
  Block
    Let(name, Call(Name(input), Str("What's your name? ")))
    Call(Name(print), Str("Hello, ", Name(name), "!"))
```

`--hir` output, after names are resolved and types checked:

```text
Fn add(a: int, b: int) -> int
  Return(+:int(a, b))

Fn main()
  Var total: int(call add:int(1, 2))
  print(interpolate("total: ", total), sep(" "), end("\n"))
```

`--recursion` output: each function that recurses, its kind, and for each call whether it is a tail call or what
is still pending when it returns:

```text
factorial: direct recursion, linear, not tail recursive
  6:16   factorial(n - 1): not a tail call; pending: `*`
sum_to: direct recursion, linear, tail recursive
  10:67  sum_to(n - 1, acc + n): tail call; `recur` would make it a loop
fib: direct recursion, branching (more than one call per step), not tail recursive
  15:10  fib(n - 1): not a tail call; pending: `+`
  15:23  fib(n - 2): not a tail call; pending: `+`
```

Errors carry a code, a location and a hint:

```text
error[E0201]: cannot add `int` and `float`
 --> bad.wh:2:17
  |
2 |     let total = 1 + 2.5
  |                 ^^^^^^^
  = help: convert one side so both match: `float(x)` or `int(x)`
```

</details>

## Meet Hope

<p align="center"><img src="docs/assets/hope.png" alt="Hope, the whope mascot: a chibi with white and blue hair chewing a blade of grass, resting on the letters WH" width="220"></p>

Hope is the mascot of whope. The `wh` is in the name, and she is already on top of it, chewing a blade of grass
while the compiler works.

## Documentation

| Topic | Where |
| ----- | ----- |
| What the language accepts today | [docs/language/reference.md](docs/language/reference.md) |
| Error codes | [docs/language/error-codes.md](docs/language/error-codes.md) |
| How the compiler is built | [docs/architecture/overview.md](docs/architecture/overview.md) |
| How we work (phases, branches, pull requests) | [docs/development/workflow.md](docs/development/workflow.md) |
| Tests | [docs/development/testing.md](docs/development/testing.md) |
| Roadmap | [docs/roadmap.md](docs/roadmap.md) |
| Decisions | [docs/decisions/](docs/decisions/) |
| Changelog | [changelog/](changelog/) |
| Instructions for Claude and other agents | [CLAUDE.md](CLAUDE.md), [AGENTS.md](AGENTS.md), [.claude/](.claude/) |
| Portuguese (pt-BR) | [docs/pt-BR/](docs/pt-BR/README.md) |

English is the main language of the documentation; `docs/pt-BR/` mirrors it in Portuguese. When
the two differ, the English one is right, and the Portuguese one should be fixed.

## Roadmap

Phases 1 to 6 are done: foundations, a minimal compiler, control flow, composite types, the runtime (lists,
maps, classes with ARC, interfaces) and the first standard library (strings, math, files, input and output, time).
Structured recursion has `recur` and `whope inspect --recursion`; next come tools, interop, concurrency,
metaprogramming and production hardening.

The full plan, with the parts of each phase and their status, is in [docs/roadmap.md](docs/roadmap.md).
