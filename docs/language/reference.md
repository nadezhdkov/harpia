# Language reference

What the compiler accepts today. The language grows phase by phase (see the [roadmap](../roadmap.md));
anything the parser reads but the compiler does not support yet is reported as `E0299`, naming the phase that adds it.

## What compiles today

```harpia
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
- `let _ = value` computes the value and throws it away: for a result ignored on purpose, such as an error
  (`let _ = fs.remove(path)`). `let _: T = value` also checks the type. The value must exist (E0214), and `var _`
  and `const _` are an error (E0258).
- **A name that nothing reads is an error** (E0333): a `let`, a `var`, the variable of a `for` and a name bound by a
  pattern (`Ok(v)`, `if let v = ...`). Only reading counts: `n = 1` and `n += 1` do not, and changing a part of a
  variable (`p.x = 1`, `xs[0] = 1`) does. To keep a value without a name, write `_`: `let _ = f()`, `for _ in 0..3`,
  `Shape.Rect(w, _)`. Parameters, top-level names and fields are not checked: they are the interface of a function and
  of a module. When a function already has another error, its unused names are not reported.
- Arithmetic on `int` stops the program with a `panic:` message on overflow and on division
  by zero (exit code 101). `float` follows IEEE 754.
- `+` joins strings; `==` and `<` compare them byte by byte; `"{expr}"` interpolates.
- `print(values..., sep: " ", end: "\n")` and `input(prompt)`.
- Arguments and operands run left to right, in the order they are written.
- Memory is managed by reference counting, without a garbage collector: a string, list, map or object is freed
  as soon as the last value using it goes away. Only cycles of objects need care (see Classes).

### Control flow

```harpia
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

### Recursion with `recur`

```harpia
fn fib(n: int, a: int = 0, b: int = 1) -> int {
    if n == 0 { return a }
    return recur(n - 1, b, a + b)        // starts `fib` again with these arguments
}

fn gcd(a: int, b: int) -> int = match b {
    0 => a
    _ => recur(b, a % b)
}

fn main() {
    print(fib(90), gcd(1071, 462))
}
```

- `recur(args)` starts the current function over with new arguments. It is compiled to a jump, so the stack does
  not grow: a depth of millions works, with or without the C compiler's optimisation. Plain recursive calls still
  work and still use the stack.
- The arguments are checked as in a call to the function: count, types, named arguments and defaults. They are
  computed first, left to right, and only then given to the parameters, so `recur(b: a, a: b)` swaps.
- `recur` must be in tail position: it is the last thing the function does, as `return recur(...)`, as the last
  statement, or as the value of the last `if`, `match` or block. Its value cannot be used, stored or held in a
  loop (E0255); carry results in an extra parameter, an accumulator.
- `recur` cannot jump past a pending `defer`, nor while a parameter or a local holds an object,
  directly or inside a struct, enum, optional, list or map (E0256). Objects
  made while computing the arguments are released before the jump.
- In a method, `self` stays the same. Only the current function can be restarted; mutual recursion is not covered.
  `recur` promises a constant stack, not that the function ends.
- `harpia inspect <file.hp> --recursion` lists the functions that recurse (directly, with others, or through an
  interface method), whether each is linear or branching and tail recursive, and for every recursive call whether
  it is a tail call or what is still pending when it returns (an operator, storing the value, a loop, a `defer`,
  releasing an object). It says when `recur` would turn a tail call into a loop, and why not when it cannot.

### Structs

```harpia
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
- A struct cannot hold itself, even through another struct: its size would be infinite. Through a list or a map it
  can (`children: []Node`), since those hold their elements elsewhere.
  Structs have no `init` or `deinit`; those belong to classes.

### Tuples

A tuple groups two to four values without declaring a type: `(int, string)` is the type, `(1, "a")` the value. It is
how a function gives back more than one thing, and it is taken apart by destructuring, not by position: there is no
`pair.0`.

```harpia
fn min_max(xs: []int) -> (int, int) {
    var lo = xs[0]
    var hi = xs[0]
    for x in xs {
        if x < lo { lo = x }
        if x > hi { hi = x }
    }
    return (lo, hi)
}

fn main() {
    let (lo, hi) = min_max([3, 9, 1])
    print(lo, hi)                       // 1 9
    let (_, second) = ("ana", 30)
    match min_max([4, 8]) {
        (4, top) => print("from four to", top)
        _ => print("other")
    }
}
```

- `let (a, b) = value` and `var (a, b) = value` bind one name for each element; `_` skips one. The names follow the
  rule of unused names (E0333). The number of names must be the tuple's (E0345).
- Tuple patterns work in `match`, `if let` and inside `Some(...)`, `Ok(...)`: `Ok((n, text))`. Each part is a name, a
  literal or `_`.
- A tuple is a value like a struct: copied on assignment, compared with `==` when its elements can be, shown by
  `print` as `(1, "a")`, stored in fields, lists, maps, optionals and results (`!(int, string)`).
- Errors stay `!T`: a value together with an error is `!(A, B)`, not `(value, error)`.
- Two to four elements (E0344); more than that, or names, is a `struct`.
- Not yet: nested tuples (`(a, (b, c))`), tuples as map keys, tuple patterns in `for` (write `for p in pairs { let (a, b) = p }`),
  `const (a, b)`, assigning several values at once, the empty tuple.

### Enums and `match`

```harpia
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
- An enum cannot hold itself directly, or through a struct or an optional: its size would be infinite. Through a list
  or a map it can, which is how a tree is written (`Node(kids: []Tree)`); `==`, `print` and copies follow it down.
  Generic enums arrive later in phase 4.
  Methods work as in structs, but `mut fn` on an enum cannot assign `self` yet.

### Optionals and errors

```harpia
struct User {
    name: string
    nickname: ?string = none              // `?T` is a `T` or `none`
}

fn find_user(id: int) -> ?User {
    if id == 1 { return User(name: "Ana") }   // a `T` becomes a `?T` by itself
    return none
}

fn divide(a: float, b: float) -> !float {     // `!T` is a `T` or an error
    if b == 0.0 { return error("division by zero") }
    return a / b
}

fn ratio(a: float, b: float) -> !float {
    let q = divide(a, b)?                     // `?` returns the error at once
    return q * 100.0
}

fn main() -> !void {
    let name = find_user(1)?.name ?? "unknown"   // `?.` chains, `??` falls back
    if let user = find_user(1) {                 // `if let` unwraps
        print(user.name)
    }
    match divide(1.0, 0.0) {
        Ok(v) => print("ok", v)
        Err(e) => print("failed:", e.message)
    }
    print(ratio(1.0, 4.0)?)                      // in `main`, an error ends the program
}
```

