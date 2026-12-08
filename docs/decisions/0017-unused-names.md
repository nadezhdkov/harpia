# 0017: A name that nothing uses is an error

Date: 2026-12-07. Status: accepted.

## Context

A variable that is declared and never read is dead weight: the reader cannot tell if it is a mistake, a leftover, or
something with a side effect. The owner asked for the rule Go has, to keep code small and without "floating"
names, and for imports to follow the same rule.

## Decision

- **An error, not a warning** (E0333 for names, E0334 for imports). A warning that nobody reads becomes noise, and
  the compiler has no warning level today.
- **What counts as a name**: a `let`, a `var`, the variable of a `for`, and a name bound by a pattern (`match`,
  `if let`). Not checked: parameters (a function that implements an interface has to accept what it does not use),
  top-level `fn`, `const`, types and fields (the interface of a module), and a local `const` (it has no storage).
- **What counts as a use**: reading the variable, including inside a lambda that captures it. Writing a plain
  variable (`n = 1`, `n += 1`) is not a use: the value never goes anywhere. Changing a part of one (`p.x = 1`,
  `xs[0] = 1`) is, because the object may be shared and the change seen elsewhere.
- **The way out is `_`**, which already exists: `let _ = f()`, `for _ in 0..3`, `Rect(w, _)`.
- **Imports**: an `import` is used when `alias.name` or `module.name` appears. For `std`, the use is looked for in the
  whole program (the checker merges the files), so a file that imports `std.io` without using it is only caught when
  no file uses it. For files and folders it is per file.
- **Quiet after another error**: a function with a mistake in it can lose a read, so its names are not reported; the
  same for imports in a program with errors. The mistake is fixed first, then the names.

## Consequences

- A variable kept only to hold a value alive until the end of a scope (a guard, an object with a `deinit`) is now an
  error. `let _ = x` reads it but does not extend its life, so the run tests of classes read their variables that
  way. If this turns out to matter, the answer is a scope-bound form, not a hole in the rule.
- **Decided (the owner left it to the maintainer): no `using`.** A resource is closed with `defer x.close()`, which
  reads the variable. An object kept alive only for its `deinit` is written as a call on it or `let _ = x`. A real case
  that needs a guard (a lock, for instance) reopens this.
- A few test programs and one example had names that nothing used; they were fixed in the same pull request.
- `Duration` needs no import: `import std.time` is only for `time.clock()`.
