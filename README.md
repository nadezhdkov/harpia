# whope

whope is a statically typed, compiled programming language: as easy to learn as Go,
with Swift-style memory management (ARC), Rust-style enums and errors, and a C ABI
for working with C, Rust, Go, Python, Java and Kotlin.

```whope
fn main() {
    let name = input("What's your name? ")
    print("Hello, {name}!")
}
```

> **Status:** roadmap phase 6, part 1 of 4. whope compiles small programs to native executables
> through C: variables, functions, `int` / `float` / `bool` / `string`, operators, `print`,
> control flow (`if`, `while`, `for`, `loop`, `break`, `continue`, `defer`), structs with
> methods, enums with `match`, optionals and errors (`?T`, `!T`), generics and interfaces, lists, maps and sets, classes with reference counting, interfaces as value types, string methods. The parser already reads the whole language; the compiler names the roadmap phase
> that brings each feature it does not support yet.

The language design lives in the *whope — Language Design v0.3* document.

## Build

Requires Rust 1.85 or newer (edition 2024) and a C compiler (clang or gcc).

```sh
cargo build --release
./target/release/whope run examples/hello.wh
```

`make help` lists the common tasks (`make check` runs formatting, lints and tests).

## Usage

```text
whope run <file.wh> [args...]         compile and run a program
whope build <file.wh> [-o <output>]   compile a program to an executable
whope check <file.wh>                 report errors without compiling
whope inspect <file.wh> --tokens      print the tokens
whope inspect <file.wh> --ast         print the syntax tree
whope inspect <file.wh> --hir         print the checked program, with types
whope inspect <file.wh> --emit-c      print the generated C
whope --version
```

The C compiler is `$WHOPE_CC`, else `$CC`, else the first of `cc`, `clang` and `gcc` found.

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

Errors carry a code, a location and a hint:

```text
error[E0201]: cannot add `int` and `float`
 --> bad.wh:2:17
  |
2 |     let total = 1 + 2.5
  |                 ^^^^^^^
  = help: convert one side so both match: `float(x)` or `int(x)`
```

## Documentation

| Topic | Where |
| ----- | ----- |
| What the language accepts today | [docs/language/reference.md](docs/language/reference.md) |
| Error codes | [docs/language/error-codes.md](docs/language/error-codes.md) |
| How the compiler is built | [docs/architecture/overview.md](docs/architecture/overview.md) |
| How we work (phases, branches, pull requests) | [docs/development/workflow.md](docs/development/workflow.md) |
| Tests | [docs/development/testing.md](docs/development/testing.md) |
| Decisions | [docs/decisions/](docs/decisions/) |
| Changelog | [changelog/](changelog/) |
| Instructions for Claude and other agents | [CLAUDE.md](CLAUDE.md), [AGENTS.md](AGENTS.md), [.claude/](.claude/) |
| Portuguese (pt-BR) | [docs/pt-BR/](docs/pt-BR/README.md) |

English is the main language of the documentation; `docs/pt-BR/` mirrors it in Portuguese. When
the two differ, the English one is right, and the Portuguese one should be fixed.

## Roadmap

1. **Lexer, parser and AST** ← done
2. **Minimal compiler: variables, functions, `print`, C output** ← done
3. **Control flow: `if`, `while`, `for`, `loop`, `break`, `continue`, `defer`** ← done
4. Structs, enums and `match`, optionals and errors, interfaces and generics ← done
5. Runtime: lists (**5a, done**), maps and sets (**5b, done**), classes and ARC (**5c, done**), interfaces as values (**5d, done**)
6. Standard library: string methods (**6a, done**), modules and math (6b), io and files (6c), time and formatting (6d); then tooling, interop, concurrency, attributes
7. Structured recursion: `recur` and `inspect --recursion` (see [ADR 0006](docs/decisions/0006-structured-recursion.md)), `@tailrec` with attributes
