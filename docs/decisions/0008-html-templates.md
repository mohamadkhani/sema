# 0008 — HTML templates are navigation-only, and Angular block structure is undecided

Date: 2026-11-21. As of `codec@7c4a1ea`.
Source: the HTML template request.

## Context

An Angular screen is split between a TypeScript component and a `.html`
template. `codec` parses the first and skips the second, so one UI change needs
a symbol query on one side and `rg` on the other. The request asked for a
decision before code because a template is not a general-purpose language:
bindings have their own scoping rules, and the useful addresses are elements,
bindings, and structural blocks, not functions.

The first slice was proposed as read-only navigation: outline elements with
their bindings and line ranges so an agent can find which template uses a
property. This page fixes the parts of that contract that do not depend on the
grammar, and records the one part that does.

## Decision

1. **Templates are read-only.** If `.html` support ships, `apply` never rewrites
   a template. A template has no hash-pinned edit path, no formatter contract,
   and no Angular expression parser. `codec langs` reports `inspect,find` with
   no `apply`, no `refs`, and no `calls`.
2. **The proposed slice is not implemented yet.** The bundled HTML grammar
   (tree-sitter-html through `ast-grep-language` 0.51.3) parses Angular control
   flow without errors but does not represent it as structure. Shipping an
   element-only outline now would silently flatten `@if`/`@for` blocks, which
   conflicts with invariant 5 (no silent truncation) and with the issue's
   acceptance fixture. The options are in the next section; the next session
   must choose one before writing the slice.

## Proposed handle and declaration contract

Any approved option keeps these rules:

- **Extension:** `.html` maps to one language row. `.htm` and `.xhtml` are not
  added by this decision.
- **Capabilities:** `inspect` and `find`. `inspect` covers `outline`, `tree`,
  and `show`. `refs` and `calls` are absent because binding-to-component
  resolution needs Angular template scope and is not a local module lookup.
- **A declaration is an element with a tag name.** This includes custom
  elements (`app-lr-button`) and `ng-template`. Text nodes, comments, and
  attribute bindings are not declarations.
- **Bindings are display text, not handles.** Interpolation (`{{ label }}`),
  property bindings (`[label]`), event bindings (`(pressed)`), and two-way
  bindings (`[(value)]`) appear in the element's display line with their raw
  text. Their expressions are never parsed or resolved.
- **Handle syntax:** `file.html::tag[index]`, for example
  `otp-entry.component.html::app-lr-button[1]`. The index is 1-based among
  element siblings with the same tag under the same parent. A nested canonical
  path joins segments with dots, for example
  `otp-entry.component.html::div[1].app-lr-button[2]`. A unique suffix such as
  `app-lr-button[1]` resolves like every other handle; ambiguity is an error
  with candidates, never a best-effort pick.
- **Ranges:** an element's range runs from its start tag through its end tag.
  A void element ends at its start tag. `outline` nests child elements;
  `tree` counts them, with the existing depth rule.
- **`find`** uses the HTML grammar's patterns. It matches element and attribute
  shapes, never Angular expression semantics.

## What stays out of reach

- Angular expression semantics: what `isActive` or `item.name` means, whether a
  binding type-checks, and which component property it targets.
- Cross-file relationships: which component declares a bound property, whether
  a selector matches, and content projection through `ng-content`.
- Structural-directive microsyntax (`*ngIf`, `*ngFor`), `@switch`/`@case`,
  `@defer`, `@let`, and ICU/i18n messages.
- Any rewrite, formatter, or refactor of a template. No `apply`.

## Why the HTML grammar is not enough

A probe parsed this template with tree-sitter-html:

```html
<div class="card" (click)="handleClick($event)" [class.active]="isActive">
  {{ count }}
  @if (isActive) {
    <span>{{ label }}</span>
  } @else {
    <p>idle</p>
  }
  @for (item of items; track item.id) {
    <app-lr-button [label]="item.name" (pressed)="select(item)"></app-lr-button>
  }
</div>
```

The tree contains zero `ERROR` or `MISSING` nodes, but `@if (isActive) {` and
`} @else {` are `text` nodes, `@for (item of items; track item.id) {` is a
`text` node, and the `<span>`, `<p>`, and `<app-lr-button>` elements are
siblings of that text under the enclosing `<div>`, not children of a block
node. The same flattening happens to the closing `}` lines. Interpolation and
bindings fare better: they are `text` and `attribute` nodes, so their raw text
and byte ranges are available.

That is why the slice stops here: an element outline would print the elements
but give no handle or range for the `@if`/`@for` block that controls them, and
the output would not say the structure was dropped.

## Options

1. **Element-only outline.** Keep the contract above and document that
   control-flow blocks are flattened: elements inside `@if`/`@for` appear under
   the enclosing element, and the block itself has no handle. This is the
   smallest slice and is honest if the limitation is printed, for example as a
   `!blocks: Angular control-flow blocks are not represented` marker. It does
   not meet the issue's block fixture as written.
2. **Template-aware pre-pass.** Scan the template for `@if (...) {`,
   `@else if`, `@else {`, `@for (...) {`, `@switch`, and their closing braces,
   synthesize block ranges, then parse the HTML inside them. This gives blocks
   handles and nesting, but adds a grammar-like component with its own rules
   for strings, comments, nested braces, and `@let`. It is a new parser
   decision, not a registry row.
3. **Angular compiler/template parser.** Use Angular's own template parser for
   blocks and expressions. This is the most accurate and the largest
   dependency; it contradicts the current no-compiler stance for this slice and
   would need a separate decision about toolchain availability.

Option 1 is the least work. Option 2 is the smallest change that still meets
the issue's `@if`/`@for` fixture. Option 3 is out of proportion to a
navigation-only slice. None is chosen here.

## Consequences

- Until an option is chosen, `.html` remains unmapped: `outline`, `tree`, and
  `find` skip it, and the agent skill says to use `rg` for templates.
- If option 1 ships, README must state that Angular blocks are flattened and
  that codec makes no Angular compiler checks.
- If option 2 ships, the pre-pass needs its own fixtures for nested blocks,
  `@else`, braces inside strings, and `ng-template`; those fixtures are not
  covered by the HTML grammar's own tests.
