# Visão geral da arquitetura

O Harpia é um compilador escrito em Rust. Ele transforma código `.hp` em C e pede ao compilador C do sistema
(`$HARPIA_CC`, `$CC`, `cc`, `clang` ou `gcc`) que gere um executável nativo.

```text
código ──lexer──▶ tokens ──parser──▶ AST ──sema──▶ HIR ──cgen──▶ C ──cc──▶ executável
```

| Etapa | Arquivo | O que faz |
| ----- | ------- | --------- |
| Lexer | `src/lexer.rs`, `src/token.rs` | Texto em tokens; a interpolação de strings já vira partes. |
| Parser | `src/parser.rs`, `src/ast.rs` | Tokens em árvore sintática. Lê a linguagem **inteira**, mesmo o que o compilador ainda não sabe gerar. |
| Verificador | `src/sema.rs` | Resolve nomes, confere tipos, calcula `const`, confere que o `match` é exaustivo. Monta a HIR. |
| HIR | `src/hir.rs` | O programa verificado: nomes resolvidos, expressões tipadas, açúcar sintático removido. |
| Gerador de C | `src/cgen.rs`, `src/runtime/` | HIR em um arquivo C11, com o runtime colado no topo. |
| Driver | `src/driver.rs`, `src/main.rs` | O pipeline, a chamada ao compilador C e o comando `harpia`. |

Apoio: `diagnostic.rs` (códigos e exibição de erros), `span.rs` (trechos, linhas e colunas), `ast_print.rs`,
`hir_print.rs`, `tree.rs` e `inspect.rs` (a saída de `harpia inspect`).

## Invariantes

- **O parser está à frente do compilador.** Um recurso que o parser lê mas o verificador não suporta é reportado uma vez
  como `E0299`, com a fase do roadmap que o traz. Nunca pode travar nem gerar C errado.
- **A HIR de um programa com erros nunca é gerada.** O verificador não devolve programa se reportou algo, então o
  `cgen.rs` pode assumir que a HIR é válida.
- **Um erro por engano.** Uma expressão que já falhou tem o tipo `{error}`, que combina com qualquer coisa, então não é
  reportada de novo.
- **A ordem de avaliação é da esquerda para a direita.** O C deixa isso em aberto, então o `cgen.rs` guarda em
  temporárias, na ordem do código, tudo o que tem efeito.
- **Valores, não referências.** Structs e enums são valores em C, copiados na atribuição. Referências chegam com as
  classes, na fase 5.
- **Overflow de inteiro e divisão por zero param o programa** (`panic:`, código de saída 101).

## Como adicionar um recurso à linguagem

1. Veja o que o parser já produz (`harpia inspect --ast`). Mude o `parser.rs` só se ele não consegue ler a sintaxe ou a
   lê errado.
2. Dê um lugar ao recurso na HIR (`hir.rs`) e em `hir_print.rs`.
3. Ensine o `sema.rs` a verificá-lo. Cada engano tem seu código de erro, um trecho preciso e um `help`.
4. Gere o C em `cgen.rs`.
5. Escreva os testes (veja [testes](../development/testing.md)), atualize a
   [referência da linguagem](../language/reference.md), os [códigos de erro](../language/error-codes.md) e o changelog.

## Organização do código

```text
src/            o compilador (veja a tabela acima)
src/runtime/    o runtime em C colado em todo programa
tests/          testes golden: lexer/, parser/, check/, run/
examples/       pequenos programas em Harpia
docs/           documentação (inglês), docs/pt-BR/ (português)
changelog/      um arquivo por versão
```
