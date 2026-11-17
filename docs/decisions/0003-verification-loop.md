# 0003 — Verification loop and `.codec.toml`

Date: 2026-11-17. As of `codec@67d7f59` (check landed in `774d91a`).
Source: issue #3, milestone M3 in [PLAN.md](../PLAN.md).

## Context

M2 can write code, but a successful re-parse only proves the file is still
syntactically valid. Types, borrows, and lints live in the language toolchain.
M3 had to surface those results without dumping compiler prose into the model's
context, and it had to make a failed check undo the edit.

## Configuration

Checks and formatters are per-language commands in `.codec.toml`:

```toml
[rust]
check = "cargo check --quiet --message-format=json"
format = "rustfmt --edition 2024 --emit stdout"
```

- Discovery walks up from the target file (or the first requested path) to the
  filesystem root and takes the first `.codec.toml`. Unknown keys are a usage
  error, so a typo cannot silently disable a command.
- `check` runs from the config's directory through `sh -c`. It may contain
  `{file}` to run once per file; without it, it runs once.
- `format` reads the new content on stdin and writes formatted content on
  stdout, from the target file's directory. It may use `{file}`. This keeps
  `--dry-run` free of temporary files and lets tools that discover config from
  the file path or the working directory keep working.
- Both fields are optional. Without `format`, the built-in rustfmt/clang-format
  path from M2 remains. A missing command or tool is a usage error (exit 2),
  never a panic.
- This repository's own `.codec.toml` configures Rust check and format. Java has
  no check command here; `--parse-only` covers it.

## `check`

`codec check [--parse-only] <path...>` prints one row per diagnostic:

```
src/main.rs:1-1 error E0308 mismatched types
```

- `--parse-only` walks tree-sitter and reports each outermost `ERROR` or
  `MISSING` region. Nested error nodes describe the same region and are
  suppressed. No configuration is needed.
- Configured mode parses cargo JSON (`reason: compiler-message`) and generic
  `path:line[:col]: severity[code]: message` output, including continuation
  lines. It does not print `rendered`, source snippets, or box drawing.
- Severity is `error`, `warning`, or `note`; levels such as `help` and
  `failure-note` are not diagnostics.
- Rows are filtered to the requested files. When rows are dropped, a final
  `!filtered: N diagnostic(s) outside the requested paths` line keeps the cut
  visible.
- Exit 0 means the check ran, not that it was clean. Errors are rows. Exit 2
  means the config or tool failed. This lets an agent consume a report without
  treating "the compiler found something" as tool failure.
- Configured rows are relative to the `.codec.toml` directory. Parse-only rows
  use the path as discovered, like `find` and `tree`.

## `apply --verify`

- `--dry-run` and `--verify` cannot be combined: verification needs written
  files.
- Before writing, `apply` requires a configured `check` for every language in
  the transaction. A missing config or command exits 2 and touches nothing.
- After writing, it runs the check over the changed files and prints the diff,
  the diagnostics, and the outcome in one stream.
- Any `error` diagnostic restores every file from its planned original and
  exits 7. `warning` and `note` rows keep the edit and end with
  `!verified: N diagnostic(s), 0 error(s)`.
- If the check itself cannot run after writing, every file is restored and the
  check's error is returned (exit 2, or 6 if the restore also fails).
- Only diagnostics in the changed files are considered. An error in another
  file does not roll back this transaction; `!filtered` reports that it was
  seen.

## Measurements

On 2026-11-17, as of `codec@67d7f59`:

| Case | Raw | Codec |
|---|---|---|
| One type error (`E0308`) | 416 B of cargo prose | 45 B, one row |
| `check src` on this repository | - | 0.47 s warm, 0 rows |
| `check --parse-only src` | - | 0.02 s, 0 rows |
| `apply --verify` with a shell check | 2 ms without verify | 4-9 ms |
| `apply --verify` with `cargo check` | 2 ms without verify | about 0.45 s |

The compiler row is 9x smaller. The time cost is the tool's: codec adds process
handling and parsing, not a second compiler.

## Consequences

- An agent can read a diff and a diagnostic list in one response, then decide
  whether to retry. A failed verification leaves the tree as it was.
- A project without `.codec.toml` can still use `--parse-only`, but not
  `--verify`.
- The transaction uses one config, taken from the first changed file. A
  transaction spanning projects with different configs is not supported.
- Cross-file type errors are visible only when the checker reports them in the
  changed files. Semantic attribution arrives with the language-server layer.
