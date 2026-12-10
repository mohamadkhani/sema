# 0007 — Language registry and capability profiles

Date: 2026-11-18. As of `codec@e4ed0b0`.
Source: the six-language registry request.

## Context

Adding a language used to mean editing a hand-written enum in several places.
The request asked for one data row per language, a single grammar source, and
four new languages through that mechanism. It also asked for capability
reporting: a command a language does not implement must fail loudly, never print
an empty success.

## Decision

`Lang` is now a small enum over a `SPECS` table. Each row holds:

- the `ast_grep_language::SupportLang` variant;
- extensions;
- a declaration profile (node kind, label, container-or-leaf);
- a display style;
- capabilities;
- a reference profile (allowed node kinds, import kinds, whether the exact rule
  exists);
- valid pattern shapes for error messages.

`SupportLang` is the single grammar source. `source.rs` obtains the
tree-sitter grammar from it, and `find.rs` compiles patterns with the same
variant. A parser and a matcher cannot disagree about a language.

### Extensions

| Extensions | Language |
|---|---|
| `.java` | Java |
| `.rs` | Rust |
| `.ts`, `.mts`, `.cts` | TypeScript |
| `.tsx` | Tsx |
| `.js`, `.mjs`, `.cjs` | JavaScript |
| `.go` | Go |

Unknown extensions stay unsupported. No extension is guessed.

### Capabilities

| Language | Capabilities |
|---|---|
| Java | inspect, find, apply, refs, calls |
| Rust | inspect, find, apply, refs, calls |
| TypeScript | inspect, find, refs |
| Tsx | inspect, find, refs |
| JavaScript | inspect, find, refs |
| Go | inspect, find, refs |

`inspect` is `outline`/`tree`/`show`; `calls` is `callers`/`callees`. An
unsupported request exits 2 with a message naming the capability and the
languages that have it. `codec langs` prints the matrix.

The four new languages are read-only in this slice:

- `apply` needs a formatter path and multiline-literal handling for each
  language. Neither exists yet; a generic edit path would risk changing string
  or template-literal contents.
- `callers`/`callees` need a call-position profile per language. Without one the
  graph would be a guess with no label.

Both are explicit capability gaps, not empty successes.

### References

Every reference in the four new languages is `guess`; the `!labels` line says
so. No resolution step exists for them, so nothing can be `exact`. TypeScript
and Tsx are separate grammars: a `.ts` scan does not see `.tsx` uses, and vice
versa. Cross-language references are not scanned.

### JSX in `.js`

`.jsx` is not a mapped extension and codec does no JSX-specific handling in a
`.js` file. The bundled JavaScript grammar parses simple JSX without errors, so
the earlier expectation that every JSX-in-`.js` file would carry `!errors` is
not what happens. The supported component path is `.tsx`. This page records the
actual behavior rather than forcing an artificial error.

### Pattern parsing

Before compilation, a pattern gets a terminating newline if it does not have
one. This is a general rule, not a language branch: Go otherwise reads
`pkg.Name(...)` at end of input as a type conversion. The newline affects only
pattern parsing, never the matched text.

### Configuration and init

`.codec.toml` accepts `[java]`, `[rust]`, `[typescript]`, `[tsx]`,
`[javascript]`, and `[go]`. `codec init` writes a starter section for every
detected language. The starters are project conventions, not universal truths;
the generated header says to replace them.

## Measurements

One clean release build on each side, after `cargo clean`, same host:

| | Before #16 | After #16 |
|---|---|---|
| Build | 38.691 s | 31.450 s |
| Binary | 7,785,648 B | 11,337,744 B |

The binary grew 3,552,096 B (+45.6%) for four grammars. Build time is a single
sample and machine-load dependent; it did not regress in this run. The after
build used cached crates with `--offline`.

## Consequences

- Adding a language is one registry row plus its declaration/ref profile. If it
  needs `apply` or `calls`, those profiles must be built and tested separately.
- The registry is the only place that maps extensions to grammars.
- The binary is larger because four grammars are linked in. A future build
  could make grammars optional features if size becomes a problem.
- The new languages are useful for outline/tree/show/find/refs now; edits and
  call graphs wait for their profiles.
