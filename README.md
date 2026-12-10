# sema

[![ci](https://github.com/mohamadkhani/sema/actions/workflows/ci.yml/badge.svg)](https://github.com/mohamadkhani/sema/actions/workflows/ci.yml)

**Give a coding agent the view of code that an IDE gives a human.**

Text is a projection of code. An agent that reads a whole file to find one
method pays for every line, then edits by replacing bytes it only partly
understands. A human stopped working that way when editors gained
go-to-definition, find references, completion, and refactoring. Agents mostly
have not.

sema gives the agent the code itself, not the text around it: declarations with
stable symbol handles, exact byte ranges, a transactional edit protocol, and
compiler-backed verification. The agent asks for `Foo.total`, not "line 42"; it
edits that declaration by hash and rolls back when the project's check fails.

**Read, edit, verify, trace.** `outline`, `tree`, `show`, and `find` read
structure; `apply` writes it back inside a transaction; `check` turns compiler
output into rows; `refs`, `callers`, and `callees` label every answer `exact`
or `guess`. The bet is that a code-native interface is cheaper and safer than
grep-and-rewrite.

## What sema is not

- **Not a chat assistant.** It does not generate code or hold a conversation.
  It is the tool layer an agent calls.
- **Not a language server.** There is no daemon and no project-wide index. Each
  call parses the working tree, or the revision passed with `--rev`, and answers
  from those bytes.
- **Not a replacement for a codebase memory.** A memory tells an agent what a
  system is; sema tells it what a declaration is and changes it.

## sema and a codebase memory

A codebase memory such as
[codebase-memory-mcp](https://github.com/DeusData/codebase-memory-mcp) builds a
persistent knowledge graph of a repository: symbols, calls, imports,
architecture, documentation, and infrastructure. It answers questions about the
shape of a system across sessions and connects code to the services and files
around it.

sema is an action layer, not a memory. It keeps no index and no state between
calls. It resolves the current source and returns the bytes that are there: this
declaration, this range, this hash, this transaction.

| | codebase memory | sema |
|---|---|---|
| What it keeps | a persistent graph and index | nothing; source is the index |
| Freshness | a snapshot that must be re-indexed | the working tree or a named revision |
| Setup | server, index build, client integration | one binary |
| Best at | architecture, cross-service links, history, impact | exact declaration content, symbol-addressed edits, verification |
| Write path | read-only knowledge | hash-pinned transactions, formatter, rollback |
| Resolution | graph and optional LSP where supported | syntax-only, labelled `exact` or `guess` |
| Scope | an indexed repository, with optional shared artifacts | one invocation over one tree or revision |

They compose. Use the memory to find the area and understand how it fits; use
sema to read the exact declaration and change it safely. The memory can say that
`Foo.total` is called from three services; sema can show the method and apply a
verified edit to it in the same session.

## Status

Reading works for Java, Rust, TypeScript, Tsx, JavaScript, and Go. Editing works
for Java, Rust, TypeScript, and Tsx; call graphs work for Java and Rust; and
JavaScript and Go are read-only. References are syntax-only and carry `exact`
or `guess` labels; cross-file type resolution is not implemented. Completion,
semantic rename, and the agent loop are not implemented yet. The roadmap is in
[docs/PLAN.md](docs/PLAN.md).

## Install

`sema` is not published on crates.io yet. Install the binary from source with
Rust 1.90 or newer:

```sh
cargo install --git https://github.com/mohamadkhani/sema --locked
```

## Build

```sh
cargo build --release
./target/release/sema --help
```

## Development

The repo ships a `justfile`. `just dev-install` compiles the working tree and
puts it on `PATH` as `sema`, replacing any previous install. It also installs
the agent skill under `skills/sema/` for OpenCode, Kilo Code, and Claude Code.

The roadmap, invariants, and interface contract live in
[docs/PLAN.md](docs/PLAN.md). Read that before changing behavior.

```sh
just dev-install   # install to ~/.cargo/bin/sema and link the agent skill
just               # list recipes
just test          # cargo test
just lint          # cargo fmt --check + cargo clippy -D warnings
just outline fixtures/Foo.java
just show fixtures/Foo.java::Foo.total
```

The skill teaches an agent when to prefer sema over reading whole files, how
to build a hash-pinned transaction, and which limits to state (guess labels,
read-only languages, unsupported templates). `just install-skill` installs only
the skill; `scripts/install-skill.sh --dry-run` shows the three links without
writing them. Existing skill directories are backed up before replacement.

## Commands

```sh
sema init [PATH] [--force]
sema langs
sema outline <file> [--depth N] [--kind method,field,...] [--rev REV]
sema tree [PATH] [--depth N] [--kind method,field,...] [--rev REV]
sema show <file>::<symbol>[:LINE] [--sig] [--context N] [--rev REV]
sema show --in <file> <symbol> [--sig] [--context N] [--rev REV]
sema find '<pattern>' [--in PATH] [--lang java|rust|typescript|tsx|javascript|go] [--limit N] [--rev REV]
sema apply [FILE] [--dry-run] [--verify] [--no-fmt]
sema check [--parse-only] <path...>
sema refs <target> [--root PATH] [--rev REV]
sema callers <target> [--depth N] [--root PATH] [--receiver NAME]
sema callees <target> [--depth N] [--root PATH]
```

Global flag: `--pretty` adds indentation hints, full symbol paths, and line
numbers in `show`.

Help and error output are colored on a terminal, plain when piped, and plain
whenever `NO_COLOR` is set. Agent output never carries ANSI codes.

### Revisions

`outline`, `tree`, `show`, `find`, and `refs` accept `--rev <revision>`, where
the revision is any commit-ish expression `git rev-parse` accepts: a commit
hash, branch, tag, `HEAD~2`, or a pull-request head. The default is the working
tree, and without `--rev` sema does not require a git repository. Revision
mode also works in a bare repository.

```sh
sema show --rev HEAD~1 'src/main.rs::main'
sema outline --rev origin/main src
sema find --rev HEAD~1 'fn main() { $$$B }' --in src
sema tree --rev HEAD~1 src --depth 1
sema refs --rev HEAD~1 'src/main.rs::main' --root src
```

Revision mode is read-only. sema reads blobs with `git cat-file` and file lists
with `git ls-tree`; it never checks out, never writes, and never touches the
working tree or index. Hashes come from the blob text at that revision. Paths
may be relative to the current directory or to the repository root, and symbol
handles keep the same `path::Container.member` grammar.

The file list is the revision's tracked tree. A tracked file that a `.gitignore`
rule matches still appears, submodules are omitted, and tracked symlinks are
skipped in directory scans; asking for a symlink path directly is an error that
names it. Git attributes that apply eol conversion or a smudge filter can make
the blob hash differ from the bytes a checkout would write. On Unix, paths are
read as raw bytes; on other platforms a non-UTF-8 path is converted lossily.

A missing revision exits 2 and names it; a path that does not exist at that
revision exits 1. `apply` is working-tree-only and rejects `--rev` with exit 2;
`check`, `callers`, and `callees` do not take it. Rev-mode read commands do not
need `.sema.toml`.

### langs

```sh
$ sema langs
java:java inspect,find,apply,refs,calls
rust:rs inspect,find,apply,refs,calls
typescript:ts,mts,cts inspect,find,apply,refs
tsx:tsx inspect,find,apply,refs
javascript:js,mjs,cjs inspect,find,refs
go:go inspect,find,refs
```

| Language | Extensions | Capabilities |
|---|---|---|
| java | `java` | inspect, find, apply, refs, calls |
| rust | `rs` | inspect, find, apply, refs, calls |
| typescript | `ts`, `mts`, `cts` | inspect, find, apply, refs |
| tsx | `tsx` | inspect, find, apply, refs |
| javascript | `js`, `mjs`, `cjs` | inspect, find, refs |
| go | `go` | inspect, find, refs |

`inspect` means `outline`, `tree`, and `show`; `calls` means `callers` and
`callees`. A command whose language lacks its capability exits 2 naming it, for
example `callers is not supported for go (missing capability: calls)`.

Java, Rust, TypeScript, and Tsx support the full read, edit, and verify path.
JavaScript and Go are read-only in this slice: the call graph and `apply` are
not implemented for them, and JavaScript has no formatter or multiline-literal
handling. `find`, `outline`, `tree`, `show`, and `refs` work for all six.

JSX in a `.js` file is not a supported path. `.jsx` is not a mapped extension,
and sema does no JSX-specific handling in JavaScript. The bundled JavaScript
grammar parses simple JSX without errors, so a `.js` file may not carry
`!errors`; do not rely on that. Use `.tsx` for components.

### init

```sh
$ sema init
wrote .sema.toml (java, rust)
check and format are guesses (detected: Gradle build (build.gradle.kts), google-java-format); edit them in .sema.toml
```

`init` detects the supported languages under `PATH` (default `.`) and writes a
starter `.sema.toml` with a `check` and `format` command for each detected
language. Every command is a guess from the build files at or above the target,
every guess is labelled in a comment saying what it assumed and what to edit,
and the second output line names the detections.

`check` detection, in order:

| Language | Detected | `check` |
|---|---|---|
| java | `gradlew` or `build.gradle(.kts)` | `./gradlew compileJava --console=plain -q` (`gradle` without the wrapper); whole-project, `{file}` is unavailable |
| java | `mvnw` or `pom.xml` | `./mvnw -q compile` (`mvn` without the wrapper); whole-project, `{file}` is unavailable |
| java | no build tool | `javac -Xlint:all -d target/sema-check {file}`; one file has no classpath, so imports fail — the comment says to add `-cp` or the project's build command |
| rust | — | `cargo check --quiet --message-format=json` |
| typescript, tsx | — | `npx tsc --noEmit` |
| javascript | — | `npx eslint .` |
| go | — | `go vet ./...` |

`format` detection for java, in order of preference:

| Detected | `format` |
|---|---|
| `google-java-format`, `googleJavaFormat`, or `fmt-maven-plugin` in the build | google-java-format, driven through a temp file because the CLI reads files, not stdin; its CLI must be on `PATH` |
| `spotless` in the build | `cat`: Spotless reformats in place and cannot be sema's stdin/stdout `format`, so the body passes through unchanged instead of falling back to clang-format. Format with the project's spotless task after `apply`, or use `apply --no-fmt` |
| `.clang-format` | `clang-format -style=file`, which reads it |
| none | clang-format with sema's built-in 4-space style; the comment says it is a fallback to replace |

Rust uses `rustfmt`, which reads the nearest `rustfmt.toml`; Go uses `gofmt`;
TypeScript, Tsx, and JavaScript use `prettier --stdin-filepath {file}`, which
reads the project's prettier config. Only the javac fallback can fail on a
normal file: `apply --verify` prints `!hint` when the reported errors look like
unresolved imports or a missing classpath rather than bad syntax.

An existing file is never overwritten without `--force` (exit 2). If no
supported file is found, `init` writes nothing and exits 1. It creates only
`.sema.toml`.

### outline

```sh
$ sema outline fixtures/Foo.java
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

If the file does not parse cleanly, `sema` still prints what it found and adds
a final `!errors: N` row.

### tree

```sh
$ sema tree fixtures
fixtures @ 7 files, 44 decls, 2 errors
  App.tsx (1 decl)
    fn App():3-6
  Foo.java (9 decls)
    class Foo:6-31
  Point.ts (9 decls)
    interface Shape:1-4
    class Point:6-18
    fn parse(input: string): number:20-22
  broken.rs (1 decl, !2)
    fn good(a: i32) -> i32:1-3
  point.go (6 decls)
    type Point:5-8
    method Area() int:10-12
    method Move(dx int):14-16
    fn Parse(input string) (Point, error):18-22
  point.rs (13 decls)
    const LIMIT:3
    struct Point:5-8
    impl Point:10-22
    impl fmt::Display for Point:24-28
    trait Shape:30-35
    fn parse(input: &str) -> Option<u32>:37-39
  tool.js (5 decls)
    fn greet(name):1-3
    const answer:5
    class Counter:7-16
```

Directories are walked with `gitignore` rules applied, hidden files skipped, and
only supported extensions parsed. Files are parsed in parallel, so a 57-file
crate takes under 100 ms.

`--depth` counts declaration levels under each file: `0` prints files only, `1`
(the default) prints containers, `2` adds their members. Counts cover the whole
file even below the printed depth, so `--depth 0` still reports what each file
contains while printing no declarations. `--kind` limits both the printed rows
and the counts.

A file with syntax errors keeps its row and its declarations, marked with `!N`.

`tree` is structure only. It does not resolve names across files and makes no
claim about who calls whom; see the roadmap for that.

### show

```sh
$ sema show fixtures/Foo.java::Foo.total:22
fixtures/Foo.java::Foo.total:22-24 @382-477 #0c812077
public int total(List<Integer> items, int offset) {
        return total(items) + offset;
    }
```

The header carries the symbol path, the line range, the byte range, and the
content hash of the whole declaration. The byte range is what a text-level
fallback needs to anchor an edit exactly; the hash is what `apply` checks before
it writes. `--sig` and `--context` change the printed slice, never the hash.

`--sig` stops at the opening brace. `--context N` widens the range to whole
lines with `N` extra lines on each side.

### find

```sh
$ sema find 'total($A)' --in fixtures/Foo.java
fixtures/Foo.java::Foo.total:23 @449-461
  total(items)
```

Patterns use ast-grep syntax: `$A` binds one node and `$$$A` binds a sequence.
Matching is structural, so `total($A)` finds the call and not a comment or a
string that spells the same text.

The header is `<file>::<symbol>:<line> @<start>-<end>`. The symbol is the
innermost declaration containing the match, taken from the file's own tree. It
is a location address, not name resolution. `-` means the match sits outside
every declaration. Snippet lines are indented by two spaces, so a header always
starts at column 0, and a multi-line body stays readable.

Drop the ` @...` suffix and the header is a `show` target:

```sh
$ sema find 'sum += $X' --in fixtures/Foo.java --limit 1
fixtures/Foo.java::Foo.total:17 @331-339
  sum += x
$ sema show fixtures/Foo.java::Foo.total:17
fixtures/Foo.java::Foo.total:14-20 @228-376
public int total(List<Integer> items) {
...
```

`--in` defaults to `.`, follows gitignore rules, and accepts a file or a
directory. `--lang` restricts the search to one language; a single file of a
different language is a usage error. Ordering is by path, then byte offset, so
the same tree always prints the same output.

`--limit N` keeps the first N matches and ends with
`!truncated: N of M matches; raise --limit for the rest`. A scan that met
syntax errors ends with `!errors: ...`; a file that could not be read ends with
`!skipped: ...`; a path with no supported files prints `!files: 0 ...`. These
lines always start with `!` and never replace a match row.

Zero matches on a clean tree prints nothing and exits 0. `find` never resolves
names: `foo($A)` matches a call shape, not the `foo` a compiler would choose.
That claim belongs to `refs`, which labels unresolved sites `guess`. A bad pattern, including one with a syntax error
below a valid root, is a usage error (exit 2). Patterns are language specific;
add `--lang` when a tree mixes languages and the pattern parses in only one.

`--pretty` appends the file's 8-character content hash to each header.

### Pattern dialect

`find` uses ast-grep's pattern language. `$X` matches one node, `$$$X` matches
a sequence, and the rest of the pattern is ordinary syntax in the target
language.

- **Modifiers and wrappers are part of the pattern.** `class $C { $$$B }` does
  not match `public class Foo`, and `function $F` does not match
  `export function f`. Write the modifier or export, e.g.
  `export class $C { $$$B }`, or one pattern per variant. This dialect has no
  modifier wildcard.
- **Declarations need a body or a terminating `;`.** `class $C` is not a Java
  fragment; write `class $C { $$$B }`. A method pattern needs its body too:
  `public int $M($$$A) { $$$B }`.
- **`$$$` matches a sequence.** `new $T($$$A)` matches any argument list,
  `if ($A) { $$$B }` matches any body, and
  `func ($R) $M($$$A) { $$$B }` matches a Go receiver method.
- **Patterns are language-specific.** Pass `--lang` when a tree mixes
  languages; the same text can mean different shapes in each. Valid shapes
  include `export class $C { $$$B }` for TypeScript, `export function $F($$$A)
  { $$$B }` for JavaScript, and `func $F($$$A) { $$$B }` for Go.

A zero-match declaration pattern prints a `!hint` naming the modifier trap. An
invalid pattern exits 2 with the construct it recognized and a valid shape for
the language.

### apply

`apply` reads a YAML transaction from a file or stdin and applies every op in
it as one change. This example edits a copy of `fixtures/Foo.java` at
`/tmp/Foo.java`:

```sh
$ cat > /tmp/edit.yaml <<'YAML'
ops:
  - op: replace
    target: /tmp/Foo.java::Foo.total:22
    hash: 0c812077
    body: |
      public int total(List<Integer> items, int offset) {
          return total(items) + offset + 1;
      }
YAML
$ sema apply /tmp/edit.yaml --dry-run
--- /tmp/Foo.java
+++ /tmp/Foo.java
@@ -20,7 +20,7 @@
...
!dry-run: 1 op(s), 1 file(s); nothing written
$ sema apply /tmp/edit.yaml
applied /tmp/Foo.java @ae62657a
```

Every op needs `target` and `hash`. `target` is a `<file>::<symbol>` handle; the
header from `find` and the symbol path from `show` or `outline` give it
directly. A trailing `:line` disambiguates overloads. `hash` is the 8 hex
characters after `#` in `show`'s header. It pins the declaration, not its line:
a target that moved still applies, while changed contents or an unresolvable
name exit 5 and write nothing.

| `op` | Effect | Extra fields |
|---|---|---|
| `replace` | replace the declaration's bytes | `body` |
| `delete` | remove the declaration's lines | — |
| `insert_before` / `insert_after` | put a declaration beside the target | `body` |
| `append_child` | add a member at the end of a container | `body` |
| `insert_child` | add a member before a named sibling | `body`, `before` |

`body` is raw code. Write it at any indentation: `apply` re-indents it to the
target. A body containing a multi-line string or text block is re-indented the
same way, with one exception: the literal's own lines are copied verbatim — the
lines after the one holding the opening delimiter, through the one holding the
closing delimiter, keep their exact bytes, because re-indenting them would
change the literal's value. The declaration's first line is never verbatim; it
always lands at the target's indentation. A body copied from `show` therefore
re-applies with an empty diff, and a body written at column 0 lands at the
target. The formatter then normalises the code around the literal without
changing it. `before` names a direct child of the container by handle suffix;
add a line hint when the sibling is overloaded.

The transaction is all-or-nothing. Every op is resolved against the original
bytes and validated in memory; files are re-parsed after editing and after
formatting. If any result is invalid, `apply` exits 4 and writes nothing. Before
the first write it re-reads every target and aborts with exit 5 if one changed
meanwhile. Writes go through a temporary file and a rename; a failure restores
files already written and exits 6.

`--dry-run` prints a unified diff and writes nothing. Formatting runs by
default: a `format` command from `.sema.toml` if one is configured, otherwise
`rustfmt` for Rust with the nearest `rustfmt.toml`, `clang-format` for Java
with the nearest `.clang-format` or a built-in 4-space style, or `prettier`
for TypeScript and Tsx with the nearest prettier config. A missing formatter
is a usage error (exit 2); `--no-fmt` skips formatting and its requirements.

`--verify` runs the configured check after writing, prints the diff and the
diagnostics, and rolls every file back if any diagnostic is an error (exit 7).
When the errors look like unresolved imports or a missing classpath rather than
bad syntax, the report carries a `!hint` naming the likely cause. Warnings and
notes keep the edit. It needs a `check` command and cannot be
combined with `--dry-run`. A file changed by another process during the check
is not overwritten on rollback; `apply` exits 6 and names it.

Known limits: a Java field declared as `String name, label;` cannot be edited
one declarator at a time (exit 2); edit the declaration as a whole. Higher-level
ops such as `add_method` do not exist yet; when added they expand to these six.
No op resolves names across files.

`apply` is available for Java, Rust, TypeScript, and Tsx. JavaScript and Go
exit 2 with `missing capability: apply`; JavaScript has no formatter or
multiline-literal handling. `sema langs` reports this. A TypeScript template
literal and a Java text block keep their own lines byte for byte when a body is
inserted, and a JSX block keeps its relative indentation.

### check

```sh
$ sema check --parse-only fixtures/broken.rs
fixtures/broken.rs:5-7 error parse syntax error
$ sema check src
src/main.rs:1-1 error E0308 mismatched types
```

Each row is `path:start-end severity code message`. `--parse-only` walks the
tree-sitter tree and needs no project setup. Without it, the language's `check`
command from `.sema.toml` runs, and its cargo JSON or
`path:line[:col]: severity: message` output becomes rows. Raw compiler text,
source snippets, and box drawing never reach stdout.

Rows are limited to the requested files; `!filtered: N` counts diagnostics
outside them. Paths are resolved against the config directory, the current
directory, and a unique suffix among the requested files, so a cargo workspace
member works. A diagnostic with no location is printed as `-:0-0`. Exit 0
means the check ran, not that it was clean: errors are rows. Exit 2 means the
configuration or the tool failed, including a non-zero exit with no error row.
Configured diagnostics are printed relative to the `.sema.toml` directory.

`--parse-only` supports all six languages. Configured checking works for any
language with a `[<name>]` section in `.sema.toml`; `sema init` writes
starters for the languages it detects. Cargo JSON, `path:line[:col]:` rows,
and TypeScript's `path(line,col): error TSxxxx:` rows are parsed.

`apply --verify` calls the same check after writing, so the diff and the
diagnostics arrive together and a failed verification restores the original
files. Verification is available where apply is: Java, Rust, TypeScript, and
Tsx today.

## Configuration

`.sema.toml` names the per-language commands. Sections are `[java]`,
`[rust]`, `[typescript]`, `[tsx]`, `[javascript]`, and `[go]`. `sema init`
writes a starter for the languages it finds; edit the commands for the
project's build. Discovery walks up from the target file (or the first
requested path) to the filesystem root:

```toml
[rust]
check = "cargo check --quiet --message-format=json"
format = "rustfmt --edition 2024 --emit stdout"
```

`check` runs from the config's directory; the command may use `{file}` to run
once per file. `format` reads the new content on stdin, writes the formatted
content on stdout, runs from the target's directory, and may use `{file}`.
Both are optional; for Java and Rust, without `format`, the built-in formatter
path is used. A missing command or tool is a usage error (exit 2). This
repository's own `.sema.toml` is the example above. Only Rust has a check
command here; use `--parse-only` for the other languages in this repository.

### refs

```sh
$ sema refs src/handle.rs::declarations --root src
src/apply.rs::direct_child:721 @25126-25138 guess
src/call.rs::run_callees:130 @4685-4697 guess
...
!refs: 1 exact, 12 guess
!labels (rust): exact only for same-file, unique, unshadowed types and top-level free functions; methods, fields, and cross-file sites are guess
!syntax-only: exact means one same-file, unqualified declaration with no shadowing or import; everything else is guess
```

`refs` lists the sites that use a declaration's name. It excludes the
declaration itself, imports, attributes, and binding sites. `--root` defaults
to `.`; only files of the target's language are scanned. A literal prefilter
parses only files that contain the name: there is no index.

`exact` is deliberately narrow. For Java and Rust the site is in the same file,
the target is a type or a top-level free Rust function, exactly one declaration
in the file has that name, no local binding or import shadows it, and the site
is not a member access, qualified path, attribute, or macro token. Everything
else is `guess`. Methods, constructors, fields, and constants are always
`guess`, because their receiver types are not resolved. The rule is per language
and every run states it in a `!labels (<lang>)` line: Java types can be exact,
while Java members and cross-file sites stay guess until a language server
resolves dispatch (see [decision
0006](docs/decisions/0006-java-exact-labels.md)). The summary counts both
labels; `!errors` and `!skipped` mark files whose references may be missing.

TypeScript and Tsx add a real module-resolution step. Each importing file
resolves against its own nearest `tsconfig.json`, cached by directory, so a
monorepo's projects cannot borrow each other's aliases. sema reads `baseUrl`
and `paths`, chooses exactly one `paths` entry (an exact key, otherwise the
longest prefix before `*`, then the longest key), and resolves relative and
alias specifiers to candidate files (`.ts`, `.tsx`, `.mts`, `.cts`, and
`index.*`). A child config that declares `paths` replaces the inherited map; a
child that omits it inherits the parent's. A chosen pattern whose targets do
not exist fails rather than falling back to a less specific pattern. `extends`
is followed only for relative or absolute file paths; package-based `extends`
is not resolved.

A row is `exact` only when one static import binds the spelled name, the import
resolves to the target file, the imported name is one of the target's exports,
including `default`, and no local binding shadows it. A qualified spelling such
as `Foo.Bar` stays `guess`: it names a property of `Foo`, not the imported
`Bar`. Renamed imports such as
`import { add as plus }` and consumers of `export { add as sum }` are followed.
The prefilter parses a file that contains `import` even when it does not spell
the declaration name, so those aliases are not dropped. These cases stay
`guess`: re-exports through an `index.ts` barrel, `export *`, dynamic
`import()`, namespace imports (`import * as`), same-file uses without an import,
non-tsconfig aliases, and specifiers that need `package.json` or `node_modules`
resolution. A missing or unparsable tsconfig applies only to importers under
it, without an error.

Shadowing follows TypeScript scope: `let`, `const`, and block-local items cover
their block; `var` and parameters cover their function, including a `var` in a
`for-of` or `for-in` head; all are visible through the whole scope, including
before the declaration. A single untyped arrow parameter (`add => add + 1`) is a
binding and is not printed as a row. `infer` names, mapped-type keys, and
index-signature keys are bindings with a deliberately over-wide scope. A
lowercase JSX tag is an intrinsic element, not a reference.

For JavaScript and Go, every reference is `guess`; the `!labels` line says so.
Every language's `!syntax-only` line states the rule that language applied.
TypeScript and Tsx are separate grammars, so a `.ts` target does not see `.tsx`
uses, and vice versa. Cross-language references are not scanned.

### callers / callees

```sh
$ sema callers src/handle.rs::declarations --root src --depth 2
src/apply.rs::direct_child:756 @26645-26657 guess on handle
src/apply.rs::missing_target:783 @27663-27675 guess on handle
...
src/handle.rs::resolve_all:67 @2063-2075 exact
  src/apply.rs::run:147 @4882-4891 guess on handle
!callers: 7 exact, 41 guess; receivers: Failure 17, handle 11, - 8, refs 3, ...
!syntax-only: call edges are approximate; overloads, trait or interface dispatch, function pointers, inheritance, and macros can break them
```

`callers` lists call sites of the target, indented two spaces per hop beyond
the first. Every row carries the receiver spelled at the call site
(`... guess on handle`); a call with no spelled receiver has no suffix. `callees`
lists calls inside the target:

```sh
$ sema callees src/handle.rs::resolve_all --root src
src/handle.rs::resolve_all:67 @2063-2075 exact -> src/handle.rs::declarations:46
src/handle.rs::resolve_all:68 @2090-2099 guess -> into_iter
...
```

The call graph is receiver-blind: it matches the callee's name, so a target
named `of` answers for every `of(` call whatever its receiver (`List.of`,
`Map.of`, `Optional.of`, ...). The receiver suffix makes those rows separable,
`--receiver NAME` keeps only the rows whose receiver is spelled exactly as
`NAME` and reports how many rows it dropped, and without the filter the
summary groups rows by receiver (`; receivers: ...`, unqualified calls as
`-`) so a noisy answer is visible as such. A receiver-exact query belongs to
`find`: `sema find 'PostingPlan.of($$$A)' --lang java` matches the receiver
structurally and answers "who calls exactly this method" today.

`--depth` defaults to 1. `callees` resolves a callee only inside the target's
file; a cross-file callee is a bare `guess` name, never an invented handle.
Every call graph says it is syntax-only: overloads, trait or interface
dispatch, function pointers, inheritance, and macros can break an edge.

Call graphs are available for Java and Rust. TypeScript, Tsx, JavaScript, and
Go exit 2 with `missing capability: calls` and point at `refs`.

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
| 4 | edited text does not parse; nothing was written |
| 5 | stale hash, or a target that changed or cannot be resolved |
| 6 | cannot write the result |
| 7 | verification found errors; the transaction was rolled back |

`find` returns 0 when it finds nothing, and it never returns 3: it still prints
the shapes it found and marks a degraded scan with `!errors`, `!skipped` or
`!files` (see above). `check` returns 0 whenever it ran; error diagnostics are
rows, not an exit code. A missing `--rev` revision exits 2 and names it; a path
absent at that revision exits 1.

## Measured cost

Two real files, full text versus `outline`. Token counts are estimated as
`chars / 4`.

| File | Full | Outline | Ratio |
|---|---|---|---|
| `clap_builder/src/builder/command.rs` (5296 lines) | ~45.2k tok | ~4.3k tok | 10x |
| `tree-sitter/binding_rust/lib.rs` (4153 lines) | ~37.5k tok | ~5.6k tok | 6x |

The same holds at project level. `sema tree src --depth 2` on this repo's own
`src/` costs ~5.3k tokens against ~44.7k for the fifteen source files.

`find` was measured the same way: one query over a whole corpus, counting only
what reaches stdout. The corpus is clap_builder's `src/` (57 files, 944,351
bytes, ~236k tokens).

| Query | Matches | Output | Output vs corpus |
|---|---|---|---|
| `self.$M($$$A)` | 502 | 94,937 B (~23.7k tok) | 10x smaller |
| `Path::new($A)` | 2 | 358 B (~90 tok) | 0.04% of corpus |

A broad query saves much less: `fn $F($$$A) -> $$$R { $$$B }` on this repo's
`src/` prints 22 bodies, 12,220 bytes against 44,555 bytes of source (3.6x).
The scan parses every file even when nothing matches, so the saving is in
output, not runtime: 0.08-0.12 s for the 57-file corpus.

`apply` carries a target, a hash, and the replacement body instead of the whole
file. On clap_builder's `command.rs` (180,725 bytes, ~45.2k tokens), replacing
`Command.arg` with the body `show` printed costs 213 bytes of `show` output plus
282 bytes of transaction: 495 bytes (~124 tokens), 365x smaller than rewriting
the file. For the 566-byte `fixtures/Foo.java` the same edit costs 412 bytes
against 566, so small files see no saving. Applying to the 180 KB file takes
36-39 ms without formatting and 116-118 ms with `rustfmt`; the fixture takes
1 ms and 12 ms.

`check` replaces compiler prose with rows. For a type error, `cargo check`
prints 416 bytes including the source snippet and box drawing; sema prints one
45-byte row, 9x smaller. `check src` on this repository takes 0.47 s warm with
cargo JSON and 0.02 s with `--parse-only`. `apply --verify` adds the check's
cost: about 2 ms for a shell check and about 0.45 s when the check is
`cargo check`.

`refs` uses a per-run name prefilter, not an index. On this repository's `src/`
(15 files, 178,789 bytes), `refs` for `handle::declarations` parses 8 files and
takes 35 ms. On clap_builder's `src/` (57 files, 944,351 bytes), `refs` for
`Command.arg` parses 22 files and takes 0.20 s for 633 rows (97,644 bytes). A
stored index is not justified at that size.

Across all 447 declarations in `src/`, running `refs` for each gives 346 exact
and 7,407 guess: 4.5% exact overall. Restricted to the 1,159 references of
exact-eligible targets (types and top-level free functions), 346 are exact
(29.9%): 40.2% for free functions and 20.3% for types. Methods, fields, and
cross-file sites are guess by rule, which dominates the overall figure.
`callers --depth 2` on `handle::declarations` takes 0.27 s for 45 rows;
`callees` on `handle::resolve_all` takes 3 ms.

### Build and binary size

The six-language registry and its four extra grammars were measured with one
clean `cargo build --release` on each side, after `cargo clean`, on the same
host:

| | Before #16 | After #16 |
|---|---|---|
| Clean release build | 38.691 s | 31.450 s |
| `target/release/sema` | 7,785,648 B | 11,337,744 B |

The binary grew by 3,552,096 bytes (+45.6%) for the four grammars. Build time is
a single sample and varies with machine load; it did not regress in this run.
The after build used cached crates (`--offline`); the compile work is the same.

## Design rules

- **Text is the source of truth.** The tree supplies addresses and ranges; it
  never becomes the storage format. Git, formatters, and human review keep
  working.
- **Names, not line numbers.** A handle survives edits that shift lines.
- **Never guess.** Ambiguous or missing means an error with candidates.
- **Degrade locally.** A file with syntax errors still yields a partial
  outline; only genuinely structural queries fail, and they say why.
- **No silent truncation.** Nothing is cut without a marker the caller can see.
- **Labels carry confidence.** A reference is `exact` only under the narrow
  same-file rule; everything unresolved is `guess`.

## Roadmap

| Step | Deliverable |
|---|---|
| M0 (done) | `langs`, `outline`, `show`, handles, exit codes |
| M0.5 (done) | `tree`: project skeleton, parallel parse, gitignore |
| M1 (done) | `find` structural patterns, built on `ast_grep_core` |
| M2 (done) | `apply`: atomic ops over byte ranges, hash-pinned, parse-validated, reformatted |
| M3 (done) | `check`: structured diagnostics; `apply --verify` rolls back on errors |
| M4 (done) | `refs` with `exact` / `guess` labels, then `callers` and `callees` |
| Languages (done) | registry + TypeScript, Tsx, JavaScript, Go |
| M5 | agent loop: budgets, structural compaction, replayable traces |
| M6 | benchmark against `str_replace` and `apply_patch` |

## Contributing

Issues and pull requests are welcome. Run `just lint` and `just test` before
opening a pull request; CI runs the same commands.

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT license](LICENSE-MIT)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this project by you, as defined in the Apache-2.0 license,
shall be dual licensed as above, without any additional terms or conditions.
