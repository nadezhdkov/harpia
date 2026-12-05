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

> **Status:** roadmap phase 1. The lexer and parser exist: whope can read a program and show
> its syntax tree, but nothing compiles or runs yet.

The language design lives in the *whope — Language Design v0.3* document.

## Build

Requires Rust 1.85 or newer (edition 2024).

```sh
cargo build --release
./target/release/whope inspect examples/hello.wh --tokens
```

## Usage

```text
whope inspect <file.wh> --tokens    print the tokens of a file
whope inspect <file.wh> --ast       print the syntax tree of a file
whope --version
```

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

Errors carry a code, a location and a hint:

```text
error[E0101]: unterminated string
 --> bad.wh:2:5
  |
2 |     "abc
  |     ^^^^
  = help: close it with `"` on the same line
```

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
  lexer.rs        source text to tokens
  token.rs        token kinds, keywords, operators
  parser.rs       tokens to syntax tree
  ast.rs          syntax tree types
  ast_print.rs    output of `whope inspect --ast`
  span.rs         byte spans, line and column lookup
  diagnostic.rs   error codes and rendering
  inspect.rs      output of `whope inspect`
tests/
  golden.rs       golden tests runner
  lexer/          *.wh inputs with expected *.tokens output
  parser/         *.wh inputs with expected *.ast output
examples/         small whope programs
```

## Tests

```sh
cargo test
```

The golden tests compare `whope inspect` output with the `.tokens` and `.ast` files. Another
test cuts every example at every character and checks the parser never crashes or hangs.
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

## Roadmap

1. **Lexer, parser and AST** ← done
2. Minimal compiler: variables, functions, `print`, C output
3. Control flow
4. Structs, enums, `match`, interfaces, generics, optionals, errors
5. Runtime: classes, ARC, strings, lists, maps
6. Standard library, then tooling, interop, concurrency, attributes