- `?T` holds a `T` or `none`; `!T` holds a `T` or an `Error`; `!void` is a function that gives nothing but can fail.
  There is no `null`: only a `?T` can be `none`.
- A `T` converts to `?T` and to `!T` by itself (`return 5`, `let x: ?int = 5`, arguments, fields); `none` is any
  `?T` and `error("message")` is any `!T`. Without a type to go with, `none` is an error:
  `let x = none` needs `let x: ?int = none`.
- The branches of an `if` or `match` that give a value go together the same way: when one gives `none`,
  `error(...)` or a `?T` / `!T` and another a `T`, the whole is a `?T` / `!T`
  (`if n > 0 { n } else { none }` is a `?int`). `none` and `error(...)`, or a `?T` and a `!T`, do not mix (E0218).
- `error("message")` makes an `Error`; `e.message` reads it. `print` shows `Some(5)`, `none`, `Ok(5)`, `Err(message)`.
- `value?` unwraps a `?T` or `!T`, or makes the function return `none` or the error right away, running its `defer`
  code first. The function must return the same kind: `?U` for a `?T`, `!U` for a `!T`.
- `a ?? b` is `a` unless it is `none`, and `b` runs only then. `a?.field` and `a?.method()` give `none` when `a`
  is `none`, and a `?T` otherwise.
- `if let x = value { ... } else { ... }` binds what is inside a `?T` (or the value of a `!T`). Any pattern works
  there: `if let Shape.Circle(r) = shape`. `Some(p)`, `none`, `Ok(p)` and `Err(p)` match the wrapper itself.
- `match` works on them too: a `?T` needs `Some` and `none`, a `!T` needs `Ok` and `Err` (or a catch-all).
- `==` and `!=` work on optionals, also against `none` or a plain value: `x == none`, `x == 5`.
- `main` may return `!void`; if it fails, the message goes to standard error and the exit code is 1.
- A `?T` or `!T` holds its `T` inline, so a struct cannot contain an optional of itself.
- Not yet: an `if` or `match` whose branches are `T` and `none` is not unified (`return` them or give the
  variable a type), and generic `Result[T, E]` with your own error enum comes with generics.

### Lambdas and function types

A function is a value. Its type is written `fn(A, B) -> R` (`fn(A)` when it returns nothing), and a **lambda** makes
one on the spot: `x => x + 1`, `(a: int, b: int) => a + b`, `s => { print(s) }`.

```harpia
fn apply(f: fn(int) -> int, x: int) -> int {
    return f(x)
}

fn double(n: int) -> int { return n * 2 }

fn make_adder(n: int) -> fn(int) -> int {
    return x => x + n
}

fn main() {
    print(apply(x => x * x, 7), apply(double, 21))   // 49 42
    let add5 = make_adder(5)
    print(add5(10), make_adder(1)(1))                 // 15 2
}
```

- **Types come from the place.** A lambda takes the types of its parameters, and the type it returns, from where it
  is written: an argument, a `let` with a type, a field, a `return`, an element of a list or a value of a map. With no
  such place, write them: `let inc = (x: int) => x + 1` (E0330 otherwise). The lambda has no return type syntax: its
  body gives it.
- **A named function is a value**: `apply(double, 21)`. Methods and C functions are not: wrap them in a lambda.
- **Captures are copies.** A lambda keeps a copy of each variable it uses, made when the lambda is made, so a later
  change to the variable does not reach it, and the lambda cannot change it (E0206, with a help). An object of a
  `class` is shared, not copied, so what is done to it through the lambda is seen by everyone; to share a counter, keep
  it in a class or a list. A lambda in a method can use `self`. Lambdas can be nested and keep what the ones around them
  captured.
- **Calling**: `f(x)` for a variable, `make_adder(1)(1)` for any value, `button.on_click(x)` for a field that holds
  a function. The arguments are by position, and the number and types are checked (E0205, E0202).
- Values of a function type can be stored in structs, lists, maps and optionals, passed, returned and captured. They
  cannot be printed or compared (`==`), and a lambda cannot `recur` (E0332) or refer to itself.
- **Functions inside functions**: `fn name(p: T) -> R { ... }` (or `= expression`) as a statement. It is a lambda with a
  name and written types: parameters always, the result after `->` or nothing for `void`.

  ```harpia
  fn main() {
      let base = 10
      fn scale(n: int) -> int = n * base
      fn show(n: int) {
          print("n = {n}")
      }
      show(scale(4))               // n = 40
  }
  ```

  It is visible from its declaration to the end of its block, like a `let`, so it cannot call itself (the name does
  not exist yet) and two of them cannot call each other: recursion goes in a top-level function. The rules of lambdas
  hold: captures are copies and cannot be changed (E0206), `recur` is E0332. It must be used (E0333) and its name
  cannot repeat one of the block (E0207). No generics and no default values (E0346). One that uses nothing from around
  it can be given to C as a callback (E0340 if it does).
- Not yet: generic functions that infer their type parameters from a lambda (the lambda needs its types written),
  and a function given to C as a callback with state (see "Calling C").

### Generics and interfaces

```harpia
interface Shape {
    fn area() -> float
}

struct Circle implements Shape {
    r: float
    fn area() -> float = 3.0 * self.r * self.r
}

struct Pair[A, B] {
    first: A
    second: B
    fn swap() -> Pair[B, A] = Pair(first: self.second, second: self.first)
}

enum Maybe[T] {
    Just(value: T)
    Nothing
}

fn max[T: Comparable](a: T, b: T) -> T {
    if a > b { return a }
    return b
}

fn total[S: Shape](a: S, b: S) -> float = a.area() + b.area()

fn main() {
    print(max(3, 9), max[float](1.0, 2.0))
    let p = Pair(first: "Hope", second: 22)      // Pair[string, int]
    let m = Maybe.Just(5)                        // Maybe[int]
    let n = Maybe[int].Nothing
    print(total(Circle(r: 1.0), Circle(r: 2.0)))
}
```

- Generic functions, structs and enums take type parameters in `[...]`. They are compiled once per set of types
  they are used with (monomorphization), so there is no runtime cost.
- Type arguments are inferred from the arguments of a call (`max(3, 9)`, `Pair(first: 1, second: 2)`,
  `Maybe.Just(5)`); write them (`max[float](...)`, `Maybe[int].Nothing`) when nothing to infer from.
  A generic type used as a type always names its arguments: `Pair[int, string]`.
