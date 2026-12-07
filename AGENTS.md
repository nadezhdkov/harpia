# Harpia

Harpia is a statically typed, compiled language, written as a Rust compiler: `.hp` source to C to a native
executable. Architecture: `docs/architecture/overview.md`. What the language accepts today:
`docs/language/reference.md`. Roadmap: `docs/roadmap.md`.

## Commands

```sh
cargo build                          # build the compiler
cargo test                           # unit and golden tests
cargo clippy --all-targets           # must be warning-free
cargo fmt --check
./target/debug/harpia run <file.hp>   # compile and run
./target/debug/harpia test <file.hp>  # run the `@test` functions
./target/debug/harpia fmt [--check] [file.hp | folder]...  # format files; --check changes nothing
./target/debug/harpia new <name>      # create a project (`harpia.toml` + `main.hp`); `init` does it in place
./target/debug/harpia inspect <file.hp> --tokens | --ast | --hir | --emit-c | --recursion
HARPIA_BLESS=1 cargo test --test golden   # regenerate golden files; review `git diff tests/`
make sanitize                        # run tests under ASAN, UBSan and leak detection (needs clang)
```

## Rules

Rules are in `.claude/rules/` (read them whatever agent you are): `git.md` (branches, worktrees, commits, pull requests), `testing.md` and
`architecture.md` (changing the compiler). The workflow is written in `docs/development/workflow.md`.

## Invariants

- Never work on `main`. Each phase or feature gets its own worktree `../whope-<slug>` and a pull request.
- `cargo fmt --check`, `cargo clippy --all-targets` and `cargo test` pass before a pull request is opened.
- A feature the compiler does not support yet is reported as `E0299` naming its phase; it never crashes.
- A language change updates `docs/language/`, the changelog and the tests together.
- Language: documentation is in English (`docs/`). The Portuguese mirror in `docs/pt-BR/` is maintained by the owner;
  do not update it in a pull request. Code, comments, commits and pull requests are in English. Talk to the user in the language
  they write in.
