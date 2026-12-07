# Testing

- `cargo test` runs the unit tests and the golden tests (`tests/golden.rs`).
- `tests/lexer`, `tests/parser`, `tests/check` hold `.hp` inputs with expected output next to them;
  `tests/run` holds programs with their expected output (`.out`) and input (`.in`).
- Regenerate expected files only after an intended change: `HARPIA_BLESS=1 cargo test --test golden`, then read
  `git diff tests/` before committing.
- Every feature needs: a check test for the program that works, a check test for its mistakes (one per error code)
  and a run test that compiles and executes it.
- A parser or checker bug gets a regression test.
- The robustness test cuts every test program at every character: the parser and checker must never crash or hang.
- `make sanitize` runs the run tests with AddressSanitizer, UBSan and leak detection (CI does too): a change to
  the emitter or the runtime must leave no leak and no memory error.
