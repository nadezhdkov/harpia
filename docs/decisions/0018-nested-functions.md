# 0018: Functions declared inside functions

Date: 2026-12-07. Status: accepted, built in 0.0.42.

## Context

With lambdas ([0014](0014-lambdas.md)) a function is a value, and a helper inside a function is written
`let double = (n: int) => n * 2`. That works, but it has no name in error messages, no return type to read, and a
block body is awkward for anything with `return`. The owner asked for named functions inside functions, as Go has
with closures and as many languages have with a nested `fn`. Today the parser does not read it: `fn` where a
statement starts is E0111.

## Decision

- **Syntax**: the same as a top-level function, as a statement in any block.

  ```harpia
  fn main() {
      let base = 10
      fn scale(n: int) -> int = n * base
      fn show(n: int) {
          print("n = {n}")
      }
      show(scale(4))
  }
  ```

- **It is a lambda with a name.** The checker treats `fn name(...) ... ` in a body as `let name = (...) => ...` with
  the types written: the same lifting, the same closure in the generated C, no new runtime. So the rules of 0014
  hold: **captures are copies** made when the declaration runs, and it cannot change them (E0206).
- **Types are written**, like a top-level function: parameters always, the result after `->` or nothing for `void`.
  There is no inference from the place (a named function has no place).
- **Visible from its declaration to the end of its block**, like a `let`. It is not hoisted, so two nested functions
  cannot call each other, and it cannot call itself: `recur` is E0332 as in a lambda, and a call by name would need
  the name to exist while the copies of the captured variables are made. Recursion goes in a top-level function.
- **Not allowed inside**: generics and defaults (E0346), `pub` and attributes (not read in a body, so a syntax
  error), and named arguments (a value of a function type is called by position, 0014). Each is a clear error, not E0299.
- **As a C callback**: one that captured nothing is accepted where a C function pointer is wanted (0021), which is what
  makes a local function useful as a handler; one that captured something is E0340.
- **The usual rules apply**: the name is in the scope of the block (E0207 if it repeats one), and **it must be used**
  ([0017](0017-unused-names.md)): a nested function nobody calls is E0333.
- **Parser**: a statement that starts with `fn` followed by a name is a nested function. `fn(` stays a function type
  in an expression. HIR and `cgen.rs` do not change: the checker lifts it like a lambda.

## Alternatives

- **Only lambdas** (today). Nothing to build, but the points above stay: no name, no written result.
- **Methods-like hoisting** (any order, mutual recursion). It needs the captured variables to exist before the
  declaration runs, so it is a different capture rule. It can come later without breaking this one.
- **Capture by reference**, so a nested function can change the variable around it. Decided against in 0014.

## Consequences

- Small change in the parser and the checker (one statement kind lowered to a lambda), a few tests, no runtime.
- The language reference gets a short subsection in "Lambdas and function types", and the error table nothing new
  except the places where E0206, E0207, E0332 and E0333 now also apply.
- Roadmap order: after the C boundary callbacks, since callbacks into C are what makes a named local function useful
  as a handler.