- A constraint `T: X` limits the types: `Comparable` (`int`, `float`, `string`), `Numeric` (`int`, `float`),
  `Equatable`, or any interface.
- An interface lists methods. A type satisfies it when it has all of them, with the same parameters, return type
  and `mut`. `implements` is optional and, when written, is checked.
- The body of a generic is checked for each set of types it is used with, so an error inside it names the instance
  (`while checking max[Plain]`). A generic that is never used is not checked.
- An interface is also a type for values; see "Interface values" under Classes.
- Not yet: generic methods, generic interfaces and default methods in interfaces.

### Lists

```harpia
struct Stack {
    items: []int = []
    mut fn push(x: int) { self.items.push(x) }
    fn size() -> int = self.items.len
}

fn main() {
    var xs = [10, 20, 30, 40, 50]
    print(xs.len, xs[0], xs[-1])           // 5 10 50: a negative index counts from the end
    let copy = xs                          // a list is a value: `copy` is independent
    xs[0] = 99
    xs.push(60)
    print(xs.pop(), xs[1:3], xs[:2], xs[3:])   // Some(60) [20, 30] [99, 20] [40, 50]
    for i, x in xs { print(i, x) }         // `for x in xs` without the index
    var names: []string = []               // `[]` needs a type to go with
    names.push("Ana")
    print(names == ["Ana"])
}
```

- `[]T` is a list of `T`; `[a, b, c]` writes one. The literal `[]` takes its type from where it is used.
  `[1, none]` is a `[]?int`.
- `xs[i]` stops the program with a `panic:` message when `i` is out of range, like integer overflow does.
  `xs[a:b]`, `xs[:b]` and `xs[a:]` make a new list and stop the program when the bounds are out of range.
- `.len` gives the length of a list or of a string (in bytes). `push(x)`, `pop()` (a `?T`) and `clear()` change the
  list, so it must be a `var`; the same rule applies to `xs[i] = ...`, `xs[i] += ...` and to a list in a field.
- **Lists have value semantics.** `let b = a`, passing a list to a function and storing it in a struct all copy it.
  The compiler copies when a variable is read as a value, not when it is only looked at (`xs[i]`, `xs.len`,
  `for x in xs`, `==`), so reading is cheap and a copy is made only when a list changes hands.
- `for x in xs` walks a copy of the list, so the body can change `xs`. The loop variables cannot change.
- `==` and `!=` compare lists element by element; `print` shows `[1, 2, 3]` (strings in quotes).
- Generics work over lists: `fn first[T](xs: []T) -> T`.
- Not yet: fixed-size arrays `[N]T`, a step in slices (`xs[::-1]`), `+` on lists,
  ranges as lists, and list comprehensions.

### Maps and sets

```harpia
fn main() {
    var ages = {"Ana": 20, "John": 25}          // map[string, int]
    ages["Bia"] = 30                            // adds or changes
    ages["Ana"] += 1
    print(ages["Ana"], ages.get("Zed"), ages.has("John"), ages.len)   // 21 none true 3
    if let age = ages.get("Bia") { print(age) }
    print(ages.remove("John"), ages)            // true {"Ana": 21, "Bia": 30}
    for name, age in ages { print(name, age) }  // in the order they were added
    for name in ages { print(name) }            // the keys

    var seen: set[int] = {}                     // `{}` takes its type from the context
    seen.add(3)
    print(seen.has(3), seen, seen == set[int]())   // true {3} false
    var counts = map[string, int]()             // another way to write an empty one
}
```

- `map[K, V]` holds values by key; `set[T]` holds each value once. `K` and `T` are `int`, `string` or `bool` for now
  (E0244 otherwise).
- `{k: v, ...}` writes a map. `{}` is empty and takes its type from where it is used (`let m: map[string, int] = {}`,
  a parameter, a field default); `map[K, V]()` and `set[T]()` write an empty one with its type. There is no literal
  for a set with elements: `add` them.
- `m[k]` stops the program with a `panic:` message when the key is missing; `m.get(k)` gives a `?V` instead.
  `m[k] = v` adds or changes, and `m[k] += 1` needs the key to be there.
- `has(k)`, `remove(k)` (says whether it was there), `clear()`, `.len`; sets have `add(x)`, `has(x)`, `remove(x)`,
  `clear()`, `.len`. Everything that changes a map or set needs a `var`.
- Entries stay in the order they were added, so `for` and `print` are deterministic. `remove` keeps the order and
  costs time proportional to the size of the map.
- Like lists, maps and sets have value semantics: assigning, passing and storing one copies it. `for` walks a copy.
  `==` compares maps and sets without regard to order; `print` shows `{"a": 1}` and `{1, 2}`.
- Not yet: keys of other types (floats, structs), set literals with elements, comprehensions, and the generic
  `map` type with a list as a value in an expression like `map[string, []int]()` (write the type on the variable).

### Classes

```harpia
class Node {
    name: string
    next: ?Node = none
    weak parent: ?Node = none          // does not keep the parent alive

    init(name: string) { self.name = name }
    deinit { print("bye", self.name) }

    fn describe() -> string = "Node({self.name})"
    mut fn rename(to: string) { self.name = to }
}

fn main() {
    let a = Node("a")
    let b = a                  // the same object, not a copy
    b.rename("b")
    print(a.name, a == b)      // b true
    let child = Node("child")
    child.parent = a
    a.next = child
}                              // deinit runs when the last reference goes away
```

- A class is a reference type: assigning, passing and storing it shares the object. `==` compares identity;
  `print` shows `<Name>`.
- Without `init` the class is built like a struct, `Name(field: value, ...)`. With `init`, the parameters of
  `init` are the ones the constructor takes, and `init` must set every field that has no default at the top of its
  body (E0246). A class has at most one `init` and one `deinit` (E0250); neither can be called (E0247).
- Objects are reference counted. A variable holds a count while it is in scope; the object is freed, after
  `deinit` runs, when the last one goes. Fields are released after `deinit`.
- Through a reference, fields can change even when the variable is a `let` (`let c = Counter(); c.n += 1`);
  a method that changes `self` still needs `mut fn`.
- `weak` fields (E0248: only in a class, only of type `?Class`) do not count. Reading one gives `none` once the
  object is gone.
- Cycles of strong references are never freed; use `weak` for back links.
- An object kept inside a struct, enum, optional, list or map counts as one more holder: it is released when
  what holds it goes out of scope, is overwritten, or loses it (`clear`, `remove`, `pop`), and when an object
  holding it is freed.
- A `panic` stops the program at once: nothing is released and no `deinit` runs.
- Not yet: generic classes.
- Structs cannot have `deinit` (E0251) or `weak` fields.

