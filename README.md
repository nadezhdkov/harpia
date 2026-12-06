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

> **Status:** roadmap phase 4, part 2 of 4. whope compiles small programs to native executables
> through C: variables, functions, `int` / `float` / `bool` / `string`, operators, `print`,
> control flow (`if`, `while`, `for`, `loop`, `break`, `continue`, `defer`), structs with
> methods, and enums with `match`. Optionals and errors are next. The parser already reads the whole language; the compiler names the roadmap phase
> that brings each feature it does not support yet.

The language design lives in the *whope — Language Design v0.3* document.

## Build

Requires Rust 1.85 or newer (edition 2024) and a C compiler (clang or gcc).

```sh
cargo build --release
./target/release/whope run examples/hello.wh
```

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

## What compiles today

```whope
const LIMIT = 2 ** 10                    // computed at compile time

fn area(r: float) -> float = 3.14159 * r ** 2.0

fn greet(name: string, greeting: string = "Hello") {
    print("{greeting}, {name}!")
}

fn main() {
    var total = 0
    total += LIMIT
    greet(greeting: "Hi", name: "Ana")   // named arguments, any order
    print(area(2.0), total, total > 1000, sep: " | ")
    let age = input("Age? ")
}
```

- Types `int` (64-bit), `float` (64-bit), `bool`, `string`; no implicit conversions:
  `float(x)`, `int(x)` (drops the fraction) and `string(x)` convert.
- `let`, `var` and `const`; `+=` and friends; parameters with defaults; named arguments.
- Arithmetic on `int` stops the program with a `panic:` message on overflow and on division
  by zero (exit code 101). `float` follows IEEE 754.
- `+` joins strings; `==` and `<` compare them byte by byte; `"{expr}"` interpolates.
- `print(values..., sep: " ", end: "\n")` and `input(prompt)`.
- Arguments and operands run left to right, in the order they are written.
- Strings built at run time are not freed yet; ARC arrives in phase 5.

### Control flow

```whope
fn first_square_over(limit: int) -> int {
    var i = 0
    loop {
        if i * i > limit { return i }
        i += 1
    }
}

fn main() {
    for i in 1..=15 {                     // `..` excludes the end, `..=` includes it
        if i % 3 == 0 { continue }
        print(i)
    }
    defer print("bye")                     // runs when main ends, however it ends
    let size = if first_square_over(50) > 5 { "big" } else { "small" }
    let code = loop {
        let line = input("> ")
        if line != "" { break line }      // a `loop` gives the value of its `break`
    }
}
```

- `if` / `else if` / `else` is a statement or, with an `else`, a value: each branch ends with
  a value of the same type. A branch that leaves (`return`, `break`, `continue`) fits any type.
- Conditions are `bool`; `if x` with an `int` or `string` is an error, not a truthiness test.
- `while cond { }`, and `loop { }` that repeats until `break`; `break value` gives a `loop` a value.
- `for i in a..b` and `for i in a..=b` over `int`, `for _ in` to repeat. The end is computed
  once; the loop variable cannot change; ranges running backwards are empty.
- `defer` runs code when its block ends: at the last line and at every `return`, `break` and
  `continue` that leaves it, last `defer` first. A `return` value is computed before it runs.
  A `panic` stops the program without running it.
- A function with a return type must `return` on every path: the checker follows `if`/`else`
  and `loop`, and knows that a `while` or `for` may run zero times.

### Structs

```whope
struct Account {
    owner: string
    balance: float = 0.0                  // a default: the field can be left out

    fn summary() -> string = "{self.owner}: {self.balance}"

    mut fn deposit(amount: float) {       // `mut fn` may change `self`
        self.balance += amount
    }
}

fn main() {
    var account = Account(owner: "Ana")   // or positional: Account("Ana", 10.0)
    account.deposit(100.0)
    let copy = account                    // a copy: structs are values
    print(account)                        // Account(owner: "Ana", balance: 100.0)
    print(copy == account)                // true: `==` compares every field
}
```

