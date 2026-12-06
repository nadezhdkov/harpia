# 0003: Dividir a fase 4 em quatro pull requests

Data: 2026-12-05. Status: aceita.

## Contexto

A fase 4 do roadmap é grande: structs, enums e `match`, optionals e erros, interfaces e generics. Um só pull request seria
grande demais para revisar e esconderia erros de design.

## Decisão

| Parte | Conteúdo | Situação |
| ----- | -------- | -------- |
| 4a | structs e métodos | mergeada (#3) |
| 4b | enums e `match` | mergeada (#4) |
| 4c | optionals e erros: `?T`, `!T`, `?`, `if let` | pronta (pull request aberto) |
| 4d | interfaces e generics | planejada |

## Consequências

- Cada parte deixa o compilador funcionando e testado.
- Recursos que dependem de uma parte posterior (`if let` para optionals, enums genéricos) são reportados como `E0299`
  com a fase que os traz, até essa parte chegar.