### Interface values

```harpia
interface Shape {
    fn area() -> int
    mut fn grow(by: int)
}

class Square implements Shape { /* side, area, grow */ }
class Rect implements Shape { /* w, h, area, grow */ }

fn describe(s: Shape) -> int = s.area()

fn main() {
    let shapes: []Shape = [Square(side: 3), Rect(w: 2, h: 5)]
    for s in shapes { print(describe(s)) }
    var maybe: ?Shape = Rect(w: 1, h: 1)
}
```

- A class that has all the methods of an interface can be used where that interface is expected: a variable, a
  parameter, a return value, a field, a list or map element, an optional. Any other type gives E0202.
- A call through an interface runs the method of the object's class. `mut fn` methods can be called through a
  `let`, as for any reference. Only the interface's methods and nothing else (no fields) can be used.
- An interface value is a counted reference like a class; `==` compares identity and `print` shows `<Shape>`.
- A list literal of different classes needs its interface from the context (`let xs: []Shape = [...]`).
- Not yet: structs and enums as interface values, converting an interface value back to its class.

### String methods

```harpia
fn main() {
    let t = "  Hello, World!  ".trim()
    print(t.upper(), t.lower(), t.len)               // HELLO, WORLD! hello, world! 13
    print(t.contains("World"), t.starts_with("He"), t.ends_with("!"))   // true true true
    print(t.index_of("World"), t.index_of("zzz"))    // Some(7) none
    print(t.replace("l", "L"), "ab".repeat(3))       // HeLLo, WorLd! ababab
    print("héllo".reverse())                         // olléh
    let parts = "a,b,c".split(",")                   // []string
    print(parts.join("-"))                           // a-b-c
}
```

- Strings are UTF-8. `.len` and `index_of` count bytes; `upper` and `lower` change ASCII letters only; `trim`
  removes ASCII whitespace at both ends; `reverse` flips the characters, not the bytes.
- `split("")` splits into characters (one UTF-8 sequence each). `replace` with an empty pattern returns the
  string as is; `repeat` with a negative count stops the program.
- `join(sep)` is a method of `[]string`. Methods give new strings; a `string` never changes.
- An unknown method is E0222, a wrong number of arguments E0215 and a wrong argument type E0202.
- Not yet: Unicode-aware `upper` and `lower`.

### Indexing strings

```harpia
fn main() {
    let s = "héllo, world"
    print(s[0], s[1], s[-1])          // h é d   (`é` takes bytes 1 and 2)
    print(s[:6], s[8:])               // héllo world
    for c in "añb" { print(c) }       // a, ñ, b: one character each
}
```

- Indexes count bytes, like `.len` and `index_of`, so they work together: an `i` from `s.index_of(",")` can
  be used as `s[i:]`.
- `s[i]` is the character (a `string`) that starts at byte `i`; a negative `i` counts from the end. `s[a:b]` is
  the bytes from `a` up to `b`, either may be left out.
- An index out of range, or one that falls in the middle of a character, stops the program with a `panic:`
  message. For ASCII text every byte is a character.
- `for c in s` walks the characters. Strings never change: `s[0] = "x"` is an error (E0206).

### Formats

```harpia
fn main() {
    let pi = 3.14159
    print("{pi:.2}")                  // 3.14
    print("[{42:>6}] [{42:<6}] [{"ab":*^7}]")   // [    42] [42    ] [**ab***]
    print("{7:03} {-7:04}")           // 007 -007
    print("{255:x} {255:X} {5:08b} {8:o}")    // ff FF 00000101 10
}
```

- `{value:format}` in a string shows the value as the format says:
  `[[fill]align][0][width][.precision][x|X|o|b]`.
- `width` pads to that many characters; `<`, `>` and `^` align left, right and centre (numbers go right by
  default, everything else left), with spaces or the `fill` character. `0` pads a number with zeros after its sign.
- `.precision` is the number of digits after the point of a `float`; `x`, `X`, `o` and `b` show an `int` in hex,
  octal or binary.
- A `:` inside parentheses, brackets or braces belongs to the expression (`{f(a: 1):>5}`); the first `:` outside
  them starts the format.
- A format that does not parse, or that does not fit the type of the value, is E0254.

### Modules and `std.math`

```harpia
import std.math

fn main() {
    print(math.sqrt(16.0), math.pow(2.0, 10.0), math.PI)   // 4.0 1024.0 3.141592653589793
    print(math.abs(-3), math.min(3, 7), math.clamp(15, 0, 10))   // 3 3 10
    print(int(math.floor(9.99)))                           // 9
}
```

- `import std.<module>` makes the module a name (`math`) that you write before a dot. Without the import the name
  is unknown (E0203, with a help). A variable with the same name hides the module.
- `std.math` has `sqrt`, `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `exp`, `ln`, `log10`, `log2`,
  `pow`, `hypot`, `floor`, `ceil`, `round`, `trunc` (all on `float`), and `abs`, `min`, `max`, `clamp`, which
  take `int`s or `float`s (not mixed). The constants are `PI`, `E`, `TAU` and `INF`.
- There are no implicit conversions: `math.sqrt(2)` is an error, write `math.sqrt(float(2))`. `floor`, `ceil`,
  `round` and `trunc` give a `float`; use `int(...)` to get an `int`. `float` functions follow IEEE 754
  (`math.sqrt(-1.0)` is `NaN`); `math.abs` of the smallest `int` and `clamp` with `lo > hi` stop the program.
- An unknown module is E0252, an unknown member E0253. `std.net` and the other planned
  modules, and imports of packages or files (`import ./api`), are reported as `E0299`.
- **An import that nothing uses is an error** (E0334), for `std` modules and for files and folders alike. `Duration`
  is built in, so `import std.time` is only needed for `time.clock()`. A `std` import is checked across the whole
  program, not file by file. With other errors the imports are not reported.

### `std.io` and `std.fs`

```harpia
import std.fs
import std.io

fn count_lines(path: string) -> !int {
    let text = fs.read(path)?                // `?` passes the error up
    return text.trim().split("\n").len
}

