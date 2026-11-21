# 0005 — Reference labels and the syntax-only call graph

Date: 2026-11-17. As of `codec@2982ca7` (feature `36aa992`).
Source: issue #4, milestone M4 in [PLAN.md](../PLAN.md).

Later decision: [0009](0009-typescript-module-labels.md) supersedes the
cross-file sentence on this page for TypeScript and Tsx. The same-file rule
here remains the rule for Java and Rust.

## Context

M4 had to answer "where is this used?" without a type resolver. The plan
forbids labelling an unresolved answer `exact`, and it forbids building a
cross-file index before a measurement demands one. The answer is a literal
prefilter plus tree-sitter verification, and a deliberately narrow `exact`
rule.

## No index

`refs` walks the requested language's files and reads each one. A file is
parsed only if its text contains the target name; there is no stored index.
Measured on 2026-11-17:

| Corpus | Files | Containing name | Parsed | Rows | Time |
|---|---|---|---|---|---|
| this repo's `src/` (`handle::declarations`) | 15 | 8 | 8 | 13 | 35 ms |
| clap_builder `src/` (`Command.arg`) | 57 | 22 | 22 | 633 | 0.20 s |

A stored index would save parsing, not the walk, and 0.20 s for 57 files does
not justify its maintenance. Revisit only if a measured query is too slow.

## The `exact` rule

A row is `exact` only when **all** hold; otherwise it is `guess`:

1. The reference is in the target's own file. Cross-file sites are always
   `guess`; no module or type resolution is attempted.
2. The target is type-like (`class`, `interface`, `enum`, `record`,
   `annotation`, `struct`, `trait`, `union`, `type`) or a top-level free Rust
   function (`fn` whose symbol has no `.`). Methods, constructors, fields,
   constants, modules, macros, and impls are always `guess`.
3. Exactly one declaration in the file carries the name. An `impl` block and a
   constructor borrow a type's name but declare nothing of their own, so they
   are not counted.
4. No binding of the name can shadow the site. Bindings are scope-based: a
   `let`, parameter, closure pattern, `for`/`match`/`if let` pattern, type
   parameter, const generic, local item, Java pattern variable, or local class
   at or before the reference in an enclosing declaration makes it `guess`.
   Rust items are hoisted through their whole block. Binding sites themselves
   are declarations, not references, and are never rows.
5. No `use`/`import`/`package` statement mentions the name or glob-imports
   into the file.
6. The occurrence is not a declaration name, an import, an attribute, a member
   name (`x.field`, struct-literal field, field pattern), a qualified path
   (`module::name`, `other.Type`), or a token inside a Rust macro. A call used
   as the receiver of a method chain (`declarations(src).into_iter()`) is still
   a normal call and can be exact.

The rule is intentionally conservative. It cannot see overloads, trait
dispatch, function pointers, Java inheritance, or macro expansion. A `guess` is
a text match worth checking, never a resolved edge.

## Rows and summaries

```
path::enclosing:line @start-end exact|guess
!refs: <E> exact, <G> guess
!syntax-only: exact means one same-file, unqualified declaration with no shadowing or import; everything else is guess
```

- The declaration's own name, imports, attributes, and binding sites are
  excluded.
- `!errors` marks parsed files with syntax errors; `!skipped` marks unreadable
  files; `!files: 0` marks an empty language file set. None is silent.
- Zero results still print the summary and the limit.

## Callers and callees

`callers` is breadth-first over call-position rows; `callees` is breadth-first
over call sites inside the target. Both are cycle-safe and deduplicated, and
`--depth` (default 1) indents two spaces per hop. `--root` scopes the scan.

The call graph is receiver-blind: edges match the callee's name, so a target
named `of` matches every `of(` call whatever its receiver. A `callers` row
carries the receiver spelled at the call site (`... guess on List`), so noisy
rows are separable: `--receiver NAME` keeps only rows whose receiver is spelled
exactly as `NAME` and reports how many rows it dropped, and the unfiltered
summary groups rows by receiver. This reports the noise instead of resolving
it; a receiver-exact answer stays `find` with the receiver in the pattern.

A callee is resolved only within the target's file: a unique name among that
file's declarations becomes a handle, labelled by the same exact rule. A
cross-file callee is a bare `guess` name; no handle is invented. A Java
`new Box<String>()` is a call site and resolves to the class, not the
constructor.

Every call graph prints:

```
!syntax-only: call edges are approximate; overloads, trait or interface dispatch, function pointers, inheritance, and macros can break them
```

## Ratio

Method: take every declaration reported by `outline` across `src/` (447),
resolve each with a line hint, run `refs --root src`, and tally the summary
rows. As of 2026-11-17:

| Set | Exact | Guess | Exact share |
|---|---|---|---|
| all references | 346 | 7,407 | 4.5% |
| exact-eligible targets | 346 | 813 | 29.9% |
| free functions | 224 | 333 | 40.2% |
| types | 122 | 480 | 20.3% |

The overall figure is dominated by fields and methods, which are `guess` by
rule because receiver types are unknown. The eligible figure is the honest
measure of how often syntax alone resolves a reference.

## Consequences

- The read-only reference answer is cheap and has an explicit confidence label
  on every row.
- Cross-file precision requires the language-server layer; until then a
  cross-file row is a candidate, not a resolved edge.
- A stored index remains unbuilt. The prefilter measurement is the evidence.
