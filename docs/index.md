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
| [PLAN.md](PLAN.md) | Milestones, invariants, interface, open decisions, verification. Living page; M0, M0.5 and M1 done, M2 next |

### Decisions

| Page | Summary |
|---|---|
| [0001 — pattern engine and the `find` contract](decisions/0001-pattern-engine-and-find-contract.md) | `ast-grep-core` is the engine; `find` matches shapes, never resolves names |

### Operations

| Page | Summary |
|---|---|
| [Remote and CI operations](notes/remote-and-ci.md) | SSH timeout workaround; the host runner cannot reach github.com |

## Adding pages

One page, one subject: a decision, a recurring problem, a subsystem. Link it
from the index above, and link it to the pages it touches.
