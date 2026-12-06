# Language reference

What the compiler accepts today. The language grows phase by phase (see the [roadmap](../../README.md#roadmap));
anything the parser reads but the compiler does not support yet is reported as `E0299`, naming the phase that adds it.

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
