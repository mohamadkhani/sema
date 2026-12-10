# 0009 — TypeScript module labels supersede the cross-file guess rule

Date: 2026-11-22. On top of `codec@7c4a1ea`.
Source: the TypeScript module label request and its review.

## Context

[0005](0005-reference-labels.md) says a reference is `exact` only under the
same-file rule and that every cross-file site is `guess`. That is still true
for Java and Rust. It is no longer true for TypeScript and Tsx: the TypeScript
request showed that the import statements the parser already reads contain
enough information to prove a cross-file reference, as long as the
module-to-file mapping is resolved instead of guessed.

This page records the resolution step and the limits. It supersedes the
cross-file sentence in 0005 for TypeScript and Tsx only.

## Decision

A TypeScript or Tsx row is `exact` when **all** hold:

1. The occurrence is a plain `identifier` or `type_identifier`, not a member
   property, a nested type name such as `Foo.Bar`, or a lowercase JSX intrinsic
   tag. A qualified spelling stays `guess` even when the spelled name matches
   an import.
2. One static `import` statement binds the spelled local name. A conflicting
   duplicate binding makes the row `guess`.
3. The imported name is one of the target declaration's exports: a named
   export, an alias from `export { add as sum }`, or `default`.
4. The import resolves to the target file under **the importing file's**
   nearest `tsconfig.json`.
5. No local binding shadows the name at that point.

Same-file TypeScript uses without an import stay `guess`. The Java and Rust
rule in 0005 is unchanged.

## Per-importer configuration

Each importing file resolves with its own nearest `tsconfig.json`, cached by
directory for the run. A monorepo can map `@/lib` to a different file in two
projects; the target's own config must not decide the importer's answer. A
missing or unparsable config applies only to that importer: its imports stay
`guess`, without an error.

`extends` is followed for relative and absolute file paths. A package-based
`extends` such as `@tsconfig/node20` is not resolved and is documented as a
limit.

## `paths` precedence and inheritance

TypeScript chooses exactly one `paths` entry:

1. An exact key wins.
2. Otherwise the wildcard pattern with the longest literal prefix before `*`
   wins.
3. A tie on the prefix is broken by the longer pattern key.

After choosing that entry, codec tries its target array in order. If no target
resolves, the specifier fails: it does not fall back to a less specific pattern
and does not then try `baseUrl`. A miss is a `guess`, not a second chance. The
old behaviour tried every matching pattern until a file existed, which could
promote a reference through a mapping the compiler would never use.

`compilerOptions.paths` is an object, so a child config that declares it
replaces the inherited mapping. A child that omits it inherits the parent's
mapping, already resolved against the parent's `baseUrl`.

## Exports and imports

- A declaration export is read from the grammar: `export function`,
  `export class`, `export const`, and the other declaration forms.
- `export { local as exported }` and `export { local as default }` are read as
  named exports.
- `export default` is detected from the grammar's anonymous `default` child,
  not from source text.
- An import-aware prefilter parses files containing `import` even when they do
  not spell the declaration name. This is required for
  `import g from "./default"` and for a consumer of `export { add as sum }`.
- Aliased imports (`import { add as plus }`) are followed: every local name
  bound to one of the target's exports is a candidate spelling.

Still `guess`: re-exports through an `index.ts` barrel, `export *`, `export *
as ns`, dynamic `import()`, namespace imports (`import * as`), non-tsconfig
aliases such as bundler aliases, and specifiers that need `package.json`
`exports` or `node_modules` resolution.

## Shadowing

A TypeScript binding is visible through its whole lexical scope, including
before its declaration:

- `let`, `const`, a block-scoped local item, and a `for`/`catch` binding use the
  nearest enclosing block.
- `var` and parameters use the nearest enclosing function, including a `var`
  in a `for-of` or `for-in` head.
- A single untyped arrow parameter (`add => add + 1`) is a binding and is
  excluded from the rows.
- `infer` names, mapped-type keys, and index-signature keys are bindings. Their
  scope is the enclosing type alias, interface body, or file, which is
  deliberately over-wide.
- A lowercase JSX tag (`<div>`) is an intrinsic element, never a binding use.

Scopes are deliberately over-wide when the grammar is awkward. An over-wide
scope turns a possible `exact` into `guess`; it never creates a false `exact`.

## Output

The label line and the `!syntax-only` line are language-specific. TypeScript
prints the static-import rule and says no type checker runs; Java and Rust keep
the same-file wording; JavaScript and Go say no name resolution runs.

## Consequences

- TypeScript `refs` can now answer "which sites import this declaration" with
  proof, including renamed and default imports.
- The literal prefilter is weaker for TypeScript: files containing `import`
  may be parsed even when they do not contain the declaration name. The
  correctness gain is worth the parse cost at the measured corpus sizes.
- A barrel remains a candidate list. Resolving through re-exports would need
  to follow a chain of files and is a separate decision.
- No language server or compiler is involved. Type errors, overloads, and
  `package.json` export maps remain outside the label.
