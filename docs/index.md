# codec wiki

Durable memory for sessions working on `codec`. Start with the plan, then read
only the pages a task needs.

## Plan

- [PLAN.md](PLAN.md) — milestones, invariants, interface contract, open
  decisions, and how to verify a change. This is the living plan; its history
  lives in git.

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

| Page | Summary |
|---|---|
| [PLAN.md](PLAN.md) | The plan: M0 and M0.5 done, M1 `find` next |

## Adding pages

One page, one subject: a decision, a recurring problem, a subsystem. Link it
from the index above, and link it to the pages it touches.
