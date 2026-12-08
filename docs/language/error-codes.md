# Error codes

Every diagnostic has a code. `E01xx` come from the lexer and parser, `E02xx` from the checker and the linking of modules, `E03xx` from the project manifest `harpia.toml`.

| Code  | Meaning |
| ----- | ------- |
| E0101 | Unterminated string |
| E0102 | Unexpected character |
| E0103 | Invalid number (missing digits, unknown suffix) |
| E0104 | Unknown or invalid escape |
| E0105 | Unmatched `}` in a string |
| E0106 | Unterminated block comment |
| E0107 | Unmatched or unclosed bracket |
| E0108 | Invalid character literal |
| E0109 | Empty or unterminated interpolation |
| E0110 | Expected a specific token |
| E0111 | Expected an expression |
| E0112 | Expected a type |
| E0113 | Expected a pattern |
| E0114 | Expected a declaration at the top level |
| E0115 | Two statements on one line without `;` |
| E0116 | Assignment to something that is not a variable, field or element |
| E0117 | Chained comparison |
| E0118 | Positional argument after a named argument |
| E0201 | Operator used on types it does not work on |
| E0202 | Value of the wrong type |
| E0203 | Unknown name |
| E0204 | Unknown type |
| E0205 | Wrong number of arguments or fields |
| E0206 | Change to a `let`, a parameter, a `const`, a function, or `self` outside `mut fn` |
| E0207 | Name declared twice |
| E0208 | Function can end without returning its value |
| E0209 | Call of something that is not a function, or a function used as a value |
| E0210 | Integer literal too large for `int` |
| E0211 | `const` not computable at compile time |
| E0212 | Missing or invalid `main` |
| E0213 | Function, method or struct defined twice, or named like a built-in |
| E0214 | Use of something with no value: a call that returns nothing, a `loop` without `break value` |
| E0215 | Unknown or repeated named argument |
| E0216 | `break` or `continue` outside a loop |
| E0217 | `break` with a value in a `while` or `for` loop |
| E0218 | Branches of an `if`, or `break`s of a `loop`, with different types |
| E0219 | `if` without `else` used as a value |
| E0220 | `return`, `break` or `continue` leaving a `defer` |
| E0221 | `for` over something that is not a range |
| E0222 | Unknown field or method, or a field used as a method (or the reverse) |
| E0223 | Struct or enum that contains itself (directly, not through a list or a map) |
| E0224 | `self` outside a method |
| E0225 | `float` used as a pattern |
| E0226 | `match` without arms |
| E0227 | `match` that does not cover every case |
| E0228 | Variant, `Some`, `Ok` or `Err` pattern with the wrong number of fields |
| E0229 | Field in an enum |
| E0230 | Range pattern that matches nothing |
| E0231 | `none` without a type to go with |
| E0232 | `?` in a function that does not return the same kind (`?T` or `!T`) |
| E0233 | `?` on a value that is neither `?T` nor `!T` |
| E0234 | `?.` on a value that is not an optional |
| E0235 | Wrong number of type arguments, or type arguments on something that is not generic |
| E0236 | Type parameter that cannot be inferred from the arguments |
| E0237 | Unknown or malformed constraint (`T: Missing`) |
| E0238 | Type argument that does not satisfy its constraint |
| E0239 | `implements` without all the methods of the interface |
| E0240 | `implements` of something that is not an interface, or a malformed `implements` |
| E0241 | `[]` without a type to go with |
| E0242 | Compound assignment whose index is computed (`xs[f()] += 1`) |
| E0243 | Index with more or fewer than one value |
| E0244 | Type that cannot be the key of a `map` or the element of a `set` |
| E0245 | `{}` without a type to go with |
| E0246 | `init` that does not set a field without default |
| E0247 | Call to `init` or `deinit` |
| E0248 | `weak` field outside a class, or not of type `?Class` |
| E0250 | Second `init` or `deinit` in a class |
| E0251 | `deinit` in a struct |
| E0252 | `import std.x` of a module that does not exist |
| E0253 | Function or constant that a standard library module does not have |
| E0254 | Format in `{value:format}` that does not parse or does not fit the value |
| E0255 | `recur` not in tail position |
| E0256 | `recur` past a pending `defer`, or while a variable holds an object |
| E0257 | `@test` on something other than a top-level function, with arguments or twice, or on a function with parameters or a return value |
| E0258 | `var _` or `const _`: only `let _ = value` ignores a value |
| E0259 | `import ./path` that finds no module, finds a file and a folder, a folder with no `.hp` file, or a file that cannot be read |
| E0260 | Modules that import each other in a circle |
| E0261 | Name of an import that is not a name, is used twice, or is also something the file declares or imports |
| E0262 | `module.name` where the module has no such name |
| E0263 | `module.name` where the name is not `pub` |
| E0310 | Calling a C function (`extern "c" fn`) or reading a C string (`c_string`) outside `unsafe { }` |
| E0311 | `extern` function with an ABI other than `"c"` or with generics |
| E0312 | A type that cannot cross to C (`string`, `int`, a struct...), `c_void` with no pointer, or a pointer to something that is not a C type or an `extern "c" struct`; also in a function exported to C |
| E0313 | An exported function (`extern "c" fn` with a body) whose C name is already taken: `harpia_free`, or another export of a module |
| E0314 | `harpia build --lib` of a program that exports nothing |
| E0320 | Showing a `Secret[string]`, or a value that holds one, with `print`, interpolation or `string(x)` |
| E0321 | Comparing a `Secret[string]`, or a value that holds one, with `==`, `!=` or an ordering |
| E0322 | `Secret[T]` with a `T` that is not `string` |
| E0330 | A lambda parameter whose type cannot be known: no annotation and no function type where the lambda is written |
| E0331 | A lambda with a different number of parameters than the function type it is written for |
| E0332 | `recur` inside a lambda |
| E0333 | A `let`, `var`, `for` variable or pattern binding that nothing reads: use it, remove it, or write `_` |
| E0340 | A callback given to a C function that uses variables from around it: a C function pointer has nowhere to keep them |
| E0345 | Taking a tuple apart wrongly: `let (a, b) = value` or a tuple pattern with another number of names, on something that is not a tuple |
| E0344 | A tuple with fewer than two or more than four elements |
| E0346 | A function inside a function that is generic or has default values |
| E0343 | An `extern "c" struct` with a field that is not a C type, a pointer or a C struct, or with a default value, generics, `implements` or a method |
| E0342 | `read`, `write`, `offset` or `elem_size` on a `*c_void`: convert it first with `cast_int()`, `cast_char()`, ... |
| E0341 | A callback that is a variable: give the name of a function, or a lambda written in the call |
| E0334 | An `import` that nothing uses: no `alias.name` for a file or folder, no `module.name` for `std.module` |
| E0299 | Feature not supported yet (names the roadmap phase that adds it, or says it is not scheduled) |
| E0301 | `harpia.toml` that is not TOML, has a key or table the manifest does not have, misses `[package]`, `name` or `version`, or has a value of the wrong type |
| E0302 | `name`, `version`, `harpia` or a `[link]` library or folder of the manifest not written the way it asks |
