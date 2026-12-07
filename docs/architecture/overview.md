# Architecture overview

Harpia is a compiler written in Rust. It turns `.hp` source into C, then asks the system C compiler
(`$HARPIA_CC`, `$CC`, `cc`, `clang` or `gcc`) to build a native executable.

```text
source ──lexer──▶ tokens ──parser──▶ AST ──sema──▶ HIR ──cgen──▶ C ──cc──▶ executable
```

| Stage | File | What it does |
| ----- | ---- | ------------ |
| Lexer | `src/lexer.rs`, `src/token.rs` | Text to tokens; string interpolation is lexed into parts. |
| Parser | `src/parser.rs`, `src/ast.rs` | Tokens to a syntax tree. It reads the **whole** language, even what the compiler cannot build yet. |
| Checker | `src/sema.rs` | Resolves names, checks types, folds `const`, checks `match` is exhaustive. Builds the HIR. |
| HIR | `src/hir.rs` | The checked program: every name resolved, every expression typed, sugar removed. |
| C emitter | `src/cgen.rs`, `src/runtime/` | HIR to one C11 file, with the runtime pasted at the top. |
| Driver | `src/driver.rs`, `src/main.rs` | The pipeline, the C compiler call, the test runner and the `harpia` command. |

Support: `diagnostic.rs` (error codes and rendering), `span.rs` (byte spans, lines and columns),
`ast_print.rs`, `hir_print.rs`, `tree.rs` and `inspect.rs` (the output of `harpia inspect`). `recursion.rs` reads
the HIR for `harpia inspect --recursion`: it builds the call graph, finds the groups of functions that call each
other, and walks each recursive function with the checker's notion of tail position to say what is pending after
each call. `modules.rs` is what `import ./api` needs: `load` reads the files an entry file imports into one `SourceFile` (the
texts one after the other, so every span is a place in one text, with a table of which file is where), and `link`
parses them and renames what each module declares to `module.name`, in declarations and uses, following scopes and
`pub`, so the checker sees one program with no modules. `project.rs` reads `harpia.toml`, finds the project a command runs in and creates one (`harpia new`, `init`).
`lsp/` is `harpia lsp`, the language server: `mod.rs` speaks JSON-RPC on stdin and stdout and keeps the text of the open
files, and `analysis.rs` loads, links and checks the program a file belongs to (reading the open files instead of the
disk) and answers "what is at this place". The checker keeps where each variable and parameter is declared and used
(`CheckResult::symbols`, with the extent of each scope) and whose type owns each name after a dot
(`CheckResult::accesses`); the top-level names and the members of each type are read from the syntax tree of each
file, so they are there when the program does not link. Calls to C (`extern "c" fn`) are ordinary functions of the HIR with no body and a `c_name`; the emitter declares them
in a second unit of the same file (`#ifdef HARPIA_EXTERN_UNIT`), which holds only the declarations the program wrote
and a wrapper for each, so they cannot clash with the system headers the runtime includes; the driver compiles that unit
to an object and links it, with the libraries of `[link]`. The same unit holds the other direction: a function exported to C
(`extern "c" fn` with a body, `Function::export`) is a `static`-free function of the program's unit, and the C unit defines
its C name as a wrapper that starts the runtime on the first call; `harpia build --lib` (`driver::build_library`,
`cgen::header`) compiles both with `-fPIC` and archives or links them. A lambda is lifted by the checker to a `Function` with a hidden environment parameter (`Function::captured`), and
`Lambda { func, captures }` makes the closure: a `hp_closure`, a function pointer and a counted `hp_obj` environment that
holds the captured values (decision 0014). The checker keeps the contexts of the functions around a lambda in
`Checker::frames`, and a name found there is copied into the lambda. `formatter.rs` is `harpia fmt`: it works on tokens, not on the tree (which forgets comments and how
things were written), and checks that its output has the same tokens as its input.

## Tests

