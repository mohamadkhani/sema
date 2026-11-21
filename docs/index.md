# codec wiki

Durable memory for sessions working on `codec`. Start with the plan, then read
only the pages a task needs.

## Conventions

Two kinds of writing live here and they behave differently:

- **The plan** (`PLAN.md`) describes current intent. Edit it in place when a
  decision changes; git keeps the previous versions.
- **Decision pages** (`decisions/NNNN-slug.md`) are dated records and are never
  rewritten. When a decision is reversed, add a new page that supersedes the
  old one and link both ways.

Claims about code cite a commit. Write "as of `<sha>`, `apply` writes nothing
when re-parsing fails", not "`apply` is atomic". Without a date or a commit, a
claim goes stale silently and misleads the next session.

## Index

### Plan

| Page | Summary |
|---|---|
| [PLAN.md](PLAN.md) | Milestones, invariants, interface, open decisions, verification. Living page; M0 through M4 and six languages done, M5 next |

### Decisions

| Page | Summary |
|---|---|
| [0001 — pattern engine and the `find` contract](decisions/0001-pattern-engine-and-find-contract.md) | `ast-grep-core` is the engine; `find` matches shapes, never resolves names |
| [0002 — edit transactions and the `apply` contract](decisions/0002-edit-transactions.md) | YAML ops, hash-pinned targets, all-or-nothing writes, formatter policy |
| [0003 — verification loop and `.codec.toml`](decisions/0003-verification-loop.md) | Structured diagnostics, verify-and-rollback, configured commands |
| [0004 — diagnostic attribution and rollback safety](decisions/0004-diagnostic-attribution-and-rollback.md) | Workspace paths, spanless errors, pipe safety, concurrent rollback |
| [0005 — reference labels and the syntax-only call graph](decisions/0005-reference-labels.md) | Exact/guess rule, prefilter measurements, call-graph limits |
| [0006 — Java member references stay guess-only](decisions/0006-java-exact-labels.md) | Per-language label rule; no syntax-only promotion of Java members |
| [0007 — language registry and capability profiles](decisions/0007-language-registry.md) | SupportLang registry, six languages, capability gates, build cost |
| [0008 — HTML templates are navigation-only](decisions/0008-html-templates.md) | Read-only template contract; Angular `@if`/`@for` blocks are flattened by the HTML grammar, so the slice waits on an option |
| [0009 — TypeScript module labels](decisions/0009-typescript-module-labels.md) | Static-import resolution, per-importer tsconfig, `paths` precedence, shadowing; supersedes 0005 for TypeScript/Tsx |

### Operations

| Page | Summary |
|---|---|
| [Remote and CI operations](notes/remote-and-ci.md) | SSH timeout workaround; the host runner cannot reach github.com |

## Adding pages

One page, one subject: a decision, a recurring problem, a subsystem. Link it
from the index above, and link it to the pages it touches.
