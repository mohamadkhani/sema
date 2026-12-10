---
name: codec
description: Structural code navigation and safe symbol-addressed edits with the `codec` CLI for Java, Rust, TypeScript, Tsx, JavaScript, and Go. Use when asked to outline a file, show a project skeleton, find a declaration or pattern, find references, list callers or callees, change or rename a declaration safely, apply a hash-pinned edit, verify an edit, or read less of a large codebase. Triggers on "codec", "outline", "who calls", "callers", "callees", "references", "symbol path", "apply transaction", "structural edit".
---

# codec

`codec` turns source files into declarations with stable symbol paths and byte
ranges. Prefer it over reading whole files or grepping for structure. It does
not resolve types across files, so read the label and the limits below before
trusting an answer.

Run `command -v codec` first. If it is missing, fall back to `rg` and file
reads, and say that codec was unavailable.

## When to use which tool

| Need | Use |
|---|---|
| What is in this file or folder? | `codec outline`, `codec tree` |
| Where is `Foo.bar`? What does it contain? | `codec show` |
| Which code has this shape? | `codec find` |
| Who uses this name? | `codec refs` |
| Who calls this function? | `codec callers` / `codec callees` (Java, Rust only) |
| Change one declaration without touching the rest | `codec apply` |
| Does the change still compile? | `codec apply --verify`, `codec check` |
| Free-text search, comments, config, templates | `rg` |
| Indexed graph queries on a large project | `codebase-memory`, when indexed |

If both codec and an indexed graph server exist, use codec for edits and for
repositories without an index, and the graph for broad call-graph questions.
Never claim codec resolves names when the output says `guess`.

## Read path

```sh
codec langs                                  # capabilities per language
codec outline src/Foo.java                   # declaration skeleton
codec outline src/Foo.java --depth 2 --kind method,field
codec tree src --depth 1                     # files and containers
codec show 'src/Foo.java::Foo.total'         # header, body, byte range, hash
codec show 'src/Foo.java::Foo.total' --sig   # signature only
codec show 'src/Foo.java::Foo.total:22'      # line hint for overloads
codec find 'self.$M($$$A)' --in src --limit 20
```

- `show` prints `path::symbol:lines @bytes #hash` on the first line. The hash
  is required by `apply`.
- `outline` and `show` still print a partial tree for a file with syntax
  errors, marked `!errors: N`.
- `find` patterns use ast-grep's dialect: `$X` is one node, `$$$X` is a
  sequence, and modifiers are part of the pattern (`public class $C`).
- `find` exits 0 on zero matches. Read `!errors`, `!skipped`, and
  `!truncated` footers instead of assuming a clean scan.

### Revisions

Read commands (`outline`, `show`, `find`, `tree`, `refs`) accept `--rev REV`,
where REV is any commit-ish expression `git rev-parse` accepts. Revision mode
is read-only: it reads blobs through git, never checks out, and never touches
the working tree or index. The default is the working tree. A tracked symlink
is not parsed as source; pass its target path instead.

```sh
codec show --rev origin/main 'src/main.rs::main'
codec find --rev HEAD~1 'fn main() { $$$B }' --in src
```

For older codec versions without `--rev`, use a temporary worktree at that
revision (`git worktree add --detach /tmp/opencode/pr-<n> <rev>`), run codec
there, then remove it. For a single historical answer, `git grep <rev>` or
`git show <rev>:<path>` is fine.

### Handles

| Form | Meaning |
|---|---|
| `path::Name` | top-level or unique name |
| `path::Container.member` | nested member |
| `path::Trait@Type.member` | Rust trait impl member |
| `path::Name:42` | line hint, only to disambiguate overloads |

## Edit path

`apply` is available for Java, Rust, TypeScript, and Tsx. JavaScript and Go are
read-only: their commands exit 2 with `missing capability: apply`.

Always read the target with `show`, then build a YAML transaction from the
returned hash and byte-addressed symbol. Prefer `--dry-run` first.

```yaml
ops:
  - op: replace
    target: "src/Foo.java::Foo.total"
    hash: "1a2b3c4d"
    body: |
      public int total(List<Integer> items) {
          return items.size();
      }
```

