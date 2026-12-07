# Testing

```sh
cargo test
```

The golden tests compare `harpia inspect` output with the `.tokens`, `.ast`, `.hir` and `.rec` (recursion report,
`tests/recursion/`) files,
compare `harpia fmt` with the `.out` of each file in `tests/fmt`, and the manifest reader with the `.out` of each
`.toml` in `tests/project`. `tests/native.rs` checks that the memory of a secret is zero when it is freed (the runtime compiled with a `free` that looks), builds a C library of its own and links it into a project, builds a library of Harpia with
`harpia build --lib` and calls it from a C program (static and shared), and checks the generated C of `extern` calls; the calls to the C library are in `tests/run/extern_c.hp`, run by the sanitizers too (a string lent to
C must leave nothing behind). Lambdas have their own run tests (`tests/run/lambdas.hp`, `lambdas_more.hp`), which the sanitizers check for leaks: a closure
made a thousand times in a loop must leave nothing behind. `tests/lsp.rs` drives `harpia lsp` the way an editor does (JSON-RPC on its stdin and stdout) and cuts programs at every
character to ask the analysis about every place. `tests/modules` holds programs of several files (each folder with a `main.hp` is run from inside, its output compared
with `expected.out`; the cases of errors hold the errors), and `tests/modules.rs` also cuts their entry files at every
character. `tests/project.rs` runs the `harpia` binary on projects in a temporary folder (`new`, `init`,
and the commands with no file),
run the `@test` functions of each file in `tests/test` (comparing the report of `harpia test` with its `.out`),
and compile and run each program in `tests/run`, comparing what it prints (and, when it fails,
its error output and exit code) with the `.out` file. Another test cuts every test program at
every character and checks the parser and checker never crash or hang, nor the recursion report on what
still checks.
After an intended change, regenerate them and review the diff:

```sh
HARPIA_BLESS=1 cargo test --test golden
git diff tests/
```

Before opening a pull request, `cargo test`, `cargo clippy --all-targets` and `cargo fmt --check` must pass.
Every new feature comes with a golden check (`tests/check/`), an error check for its mistakes and a run test
(`tests/run/`).
