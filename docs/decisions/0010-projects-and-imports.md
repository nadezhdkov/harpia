# 0010: Projects, and how a file is imported

Date: 2026-12-07. Status: accepted.

## Context

[Decision 0009](0009-split-phase-7.md) put the manifest, `harpia new` / `init` and projects of several files in one
part, 7c. Importing a file touches more of the compiler than the manifest does: every span is a byte offset into
one file, and the checker has one namespace for the whole program. Two questions were the owner's: how much to put
in one pull request, and what `import ./api` gives the file that imports it.

## Decision

- **7c is split in two.** 7c: `harpia.toml`, `harpia new`, `harpia init`, and the commands working on the project when
  given no file. 7c2: importing files and folders.
- **An import is qualified, everywhere.** After `import ./api`, only what `api` declares `pub` is visible, always
  with the module's name: `api.fetch(x)`, `api.LIMIT`, `api.Client` as a type, `api.Shape.Circle(r)` as a value and
  as a pattern. It is how `std` modules already work (`math.sqrt`). The other options were qualifying only
  functions and constants (two rules, and type names collide) and importing everything unqualified (a file's
  namespace grows with whatever its imports declare).
- **A folder is a module** (design, section 17): `import ./api` is the file `api.hp` or the folder `api/`, whose
  `.hp` files form one module. This part is built in 7c2.
- **The manifest is `harpia.toml`**, read with `toml` and `serde` (the dependencies decision 0009 allows):
  `[package]` with `name` (a lowercase letter, then lowercase letters, digits, `_`, `-`), `version` (`MAJOR.MINOR.PATCH`)
  and, optionally, `harpia` (the language version, `MAJOR.MINOR`, checked for its shape only until there are
  releases to compare with), and an empty `[dependencies]`. Unknown keys are errors. Dependencies on other packages
  and the lock file stay unscheduled.
- **A project** is the folder with `harpia.toml`, found from the current folder going up; its entry is `main.hp`
  and `harpia build` writes `target/<name>`.
- **A file argument is a name ending in `.hp`.** `harpia run`, `build`, `check`, `test` and `fmt` with no file work on
  the project; with a file, nothing changes. `harpia run -- a b` runs the project with arguments.

## How 7c2 does it

- `modules::load` puts the texts of all the files one after the other in one `SourceFile`, so a `Span` stays two
  numbers and means one place; a table of file parts says which file holds an offset. Errors name the right file.
- `modules::link` renames what a module declares to `module.name` and every use of it, before the checker runs.
  A name with a dot cannot be written by a programmer, so it never clashes, and the checker's messages show the
  name as it is written. The rewrite follows scopes, so a variable named like a function still hides it. The
  other option, making the checker know modules, meant changing the sixty places where it looks a name up.
- A module is found by its real path, so one imported from two places is loaded once and its types are the same.

## Consequences

- Manifest errors have codes of their own: E0301 (the file's shape) and E0302 (a value not written as asked), and
  E0299 for a `[dependencies]` that is not empty.
- Qualified type and pattern paths (`api.Client`) work for modules of the project (7c2); the standard library's
  types still have no path.
- `pub` is checked on the items of a module (E0263). On the fields and methods of a struct it is read, not checked:
  that needs the checker to know where a struct was declared, and is listed under "Not scheduled".
- `harpia fmt` takes folders, and with no argument formats every `.hp` file of the project except `target/`.
