# 0004 — Diagnostic attribution and rollback safety

Date: 2026-11-17. As of `codec@2d7d439`.
Extends [0003](0003-verification-loop.md) with the edge cases found in review.

## Context

The first M3 implementation assumed a checker's relative paths resolve against
`.codec.toml`'s directory and that the caller's directory is a valid fallback.
Both assumptions are false in real projects: cargo in a workspace reports paths
relative to the workspace root, and a file outside any project must not borrow
the caller's configuration. Review also found that a large formatted file could
deadlock a streaming formatter and that rollback could overwrite a concurrent
edit.

## Decisions

### Diagnostic paths

A relative diagnostic path is attributed by trying, in order:

1. the absolute path as given;
2. the config directory;
3. the process working directory;
4. a **unique** suffix match among the requested files.

If the suffix is ambiguous, the row is filtered and counted in `!filtered`.
This maps a cargo workspace's `member/src/main.rs` to the requested
`member/src/main.rs` without guessing when two files share a suffix.

### Configuration discovery

Configuration is found only from the requested paths, never from the caller's
current directory. A file outside any project exits 2 even when the shell sits
inside a configured project. This prevents `apply --verify` from running one
project's check against another project's file and calling it verified.

### Checker exit status

A non-zero exit is a tool failure unless at least one parsed row is an `error`.
Cargo's exit 101 with compiler errors is normal; a checker that prints only a
warning and fails is not a clean run.

### Spanless diagnostics

A cargo `compiler-message` without spans is reported as `-:0-0 severity code
message`. Linker and driver failures therefore appear in the report and count
as errors for `apply --verify`. `-` is a placeholder location, not a file.

### Rollback safety

Before restoring a file, rollback re-reads it and compares it with the content
this transaction wrote. If the file changed since the write, rollback refuses
to overwrite it, reports `changed during rollback; not restored`, and exits 6.
The transaction can therefore leave a file modified when another process is
also writing it; silently discarding that work would be worse.

### Formatter pipes

Configured and built-in formatters are fed on stdin by a separate thread while
the main thread drains stdout. Writing all input first deadlocks once both
pipes fill on a file larger than the pipe buffer.

### Verify summary

`!verified: N diagnostic(s), 0 error(s)` appends `; F filtered` when rows were
filtered. A verification with filtered rows still reports them, so "verified"
never implies the checker saw only this transaction.

## Measurements

On 2026-11-17, as of `codec@2d7d439`: 123 integration tests. A configured
`format = "cat"` completes on a 1 MB file (the prior code deadlocked). A cargo
workspace member's `E0308` is attributed instead of filtered.

## Consequences

- Diagnostic attribution depends on at least one requested file sharing a
  suffix with the reported path; otherwise the row is filtered and counted.
- Rollback is best-effort under concurrency by design: it will not destroy a
  concurrent writer's change, and it exits 6 to say the transaction may be
  partially applied.
