# codec — project plan

Status as of 2026-11-22, after M4 (`172c040`, `10bcfa7`), the pattern-dialect
follow-up (`837aee5`), `init` (`e7b6dde`), the Java label decision (`0667c4d`),
the language registry (`e4ed0b0`), and read-only revision support (`08e91ca`).
This is a Rust project. `main` is the only long-lived branch; feature work goes
on a branch and through a pull request.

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
codec outline <file> [--depth N] [--kind k1,k2] [--rev REV]
codec tree [PATH] [--depth N] [--kind k1,k2] [--rev REV]
codec show <file>::<symbol>[:LINE] [--sig] [--context N] [--rev REV]
codec show --in <file> <symbol> [--sig] [--context N] [--rev REV]
codec find '<pattern>' [--in PATH] [--lang java|rust|typescript|tsx|javascript|go] [--limit N] [--rev REV]
codec apply [FILE] [--dry-run] [--verify] [--no-fmt]
codec check [--parse-only] <path...>
codec refs <target> [--root PATH] [--rev REV]
codec init [PATH] [--force]
codec callers <target> [--depth N] [--root PATH]
codec callees <target> [--depth N] [--root PATH]
```

The read commands (`outline`, `show`, `find`, `tree`, `refs`) accept `--rev
REV`, where REV is any commit-ish expression `git rev-parse` accepts. Revision
mode reads blobs with `git cat-file` and file lists with `git ls-tree`; it never
checks out, writes, or touches the working tree or index. A bare repository
works too. Without `--rev` they read the working tree and do not require a git
repository. `apply` rejects `--rev` with exit 2; `check`, `callers`, and
`callees` do not take it.

`refs`, `callers` and `callees` label every row `exact` or `guess`. For Java
and Rust, `exact` requires a same-file, unqualified occurrence of a type or
top-level free Rust function whose name has one declaration in the file and no
shadowing binding or import; methods, fields, constructors, macros, and every
cross-file site are `guess`. For TypeScript and Tsx, `exact` requires a static
import that resolves through the nearest `tsconfig.json` (`baseUrl` and
`paths`) to the target file and one of its exported names. Barrel and wildcard
re-exports, dynamic imports, and aliases outside tsconfig stay `guess`. The
TypeScript rule is in
[`decisions/0009-typescript-module-labels.md`](decisions/0009-typescript-module-labels.md);
the same-file rule for Java and Rust is in
[`decisions/0005-reference-labels.md`](decisions/0005-reference-labels.md).

Checks and formatters come from `.codec.toml`, discovered upward from the
target file or the first requested path. Both commands are optional; a missing
command or tool is a usage error. `codec init [PATH] [--force]` writes a starter
for the languages under PATH; it refuses an existing file without `--force` and
writes nothing when no supported file is found. This repository's file
configures Rust `check = "cargo check --quiet --message-format=json"` and a
rustfmt `format` command.

Handle grammar:

| Form | Meaning |
|---|---|
| `path::Name` | top-level or unique name |
| `path::Container.member` | nested member |
| `path::Trait@Type.member` | Rust trait impl member |
| `path::Name:42` | line hint, only to disambiguate overloads |

`show` prints the declaration's content hash after the byte range
(`#0c812077`). `apply` refuses a transaction without it; the hash pins contents,
not a line, so a moved declaration still matches.

Exit codes, which agents branch on:

| Code | Meaning |
|---|---|
| 0 | success |
| 1 | not found, or ambiguous |
| 2 | usage error or unsupported file type |
| 3 | syntax errors make a structural answer unreliable |
| 4 | the edited text does not parse; nothing was written |
| 5 | stale hash, or a target that changed or cannot be resolved |
| 6 | cannot write the result |
| 7 | verification found errors; the transaction was rolled back |

`find` exits 0 when it finds nothing. It never exits 3: it prints the shapes it
found and marks the scan with `!errors` or `!skipped`, because a partial parse
does not make a shape match untrue, only possibly incomplete. `!truncated`
marks a `--limit` cut and names the full count.

`find` patterns follow ast-grep's dialect. Modifiers are part of the pattern
(`class $C` does not match `public class Foo`), declarations need a body or a
terminating `;`, `$X` is one node, and `$$$X` is a sequence. A zero-match
declaration pattern prints a modifier hint; an invalid pattern exits 2 with the
recognized construct and a valid shape. README has the full dialect section.

