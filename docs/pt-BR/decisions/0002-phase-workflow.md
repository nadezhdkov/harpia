# 0002: Um worktree e um pull request por fase

Data: 2026-12-05. Status: aceita.

## Contexto

O compilador é construído em fases do roadmap. O checkout principal também é o que é compilado e executado todo dia,
então não pode guardar trabalho pela metade.

## Decisão

Cada fase (ou parte de uma fase) ganha seu próprio git worktree, `../whope-<slug>`, numa branch `<tipo>/<slug>`, e chega
ao `main` por um pull request. Depois do merge, o worktree e a branch são removidos.

## Consequências

- O `main` sempre compila e passa nos testes.
- Várias linhas de trabalho podem existir ao mesmo tempo, como pull requests empilhados quando um depende do outro.
- A rotina está escrita em [como trabalhamos](../development/workflow.md).
