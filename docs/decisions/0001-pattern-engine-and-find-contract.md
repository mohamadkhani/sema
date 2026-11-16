# 0001 — Pattern engine and the `find` contract

Date: 2026-11-17. As of `codec@e78068f`.
Source: issue #1, milestone M1 in [PLAN.md](../PLAN.md).

## Context

M1 needed structural search: patterns with metavariables, matched against a
syntax tree. Section 2 of the plan forbids guessing and silent truncation, and
M1 explicitly matches shapes rather than resolving names. Writing a matcher
would cost an engine, its tests, and its bugs without adding a capability M1
needs.

## Decision

Use `ast-grep-core` 0.51.3 with `ast-grep-language` for the Java and Rust
grammars. The pattern language is ast-grep's; `codec` does not define its own.

As of `codec@e78068f`, `find` behaves as follows:

- A match header is `<file>::<symbol>:<line> @<start>-<end>`. `<symbol>` is the
  innermost declaration whose anchor contains the match's first byte, or `-`
  when the match sits outside every declaration.
- The symbol is a location address taken from the file's own tree. It is not a
  name resolution, so `find` uses neither `exact` nor `guess`: it makes no claim
  about what a name refers to. `refs` owns that claim (M4).
- Results are ordered by path, then start byte. A `--limit` cut prints
  `!truncated: N of M matches; raise --limit for the rest`.
- Files with syntax errors are marked with `!errors`; files that could not be
  read are marked with `!skipped`; a path with no supported files prints
  `!files: 0`. These markers appear even when no match was found, because a
  degraded scan must not look like a clean negative.
- A bad pattern exits 2. "Bad" includes a syntax error below a valid pattern
  root, which `Pattern::has_error` alone does not catch, and nesting deeper
  than 256 bracket levels, which overflows ast-grep's recursive conversion.
- Every file is parsed twice: once by `Source` for declaration anchors and once
  by ast-grep for matching. This is accepted for M1 and measured at 0.08-0.12 s
  for 57 files.
- A Java field declared as `String name, label;` gives each declarator its own
  anchor on `tree::Entry`, so `find` can attribute a byte to the right name
  without guessing.

## Consequences

- `find` output feeds `show`: strip the range and pass the header, unless the
  symbol is `-`.
- Changing the pattern syntax means moving off ast-grep, not extending a local
  grammar.
- No cross-file index exists and none is planned until a measurement demands
  one (PLAN section 5).
- `find` is read-only. Replacement belongs to M2.

## Measurements

On 2026-11-17, as of `codec@e78068f`, on clap_builder 4.6.7 `src/`
(57 files, 944,351 bytes, ~236k tokens at chars/4):

| Query | Matches | Output |
|---|---|---|
| `self.$M($$$A)` | 502 | 94,937 B (~23.7k tok) |
| `Path::new($A)` | 2 | 358 B (~90 tok) |

`find 'fn $F($$$A) -> $$$R { $$$B }' --in src` on this repository prints 22
matches in 12,220 bytes against 44,555 bytes of source.
