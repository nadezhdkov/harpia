# 0020: The language is called Harpia

Date: 2026-12-07. Status: accepted.

## Context

The owner wanted a name that says more about where the language comes from. The harpy eagle (*Harpia harpyja*, the
*gavião-real* in Portuguese) is the largest eagle of the Brazilian forests, a hunter with a sharp eye. The mascot and
the banner were drawn for it.

## Decision

- **Name**: Harpia. Written with a capital in text, lowercase where it is a command, a file or a crate.
- **Command and crate**: `harpia` (`harpia run`, `harpia test`, `harpia fmt`, ...), crate `harpia`.
- **Files**: source files end in `.hp` (was `.wh`); the manifest is `harpia.toml`; the project folder for local state is
  `.harpia/`.
- **Environment**: variables start with `HARPIA_` (`HARPIA_CC`, `HARPIA_CFLAGS`, `HARPIA_LDFLAGS`, `HARPIA_BLESS`, ...).
- **Generated C and the runtime**: the runtime and the generated code use the prefix `hp_` (`hp_list`, `hp_string`,
  `HP_...`). What a C user sees of a library built with `harpia build --lib` uses the full name: `harpia_free`,
  the header `harpia_rt.h`, guards `HARPIA_..._H`.
- **Everything was renamed in one pull request, with a script**, so no file mixes the two names: sources, tests and
  their expected outputs, `docs/` and the Portuguese mirror `docs/pt-BR/` (only this time: the rename touches every
  line that names the language), changelogs and decisions already written. Older decisions and changelog entries
  therefore say Harpia even where the language was still called something else when they were written.
- **What stays until the owner changes it**: the repository address (`github.com/nadezhdkov/whope`, in links to pull
  requests) and the name of the repository folder, so the worktree rule still says `../whope-<slug>`. When the
  repository is renamed on GitHub, those two are a search and replace.
- **The mascot** is the harpy eagle, in `docs/assets/harpia-mascot.png` (black and white) and the colour drawing
  on the banners; the old mascot was removed.

## Consequences

- Programs written for the old name need `.hp` as the extension, `harpia.toml` and `HARPIA_*`; the language itself did
  not change. There are no users yet, so no compatibility is kept.
- `import ./api` now looks for `api.hp`, and a folder module reads its `.hp` files.
- Programs that the old compiler produced as C have other names (`hp_`); nothing outside the repository depended on them.