The checker records the `@test` functions in `Program::tests` and lowers `assert` and `assert_eq` into ordinary
HIR (an `if`, the values in hidden locals, an interpolated message) around one built-in, `AssertFailed`, which
prints and exits. `cgen::emit_tests` gives the program a `main` that runs the test whose index is its first
argument; `driver::run_tests` builds that once and runs it once per test, so a crash fails only its test.

## Platforms

The generated C is standard C11. The runtime (`src/runtime/harpia_rt.h`) has one platform layer, for files and
time: POSIX calls on Linux and macOS, and on Windows the C runtime's wide functions (`_wfopen`, `_wfindfirst64`,
...) with paths converted from UTF-8 to UTF-16, plus a few Win32 calls declared by hand (`windows.h` is not
included, so its macros cannot clash with names in programs). On Windows `main` also puts the standard streams in
binary mode and the console in UTF-8. The C compiler must accept GNU-style flags (`-std=c11 -O2 -o`), so MinGW-w64
gcc or clang; `-lm` is passed only outside Windows. CI (`.github/workflows/ci.yml`) runs `cargo test`, golden and
run tests included, on Linux, macOS and Windows, and once more on Linux with AddressSanitizer, UBSan and leak
detection (`HARPIA_CFLAGS`), so a leak or a memory error fails the build.

## Invariants

- **The parser is ahead of the compiler.** A feature the parser reads but the checker does not support
  is reported once as `E0299`, with the roadmap phase that adds it. It must never crash or generate wrong C.
- **The HIR of a program with errors is never emitted.** The checker returns no program when it reported
  anything, so `cgen.rs` can assume the HIR is valid.
- **One mistake, one error.** An expression that already failed has the type `{error}`, which matches
  anything, so it is not reported again.
- **Order of evaluation is left to right.** C leaves it open, so `cgen.rs` stores anything with an effect in a
  temporary, in source order.
- **Lists are values too.** Every `[]T` is the C type `hp_list` (length, room, pointer). The emitter writes a
  `hp_clone_*` call where a variable holding a list (directly or inside a struct) is read as a value, so no two
  variables share elements; looking at a list (indexing, `.len`, `for`, `==`) does not copy.
- **Values and references.** Structs, enums, lists and maps are C values, copied on assignment. Classes are
  references to heap objects counted by `hp_retain` / `hp_release` (see the reference, "Classes"). A value that
  holds objects (a struct, enum, optional, result, list or map with one inside) is counted too: `emit_counting`
  gives its type `hp_retain_X` / `hp_release_X`, which go through what it holds; `is_ref` and `ref_op` treat it
  like a reference.
- **Memory is counted** ([decision 0007](../decisions/0007-memory.md)). Strings, lists, maps and sets keep their
  contents in counted buffers (`hp_hdr`); a `hp_str` carries a pointer to its buffer's count, `NULL` for a
  literal. Every value the emitter holds is either borrowed (a variable, a literal) or owned by a temporary
  released when the statement ends (`hold`, `is_new`); storing a value takes a count, leaving a scope or
  overwriting releases one. Text for `print`, interpolation and `string(x)` is built in one `hp_buf` by the
  `hp_put_*` functions. A list or map changes only through the variable that owns it, so its buffer then has a
  count of one (`hp_unique` checks it).
- **Integer overflow and division by zero stop the program** (`panic:`, exit code 101).

## How to add a language feature

1. Check what the parser already produces (`harpia inspect --ast`). Change `parser.rs` only if it cannot
   read the syntax or reads it wrongly.
2. Give it a place in the HIR (`hir.rs`) and in `hir_print.rs`.
3. Teach `sema.rs` to check it. Report every mistake with its own error code, a precise span and a `help`.
4. Emit it in `cgen.rs`.
5. Add tests (see [testing](../development/testing.md)), update the
   [language reference](../language/reference.md), the [error codes](../language/error-codes.md) and
   the changelog.

## Source layout

```text
src/            the compiler (see the table above)
src/runtime/    the C runtime pasted into every program
tests/          golden tests: lexer/, parser/, check/, run/
examples/       small Harpia programs
docs/           documentation (English), docs/pt-BR/ (Portuguese)
changelog/      one file per version
```
