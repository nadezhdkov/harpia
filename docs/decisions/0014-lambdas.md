# 0014: Lambdas and function types

Date: 2026-12-07. Status: accepted.

## Context

The parser read `fn(int) -> int` and `x => x + 1` since phase 1, and the checker answered E0299 to both. Callbacks
(for C, for a scheduler, for a standard library that takes a function) all need them. The design has to settle three
things the syntax does not say: what a lambda keeps of the variables around it, how its types are known, and what a
closure is in the generated C.

## Decision

- **A lambda captures by value.** When the lambda is made it copies each variable it uses; later changes to the
  variable are not seen, and the lambda cannot change what it copied (the usual E0206, with a help that says why).
  A class object is a reference, so the copy and the original are one object: that is how a lambda shares state, and
  what Harpia already does with every assignment. The alternative, capture by reference, needs the variable to live
  as long as the lambda (a box, or a rule on where lambdas can go), and makes the counted memory of the runtime
  depend on who is still looking at a stack slot. By value costs nothing to explain and nothing in the runtime.
- **Types flow from the place into the lambda, not out of it.** A lambda takes its parameter types, and its result
  type, from the function type it is written for (an argument, a typed `let`, a field, a `return`, an element of a
  list or a value of a map), or from annotations. Inferring parameter types from the body would need unification
  across the whole function. Without either, E0330 names the parameter and says what to write.
- **A closure is a function pointer and a counted environment.** `hp_closure` is `{ void (*call)(void); void *env }`:
  the pointer is kept as a generic function pointer and cast back to the real type to call, so one C type serves
  every function type and nothing about its parameters has to be declared before it. The environment is a `hp_obj`
  (the header classes have) followed by the captured values, with a destroy function that releases them; it is NULL
  for a lambda that captured nothing. Copying a closure counts the environment, as copying any other reference does,
  and a call holds one count while it runs, because what it runs may reassign the variable it was called through.
- **A lambda is a function of the program.** The checker lifts it to a `Function` with a hidden first parameter, the
  environment, and `Function::captured` lists the locals the function reads from it. The expression
  `Lambda { func, captures }` makes the closure. A named function used as a value is a lambda that calls it, made
  once per function. Everything that works on functions (the HIR printer, the emitter, the recursion analysis) sees
  ordinary ones.
- **A function type is a type of its own**, interned like `?T` and `[]T` (`Program::fn_types`). It is counted (a
  struct or list that holds a closure releases its environment) and it cannot be compared or printed.
- **Calling a value**: `f(x)`, `make()(x)` and `button.on_click(x)` (a field of a function type, when the struct has
  no method of that name) are `CallValue`. The arguments are positional: the names of parameters are not part of a
  function type.

## Consequences

- A lambda cannot change a variable of the function around it. State that must be shared goes in a class or a list,
  which is one line more than in a language with capture by reference, and has one rule less to learn.
- Generic functions do not infer their type parameters from a lambda: `map(xs, x => x * 2)` needs `x` written until
  the inference of generics learns to look at the other arguments first.
- Callbacks for C (a Harpia function given to C) are still out: a closure has an environment, and a C function pointer
  has none. That needs its own decision (a trampoline per function, or only functions without captures).
- `recur` is not available in a lambda: it has no name to restart.