```sh
codec apply /tmp/edit.yaml --dry-run
codec apply /tmp/edit.yaml
codec apply /tmp/edit.yaml --verify
```

Supported ops: `replace`, `insert_before`, `insert_after`, `append_child`,
`insert_child` (with `before:`), and `delete`.

Rules that prevent failures:

- The hash must match the current declaration; a stale hash exits 5.
- `append_child` and `insert_child` require a container such as a class,
  struct, impl, or interface.
- Java multi-declarator fields (`int a, b;`) must be edited as a whole.
- Bodies are raw code and are re-indented to the target. Multi-line string
  literals keep their own lines.
- Every file is re-parsed after editing; an invalid result exits 4 and writes
  nothing.
- `--verify` runs the `check` command from `.codec.toml` and rolls back on an
  error (exit 7). Without a configured check it exits 2.
- Formatting runs by default (`rustfmt`, `clang-format`, or `prettier`). Use
  `--no-fmt` when the tool is missing or the project formats separately.
- `codec init` writes a starter `.codec.toml` with detected `check` and
  `format` commands.

### Multi-file changes

`apply` edits one declaration per op, but one transaction can contain ops for
several files. It is not a rename tool: codec does not rewrite call sites.
For a rename, use `codec refs` to list sites, then apply each edit deliberately
or fall back to a language-aware IDE refactor. Do not promise a cross-file
rename that codec cannot perform.

## References and call graph

```sh
codec refs 'src/Foo.java::Foo.total' --root src
codec callers 'src/Foo.java::Foo.total' --depth 2
codec callees 'src/Foo.java::Foo.total'
```

Every reference row ends in `exact` or `guess`.

- `exact` currently requires a same-file, unqualified, unshadowed occurrence of
  a type or top-level free Rust function.
- Methods, fields, constructors, cross-file uses, and all TypeScript and Go
  references are `guess`. Read the `!labels (<lang>)` footer.
- `callers` and `callees` exist for Java and Rust only and are syntax-only.
  Overloads, trait dispatch, inheritance, function pointers, and macros can
  break an edge.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | success |
| 1 | not found, or ambiguous |
| 2 | usage error or unsupported file or capability |
| 3 | syntax errors make a structural answer unreliable |
| 4 | edited text does not parse; nothing written |
| 5 | stale hash, or target changed or cannot be resolved |
| 6 | cannot write the result |
| 7 | verification found errors; rolled back |

## Language support today

| Language | Extensions | Capabilities |
|---|---|---|
| Java | `.java` | outline, tree, show, find, apply, refs, calls |
| Rust | `.rs` | outline, tree, show, find, apply, refs, calls |
| TypeScript | `.ts`, `.mts`, `.cts` | outline, tree, show, find, apply, refs |
| Tsx | `.tsx` | outline, tree, show, find, apply, refs |
| JavaScript | `.js`, `.mjs`, `.cjs` | outline, tree, show, find, refs |
| Go | `.go` | outline, tree, show, find, refs |

HTML and Angular templates are not parsed. `find` and `tree` skip `.html`
files silently; use `rg` for templates.

## Recipes

### Read a large file cheaply

1. `codec outline FILE --depth 1` to see containers.
2. `codec show 'FILE::Container.member'` for the one declaration.
3. Only read the raw file when the task is outside structural code.

### Change one method and prove it still parses

1. `codec show 'FILE::Type.method'` (copy the hash).
2. Write the transaction with `replace` and the new body.
3. `codec apply edit.yaml --dry-run` and inspect the diff.
4. `codec apply edit.yaml --verify` when `.codec.toml` has a check command.

### Find every use before changing a signature

1. `codec refs 'FILE::Type.method' --root REPO`.
2. Treat `guess` rows as candidates, not facts; open them before editing.
3. Edit the declaration and each confirmed site with separate `apply` ops.

### Decide between `tree` and `outline`

Use `tree` for the project shape and `outline` for one file. `tree --depth 0`
lists files with true declaration counts even though it prints no declarations.

## Reporting

When codec answered the question, say which command produced the answer. When
the answer is `guess`, say so. If a capability is missing, name it and use a
fallback instead of inventing output.
