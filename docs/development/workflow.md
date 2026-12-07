# How we work

Each roadmap phase (or part of a phase) is one pull request, built in its own git worktree so that `main`
stays clean.

```text
idea ──▶ branch + worktree ──▶ implement + tests ──▶ cargo test / clippy / fmt ──▶ pull request ──▶ review ──▶ merge
```

## Day to day

**Start something new.** From the main checkout, create a sibling worktree on a new branch:

```sh
git worktree add ../whope-<slug> -b <type>/<slug> main
```

Branch names are `<type>/<slug>`: `feat/phase4c-optionals`, `fix/guard-lambda`, `docs/structure`.
Work only inside the worktree.

**Commit.** [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `docs:`,
`test:`, `refactor:`, `chore:`. One commit per pull request is fine; the title says what changed for the language.

**Check before the pull request.**

```sh
cargo fmt --check && cargo clippy --all-targets && cargo test
```

`make check` runs the same three; `make sanitize` runs the run tests under AddressSanitizer and leak detection
(needs clang); `make help` lists the other tasks (`make run FILE=x.wh`, `make bless`, ...).

**Open the pull request** against `main` using the template. List what changed in the language, how it was
verified and what was left out on purpose.

**After the merge,** update `main` and remove the worktree and the branch:

```sh
git pull --ff-only
git worktree remove ../whope-<slug>
git branch -d <type>/<slug>
```

Never delete a worktree with uncommitted or unpushed work.

## Rules

- `main` only changes through merged pull requests.
- A phase can be split into several pull requests (see [decision 0003](../decisions/0003-split-phase-4.md)).
- A change to the language comes with tests, an update to the reference and a changelog entry.
- Error messages are part of the product: a code, a precise location and a `help` that says what to do.

## Versions

[Semantic Versioning](https://semver.org/). While the language is under construction the version is `0.0.x`;
each release has a file in `changelog/` (copy `changelog/template.md`).