`apply` exits 5 when a hash no longer matches or a target cannot be re-resolved,
and 6 when a write fails after validation. It re-reads every target before
writing, so a file changed during the transaction is a conflict, never a lost
update. `check` exits 0 whenever it ran: error diagnostics are rows, not an
exit code.

Language support is one registry row per language in `src/lang.rs`: the
`SupportLang` variant, extensions, declaration profile, display style,
capabilities, reference profile, and valid pattern shapes. Parsing and pattern
matching use the same `SupportLang`, so they cannot disagree.

| Language | Extensions | Capabilities |
|---|---|---|
| java | `java` | inspect, find, apply, refs, calls |
| rust | `rs` | inspect, find, apply, refs, calls |
| typescript | `ts`, `mts`, `cts` | inspect, find, apply, refs |
| tsx | `tsx` | inspect, find, apply, refs |
| javascript | `js`, `mjs`, `cjs` | inspect, find, refs |
| go | `go` | inspect, find, refs |

`inspect` is outline/tree/show; `calls` is callers/callees. A command whose
language lacks its capability exits 2 naming it. TypeScript and Tsx support
`apply`, while JavaScript and Go are read-only: `apply` and call graphs are not
implemented for them. The four new languages have no `calls`. TypeScript and
Tsx resolve a static import through each importer's nearest `tsconfig.json` for
`exact` labels; JavaScript and Go references remain all `guess`. TypeScript and
Tsx are separate grammars, so a `.ts` scan does not see `.tsx` uses. JSX in
`.js` is not a supported path;
`.jsx` is unmapped, and the bundled JavaScript grammar may parse simple JSX
without errors, so do not rely on `!errors` alone.

The full decision is in
[`decisions/0007-language-registry.md`](decisions/0007-language-registry.md).

## 4. Milestones

Each milestone is shippable on its own. Do not start the next one before the
previous one's acceptance criteria are met and recorded.

| # | Deliverable | Status |
|---|---|---|
| M0 | `langs`, `outline`, `show`, handles, exit codes | done |
| M0.5 | `tree`: project skeleton, parallel parse, gitignore | done |
| M1 | `find`: structural patterns | done |
| M2 | `apply`: atomic edits, validated, rollback | done |
| M3 | `check` / `fmt`, diagnostics as data | done |
| M4 | `refs`, then `callers` / `callees` | done |
| M5 | agent loop: budgets, compaction, replay | next |
| M6 | benchmark against `str_replace` and `apply_patch` | planned |

### Languages (post-M4, done)

- One registry row per language; `SupportLang` is the parser and matcher.
- Added TypeScript, Tsx, JavaScript, and Go with declaration profiles and
  fixtures.
- `codec langs` prints extensions and capabilities; unsupported capabilities
  exit 2 naming them.
- `outline`/`tree`/`show`/`find`/`refs` work for all six. Go receiver methods
  are addressed as `Type.Method`.
- One clean release build: 38.691 s before, 31.450 s after; binary 7,785,648 B
  before, 11,337,744 B after (+45.6%). Build time is a single noisy sample.
- 238 integration tests pass; `clippy -D warnings` clean.

Deliberately not done: `apply` and call graphs for JavaScript and Go, call
graphs for TypeScript and Tsx, JSX support in `.js`, and grammars outside the
ast-grep registry (TOML, Sass, SCSS).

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
- Counts cover each file's whole declaration tree, including declarations below
  the printed depth, so a files-only view never implies an empty file.

### M1 — `find` (done)

Structural search with ast-grep patterns. The engine and the output contract
are recorded in
[`decisions/0001-pattern-engine-and-find-contract.md`](decisions/0001-pattern-engine-and-find-contract.md).

Acceptance, all met:

- `codec find 'total($A)' --in fixtures/Foo.java` prints
  `fixtures/Foo.java::Foo.total:23 @449-461` and the matched text. Removing the
  ` @...` suffix leaves a header `show` accepts.
- Patterns compile per language. A bad pattern exits 2, including a syntax
  error below a valid root; a pattern nesting more than 256 bracket levels is
  rejected before ast-grep's recursion can overflow the stack.
- Results are ordered by path, then byte offset, and repeat byte for byte.
- Over clap_builder's `src/` (57 files, 944,351 bytes), `self.$M($$$A)` prints
  502 matches in 94,937 bytes, 10x smaller than the corpus. `Path::new($A)`
  prints 358 bytes. The scan still parses every file: 0.08-0.12 s.
