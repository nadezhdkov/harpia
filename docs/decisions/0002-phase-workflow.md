# 0002: One worktree and one pull request per phase

Date: 2026-12-05. Status: accepted.

## Context

The compiler is built in roadmap phases. The main checkout is also the one that is built and run every day, so it
cannot hold half-finished work.

## Decision

Each phase (or part of a phase) gets its own git worktree, `../whope-<slug>`, on a branch `<type>/<slug>`, and
reaches `main` through a pull request. After the merge the worktree and the branch are removed.

## Consequences

- `main` always builds and passes its tests.
- Several lines of work can exist at once, as stacked pull requests when one depends on another.
- The routine is written down in [workflow](../development/workflow.md).
