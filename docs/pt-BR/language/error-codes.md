# Códigos de erro

Todo diagnóstico tem um código. Os `E01xx` vêm do lexer e do parser, os `E02xx` do verificador.

| Código | Significado |
| ----- | ------- |
| E0101 | String sem fim |
| E0102 | Caractere inesperado |
| E0103 | Número inválido (faltam dígitos, sufixo desconhecido) |
| E0104 | Escape desconhecido ou inválido |
| E0105 | `}` sem par numa string |
| E0106 | Comentário de bloco sem fim |
| E0107 | Colchete ou parêntese sem par ou sem fechar |
| E0108 | Literal de caractere inválido |
| E0109 | Interpolação vazia ou sem fim |
| E0110 | Esperava-se um token específico |
| E0111 | Esperava-se uma expressão |
| E0112 | Esperava-se um tipo |
| E0113 | Esperava-se um padrão |
| E0114 | Esperava-se uma declaração no nível superior |
| E0115 | Dois comandos na mesma linha sem `;` |
| E0116 | Atribuição a algo que não é variável, campo ou elemento |
| E0117 | Comparação encadeada |
| E0118 | Argumento posicional depois de um argumento nomeado |
| E0201 | Operador usado em tipos com os quais não funciona |
| E0202 | Valor do tipo errado |
| E0203 | Nome desconhecido |
| E0204 | Tipo desconhecido |
| E0205 | Número errado de argumentos ou campos |
| E0206 | Alteração de um `let`, de um parâmetro, de uma `const`, de uma função, ou de `self` fora de um `mut fn` |
| E0207 | Nome declarado duas vezes |
| E0208 | Função pode terminar sem devolver seu valor |
| E0209 | Chamada de algo que não é função, ou função usada como valor |
| E0210 | Literal inteiro grande demais para `int` |
| E0211 | `const` que não pode ser calculada em tempo de compilação |
| E0212 | `main` ausente ou inválida |
| E0213 | Função, método ou struct definidos duas vezes, ou com nome de item embutido |
| E0214 | Uso de algo sem valor: uma chamada que não devolve nada, um `loop` sem `break valor` |
| E0215 | Argumento nomeado desconhecido ou repetido |
| E0216 | `break` ou `continue` fora de um laço |
| E0217 | `break` com valor num laço `while` ou `for` |
| E0218 | Ramos de um `if`, ou `break`s de um `loop`, com tipos diferentes |
| E0219 | `if` sem `else` usado como valor |
| E0220 | `return`, `break` ou `continue` saindo de um `defer` |
| E0221 | `for` sobre algo que não é um intervalo |
| E0222 | Campo ou método desconhecido, ou campo usado como método (ou o contrário) |
| E0223 | Struct ou enum que contém a si mesmo |
| E0224 | `self` fora de um método |
| E0225 | `float` usado como padrão |
| E0226 | `match` sem braços |
| E0227 | `match` que não cobre todos os casos |
| E0228 | Padrão de variante, `Some`, `Ok` ou `Err` com número errado de campos |
| E0229 | Campo num enum |
| E0230 | Padrão de intervalo que não combina com nada |
| E0231 | `none` sem um tipo que o acompanhe |
| E0232 | `?` numa função que não devolve o mesmo tipo (`?T` ou `!T`) |
| E0233 | `?` num valor que não é `?T` nem `!T` |
| E0234 | `?.` num valor que não é um optional |
| E0299 | Recurso ainda não suportado (diz a fase do roadmap que o traz) |