- A struct is a value: assigning it, passing it or returning it copies it.
- Create one by naming it with its fields, by name or in order; defaults fill the rest.
- Methods reach fields through `self`. A `fn` method sees a copy; a `mut fn` changes the
  value it is called on, so it needs a `var` (or `self` in another `mut fn`).
- Fields of a `var` can change, nested too: `line.from.x += 1`. Fields of a `let`, a parameter
  or a `for` variable cannot.
- `==` and `!=` compare field by field; `print` and interpolation show `Name(field: value, ...)`.
- A struct cannot hold itself, even through another struct: its size would be infinite.
  Generic structs and `implements` arrive later in phase 4; `init`, `deinit` and classes in
  phase 5.

### Enums and `match`

```whope
enum Shape {
    Circle(radius: float)
    Rect(width: float, height: float)
    Dot                                   // a variant without data

    fn area() -> float = match self {
        Circle(r) => 3.14 * r * r
        Rect(w, h) => w * h
        Dot => 0.0
    }
}

fn grade(score: int) -> string = match score {
    90..=100 => "A"
    60..90 => "pass"
    0 | 1 => "zero"
    n if n < 0 => "invalid"
    _ => "fail"
}

fn main() {
    let shape = Shape.Rect(width: 2.0, height: 3.0)
    print(shape, shape.area())            // Rect(width: 2.0, height: 3.0) 6.0
    print(shape == Shape.Dot)             // false
}
```

- A variant is built as `Enum.Variant`, with its fields by name or in order when it has any.
  An enum is a value, like a struct, and `==` compares the variant and its fields.
- `match` is an expression: every arm gives a value of the same type (or none, as a statement).
  The first arm that fits runs; an arm may end in `if condition` to add a guard.
- Patterns: `_`, a name that takes the value, a literal (`int`, `bool`, `string`), a range
  (`1..=9`, `1..9`), a variant with a pattern per field (`Circle(r)`, `Shape.Rect(_, h)`), a
  `const`, and `a | b` (without names). Inside a `match` on an enum, a variant may be written
  without its enum name.
- A `match` must cover every case, or the program does not compile; arms with a guard do not
  count. A capitalised name that is not a variant is an error, not a new variable.
- An enum cannot hold itself, even through another type. Generic enums arrive later in phase 4.
  Methods work as in structs, but `mut fn` on an enum cannot assign `self` yet.

## Statements and line breaks

A line break ends a statement, except when:

- it is inside `( )` or `[ ]`;
- the line ends with `(`, `[`, `{`, `,`, `.`, `:`, `=`, `->`, `=>`, a binary operator, `and` or `or`;
- the next line starts with `.` or `?.` (a method chain).

```whope
let total = price +
            tax                       // continues: the line ends with +

let sum = items
    .filter(x => x > 0)               // continues: the line starts with .
    .sum()

let file = fs.open(path)?             // ends here: postfix ? can end a statement
```

## Operator precedence

Loosest first. Comparisons cannot be chained: write `a < b and b < c`.

| Operators | Associativity |
| --------- | ------------- |
| `or` | left |
| `and` | left |
| `not` (prefix) | |
| `==` `!=` `<` `<=` `>` `>=` `in` `not in` `is` | none |
| `??` | right |
| `..` `..=` | left |
| `\|` | left |
| `^` | left |
| `&` | left |
| `<<` `>>` | left |
| `+` `-` | left |
| `*` `/` `%` | left |
| `-` `~` (prefix), `await`, `spawn` | |
| `**` | right |
| calls, `.field`, `?.field`, `[index]`, postfix `?` | left |

`{` after `=>`, `spawn` or `defer` starts a block; anywhere else an expression starts it
is a map literal (`{}` is an empty map).

## Layout

