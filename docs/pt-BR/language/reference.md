# Referência da linguagem

O que o compilador aceita hoje. A linguagem cresce fase por fase (veja o [roadmap](../../../README.md#roadmap)); tudo o
que o parser lê mas o compilador ainda não suporta é reportado como `E0299`, com o nome da fase que traz o recurso.

> Os exemplos de código são os mesmos da versão em inglês, inclusive os comentários.

## O que compila hoje

```harpia
const LIMIT = 2 ** 10                    // computed at compile time

fn area(r: float) -> float = 3.14159 * r ** 2.0

fn greet(name: string, greeting: string = "Hello") {
    print("{greeting}, {name}!")
}

fn main() {
    var total = 0
    total += LIMIT
    greet(greeting: "Hi", name: "Ana")   // named arguments, any order
    print(area(2.0), total, total > 1000, sep: " | ")
    let age = input("Age? ")
}
```

- Tipos `int` (64 bits), `float` (64 bits), `bool`, `string`; sem conversões implícitas:
  `float(x)`, `int(x)` (descarta a fração) e `string(x)` convertem.
- `let`, `var` e `const`; `+=` e afins; parâmetros com valor padrão; argumentos nomeados.
- A aritmética de `int` para o programa com uma mensagem `panic:` em caso de overflow e de divisão
  por zero (código de saída 101). `float` segue o IEEE 754.
- `+` junta strings; `==` e `<` comparam byte a byte; `"{expr}"` interpola.
- `print(valores..., sep: " ", end: "\n")` e `input(prompt)`.
- Argumentos e operandos são avaliados da esquerda para a direita, na ordem em que foram escritos.
- Strings montadas em tempo de execução ainda não são liberadas; o ARC chega na fase 5.

### Controle de fluxo

```harpia
fn first_square_over(limit: int) -> int {
    var i = 0
    loop {
        if i * i > limit { return i }
        i += 1
    }
}

fn main() {
    for i in 1..=15 {                     // `..` excludes the end, `..=` includes it
        if i % 3 == 0 { continue }
        print(i)
    }
    defer print("bye")                     // runs when main ends, however it ends
    let size = if first_square_over(50) > 5 { "big" } else { "small" }
    let code = loop {
        let line = input("> ")
        if line != "" { break line }      // a `loop` gives the value of its `break`
    }
}
```

- `if` / `else if` / `else` é um comando ou, com `else`, um valor: cada ramo termina com
  um valor do mesmo tipo. Um ramo que sai (`return`, `break`, `continue`) serve para qualquer tipo.
- Condições são `bool`; `if x` com `int` ou `string` é erro, não um teste de "verdadeiro".
- `while cond { }` e `loop { }`, que repete até um `break`; `break valor` dá um valor ao `loop`.
- `for i in a..b` e `for i in a..=b` sobre `int`, e `for _ in` para repetir. O fim é calculado
  uma vez; a variável do laço não pode mudar; intervalos de trás para frente são vazios.
- `defer` executa código quando seu bloco termina: na última linha e em cada `return`, `break` e
  `continue` que o abandona, o último `defer` primeiro. O valor de um `return` é calculado antes.
  Um `panic` para o programa sem executá-lo.
- Uma função com tipo de retorno deve dar `return` em todos os caminhos: o verificador acompanha `if`/`else`
  e `loop`, e sabe que um `while` ou `for` pode executar zero vezes.

### Structs

```harpia
struct Account {
    owner: string
    balance: float = 0.0                  // a default: the field can be left out

    fn summary() -> string = "{self.owner}: {self.balance}"

    mut fn deposit(amount: float) {       // `mut fn` may change `self`
        self.balance += amount
    }
}

fn main() {
    var account = Account(owner: "Ana")   // or positional: Account("Ana", 10.0)
    account.deposit(100.0)
    let copy = account                    // a copy: structs are values
    print(account)                        // Account(owner: "Ana", balance: 100.0)
    print(copy == account)                // true: `==` compares every field
}
```

- Uma struct é um valor: atribuir, passar ou devolver uma struct a copia.
- Crie uma citando seus campos, por nome ou em ordem; os valores padrão preenchem o resto.
- Métodos acessam os campos por `self`. Um método `fn` vê uma cópia; um `mut fn` altera o
  valor em que é chamado, então precisa de um `var` (ou de `self` em outro `mut fn`).
- Campos de um `var` podem mudar, inclusive os aninhados: `line.from.x += 1`. Campos de um `let`,
  de um parâmetro ou da variável de um `for` não podem.
- `==` e `!=` comparam campo a campo; `print` e a interpolação mostram `Nome(campo: valor, ...)`.
- Uma struct não pode conter a si mesma, nem por meio de outra struct: seu tamanho seria infinito.
  Structs genéricas e `implements` chegam depois, na fase 4; `init`, `deinit` e classes na fase 5.

### Enums e `match`

```harpia
enum Shape {
    Circle(radius: float)
    Rect(width: float, height: float)
    Dot                                   // a variant without data

    fn area() -> float = match self {
        Circle(r) => 3.14 * r * r
        Rect(w, h) => w * h
        Dot => 0.0
    }
}

fn grade(score: int) -> string = match score {
    90..=100 => "A"
    60..90 => "pass"
    0 | 1 => "zero"
    n if n < 0 => "invalid"
    _ => "fail"
}

fn main() {
    let shape = Shape.Rect(width: 2.0, height: 3.0)
    print(shape, shape.area())            // Rect(width: 2.0, height: 3.0) 6.0
    print(shape == Shape.Dot)             // false
}
```

- Uma variante é criada como `Enum.Variante`, com seus campos por nome ou em ordem, quando os tem.
  Um enum é um valor, como uma struct, e `==` compara a variante e seus campos.
- `match` é uma expressão: cada braço dá um valor do mesmo tipo (ou nenhum, como comando).
  Executa o primeiro braço que combina; um braço pode terminar em `if condição` para ter uma guarda.
- Padrões: `_`, um nome que recebe o valor, um literal (`int`, `bool`, `string`), um intervalo
  (`1..=9`, `1..9`), uma variante com um padrão por campo (`Circle(r)`, `Shape.Rect(_, h)`), uma
  `const` e `a | b` (sem nomes). Num `match` sobre um enum, a variante pode ser escrita
  sem o nome do enum.
- Um `match` deve cobrir todos os casos, senão o programa não compila; braços com guarda não
  contam. Um nome em maiúscula que não é variante é erro, não uma variável nova.
- Um enum não pode conter a si mesmo, nem por meio de outro tipo. Enums genéricos chegam depois, na fase 4.
  Métodos funcionam como nas structs, mas um `mut fn` num enum ainda não pode atribuir a `self`.

### Optionals e erros

```harpia
struct User {
    name: string
    nickname: ?string = none              // `?T` é um `T` ou `none`
}

fn find_user(id: int) -> ?User {
    if id == 1 { return User(name: "Ana") }   // um `T` vira `?T` sozinho
    return none
}

fn divide(a: float, b: float) -> !float {     // `!T` é um `T` ou um erro
    if b == 0.0 { return error("division by zero") }
    return a / b
}

fn ratio(a: float, b: float) -> !float {
    let q = divide(a, b)?                     // `?` devolve o erro na hora
    return q * 100.0
}

fn main() -> !void {
    let name = find_user(1)?.name ?? "unknown"   // `?.` encadeia, `??` dá um valor reserva
    if let user = find_user(1) {                 // `if let` desembrulha
        print(user.name)
    }
    match divide(1.0, 0.0) {
        Ok(v) => print("ok", v)
        Err(e) => print("failed:", e.message)
    }
    print(ratio(1.0, 4.0)?)                      // no `main`, um erro encerra o programa
}
```

- `?T` guarda um `T` ou `none`; `!T` guarda um `T` ou um `Error`; `!void` é uma função que não devolve nada mas pode
  falhar. Não existe `null`: só um `?T` pode ser `none`.
- Um `T` vira `?T` e `!T` sozinho (`return 5`, `let x: ?int = 5`, argumentos, campos); `none` serve para qualquer `?T` e
  `error("mensagem")` para qualquer `!T`. Sem um tipo para acompanhar, `none` é um erro: `let x = none` precisa de
  `let x: ?int = none`.
- `error("mensagem")` cria um `Error`; `e.message` o lê. O `print` mostra `Some(5)`, `none`, `Ok(5)`, `Err(mensagem)`.
- `valor?` desembrulha um `?T` ou `!T`, ou faz a função devolver `none` ou o erro na hora, executando antes o código
  dos seus `defer`. A função deve devolver o mesmo tipo: `?U` para um `?T`, `!U` para um `!T`.
- `a ?? b` é `a`, a menos que seja `none`, e só então `b` é executado. `a?.campo` e `a?.metodo()` dão `none` quando `a` é
  `none`, e um `?T` caso contrário.
- `if let x = valor { ... } else { ... }` liga o que está dentro de um `?T` (ou o valor de um `!T`). Qualquer padrão
  serve: `if let Shape.Circle(r) = shape`. `Some(p)`, `none`, `Ok(p)` e `Err(p)` casam com o próprio embrulho.
- `match` também funciona: um `?T` precisa de `Some` e `none`, um `!T` de `Ok` e `Err` (ou de um caso geral).
- `==` e `!=` funcionam em optionals, inclusive contra `none` ou um valor simples: `x == none`, `x == 5`.
- O `main` pode devolver `!void`; se falhar, a mensagem vai para a saída de erro e o código de saída é 1.
- Um `?T` ou `!T` guarda o `T` dentro de si, então uma struct não pode conter um optional de si mesma.
- Ainda não: um `if` ou `match` cujos ramos são `T` e `none` não é unificado (use `return` ou dê um tipo à
  variável), e o `Result[T, E]` genérico com seu próprio enum de erros chega com os generics.

## Comandos e quebras de linha

Uma quebra de linha termina um comando, exceto quando:

- está dentro de `( )` ou `[ ]`;
- a linha termina com `(`, `[`, `{`, `,`, `.`, `:`, `=`, `->`, `=>`, um operador binário, `and` ou `or`;
- a próxima linha começa com `.` ou `?.` (encadeamento de métodos).

```harpia
let total = price +
            tax                       // continues: the line ends with +

let sum = items
    .filter(x => x > 0)               // continues: the line starts with .
    .sum()

let file = fs.open(path)?             // ends here: postfix ? can end a statement
```

## Precedência dos operadores

Do mais fraco para o mais forte. Comparações não podem ser encadeadas: escreva `a < b and b < c`.

| Operadores | Associatividade |
| ---------- | --------------- |
| `or` | esquerda |
| `and` | esquerda |
| `not` (prefixo) | |
| `==` `!=` `<` `<=` `>` `>=` `in` `not in` `is` | nenhuma |
| `??` | direita |
| `..` `..=` | esquerda |
| `\|` | esquerda |
| `^` | esquerda |
| `&` | esquerda |
| `<<` `>>` | esquerda |
| `+` `-` | esquerda |
| `*` `/` `%` | esquerda |
| `-` `~` (prefixo), `await`, `spawn` | |
| `**` | direita |
| chamadas, `.campo`, `?.campo`, `[índice]`, `?` pós-fixo | esquerda |

`{` depois de `=>`, `spawn` ou `defer` abre um bloco; em qualquer outro lugar onde começa uma expressão
é um literal de mapa (`{}` é um mapa vazio).
