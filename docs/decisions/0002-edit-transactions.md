# 0002 — Edit transactions and the `apply` contract

Date: 2026-11-17. As of `codec@36fb436`.
Source: issue #2, milestone M2 in [PLAN.md](../PLAN.md).

## Context

M1 read structure. M2 had to write it back without giving up the invariants:
text stays the source of truth, handles are names not lines, nothing is guessed,
and no output is silently cut. The unit of change is a transaction, because an
edit that succeeds while a second op fails leaves a half-edited file.

## Decision

The edit DSL is a YAML envelope read from a file or stdin:

```yaml
ops:
  - op: replace
    target: fixtures/Foo.java::Foo.total:22
    hash: 0c812077
    body: |
      public int total(List<Integer> items, int offset) {
          return total(items) + offset + 1;
      }
```

- `op` is `replace`, `delete`, `insert_before`, `insert_after`,
  `append_child`, or `insert_child`. `body` is required except for `delete`;
  `insert_child` also requires `before`, a direct child named by handle suffix.
- `target` is a handle. A trailing `:line` disambiguates overloads; the edit
  itself uses the declaration's byte range.
- `hash` is required. It is the 8-hex blake3 of the whole declaration printed
  by `show` as `#……`. A moved declaration still matches; changed contents or an
  unresolvable target exit 5. A Java declarator that shares a line with another
  is refused (exit 2), because one hash and one range cannot identify which
  name an edit meant.
- All ops resolve against the original bytes. Two ops on overlapping bytes, or
  two insertions at the same offset, are a usage error (exit 2).

## Failure model

1. Build every file's new content in memory. Re-parse; any error exits 4 and
   writes nothing.
2. Format unless `--no-fmt`. Re-parse. Compare every string and char literal
   before and after formatting; a formatter that changes one is rejected (exit
   4), because that would change program data.
3. Re-read every target and compare it with the planned original. A concurrent
   change exits 5.
4. Write each file through a temporary file and an atomic rename, preserving
   its mode. A write failure restores already-written files and exits 6.

A target file with syntax errors is refused before editing (exit 3). `--dry-run`
stops after the validation and literal check, prints a unified diff, and writes
nothing.

Paths are canonicalized before planning. Two spellings of one file therefore
share one plan instead of losing an edit, and a symlink is written through
rather than replaced.

## Indentation and literals

Bodies may be written at any indentation. The common indentation is stripped
and replaced with the target's indentation. A body copied from `show` starts at
the declaration token with its later lines still indented; that case is
recognised by the indentation of its last line and stripped correctly.

A body containing a string or text block that crosses a line keeps the
literal's own lines verbatim: the lines after the one holding the opening
delimiter, through the one holding the closing delimiter, are copied unchanged,
because re-indenting them would change the literal's value. The verbatim rule
does not extend to the declaration's first line, nor to the line holding the
opening delimiter: their leading whitespace is code, so they are re-indented
like the rest of the body. A body copied from `show` re-applies with an empty
diff even for a text-block declaration, and a body written at column 0 lands at
the target's indentation. The formatter then normalises the code around the
literal. CRLF files keep their endings.

## Formatters

- Rust: `rustfmt`, edition from the nearest ancestor `Cargo.toml`, config from
  the nearest `rustfmt.toml` or `.rustfmt.toml`, invoked through stdin.
- Java: `clang-format`, config from the nearest `.clang-format` or
  `_clang-format`; without one, a built-in 4-space style.
- A missing formatter is a usage error (exit 2) with a message naming it and
  `--no-fmt`.

## Not in M2

`add_method` and `add_import` do not exist yet. When added they expand to the
six atomics; there will be one validation and application path. Semantic
refactors and cross-file edits belong to M4 and later. Whole-file formatting can
produce diff lines unrelated to the edit; that is the cost of never spending
model tokens on whitespace.

## Measurements

On 2026-11-17, as of `codec@36fb436`:

| Case | Full file | `show` + transaction | Ratio |
|---|---|---|---|
| clap_builder `command.rs` (180,725 B), replace `Command.arg` | ~45.2k tok | 213 B + 282 B = 495 B (~124 tok) | 365x smaller |
| `fixtures/Foo.java` (566 B), same edit | 566 B | 174 B + 238 B = 412 B | 73% |

Runtime: 36-39 ms without formatting and 116-118 ms with `rustfmt` on the
180 KB file; 1 ms and 12 ms on the 566-byte fixture. The transaction engine
itself is not the cost; parsing and the formatter are.

## Consequences

- The read-before-write path is `show <handle>`, then `apply` with the printed
  hash. A `find` header becomes the target after dropping ` @range`.
- Small files do not save tokens. The break-even is roughly a file large enough
  that the YAML and hash overhead is below the body the agent must carry
  anyway.
- A stale hash is a hard stop, not a heuristic. Retrying requires reading the
  declaration again.
- `--no-fmt` is the supported escape hatch when a formatter is unavailable or
  the project wants to keep its own formatting.
