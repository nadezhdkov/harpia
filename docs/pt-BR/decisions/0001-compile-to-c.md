# 0001: Compilar para C

Data: 2026-12-05. Status: aceita.

## Contexto

O Harpia precisa gerar executáveis nativos rápidos e, mais tarde, conversar com C, Rust, Go, Python, Java e Kotlin pela
ABI de C. Escrever um back end nativo (geração de código, otimização, ligação para cada plataforma) levaria muito mais
tempo que a própria linguagem.

## Decisão

O compilador gera um arquivo C11 e chama o compilador C do sistema. O runtime é um header em C colado no topo da saída.

## Consequências

- Otimização, ligação e todas as plataformas suportadas vêm do `clang` ou do `gcc`.
- A interoperabilidade com C é natural; a ABI de C já é o alvo.
- É preciso ter um compilador C instalado para construir programas em Harpia.
- O C gerado deve ser legível (`harpia inspect --emit-c`) e nunca causar comportamento indefinido: overflow, divisão por
  zero e ordem de avaliação são tratados no gerador e no runtime.
- Os locais dos erros do compilador C não voltam para os arquivos `.hp`, então o verificador precisa pegar todo engano
  antes.