- Java fields declared on one line carry per-declarator anchors, so a match on
  `label` is attributed to `Foo.label`, not `Foo.name`.
- 45 integration tests pass; `clippy -D warnings` clean.

Deliberately not done: name resolution, replacement, any cross-file index.
Known cost: each file is parsed twice, once for declarations and once by
ast-grep. Revisit only if a measurement demands it.

### M2 — `apply` (done)

Transactions of structural edits. The envelope, hash contract, and failure
model are recorded in
[`decisions/0002-edit-transactions.md`](decisions/0002-edit-transactions.md).

Acceptance, all met:

- `codec apply` takes a YAML `ops:` list of `replace`, `insert_before`,
  `insert_after`, `append_child`, `insert_child`, and `delete`. Each target is
  a handle plus the 8-hex declaration hash printed by `show`; edits use byte
  ranges, never line numbers.
- Every op is resolved against the original bytes. Files are re-parsed after
  editing and after formatting; an invalid result exits 4 and writes nothing.
  A stale or unresolvable hash exits 5. Malformed envelopes and overlapping
  edits exit 2; a target with syntax errors exits 3.
- `--dry-run` prints a unified diff and writes nothing. A before-write re-read
  turns a concurrent change into exit 5.
- Multi-file transactions validate everything before the first rename and
  restore already-written files on failure (exit 6).
- `rustfmt`, `clang-format`, and `prettier` run after a successful apply,
  reading the project's config; `--no-fmt` opts out. A missing formatter exits
  2. TypeScript and Tsx apply too.
- Replacing `Command.arg` in clap_builder's `command.rs` (180,725 bytes) costs
  213 bytes of `show` output plus 282 bytes of transaction, 365x smaller than
  the file. On the 566-byte `Foo.java` the same edit costs 412 bytes against
  566, so small files do not save.
- 89 integration tests pass; `clippy -D warnings` clean.

Deliberately not done: `add_method`/`add_import` macros, semantic refactors,
cross-file edits, and whole-file reformatting beyond the configured formatter.
A Java multi-declarator field must be edited as a whole.

### M3 — verification loop (done)

- `codec check [--parse-only] <path...>` prints rows of
  `path:start-end severity code message`. `--parse-only` walks the tree-sitter
  tree; configured mode runs the language's `check` command and parses cargo
  JSON, `path:line[:col]: severity: message`, or TypeScript's
  `path(line,col): error TSxxxx: message` output.
- `codec apply --verify` runs that check after writing, prints the diff and the
  diagnostics together, and restores every file when an error is reported
  (exit 7). Warnings and notes keep the edit.
- Per-language `check` and `format` commands come from `.codec.toml`; a missing
  command or tool is a usage error. Configured formatters read stdin and write
  stdout, so `--dry-run` still writes nothing.
- Diagnostics are limited to the requested files; `!filtered` counts the rest.
  Errors outside the changed files do not trigger rollback. Workspace-relative
  paths and spanless cargo errors are attributed rather than dropped.
- A checker that exits non-zero without an error row is a tool failure. A file
  changed during verification is not overwritten on rollback (exit 6).
- For a type error, `cargo check` prints 416 bytes against codec's 45-byte row
  (9x). `check src` takes 0.47 s warm with cargo JSON and 0.02 s with
  `--parse-only`. `apply --verify` adds about 2 ms for a shell check or about
  0.45 s for `cargo check`.
- 123 integration tests pass; `clippy -D warnings` clean.

Not done: JSON or SARIF output, per-file config across projects, and
cross-file diagnostic attribution. A checker that emits a shape other than the
two parsed above needs a parser addition.

### M4 — references and call graph (done)

Order matters: `refs` first, `callers`/`callees` on top of it. The label rule
and the call-graph contract are recorded in
[`decisions/0005-reference-labels.md`](decisions/0005-reference-labels.md).

Acceptance, all met:

- `codec refs <target>` lists sites that use the name, excluding the
  declaration, imports, attributes, and binding sites. Every row is `exact` or
  `guess`; the summary counts both.
