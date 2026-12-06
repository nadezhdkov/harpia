# Como trabalhamos

Cada fase do roadmap (ou parte de uma fase) é um pull request, feito em um git worktree próprio para que o `main`
fique limpo.

```text
ideia ──▶ branch + worktree ──▶ implementar + testes ──▶ cargo test / clippy / fmt ──▶ pull request ──▶ revisão ──▶ merge
```

## No dia a dia

**Começar algo novo.** No checkout principal, crie um worktree irmão numa branch nova:

```sh
git worktree add ../whope-<slug> -b <tipo>/<slug> main
```

Os nomes de branch são `<tipo>/<slug>`: `feat/phase4c-optionals`, `fix/guard-lambda`, `docs/structure`.
Trabalhe só dentro do worktree.

**Commit.** [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `docs:`, `test:`,
`refactor:`, `chore:`. Um commit por pull request basta; o título diz o que mudou na linguagem.

**Conferir antes do pull request.**

```sh
cargo fmt --check && cargo clippy --all-targets && cargo test
```

**Abrir o pull request** para o `main` com o template. Liste o que mudou na linguagem, como foi verificado e o que ficou
de fora de propósito.

**Depois do merge,** atualize o `main` e remova o worktree e a branch:

```sh
git pull --ff-only
git worktree remove ../whope-<slug>
git branch -d <tipo>/<slug>
```

Nunca apague um worktree com trabalho não commitado ou não enviado.

## Regras

- O `main` só muda por pull requests mergeados.
- Uma fase pode ser dividida em vários pull requests (veja a [decisão 0003](../decisions/0003-split-phase-4.md)).
- Uma mudança na linguagem vem com testes, atualização da referência e uma entrada no changelog.
- Mensagens de erro fazem parte do produto: um código, um local preciso e um `help` que diz o que fazer.

## Versões

[Versionamento Semântico](https://semver.org/lang/pt-BR/). Enquanto a linguagem está em construção a versão é `0.0.x`;
cada versão tem um arquivo em `changelog/` (copie `changelog/template.md`).
