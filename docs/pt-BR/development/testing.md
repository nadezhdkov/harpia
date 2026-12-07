# Testes

```sh
cargo test
```

Os testes golden comparam a saída de `harpia inspect` com os arquivos `.tokens`, `.ast` e `.hir`, e compilam e executam
cada programa de `tests/run`, comparando o que ele imprime (e, quando falha, a saída de erro e o código de saída) com o
arquivo `.out`. Outro teste corta cada programa de teste em cada caractere e confere que o parser e o verificador nunca
travam nem ficam em laço infinito.
Depois de uma mudança intencional, gere os arquivos de novo e revise a diferença:

```sh
HARPIA_BLESS=1 cargo test --test golden
git diff tests/
```

Antes de abrir um pull request, `cargo test`, `cargo clippy --all-targets` e `cargo fmt --check` devem passar.
Todo recurso novo vem com um teste de verificação (`tests/check/`), um teste dos seus erros e um teste de execução
(`tests/run/`).