```text
src/
  main.rs         the whope command
  driver.rs       the pipeline, and the C compiler call
  lexer.rs        source text to tokens
  token.rs        token kinds, keywords, operators
  parser.rs       tokens to syntax tree
  ast.rs          syntax tree types
  sema.rs         name resolution and type checking: syntax tree to HIR
  hir.rs          the checked program, every expression typed
  cgen.rs         HIR to C
  runtime/        the C runtime pasted into every program
  ast_print.rs    output of `whope inspect --ast`
  hir_print.rs    output of `whope inspect --hir`
  tree.rs         tree printing shared by both
  span.rs         byte spans, line and column lookup
  diagnostic.rs   error codes and rendering
  inspect.rs      output of `whope inspect`
tests/
  golden.rs       golden tests runner
  lexer/          *.wh inputs with expected *.tokens output
  parser/         *.wh inputs with expected *.ast output
  check/          *.wh inputs with expected *.hir output (or errors)
  run/            programs with their expected output (*.out) and input (*.in)
examples/         small whope programs
```

## Tests

```sh
cargo test
```

The golden tests compare `whope inspect` output with the `.tokens`, `.ast` and `.hir` files,
and compile and run each program in `tests/run`, comparing what it prints (and, when it fails,
its error output and exit code) with the `.out` file. Another test cuts every test program at
every character and checks the parser and checker never crash or hang.
After an intended change, regenerate them and review the diff:

```sh
WHOPE_BLESS=1 cargo test --test golden
git diff tests/
```

## Error codes

| Code  | Meaning |
| ----- | ------- |
| E0101 | Unterminated string |
| E0102 | Unexpected character |
| E0103 | Invalid number (missing digits, unknown suffix) |
| E0104 | Unknown or invalid escape |
| E0105 | Unmatched `}` in a string |
| E0106 | Unterminated block comment |
| E0107 | Unmatched or unclosed bracket |
| E0108 | Invalid character literal |
| E0109 | Empty or unterminated interpolation |
| E0110 | Expected a specific token |
| E0111 | Expected an expression |
| E0112 | Expected a type |
| E0113 | Expected a pattern |
| E0114 | Expected a declaration at the top level |
| E0115 | Two statements on one line without `;` |
| E0116 | Assignment to something that is not a variable, field or element |
| E0117 | Chained comparison |
| E0118 | Positional argument after a named argument |
| E0201 | Operator used on types it does not work on |
| E0202 | Value of the wrong type |
| E0203 | Unknown name |
| E0204 | Unknown type |
| E0205 | Wrong number of arguments or fields |
| E0206 | Change to a `let`, a parameter, a `const`, a function, or `self` outside `mut fn` |
| E0207 | Name declared twice |
| E0208 | Function can end without returning its value |
| E0209 | Call of something that is not a function, or a function used as a value |
| E0210 | Integer literal too large for `int` |
| E0211 | `const` not computable at compile time |
| E0212 | Missing or invalid `main` |
| E0213 | Function, method or struct defined twice, or named like a built-in |
| E0214 | Use of something with no value: a call that returns nothing, a `loop` without `break value` |
| E0215 | Unknown or repeated named argument |
| E0216 | `break` or `continue` outside a loop |
| E0217 | `break` with a value in a `while` or `for` loop |
| E0218 | Branches of an `if`, or `break`s of a `loop`, with different types |
| E0219 | `if` without `else` used as a value |
| E0220 | `return`, `break` or `continue` leaving a `defer` |
| E0221 | `for` over something that is not a range |
| E0222 | Unknown field or method, or a field used as a method (or the reverse) |
| E0223 | Struct or enum that contains itself |
| E0224 | `self` outside a method |
| E0225 | `float` used as a pattern |
| E0226 | `match` without arms |
| E0227 | `match` that does not cover every case |
| E0228 | Variant pattern with the wrong number of fields |
| E0229 | Field in an enum |
| E0230 | Range pattern that matches nothing |
| E0299 | Feature not supported yet (names the roadmap phase that adds it) |

## Roadmap

1. **Lexer, parser and AST** ← done
2. **Minimal compiler: variables, functions, `print`, C output** ← done
3. **Control flow: `if`, `while`, `for`, `loop`, `break`, `continue`, `defer`** ← done
4. Structs (**done**), enums and `match` (**done**), optionals and errors, interfaces and generics
5. Runtime: classes, ARC, strings, lists, maps
6. Standard library, then tooling, interop, concurrency, attributes