fn main() -> !void {
    fs.write("notes.txt", "one\n")?
    fs.append("notes.txt", "two\n")?
    print(count_lines("notes.txt"))          // Ok(2)
    print(fs.read("missing.txt"))            // Err(cannot read missing.txt: No such file or directory)
    io.stdout.write("no line break")
    if let line = io.stdin.read_line() { print(line) }
}
```

- `fs.read(path)` gives a `!string`; `fs.write`, `fs.append`, `fs.remove` and `fs.mkdir` give a `!void`;
  `fs.list(dir)` gives a `![]string` with the names in the directory, sorted, without `.` and `..`;
  `fs.exists(path)` gives a `bool`.
- A failure is an `Error` whose message says what failed and why, in the words of the operating system:
  `cannot read missing.txt: No such file or directory`. Handle it with `?`, `match` or `if let`; a `main` that
  returns `!void` prints it to standard error and exits with code 1.
- `io.stdout.write(s)` and `io.stderr.write(s)` write without a line break; `io.stdout.flush()` sends what is
  buffered. `io.stdin.read_line()` gives a `?string` (`none` at the end of input) and `io.stdin.read_all()` the
  rest of the input. `print` and `input` still work and share the same streams.
- Files are read and written as bytes; paths are relative to the directory the program runs in.
- Not yet: opening a file and reading it piece by piece, file metadata, paths as a type, working directories.

### `std.env`

```harpia
import std.env

fn main() {
    let port = env.get("PORT") ?? "8080"
    if env.has("DEBUG") { print("debugging") }
    env.set("MODE", "test")
    for arg in env.args() { print(arg) }
}
```

- `env.get(name)` is `?string`: `none` when the variable is not set (an empty value is a value). `env.has(name)` asks.
- `env.set(name, value)` sets it for this program and the programs it starts. On Windows an empty value removes it.
- `env.args()` is the `[]string` of the arguments the program was started with, without its own name:
  `harpia run file.hp a b` or `harpia run -- a b` gives `["a", "b"]`. In a library built with `--lib` it is empty.
- A value that is a secret (a key, a token) is read with `secrets.get`, not `env.get`: see `std.secrets`.
- Not yet: removing a variable, listing them all, the working directory, and exiting with a status.

### `std.strings`

```harpia
import std.strings

fn main() {
    let port = strings.parse_int("8080") ?? 80       // reading a number from text: `?int`, never a crash
    let ratio = strings.parse_float("0.75")          // Some(0.75)
    print(strings.parse_int("12 "), strings.parse_float("1e999"))   // none none
    print(strings.from_code(233), strings.code("€"))                // Some("é") Some(8364)
}
```

- `parse_int(text)` and `parse_float(text)` are `?int` and `?float`: the whole text must be the number, with an optional
  sign (no spaces, no `0x`, no `inf` or `nan`). `none` when it is not, or when an `int` does not fit in 64 bits
  or a `float` is too large. `int("42")` still does not exist: reading text can fail, so the result says so.
- `from_code(n)` is the character with Unicode code point `n` as a `?string` (`none` for a surrogate, a negative
  number or one past U+10FFFF); `code(s)` is the code point of the first character of `s`, `none` when it is empty.

### `std.json`

```harpia
import std.json

fn main() -> !void {
    let doc = json.parse("{{\"user\": {{\"name\": \"Ana\", \"tags\": [\"a\", \"b\"]}}, \"age\": 30}}")?
    let name = doc.get("user")?.get("name")?.as_string() ?? "?"      // `?.` stops at the first `none`
    print(name, doc.get("age")?.as_int(), doc.get("user")?.get("tags")?.at(1)?.as_string())
    match doc {
        Object(fields) => print(fields.len)                           // 2
        _ => print("not an object")
    }
    let reply = json.Json.Object({"ok": json.Json.Bool(true), "n": json.Json.Number(3.0)})
    print(json.stringify(reply))                                      // {"ok":true,"n":3}
    print(json.pretty(reply))                                         // the same over several lines
}
```

- A JSON value is a `json.Json`, an enum: `Null`, `Bool(value)`, `Number(value: float)`, `Str(value)`,
  `List(items: []Json)` and `Object(fields: map[string, Json])`. It is inspected with `match`, as any enum, and
  compared with `==`.
- `json.parse(text)` is a `!Json`, following RFC 8259: no comments, no trailing commas, no `NaN`. The error says
  where: `line 3, column 3: expected a value`. Arrays and objects may nest 512 deep. When a key repeats, the last
  one counts. `\uXXXX` escapes are read, surrogate pairs included; a lone surrogate becomes U+FFFD.
- A `Number` is a `float`, as in JavaScript: an integer above 2^53 loses its last digits.
- Methods of `Json`: `get(key)` and `at(index)` give a `?Json` (`none` for the wrong kind of value, a missing key or an
  index out of range), and `as_string()`, `as_bool()`, `as_float()`, `as_int()` (`none` when the number has a
  fraction) and `is_null()` read a scalar.
- `json.stringify(value)` is compact; `json.pretty(value)` indents by two spaces. A whole number is written without
  `.0` (`3`), and infinity and `NaN`, which JSON cannot say, are written as `null`. Object keys come out in the
  order the map has them.
- `std.json` is written in Harpia and compiled into the program that imports it: nothing else is linked.
- Not yet: reading into a `struct` of your own (`json.decode[User](text)`), which is meant to use attributes
  such as `@json(name: "user_id")` once attributes exist (phase 10); see decision 0025.

### Durations and `std.time`

```harpia
import std.time

const TIMEOUT = 2min

fn main() {
    let d = 3 * 1500ms
    print(d, d / 2, d / 1s, d > 4s)        // 4.5s 2.25s 4 true
    print(1h + 30min, 90s, 250us)          // 1h30min 1min30s 250us
    print(d.seconds(), d.millis())         // 4.5 4500

    let start = time.clock()
    time.sleep(20ms)
    print(time.clock() - start >= 20ms)    // true
    print(time.unix())                     // seconds since 1970
}
```

- `Duration` is a built-in type. Its literals are an integer with a unit: `ns`, `us`, `ms`, `s`, `min`, `h`
  (`1_500ms` works too). It holds nanoseconds, up to about 292 years; a longer literal is E0210.
- Durations add and subtract with durations, multiply by an `int` (`n * 1s`), divide by an `int` (a
  `Duration`) or by another duration (an `int`: how many times it fits), compare with `<`, `==` and the rest,
  and negate. Overflow stops the program, like for `int`. There is no conversion between `int` and `Duration`
  other than through a unit: `n * 1ms`, `d.millis()`.
- `print` shows the largest units that fit: `1h30min`, `1.5s`, `250ms`, `0s`.
- `d.seconds()` is a `float`, `d.millis()` and `d.nanos()` are `int`s.
- `std.time` has `time.clock()`, a monotonic `Duration` (only the difference between two readings means
  something), `time.sleep(d)`, and `time.unix()` and `time.unix_ms()`, the seconds and milliseconds since
  1970-01-01 UTC.
- Not yet: dates, time zones, calendars; `Duration` as a map key.

### Secrets and `std.secrets`

A credential is a `Secret[string]`: it cannot be shown, compared or written to a file by accident. The protection is
the type, so it follows the value through `let copy = key`, function calls, fields, lists and everything else the
checker looks at.

```harpia
import std.secrets