- `exact` requires the narrow same-file rule: target is a type or top-level
  free Rust function, one declaration of the name in the file, no shadowing
  binding or import, and an unqualified, non-member, non-macro occurrence.
  Methods, fields, constructors, and cross-file sites are always `guess`.
  Every run prints a `!labels (<lang>)` line; Java members stay guess-only
  until a language server (decision 0006).
- Follow-up (#23): TypeScript and Tsx promote a cross-file row when a static
  import resolves through the nearest tsconfig's `baseUrl`/`paths` to the
  target file and exported name. Renamed imports are followed. Barrel and
  wildcard re-exports, dynamic imports, namespace imports, and aliases outside
  tsconfig stay `guess`; a missing or unparsable tsconfig disables the step.
- `callers` and `callees` restrict references to call positions, with `--depth`
  (default 1) and `--root`. BFS is cycle-safe and deduplicated; callees resolve
  only within the target's file, so a cross-file callee is a bare `guess` name.
- The literal prefilter parses 8 of 15 files for `handle::declarations` on
  `src/` in 35 ms, and 22 of 57 files for `Command.arg` on clap_builder in
  0.20 s (633 rows, 97,644 bytes). No index is justified.
- Across 447 declarations in `src/`, 346 references are exact and 7,407 guess
  (4.5%). On exact-eligible targets the ratio is 346 of 1,159 (29.9%): 40.2%
  for free functions, 20.3% for types.
- `callers --depth 2` on `handle::declarations` takes 0.27 s for 45 rows;
  `callees` on `handle::resolve_all` takes 3 ms.
- Follow-up (#10): invalid patterns name the construct and show valid shapes;
  a zero-match declaration pattern hints that modifiers are part of the
  pattern.
- 173 integration tests passed at the time; the suite is 238 now.
  `clippy -D warnings` clean.

Explicit non-goal, still open: no cross-file type resolution beyond local
TypeScript module imports. The call graph is syntax-only and says so in every
output. Overloads, trait dispatch, function pointers, Java inheritance, and
macros can break an edge.

Deliberately not done: a stored reference index, SARIF/JSON output, and a
precise mode. A language-server layer is the next step if precision is needed.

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
| Semantic layer | LSP client (M4+) | Accurate but per-language setup cost |
| Java semantics | Spoon or JDT | Needed only if Java refactors go beyond syntax |

Decided on 2026-11-17: the pattern engine is `ast-grep-core` 0.51.3, and
`find` matches shapes without claiming name resolution. See
[`decisions/0001-pattern-engine-and-find-contract.md`](decisions/0001-pattern-engine-and-find-contract.md).

Decided on 2026-11-17: the edit DSL is a YAML `ops:` envelope of six atomic
operations with raw code bodies and per-declaration hashes. See
[`decisions/0002-edit-transactions.md`](decisions/0002-edit-transactions.md).
Macros will expand to these operations when added.

Decided on 2026-11-17: checks and formatters are per-language commands in
`.codec.toml`; `check` exits 0 when it ran, and `apply --verify` rolls back on
error diagnostics. See
[`decisions/0003-verification-loop.md`](decisions/0003-verification-loop.md).

Decided on 2026-11-18: Java member references stay `guess` until a
language-server resolver. A same-file scope heuristic is not resolution, so it
is not used. See
[`decisions/0006-java-exact-labels.md`](decisions/0006-java-exact-labels.md).

Decided on 2026-11-18: language support is a data registry over ast-grep's
`SupportLang`. New languages advertise inspect/find/refs; apply and calls stay
unavailable until their formatter, literal, and call-position profiles exist.
See [`decisions/0007-language-registry.md`](decisions/0007-language-registry.md).

Decided on 2026-11-22: TypeScript and Tsx `exact` labels come from static
imports resolved through each importer's nearest tsconfig, with TypeScript
`paths` precedence and block/function shadowing. This supersedes 0005 for those
two languages only. See
[`decisions/0009-typescript-module-labels.md`](decisions/0009-typescript-module-labels.md).

Decided on 2026-11-17: no cross-file index. A literal prefilter plus parsing
only the files containing the name answers a 57-file reference query in 0.20 s
(22 files parsed, 633 rows), so an index would be unearned. Reference labels
and the call-graph contract are in
[`decisions/0005-reference-labels.md`](decisions/0005-reference-labels.md);
revisit the index only if a measured query is too slow.

## 6. How to verify a change

```sh
just lint    # cargo fmt --check + clippy -D warnings
just test    # 238 integration tests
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
