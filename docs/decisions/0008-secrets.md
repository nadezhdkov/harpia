# 0008: Secrets: a protected type first, loading and tools later

Date: 2026-12-07. Status: accepted.

Source: the proposal "Harpia Secrets v0.1" (a design note kept outside the repository). This record keeps the parts
we will build, decides how they fit the language, and says what is left to other tools.

## Context

Programs read credentials (database passwords, API keys, tokens) from `.env` files or environment variables and
hold them as plain strings. Nothing stops a program from printing one, putting it in an error message or writing it
to a file, and `.env` files end up in commits. The proposal adds a protected type, a standard module, an encrypted
vault, a leak scanner and a CLI, plus teams, rotation, audit and cloud providers.

The owner also asked whether an annotation (`@secret`) could replace the type, so that a variable does not have to
be written as a secret.

## Decision

### The protection is a type; the annotation says where the value comes from

A protected value has the built-in type `Secret[T]` (Harpia writes type arguments in `[...]`, not `<...>`). The
protection must follow the value through `let copy = key`, function calls, fields, lists and generics; a type does
that, and the checker already checks every one of those places. An attribute stays on the declaration it is
written on; making it follow the value would be an information-flow analysis, which is a hidden type with worse
error messages.

The annotation is kept for what it does well: loading. `@secret("NAME")` on a field of a struct generates the code
that reads the value, so no variable calls `secrets.get` by hand:

```harpia
struct Config {
    @secret("DATABASE_URL") db_url: Secret[string]
    @secret api_key: Secret[string]           // name from the field: API_KEY
    @env("PORT") port: int = 8080
}

fn main() -> !void {
    let config = Config.load()?
    print(config.api_key)                     // error: a Secret cannot be printed
}
```

### Parts

Built in this order; S1 does not depend on any phase, the others wait for theirs.

| Part | Content | Needs |
| ---- | ------- | ----- |
| S1 | `Secret[T]` and `std.secrets` reading environment variables | nothing |
| S2 | `harpia secrets` CLI, an encrypted vault, `harpia run --env <name>` | the manifest (phase 7); the `age` crate |
| S3 | `@secret` and `@env` on struct fields, generating `load()` | attributes (phase 10) |
| S4 | `harpia secrets scan` and a lint for literals that look like keys | the tools of phase 7 |

Rules for S1:

- `secrets.get("NAME")` returns `!Secret[string]`. A missing variable is an error that names the variable, never a
  value.
- A `Secret[T]` cannot be printed, interpolated, converted with `string(...)`, passed to `error(...)` or written by
  `std.io` / `std.fs`. A struct, enum, optional, list or map that holds one cannot either. Each of these is a
  checker error with its own code and a help that names `.expose()`. A generic used with a `Secret` is checked
  for that instance, so `print` inside it is caught too.
- A `Secret` has no `==`: `secrets.equal(a, b)` compares in constant time, so the comparison does not leak the
  value through its timing.
- `s.expose()` returns the `T` inside. It is the one way out, explicit and easy to search for, like
  `ExposeSecret` in Rust's `secrecy`. The block form of the proposal (`secrets.expose(s) as value { ... }`) is not
  built: a block does not stop copies, so it would promise more than it gives.
- The runtime overwrites the memory of a secret when its last reference is released (best effort; copies made after
  `.expose()` are ordinary values).

S1 as built (2026-12-07):

- Only `Secret[string]` exists; `Secret[int]` and the rest are E0322. Environment variables are strings, and a type
  parameter would need a rule for each `T`.
- `std.secrets` also has `secrets.wrap(s)`, which makes a secret from a `string`: a value read from a prompt, a file
  or another program has to enter the type somewhere, and tests have nothing to read from the environment.
- The errors have codes of their own: E0320 (shown), E0321 (compared). A secret passed where a `string` is wanted is
  the usual E0202, with the help naming `.expose()`.
- The wiping is in the header of the counted buffer (`wipe`, the number of bytes to overwrite when the count reaches
  zero), so it happens whoever lets go last, the secret or a `string` from `.expose()`. The overwrite is a loop over
  a `volatile` pointer, which the C compiler may not remove.
- `secrets.equal` compares the bytes in constant time when the lengths are equal; the length itself is not hidden.

Rules for S2:

- Decryption happens in `harpia`, the Rust tool, never in the C runtime. `harpia run --env dev` opens the vault and
  passes the values to the program through its environment. A compiled program only reads its environment, so the
  same binary runs with a vault in development and with Vault, Kubernetes or the CI's secrets in production.
- The vault (`.harpia/secrets.lock`) uses `age`; no cryptography of our own. The private key is never stored in the
  repository. `harpia secrets set` reads values from a hidden prompt, never from arguments.
- There is no silent fallback to plain text. Production is never selected implicitly.

## Not built

Teams and identities, rotation, audit, OS keyrings and cloud providers (AWS, Azure, Google). They are platform
products; SOPS, Vault and the clouds' own managers already do this, and a Harpia program reads what they put in its
environment. The proposal's examples of `log`, `json`, `http` and `database` modules wait for those modules; when
they exist, their credential parameters take `Secret[string]`.

## Consequences

- Printing or logging a credential becomes a compile error in the common cases, not a review comment.
- `Secret[T]` is a new built-in type, like `?T` and `Duration`: the checker, the HIR printer and the C emitter learn
  it. It is a wrapper with no new runtime representation beyond the wiping on release.
- The protection is against accidents. A program that calls `.expose()` and sends the value away does so on
  purpose, and code outside Harpia (C functions through FFI, a debugger) is not covered.