fn main() -> !void {
    let key = secrets.get("API_KEY")?          // !Secret[string]: an error naming the variable if it is not set
    print("key has {key.expose().len} bytes")  // .expose() is the one way out
    print(secrets.equal(key, secrets.wrap("expected")))
    print(key)                                  // error E0320: a secret is never shown
}
```

- **`secrets.get(name)`** reads an environment variable as a `!Secret[string]`; **`secrets.wrap(s)`** makes a secret from
  a `string` (a value read from a prompt or a file); **`secrets.equal(a, b)`** compares two secrets in time that does not
  depend on where they differ (it does depend on their length).
- **`s.expose()`** returns the `string` inside. It is the one way out, explicit and easy to search for: a program that
  calls it and sends the value away does so on purpose.
- A secret cannot be printed, interpolated (`"{key}"`) or converted with `string(key)` (E0320), and
  neither can anything that holds one: a struct, enum, optional, result, list, map or set with a `Secret[string]` inside.
  A secret does not pass for a `string` (E0202, with the way out in the help), so `error(key)`, `io.stdout.write(key)`
  and `fs.write(path, key)` are mistakes too.
- A secret has no `==`, `!=` or ordering, and neither does what holds one (E0321): use `secrets.equal`.
- The memory of a secret is overwritten when its last reference is released. Best effort: a `string` from
  `.expose()` shares the buffer (so it is wiped with it), but bytes copied by other means are not.
- Only `Secret[string]` exists (E0322 for another type). Loading from a vault, `@secret` on fields and a scanner are the
  next parts of the track; see the roadmap.

### Tests and assertions

```harpia
fn add(a: int, b: int) -> int = a + b

fn half(n: int) -> !int {
    if n % 2 != 0 { return error("{n} is odd") }
    return n / 2
}

@test
fn add_sums_two_numbers() {
    assert(add(2, 3) == 5)
    assert_eq(add(-1, 1), 0)
    assert(add(1, 1) > 1, "add(1, 1) should be above 1")
}

@test
fn halves() -> !void {
    let h = half(84)?                    // an error fails the test
    assert_eq(h, 42, message: "the answer")
}
```

```text
$ harpia test math.hp
running 2 tests
test add_sums_two_numbers ... ok
test halves ... ok

