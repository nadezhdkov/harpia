# Git and GitHub

## Before changing anything

- `git status --short` and `git worktree list`. If the main checkout has uncommitted changes, ask what to do.
- Reuse an existing worktree for the same work instead of creating another.

## Branches and worktrees

- Branch `<type>/<slug>` with type `feat`, `fix`, `docs`, `test`, `refactor` or `chore`.
- Worktree `../whope-<slug>`, a sibling of the repository, created from an up-to-date `main`.
- Work, test and commit only inside the worktree, with absolute paths.
- After the merge, remove the worktree and the branch, and `git pull --ff-only` in the main checkout. Never remove a
  worktree with uncommitted or unpushed work.
- A phase that depends on an open pull request is stacked: branch from that branch and point the pull request at it.

## Commits

Conventional Commits. End the message with the attribution line the session asks for. Do not commit `target/`.

## Pull requests

Use `.github/pull_request_template.md`. State what changed in the language, how it was verified and what was left
out. Do not merge a pull request yourself; the owner does.
