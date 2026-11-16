# codec — project plan

Status as of 2026-11-16, at the M0.5 commit.
Repository: `the working copy` (Rust, no remote yet).

## 1. What this is

`codec` is a structural navigation and editing layer for coding agents. Instead
of an agent reading a whole file to change one method, `codec` hands it the
declaration skeleton, a symbol path, and an exact byte range.

The bet: for structured languages, an agent that addresses code by symbol
rather than by line is cheaper, more accurate, and less destructive than one
that greps and rewrites text.

## 2. Non-negotiables (invariants)

These are the reasons the design holds together. A change that breaks one of
them needs an explicit decision recorded in `docs/`, not a quiet edit.

1. **Text is the source of truth.** The tree supplies addresses and ranges; it
   never becomes the storage format. Git, formatters, and human review keep
   working.
2. **Names, not line numbers.** A handle is `<file>::<symbol>`, and the symbol
   path comes from container names (`Foo.total`, `Display@Point.fmt`). Every
   process can re-resolve a handle without session state.
3. **Never guess.** Ambiguous or missing means an error carrying candidates,
   never a best-effort pick.
4. **Degrade locally.** A file with syntax errors still yields a partial
   outline. Only genuinely structural queries fail, and they say why.
5. **No silent truncation.** Anything cut from output is marked, and the caller
   keeps a way to ask for the rest.
6. **Agent output is plain.** No ANSI on stdout in the default mode. Color is
   for `--pretty` and for `--help`, gated on a TTY and on `NO_COLOR`.
7. **Labels carry confidence.** Any answer produced without real name
   resolution is labelled `guess`. Nothing is labelled `exact` that was not
   resolved.

## 3. Interface contract

Commands implemented today:

```
codec langs
codec outline <file> [--depth N] [--kind k1,k2]
codec tree [PATH] [--depth N] [--kind k1,k2]
codec show <file>::<symbol>[:LINE] [--sig] [--context N]
codec show --in <file> <symbol> [--sig] [--context N]
```

Handle grammar:

| Form | Meaning |
|---|---|
| `path::Name` | top-level or unique name |
| `path::Container.member` | nested member |
| `path::Trait@Type.member` | Rust trait impl member |
| `path::Name:42` | line hint, only to disambiguate overloads |

Exit codes, which agents branch on:

| Code | Meaning |
|---|---|
| 0 | success |
| 1 | not found, or ambiguous |
| 2 | usage error or unsupported file type |
| 3 | syntax errors make a structural answer unreliable |

Supported languages: Java and Rust. Adding one means two edits in
`src/lang.rs` (`classify`, `describe`) plus a grammar crate.

## 4. Milestones

Each milestone is shippable on its own. Do not start the next one before the
previous one's acceptance criteria are met and recorded.

| # | Deliverable | Status |
|---|---|---|
| M0 | `langs`, `outline`, `show`, handles, exit codes | done |
| M0.5 | `tree`: project skeleton, parallel parse, gitignore | done |
| M1 | `find`: structural patterns | next |
| M2 | `apply`: atomic edits, validated, rollback | planned |
| M3 | `check` / `fmt`, diagnostics as data | planned |
| M4 | `refs`, then `callers` / `callees` | planned |
| M5 | agent loop: budgets, compaction, replay | planned |
| M6 | benchmark against `str_replace` and `apply_patch` | planned |

### M0 — read path (done)

Acceptance, all met:

- `outline` on `clap_builder/src/builder/command.rs` costs ~10x fewer tokens
  than the file, and ~6x on `tree-sitter/binding_rust/lib.rs`.
- Overloads produce an ambiguity error listing every candidate with its
  signature.
- A file with syntax errors still outlines, marked `!errors: N`.
- 20 integration tests pass; `clippy -D warnings` clean.

### M0.5 — project skeleton (done)

- `tree` walks with gitignore rules, parses files in parallel (57 files in
  94 ms), and prints directory aggregates.
- `--depth` counts declaration levels, not directory levels.
- Counts always describe what the filter would print.

### M1 — `find` (next)

Search by structure, not by text: patterns with metavariables (`$A`) and
ellipsis, then replacement previews.

Acceptance:

- `codec find 'foo($A)' --in src` returns handles plus byte ranges.
- Patterns compile per language; a bad pattern is a usage error, not a crash.
- Results are stable across runs for the same tree.
- Reuse `ast_grep_core` as the matcher engine. Do not write a pattern engine.

Explicit non-goal: `find` must not claim to resolve names. It matches shapes.

### M2 — `apply`

Atomic operations over byte ranges, applied as one transaction.

- Operations: `replace`, `insert_before`, `insert_after`, `append_child`,
  `insert_child`, `delete`. Higher-level moves (`add_method`, `add_import`)
  are macros that expand to these.
- A transaction is all-or-nothing: re-parse after applying; if the tree is
  invalid, write nothing and exit 4.
- `--dry-run` prints the diff and touches nothing.
- Handles carry a content hash; a stale hash with an unresolvable symbol is a
  conflict (exit 5), not a guess.
- Format afterwards with the language's formatter; the model never spends
  tokens on whitespace.

### M3 — verification loop

- `codec check` returns structured diagnostics (file, range, severity, code,
  message), not raw compiler text.
- `codec apply --verify` runs the check after writing and reports both.
- Roll back to the last valid state when verification fails.

### M4 — references and call graph

Order matters: `refs` first, `callers`/`callees` only after it.

- `codec refs <symbol>` lists reference sites, each labelled `exact` or
  `guess`.
- Start with a prefilter (`ripgrep` for the identifier) plus tree-sitter
  verification of each hit. Measure before building any index; build the index
  only if the measurement demands it.
- `callers` / `callees` are `refs` restricted to call positions, with
  `--depth` and `--root`.
- A call graph built from syntax only is approximate by nature: overloads,
  trait dispatch, function pointers, and macros break it. Say so in the output.

Explicit non-goal: no cross-file type resolution in this milestone. That
arrives with the language-server layer.

### M5 — agent loop

Only after M4. The loop owns budgets (tokens, tool calls, diff lines), a state
object (working set, focus handle, plan, checkpoints, transaction log), and
structural compaction. Every session is replayable from its tool-call trace.

### M6 — measurement

Fifty real edit tasks, compared against `str_replace` and `apply_patch`:
success rate, total tokens, retry count, and unnecessary diff lines. Claims
about this project rest on this table, not on intuition.

## 5. Open decisions

| Decision | Current leaning | Why it is open |
|---|---|---|
| Pattern engine | `ast_grep_core` | Mature, but couples the pattern language to ast-grep's |
| Index storage | none until measured | Premature indexing is unearned maintenance |
| Semantic layer | LSP client (M4+) | Accurate but per-language setup cost |
| Edit DSL shape | atomic ops + macros | YAML envelope, raw code bodies |
| Java semantics | Spoon or JDT | Needed only if Java refactors go beyond syntax |

## 6. How to verify a change

```sh
just lint    # cargo fmt --check + clippy -D warnings
just test    # 20 integration tests
just dev-install
```

Any change to output format must update `README.md` and add an integration test
in `tests/cli.rs`. Any change to an invariant in §2 needs a dated page under
`docs/`.

## 7. Working agreements

- Conventional Commits; one logical change per commit.
- Keep `README.md` honest: if a command does not exist, it is not in the
  command list.
- Measure before optimizing. The current numbers are in `README.md`.
- Prior art to consult before reinventing: `ast-grep`, `comby`, Coccinelle
  SmPL, `stack-graphs`, SCIP, and the LSP call-hierarchy API.