test result: ok. 2 passed; 0 failed; 0 filtered out
```

- `@test` marks a top-level function as a test. It takes no parameters and returns nothing or `!void` (E0257).
  It is the only attribute before phase 10; others report E0299.
- `harpia test <file.hp> [filter]` builds the file once and runs each test (or each whose name contains `filter`)
  in a process of its own, so a failed assertion, an error or a panic fails that test and the others still run.
  A test still running after 60 seconds is stopped and fails (`--timeout <seconds>` changes the limit, `0` removes
  it). The output of a failing test is shown; the exit code is 1 when one failed. A file of tests needs no `main`;
  `harpia run` and `harpia build` ignore the tests.
- `assert(condition)` stops the program when `condition` is false, quoting it and saying where:
  `assertion failed: add(2, 2) == 5` then `--> math.hp:10:5`. `assert(condition, "message")` shows the message
  instead; it is computed only when the assertion fails.
- `assert_eq(left, right)` compares like `==` (the two must be comparable, E0201) and, when they differ, shows both
  values (strings in quotes), each computed once, in the order written. It takes `message:` too.
- Both work in any program, not only in tests; a failure exits with code 101, like a panic.

### Formatting

`harpia fmt <file.hp>...` rewrites each file in the one style the language has; `harpia fmt --check <file.hp>...`
changes nothing, lists the files that are not formatted and exits with 1 when there is one (for CI).

```harpia
fn main(){
let total=add( 1,2 )   // a trailing comment
if total>2 {print( "big" )}
}
```

```harpia
fn main() {
    let total = add(1, 2) // a trailing comment
    if total > 2 { print("big") }
}
```

- 4 spaces for each `{`, `(` or `[` that ends its line; a line that continues a statement (a method chain, or the
  line after an operator) is indented one more level.
- One space around binary operators, `=`, `=>` and `->`, and after `,` and `:`; none inside brackets, before a
  call, after a prefix operator (`-x`, `not` keeps its space), around `.` and `?.`, or in `xs[1:2]`.
- A block on one line is written `{ stmt }`; an empty one `{}`. `**`, `..` and `..=` keep the spacing the author
  used (`2**3` or `2 ** 3`, `0..n`).
- At most one blank line in a row, and none right after an opening bracket or before a closing one. The file ends
  with one line break. Line breaks are `\n`.
- Comments stay: a trailing comment goes one space after the code, a comment on its own line takes the
  indentation of the code that follows it. Strings, numbers and what is inside `{...}` of an interpolation are
  written as they were.
- **Alignment**: on consecutive lines at the same indentation, the `=>` of `match` arms, the `=` of `let`, `var`,
  `const` and assignments, and trailing `//` comments are lined up, as `gofmt` does. A blank line, a line without that
  token or a line far longer than the others (more than 24 columns) starts a new group.

  ```harpia
  const MAX               = 10
  pub const MINIMUM_VALUE = 1

  return match s {
      Circle(r)  => 3.14159 * r ** 2.0
      Rect(w, h) => w * h
  }

  let x         = 1 // one
  let long_name = 2 // two
  ```

- The formatter keeps the author's line breaks: it never joins or splits lines, and does not wrap at 100 columns
  yet. A file with a syntax error is reported (as `harpia check` does) and left as it is. The formatter lexes its
  own output and refuses to write it if the tokens are not the ones it read, so formatting never changes what a
  program does.

## Projects

A project is a folder with a `harpia.toml` and a `main.hp`.

```text
$ harpia new weather
created the project `weather`

next:
    cd weather
    harpia run
```

```toml
[package]
name = "weather"
version = "0.1.0"
```

- `harpia new <name>` makes the folder, with `harpia.toml`, `main.hp` (a hello world) and a `.gitignore` for
  `target/`. `harpia init` does the same in the current folder, named after it (`--name` picks another), and never
  overwrites a file; it refuses a folder that already has a `harpia.toml`.
- `[package]` needs a `name` (a lowercase letter, then lowercase letters, digits, `_` and `-`) and a `version`
  (`0.1.0`: three numbers, E0302). `harpia = "0.1"` may say which language version the project is written for; only
  its shape is checked for now. A table or key the manifest does not have is E0301; so is a missing field.
  `[dependencies]` must be empty: packages from elsewhere are not scheduled (E0299).
- Inside a project (the folder with the manifest, or any folder below it), the commands that take a file work
  without one, on the entry file `main.hp`: `harpia run` (`harpia run -- a b` gives the program arguments),
  `harpia build` (writes `target/<name>`, `.exe` on Windows; `harpia build --lib` a library, see
  [Exporting to C](#exporting-to-c)), `harpia check` and `harpia test` (`harpia test add` runs
  the tests whose name contains `add`). `harpia fmt` formats every `.hp` file of the project except those in `target/`.
- A name that ends in `.hp` is a file, and the commands then work as before. `harpia fmt` also takes folders.
- A project of several files: see [Modules](#modules).

### Modules

```text
weather/
├── harpia.toml
├── main.hp
├── api/
│   ├── client.hp
│   └── types.hp
└── util.hp
```

```harpia
// main.hp
import ./api
import ./util

fn main() {
    let city: api.City = api.City(name: "Lima")
    match api.fetch(city) {
        api.Forecast.Sunny(t) => print("sunny, {t} degrees"),
        api.Forecast.Rain(mm) => print("rain, {mm} mm"),
    }
    print(util.shout("done"))
}
```

```harpia
// api/types.hp, in the module `api`
pub struct City {
    name: string
}

pub enum Forecast {
    Sunny(temperature: int)
    Rain(millimetres: float)
}
```

- `import ./api` names the module in `api.hp` or in the folder `api/`, found next to the file that imports it;
  `import ../shared/util` goes up a folder. A folder is **one module**: its `.hp` files (not those of the folders
  inside it) share their declarations. It is an error for both `api.hp` and `api/` to exist, or for the folder to
  have no `.hp` file (E0259).
- Inside the file the module is called by the last part of the path (`api`, `util`), and what it declares `pub` is
  reached with that name: `api.fetch(city)` for functions, `api.LIMIT` for constants, `api.City` as a type,
  `api.Forecast.Sunny(30)` as a value and `api.Forecast.Sunny(t)` as a pattern, the way `math.sqrt` works.
  Whatever is not `pub` is private to the module (E0263); a name the module does not have is E0262, with a
  "did you mean" when one is close.
- Two imports of a file cannot have the same name, a module name must be a name (`my-lib.hp` cannot be imported),
  and it cannot be the name of something the importing file's module declares or of a standard library module the
  file imports (E0261). Two modules may declare the same name: `left.make()` and `right.make()` are different
  functions.
- A module imports other modules the same way, with the path next to its own file. Imports must not go in a circle
  (E0260). A module imported from two places is one module: its types are the same in both.
- A module cannot use what the file that imports it declares (E0203, or E0204 for a type); move what both need into a
  module. A module uses the standard library with its own `import std.math`.
- A variable or parameter with the name of a module or of a function hides it, as everywhere else.
- Errors name the file and line they are in, and the checker calls what a module declares `api.fetch`.
  `@test` functions of every imported module run with `harpia test`, as `api.name`.
- Not yet: `pub` on fields and methods is read but not checked (a struct's fields can be used wherever the struct
  can); a file that no import reaches is not part of the program; packages from elsewhere (`import github.com/...`)
  are not scheduled (E0299).

## Calling C

A Harpia program can call the C library, the maths library and any library of C functions it links. `extern "c" fn`
declares one, with the C types in its signature, and the call goes inside `unsafe { }`:

```harpia
extern "c" fn strlen(s: *c_char) -> c_size
extern "c" fn getenv(name: *c_char) -> *c_char
extern "c" fn pow(x: c_double, y: c_double) -> c_double

fn main() {
    unsafe {
        print(int(strlen("hello")))                      // 5
        let home = getenv("HOME")
        if not is_null(home) {
            print(c_string(home))
        }
        print(float(pow(2, 10)))                         // 1024.0
    }
}
```

- **C types**: `c_char`, `c_int`, `c_uint`, `c_long`, `c_ulong`, `c_size` (`size_t`), `c_float`, `c_double`, and
  pointers to them, `*c_char`, `*c_int`, ... and `*c_void` for any pointer. They are the sizes the C compiler of the
  machine gives (a `long` is 32 bits on Windows). Only these types, and nothing else, cross to C (E0312): a `string`,
  an `int`, a struct or a list cannot be passed as they are.
- **Numbers**: a C number has no arithmetic of its own; convert it, `int(n)` and `float(x)`, and make one from an
  `int` or a `float` with `c_int(n)`, `c_long(n)`, `c_double(x)`, ... (`c_double`, `c_float` take floats; a C
  integer takes an `int`, so a `float` goes through `int(x)` first). A number written in the program (`5`, `-1`, `2.5`)
  is already the C type that is wanted. `==` works between values of one C type.
- **Strings**: a `string` passed for a `*c_char` is **lent**: C gets a copy with a NUL at its end, which is released
  when the statement ends, so C must not keep the pointer. `c_string(p)` copies the text a `*c_char` points to into a
  `string` (the program stops if `p` is null). A `string` with a NUL inside is cut there for C.
- **Pointers**: `none` is the null pointer, `is_null(p)` asks. In `unsafe`, a typed pointer (`*c_int`, `*c_char`,
  `*c_double`, ...) has `p.read()`, `p.write(v)` and `p.offset(n)` (`n` elements further); `p.elem_size()` is the size in
  bytes of what it points to. A `*c_void` points to nothing in particular, so it is converted first, with
  `p.cast_int()`, `p.cast_char()`, ... (E0342 otherwise); a `*c_int` is accepted where a `*c_void` is wanted. Reading
  or writing through a null pointer stops the program; the bounds are C's, and going past them is undefined behaviour.

  ```harpia
  extern "c" fn malloc(n: c_size) -> *c_void
  extern "c" fn free(p: *c_void)

  fn main() {
      unsafe {
          let buf = malloc(c_size(3 * 4)).cast_int()
          buf.write(7)
          buf.offset(1).write(8)
          print(int(buf.read()) + int(buf.offset(1).read()))   // 15
          free(buf)
      }
  }
  ```
- **`unsafe`**: C checks nothing, so calling an `extern` function or `c_string` outside `unsafe { }` is E0310. An
  `unsafe` block is an expression like any block, and the check is lexical: a function that wraps the unsafe
  call is safe to call.
- An `extern` function without a body declares a C function; it has no generics, and the ABI is `"c"` (E0311). In a
  module it is a name of the module like any function (`pub extern "c" fn`, used as `native.abs(...)`). C varargs
  functions (`printf`) cannot be declared. With a body it is the other direction: see
  [Exporting to C](#exporting-to-c).
- **C structs**: `extern "c" struct Name { x: c_int, ... }` declares the layout of a struct C defines, with the fields in
  C's order. They are C types, pointers and other C structs (E0343 otherwise; no defaults, generics, interfaces or
  methods). It is a value (built as `Name(x: c_int(1), ...)`, compared with `==`, shown by `print`) that crosses by
  value as a parameter or a result; `*Name` is a pointer to it, with the methods of every pointer (`read`, `write`,
  `offset`, `elem_size`), `none`, and `p.cast_Name()` from a `*c_void`.

  ```harpia
  extern "c" struct DivResult {
      quot: c_int
      rem: c_int
  }

  extern "c" fn div(a: c_int, b: c_int) -> DivResult

  fn main() {
      unsafe {
          let r = div(c_int(17), c_int(5))
          print(int(r.quot), int(r.rem))   // 3 2
      }
  }
  ```

- **Callbacks**: a parameter of a function type made of C types is a C function pointer, and what is given for it is
  the name of a function or a lambda written in the call that **captures nothing**:

  ```harpia
  extern "c" fn signal(sig: c_int, handler: fn(c_int)) -> *c_void
  extern "c" fn raise(sig: c_int) -> c_int

  fn on_signal(sig: c_int) {
      print("got signal", int(sig))
  }

  fn main() {
      unsafe {
          let _ = signal(2, on_signal)
          let _ = raise(2)
          let _ = signal(2, (s: c_int) => print("again", int(s)))
      }
  }
  ```

  A lambda that uses a variable around it is E0340 (C has nowhere to keep it), and a variable that holds a function is
  E0341. A function type with other types in it is E0312. A panic in a callback ends the program. A function that C
  gives to Harpia is not supported yet.
- **Libraries**: the C library and the maths library are always linked. Others are in the manifest, and the
  folders are relative to the project:

  ```toml
  [link]
  libs = ["sqlite3", "m"]      # -lsqlite3 -lm
  paths = ["vendor/lib"]       # -Lvendor/lib
  ```

  For a file that is not in a project, `$HARPIA_LDFLAGS` has the linker flags (`HARPIA_LDFLAGS="-L/opt/lib -lfoo"`).

## Exporting to C

An `extern "c" fn` **with a body** is a function that C can call, under the name it is written with. `harpia build --lib`
turns a file or project into a library and writes the C header that declares it:

```harpia
extern "c" fn greet_add(a: c_int, b: c_int) -> c_int {
    return c_int(int(a) + int(b))
}

extern "c" fn greet_hello(name: *c_char) -> *c_char {
    unsafe {
        return c_new_string("hello, {c_string(name)}!")
    }
}
```

```sh
harpia build --lib greet.hp                 # libgreet.a and greet.h, next to the current directory
harpia build --lib --shared greet.hp        # libgreet.so (libgreet.dylib, greet.dll) instead of the .a
harpia build --lib                          # in a project: target/lib<name>.a and target/<name>.h
harpia build --lib greet.hp -o out/libg.a --header out/greet.h
```

```c
#include "greet.h"
char *s = greet_hello("C");     /* cc use.c libgreet.a -lm */
harpia_free(s);
```

- **What crosses** is what crosses to C when calling it: the C types and their pointers, and nothing else (E0312).
  The help says what to write instead of a `string`.
- **Strings**: a `*c_char` parameter belongs to the caller; read it with `c_string(p)` (a copy, in `unsafe`). A function
  returns text with `c_new_string(s)`: a `*c_char` with a copy of the text, made with `malloc`, that **C frees with
  `harpia_free`** (the header declares it). `c_free(p)` (in `unsafe`) frees such a pointer inside the program, or one C
  made. Harpia owns what Harpia makes; the library's callers own what the library gives them.
- **Names**: the name is the name in C, so two exports cannot share one and `harpia_free` is taken (E0313). In a module
  the C name is the last part of the name. Inside the program an exported function is called as any other, with no
  `unsafe`.
- A library has no `main`; `harpia check` accepts a file that exports, `harpia run` says to build it with `--lib`
  (E0212), and a library that exports nothing is E0314. A file with a `main` and exports can be both run and built
  as a library.
- The library holds the Harpia runtime, which starts itself on the first call: link the C library and the maths library
  (`-lm`). The header is C and C++ ready (`extern "C"`). The libraries of `[link]` are linked into a shared library.
- Not yet: lists across the boundary, arrays, unions and bit fields in C structs, a function that C gives to a Harpia function, a `.h` for other
  languages' bindings (`harpia bind`), and a version number in the library.

## Editors

`harpia lsp` is a language server (the Language Server Protocol, on stdin and stdout), so an editor that can run one
gets, as the file is typed:

- the **errors** of the program, with their codes and `help`, in the file they are in (a module's errors show in the
  module's file); a file with no `main` is not an error while it is typed;
- **hover**: the type of a variable or parameter (`let total: int`) and the signature of a function
  (`fn add(a: int, b: int) -> int`), also for `module.name`;
- **go to definition** for the same names, in other files too;
- hover and definition also for the **fields and methods** of a struct, class, enum or interface (`p.x`, `p.norm()`)
  and for the **variants** of an enum (`Shape.Circle`);
- **completion**, on `.` and as a name is typed: after a value, its fields and methods; after an enum, its variants;
  after a module, what it declares `pub` (or the functions of a `std` module); elsewhere, the variables in scope at
  that place, what the file's module declares, the modules it imports, the built-in functions and the keywords;
- **formatting** of the whole file, as `harpia fmt` does it (a file with a syntax error is left as it is).

The program a file belongs to is the project's `main.hp` and what it imports; the text of the files the editor has
open is used, saved or not. Point the editor at the command `harpia lsp` for files ending in `.hp`. Not yet: members
of the built-in types (`"text".upper()`, lists, maps), of the standard library's own types and after `?.`; and
nothing is offered inside a string (so not inside `{...}` of an interpolation) or a comment.

## Statements and line breaks

A line break ends a statement, except when:

- it is inside `( )` or `[ ]`;
- the line ends with `(`, `[`, `{`, `,`, `.`, `:`, `=`, `->`, `=>`, a binary operator, `and` or `or`;
- the next line starts with `.` or `?.` (a method chain).

```harpia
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
