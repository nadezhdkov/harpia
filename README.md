<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/harpia-banner-light.svg">
    <img src="docs/assets/harpia-banner-light.svg" alt="Harpia: a statically typed language that compiles to native code through C" width="960">
  </picture>
</p>

<h3 align="center">A small, strict language that compiles to native code.<br>Learn it in an afternoon; let the compiler catch the rest.</h3>

<p align="center">
  <a href="#quick-start">Quick start</a>&nbsp;·&nbsp;
  <a href="#the-language">The language</a>&nbsp;·&nbsp;
  <a href="#the-compiler">The compiler</a>&nbsp;·&nbsp;
  <a href="docs/roadmap.md">Roadmap</a>&nbsp;·&nbsp;
  <a href="docs/decisions/">Decisions</a>
</p>

<p align="center">
  <a href="https://github.com/nadezhdkov/harpia/actions/workflows/ci.yml"><img src="https://github.com/nadezhdkov/harpia/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/status-phase%207%20in%20progress-38bdf8" alt="Status: phase 7 in progress">
  <img src="https://img.shields.io/badge/rust-%E2%89%A5%201.85-dea584?logo=rust&logoColor=white" alt="Rust 1.85 or later">
  <img src="https://img.shields.io/badge/backend-C11-64748b" alt="Backend: C11">
  <img src="https://img.shields.io/badge/ARC-no%20GC-34d399" alt="Reference counted, no garbage collector">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-a78bfa" alt="License: MIT"></a>
</p>

Harpia is a statically typed language for programs that should be **easy to write, hard to get wrong and plain to
run**: command-line tools, services and libraries. A `.hp` file compiles to readable C, and the system C compiler
turns it into a native executable with no virtual machine and no garbage collector.

```harpia
struct User {
    name: string
    age: int
}

// Might be missing: the type says so, and the caller must check.
fn find(users: []User, name: string) -> ?User {
    for u in users {
        if u.name == name { return u }
    }
    return none
}

// Might fail: the error is part of the type, not an exception.
fn average_age(users: []User) -> !float {
    if users.len == 0 { return error("no users") }
    var total = 0
    for u in users { total += u.age }
    return float(total) / float(users.len)
}

fn main() -> !void {
    let users = [User(name: "Ana", age: 20), User(name: "Bia", age: 31)]
    if let bia = find(users, "Bia") {
        print("{bia.name} is {bia.age}")
    }
    let average = average_age(users)?    // `?` passes the error up
    print("average age: {average:.1}")
}

@test
fn nobody_is_found_in_an_empty_list() {
    assert_eq(find([], "Ana"), none)
}
```

## What Harpia stands for

1. **Learnable in an afternoon.** A small syntax with one clear way to do common things. `print`, `input`, lists,
   maps and string interpolation need no imports, so a first program is a few lines and reads like what it does.
2. **Nothing hidden in a signature.** There is no `null` and there are no exceptions. A value that may be missing
   is a `?T`, an operation that may fail returns a `!T`, and `match` must cover every case. Reading a function's
   type tells you what can go wrong.
3. **Mistakes stop the program; they never corrupt it.** Integer overflow, division by zero and an index out of
   range end the program with a clear `panic:` message. The generated C is kept free of undefined behaviour, and
   CI runs the test programs under AddressSanitizer, UBSan and leak detection.
4. **Memory you can predict.** Structs, enums, lists and maps are values, copied when assigned. Classes are
   references counted at run time (ARC), so an object is freed, and its `deinit` runs, at a moment you can point
   to. There is no collector and no pause.
5. **A compiler you can look inside.** `harpia inspect` prints every stage (tokens, syntax tree, typed program,
   generated C), and every error has a code, a precise location and a hint about what to do.
6. **Promises the compiler can check.** A feature exists when the compiler can verify it: `recur` guarantees a
   constant stack or reports why it cannot, `@test` functions are checked like any code, and the planned
   `Secret[T]` makes printing a password a compile error rather than a code-review comment.

