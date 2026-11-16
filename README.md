# codec

Structural code navigation for agents.

An agent that reads a whole file to find one method pays for every line. `codec`
gives it the declaration skeleton instead: names, signatures, line ranges, and a
stable symbol path it can address later. The output is line-oriented and meant
for a model, not for a human, though `--pretty` is there when you want to look.

**M0 scope: read-only.** No editing yet. This slice exists to answer one
question: is the structural view actually cheaper than raw text?

## Build

```sh
cargo build --release
./target/release/codec --help
```

## Development

The repo ships a `justfile`. `just dev-install` compiles the working tree and
puts it on `PATH` as `codec`, replacing any previous install.

The roadmap, invariants, and interface contract live in
[docs/PLAN.md](docs/PLAN.md). Read that before changing behavior.

```sh
just dev-install   # install to ~/.cargo/bin/codec
just               # list recipes
just test          # cargo test
just lint          # cargo fmt --check + cargo clippy -D warnings
just outline fixtures/Foo.java
just show fixtures/Foo.java::Foo.total
```

## Commands

```sh
codec langs
codec outline <file> [--depth N] [--kind method,field,...]
codec tree [PATH] [--depth N] [--kind method,field,...]
codec show <file>::<symbol>[:LINE] [--sig] [--context N]
codec show --in <file> <symbol> [--sig] [--context N]
```

Global flag: `--pretty` adds indentation hints, full symbol paths, and line
numbers in `show`.

Help and error output are colored on a terminal, plain when piped, and plain
whenever `NO_COLOR` is set. Agent output never carries ANSI codes.

### outline

```sh
$ codec outline fixtures/Foo.java
fixtures/Foo.java @3e798411
class Foo:6-31
  field count: int:7
  field name: String:8
  field label: String:8
  ctor Foo(int count):10-12
  method total(List<Integer> items):int:14-20
  method total(List<Integer> items, int offset):int:22-24
  class Inner:26-30
    method touch():void:27-29
```

First line is the file and its content hash. Each row is
`<label> <display>:<start>[-<end>]`, two spaces per nesting level. Bodies never
appear, so the cost of an outline grows with the number of declarations, not
with the size of their implementations.

If the file does not parse cleanly, `codec` still prints what it found and adds
a final `!errors: N` row.

### tree

```sh
$ codec tree fixtures
fixtures @ 3 files, 8 decls, 2 errors
  Foo.java (1 decl)
    class Foo:6-31
  broken.rs (1 decl, !2)
    fn good(a: i32) -> i32:1-3
  point.rs (6 decls)
    const LIMIT:3
    struct Point:5-8
    impl Point:10-22
    impl fmt::Display for Point:24-28
    trait Shape:30-35
    fn parse(input: &str) -> Option<u32>:37-39
```

Directories are walked with `gitignore` rules applied, hidden files skipped, and
only supported extensions parsed. Files are parsed in parallel, so a 57-file
crate takes under 100 ms.

`--depth` counts declaration levels under each file: `0` prints files only, `1`
(the default) prints containers, `2` adds their members. Counts always describe
what the filter would print, so `--kind fn` reports function counts only.

A file with syntax errors keeps its row and its declarations, marked with `!N`.

`tree` is structure only. It does not resolve names across files and makes no
claim about who calls whom; see the roadmap for that.

### show

```sh
$ codec show fixtures/Foo.java::Foo.total:22
fixtures/Foo.java::Foo.total:22-24 @382-477
public int total(List<Integer> items, int offset) {
        return total(items) + offset;
    }
```

The header carries the symbol path, the line range, and the byte range. The
byte range is what a text-level fallback needs to anchor an edit exactly.

`--sig` stops at the opening brace. `--context N` widens the range to whole
lines with `N` extra lines on each side.

## Handles

A handle is `<file>::<symbol>`, and the symbol path is built from container
names:

| Declaration | Symbol path |
|---|---|
| `class Foo` → `method total` | `Foo.total` |
| `struct Point` → `fn origin` | `Point.origin` |
| `impl fmt::Display for Point` → `fn fmt` | `Display@Point.fmt` |
| `trait Shape` → `fn area` | `Shape.area` |

Trait impls get `Trait@Type` so an inherent method and a trait method with the
same name never collide. Nested containers chain with dots (`Foo.Inner.touch`).

The path is the identity. Line numbers drift after every edit; names do not.

Resolution order in `show`:

1. exact symbol path,
2. unique suffix (`origin` for `Point.origin`),
3. a line hint (`Foo.total:22`) when the name is overloaded.

Ambiguity is an error, not a guess. The error lists every candidate with its
signature, so the caller can retry precisely.

## Exit codes

These are part of the interface; an agent branches on them.

| Code | Meaning |
|---|---|
| 0 | success |
| 1 | symbol or file not found, or ambiguous |
| 2 | usage error or unsupported file type |
| 3 | file has syntax errors, structural lookup unreliable |

## Measured cost

Two real files, full text versus `outline`. Token counts are estimated as
`chars / 4`.

| File | Full | Outline | Ratio |
|---|---|---|---|
| `clap_builder/src/builder/command.rs` (5296 lines) | ~45.2k tok | ~4.3k tok | 10x |
| `tree-sitter/binding_rust/lib.rs` (4153 lines) | ~37.5k tok | ~5.6k tok | 6x |

The same holds at project level. `codec tree src --depth 2` on this repo's own
`src/` costs ~1.3k tokens against ~8.1k for the eight source files.

## Design rules

- **Text is the source of truth.** The tree supplies addresses and ranges; it
  never becomes the storage format. Git, formatters, and human review keep
  working.
- **Names, not line numbers.** A handle survives edits that shift lines.
- **Never guess.** Ambiguous or missing means an error with candidates.
- **Degrade locally.** A file with syntax errors still yields a partial
  outline; only genuinely structural queries fail, and they say why.
- **No silent truncation.** Nothing is cut without a marker the caller can see.

## Roadmap

| Step | Deliverable |
|---|---|
| M0 (done) | `langs`, `outline`, `show`, handles, exit codes |
| M0.5 (done) | `tree`: project skeleton, parallel parse, gitignore |
| M1 | `find` structural patterns, built on `ast_grep_core` |
| M2 | `apply`: atomic ops over byte ranges, parse-validated, rollback on failure |
| M3 | `check` / `fmt` integration, diagnostics as structured data |
| M4 | `refs` with `exact` / `guess` labels, then `callers` and `callees` |
| M5 | agent loop: budgets, structural compaction, replayable traces |
| M6 | benchmark against `str_replace` and `apply_patch` |
