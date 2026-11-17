# 0006 — Java member references stay guess-only

Date: 2026-11-18. As of `codec@404f52f`.
Source: issue #12, from the review in issue #9.

## Context

A Java review got `0 exact, 11 guess` for a method target. That is the
conservative rule from [0005](0005-reference-labels.md): `exact` requires a
same-file, unique, unshadowed, unqualified reference to a type or a top-level
free Rust function. Java methods are therefore always `guess`. The question is
whether a syntax-only tool should relax that rule so the label carries
information on Java.

## Options

1. Keep Java members guess-only until the language-server layer, and state the
   per-language rule in the output.
2. Extend `exact` to same-file member scope resolution: a member call resolved
   inside its enclosing type becomes exact without a compiler.
3. Keep the syntax rule and add an opt-in `--exact` mode backed by a language
   server later.

## Decision

Option 1. Java **types** can still be `exact` under the 0005 rule; Java
**methods, fields, constructors, and cross-file sites** stay `guess`. `refs`
prints the rule it applied for the target language.

## Why not option 2

A same-file member call is not necessarily resolved by its text:

- `this.foo()` can dispatch to an override in a subclass, so the declaration in
  this file is not necessarily the runtime target.
- Inherited methods and interfaces mean the visible declaration may live in
  another file or an interface.
- Overloads require argument types; a unique-name check is not a resolved call.
- The enclosing class can extend or implement a type declared elsewhere; the
  file alone cannot rule out shadowing or overriding.

Labelling those sites `exact` would violate invariant 7: nothing is `exact`
that was not resolved. A scope heuristic is not a resolver.

## Why not option 3 yet

An LSP-backed opt-in mode is the right future path, but it needs a resolver,
a protocol, failure behavior, and its own tests. It is not implemented here.
When it exists it will be opt-in and will still label only what the server
resolved. Until then, the syntax rule is the whole contract.

## Output

Every `refs` run prints a language-specific line before the generic
syntax-only footer:

```
!labels (java): types can be exact under the same-file rule; methods, fields, constructors, and cross-file sites are guess until a language server resolves dispatch
!syntax-only: exact means one same-file, unqualified declaration with no shadowing or import; everything else is guess
```

Rust prints its own `!labels (rust): ...` line.

## Consequences

- Java member references remain a candidate list, not a call graph. This is the
  same limitation callers/callees state.
- The label now carries per-language meaning: a Java `0 exact` is explained
  rather than presented as an unexplained result.
- No syntax-only heuristic is allowed to promote a Java member to `exact`.
- A future precise mode is a separate decision and implementation.