**Who it is for.** First, people who write **libraries** that others call from C, C++, Python or Rust: Harpia calls C
libraries and builds a `.a`/`.so` with a C header. Then people who write **tools and services** that should be one
binary, with errors in the types and credentials that cannot reach a log. Harpia stays on C: there is no virtual
machine to run on ([decision 0015](docs/decisions/0015-positioning.md)).

**What Harpia is not:** it has no class inheritance (interfaces instead), no garbage collector, virtual machine or
JIT, no `null`, no exceptions and no macros that rewrite code. And it is not ready for production yet: the language
is built in public, phase by phase, and the [roadmap](docs/roadmap.md) says what works today.

> [!NOTE]
> **Status: roadmap phases 1 to 6 are done, and phase 7 (tools) is in progress.** The compiler handles real
> programs today: structs, enums and `match`, optionals and errors, generics and interfaces, lists, maps and sets,
> classes with reference counting, string methods and formats, durations, `std.math`, `std.io`, `std.fs` and
> `std.time`, structured recursion with `recur`, and `harpia test`. The parser already reads the whole language;
> what the compiler does not support yet is reported as `E0299`, naming the phase that brings it. Details:
> [language reference](docs/language/reference.md).

## Quick start

```sh
cargo build --release
./target/release/harpia run examples/hello.hp
```

```harpia
fn main() {
    let name = input("What's your name? ")
    print("Hello, {name}!")
}
```

Needs Rust 1.85 or newer (edition 2024) and a C compiler: clang or gcc on Linux and macOS, MinGW-w64 gcc or clang
on Windows (MSVC's `cl` is not supported). CI runs the tests on all three systems. `make help` lists the common tasks;
`make check` runs formatting, lints and tests.

## The language

A longer tour, with enums, classes and collections, is in [`examples/tour.hp`](examples/tour.hp):

```harpia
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

Errors explain themselves:

```text
error[E0201]: cannot add `int` and `float`
 --> bad.hp:2:17
  |
2 |     let total = 1 + 2.5
  |                 ^^^^^^^
  = help: convert one side so both match: `float(x)` or `int(x)`
```

Everything the compiler accepts today is in the [language reference](docs/language/reference.md).

## The compiler

```text
harpia run <file.hp> [args...]         compile and run a program
harpia build <file.hp> [-o <output>]   compile a program to an executable
harpia build --lib [--shared] <file.hp>  build the functions it exports to C as a library, with a C header
harpia check <file.hp>                 report errors without compiling
harpia test <file.hp> [filter]         run the `@test` functions
harpia inspect <file.hp> --tokens      print the tokens
harpia inspect <file.hp> --ast         print the syntax tree
harpia inspect <file.hp> --hir         print the checked program, with types
harpia inspect <file.hp> --emit-c      print the generated C
harpia inspect <file.hp> --recursion   print which functions recurse, and what each recursive call leaves pending
harpia --version
```

The C compiler is `$HARPIA_CC`, else `$CC`, else the first of `cc`, `clang` and `gcc` found; `$HARPIA_CFLAGS` adds
flags to it (`HARPIA_CFLAGS="-fsanitize=address" harpia run x.hp`). The pipeline is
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

</details>

## Meet the harpy eagle

<p align="center"><img src="docs/assets/harpia-mascot.png" alt="The Harpia mascot: a harpy eagle with its crest raised, in black and white" width="220"></p>

Harpia is named after the harpy eagle (*Harpia harpyja*, the *gavião-real*), the largest eagle of the Brazilian
forests: a patient hunter with a sharp eye that does not miss. The language wants the same from your code: to see the
mistake before the program runs.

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
Structured recursion has `recur` and `harpia inspect --recursion`. Phase 7, the tools, is in progress: `harpia test`
is done, and the formatter, projects and a language server come next. After them: interop with C, concurrency,
metaprogramming, protected secrets and production hardening.

The full plan, with the parts of each phase and their status, is in [docs/roadmap.md](docs/roadmap.md).
