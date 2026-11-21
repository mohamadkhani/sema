//! Applying a transaction of structural edits.
//!
//! Every edit is a byte range over the file as it was read, so line numbers
//! never enter the transaction. The new content is built and checked entirely
//! in memory: re-parse, format, re-parse again, and only then replace files
//! through a temporary file and a rename. A failure before the first rename
//! leaves every file untouched.
//!
//! Plans are keyed by the canonical path, so two spellings of one file merge
//! into one plan and a symlink is written through, not replaced. Inserted text
//! uses the file's own line ending. A body whose string or char literals cross
//! a line keeps the literal's own lines verbatim, because re-indenting them
//! would insert spaces into the literal value: the lines after the one holding
//! the opening delimiter, through the one holding the closing delimiter, are
//! copied through unchanged. Every other line, including the declaration's
//! first line, is re-indented to the target, so `show` output re-applies with
//! an empty diff.
//!
//! Formatting uses the command `format` from the nearest `.codec.toml` when
//! one is configured for the file's language; otherwise the built-in
//! `rustfmt` / `clang-format` path runs. A configured formatter reads the new
//! file content on stdin and writes the formatted content on stdout. It runs
//! through `sh -c` in the target file's directory, and `{file}` in the command
//! is replaced by the shell-quoted path to the target.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer};
use tree_sitter::Node;

use crate::check;
use crate::config;
use crate::fail::{CONFLICT, Failure, INVALID, IO, PARSE, Result, VERIFY};
use crate::handle;
use crate::lang::{Capability, Lang, Role};
use crate::source::{self, Source};
use crate::tree::Entry;

/// One level of nesting for the four-space styles.
const CHILD_INDENT: &str = "    ";

/// The nesting step a language's own code uses. TypeScript and JavaScript are
/// conventionally two spaces, and a formatter-free insert should match the
/// surrounding file.
fn child_indent(lang: Lang) -> &'static str {
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => "  ",
        _ => CHILD_INDENT,
    }
}

/// Java formatting style. The body is emitted as one line so the value can be
/// passed to `clang-format -style=` without shell quoting.
const JAVA_STYLE: &str = "{BasedOnStyle: LLVM, IndentWidth: 4, ColumnLimit: 100, \
ContinuationIndentWidth: 8, AllowShortFunctionsOnASingleLine: None, \
AllowShortBlocksOnASingleLine: Never, AllowShortIfStatementsOnASingleLine: Never, \
AllowShortLoopsOnASingleLine: false}";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    ops: Vec<Op>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Op {
    op: OpKind,
    target: String,
    /// Accepts a quoted hash, the `#hash` copied from a `show` header, or an
    /// unquoted all-digit hash (YAML reads that as a number).
    #[serde(deserialize_with = "deserialize_hash")]
    hash: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    before: Option<String>,
}

fn deserialize_hash<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_yaml_ng::Value::deserialize(deserializer)?;
    let text = match value {
        serde_yaml_ng::Value::String(text) => text,
        serde_yaml_ng::Value::Number(number) => number.to_string(),
        other => {
            return Err(serde::de::Error::custom(format!(
                "hash must be 8 hex characters, got {other:?}"
            )));
        }
    };
    Ok(text.strip_prefix('#').unwrap_or(&text).to_string())
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OpKind {
    Replace,
    InsertBefore,
    InsertAfter,
    AppendChild,
    InsertChild,
    Delete,
}

impl OpKind {
    fn takes_body(self) -> bool {
        self != OpKind::Delete
    }
}

struct FilePlan {
    /// The spelling from the first op that named this file, used in output and
    /// error messages. Reads and writes use the canonical plan key instead.
    display: PathBuf,
    source: Source,
    edits: Vec<Edit>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Range,
    Insert,
}

struct Edit {
    start: usize,
    end: usize,
    text: String,
    kind: EditKind,
    /// 1-based position in the envelope, for error messages.
    op: usize,
}

pub fn run(
    path: &Path,
    dry_run: bool,
    no_fmt: bool,
    verify: bool,
    revision: Option<&str>,
) -> Result<()> {
    if let Some(revision) = revision {
        return Err(Failure::usage(format!(
            "apply does not support --rev {revision}: it edits the working tree only"
        )));
    }
    if verify && dry_run {
        return Err(Failure::usage(
            "--dry-run and --verify cannot be combined; verification needs a written file",
        ));
    }

    let yaml = if path == Path::new("-") {
        let mut buffer = String::new();
        std::io::stdin()
            .read_to_string(&mut buffer)
            .map_err(|e| Failure::usage(format!("cannot read the transaction from stdin: {e}")))?;
        buffer
    } else {
        fs::read_to_string(path)
            .map_err(|e| Failure::not_found(format!("cannot read {}: {e}", path.display())))?
    };

    let envelope: Envelope = serde_yaml_ng::from_str(&yaml)
        .map_err(|e| Failure::usage(format!("invalid transaction YAML: {e}")))?;
    validate(&envelope.ops)?;

    let plans = plan(&envelope.ops)?;

    // A verification that cannot run must fail before any file is touched.
    if verify {
        let files: Vec<PathBuf> = plans.keys().cloned().collect();
        check::require_configured(&files)?;
    }

    // Re-parse every file before formatting, so a structural mistake is
    // reported before any formatter touches it.
    let mut contents: BTreeMap<PathBuf, String> = BTreeMap::new();
    for (path, plan) in &plans {
        check_overlaps(&plan.display, &plan.edits)?;
        let content = apply_edits(&plan.source.text, &plan.edits);
        verify_parse(path, &plan.display, &content)?;
        contents.insert(path.clone(), content);
    }

    if !no_fmt {
        for (path, content) in contents.iter_mut() {
            let plan = &plans[path];
            let lang = Lang::from_path(path).ok_or_else(|| {
                Failure::usage(format!("unsupported file type: {}", plan.display.display()))
            })?;
            let formatted = match configured_formatter(path, lang)? {
                Some((command, config_path)) => {
                    format_configured(path, content, &command, &config_path)?
                }
                None => match lang {
                    Lang::Rust => format_rust(path, content)?,
                    Lang::Java => format_java(path, content)?,
                    Lang::TypeScript | Lang::Tsx => format_typescript(path, content)?,
                    _ => return Err(lang.unsupported(Capability::Apply, "apply")),
                },
            };
            let before = Source::parse(path, content.clone())?;
            let after = Source::parse(path, formatted.clone())?;
            if string_literals(&before) != string_literals(&after) {
                return Err(Failure::new(
                    INVALID,
                    format!(
                        "the formatter changed a string literal in {}\nretry with --no-fmt\nnothing was written",
                        plan.display.display()
                    ),
                ));
            }
            verify_parse(path, &plan.display, &formatted)?;
            *content = formatted;
        }
    }

    // A file that changed after planning would silently lose the change.
    for (path, plan) in &plans {
        let current = fs::read_to_string(path).map_err(|err| {
            Failure::not_found(format!(
                "cannot re-read {}: {err}\nnothing was written",
                plan.display.display()
            ))
        })?;
        if current != plan.source.text {
            return Err(Failure::new(
                CONFLICT,
                format!(
                    "{} changed while the transaction was being built\nnothing was written",
                    plan.display.display()
                ),
            ));
        }
    }

    if dry_run {
        let mut out = String::new();
        for (path, content) in &contents {
            let plan = &plans[path];
            out.push_str(&render_diff(&plan.display, &plan.source.text, content));
        }
        out.push_str(&format!(
            "!dry-run: {} op(s), {} file(s); nothing written\n",
            envelope.ops.len(),
            contents.len()
        ));
        print!("{out}");
        return Ok(());
    }

    let mut written: Vec<Written> = Vec::new();
    for (path, content) in &contents {
        let plan = &plans[path];
        if let Err(err) = write_atomic(path, content) {
            let failures = restore(&written, &plans);
            let mut msg = format!("cannot write {}: {err}\n", plan.display.display());
            if failures.is_empty() {
                msg.push_str(&format!(
                    "restored {} file(s); no file was left modified",
                    written.len()
                ));
            } else {
                msg.push_str(&format!(
                    "rollback failed for {}; these files may be modified",
                    failures.join(", ")
                ));
            }
            return Err(Failure::new(IO, msg));
        }
        written.push(Written {
            path: path.clone(),
            original: plan.source.text.clone(),
            content: content.clone(),
        });
    }

    if !verify {
        let mut out = String::new();
        for (path, content) in &contents {
            let plan = &plans[path];
            out.push_str(&format!(
                "applied {} @{}\n",
                plan.display.display(),
                source::short_hash(content.as_bytes())
            ));
        }
        print!("{out}");
        return Ok(());
    }

    verify_written(&contents, &plans, &written)
}

/// A file this transaction wrote, with both the bytes it wrote and the bytes
/// that were there before.
struct Written {
    path: PathBuf,
    original: String,
    content: String,
}

/// Put every written file back from the bytes planned at the start. Returns one
/// description per file that could not be restored.
///
/// A file whose current bytes are not what this transaction wrote was changed
/// by someone else in the meantime (a checker can do it too). Overwriting that
/// change would lose work, so the file is reported instead.
fn restore(written: &[Written], plans: &BTreeMap<PathBuf, FilePlan>) -> Vec<String> {
    let mut failures = Vec::new();
    for entry in written.iter().rev() {
        let display = plans.get(&entry.path).map_or_else(
            || entry.path.display().to_string(),
            |plan| plan.display.display().to_string(),
        );
        match fs::read_to_string(&entry.path) {
            Ok(current) if current == entry.content => {
                if let Err(err) = write_atomic(&entry.path, &entry.original) {
                    failures.push(format!("{display} ({err})"));
                }
            }
            Ok(_) => failures.push(format!("{display}: changed during rollback; not restored")),
            Err(err) => failures.push(format!("{display} (cannot re-read during rollback: {err})")),
        }
    }
    failures
}

/// Run the configured check over the files just written. A clean report keeps
/// the edits; an error rolls every file back to its planned original.
fn verify_written(
    contents: &BTreeMap<PathBuf, String>,
    plans: &BTreeMap<PathBuf, FilePlan>,
    written: &[Written],
) -> Result<()> {
    let files: Vec<PathBuf> = contents.keys().cloned().collect();
    let report = match check::collect(&files, false) {
        Ok(report) => report,
        Err(err) => {
            // The check could not produce diagnostics: the transaction is not
            // verified, so it must not stand.
            let failures = restore(written, plans);
            let mut msg = err.msg;
            if failures.is_empty() {
                msg.push_str(&format!("\nrolled back {} file(s)", written.len()));
            } else {
                msg.push_str(&format!(
                    "\nrollback failed for {}; these files may be modified",
                    failures.join(", ")
                ));
            }
            let code = if failures.is_empty() { err.code } else { IO };
            return Err(Failure::new(code, msg));
        }
    };

    let errors = report
        .rows
        .iter()
        .filter(|row| row.severity.is_error())
        .count();
    let mut out = String::new();
    for (path, content) in contents {
        let plan = &plans[path];
        out.push_str(&render_diff(&plan.display, &plan.source.text, content));
    }
    out.push_str(&report.render());
    if report
        .rows
        .iter()
        .filter(|row| row.severity.is_error())
        .any(|row| looks_like_resolution_error(&row.message))
    {
        out.push_str(
            "!hint: some errors look like unresolved imports or a missing classpath, not bad syntax; if check needs the project's dependencies or -cp, edit check in .codec.toml\n",
        );
    }

    if errors > 0 {
        let failures = restore(written, plans);
        if failures.is_empty() {
            out.push_str(&format!(
                "!verify-failed: {errors} error(s); rolled back {} file(s)\n",
                written.len()
            ));
            print!("{out}");
            // The report above is the explanation; no extra stderr line.
            return Err(Failure::new(VERIFY, ""));
        }
        print!("{out}");
        return Err(Failure::new(
            IO,
            format!(
                "rollback failed for {}; these files may be modified",
                failures.join(", ")
            ),
        ));
    }

    for (path, content) in contents {
        let plan = &plans[path];
        out.push_str(&format!(
            "applied {} @{}\n",
            plan.display.display(),
            source::short_hash(content.as_bytes())
        ));
    }
    out.push_str(&format!(
        "!verified: {} diagnostic(s), 0 error(s)",
        report.rows.len()
    ));
    if report.filtered > 0 {
        out.push_str(&format!("; {} filtered", report.filtered));
    }
    out.push('\n');
    print!("{out}");
    Ok(())
}

/// Messages that report a name the tool could not resolve rather than
/// malformed code. They usually mean the `check` command runs without the
/// project's classpath or dependencies, so the edited code is blamed for an
/// environment problem.
fn looks_like_resolution_error(message: &str) -> bool {
    const PATTERNS: [&str; 7] = [
        "cannot find symbol",
        "cannot find module",
        "cannot find name",
        "cannot find package",
        "unresolved import",
        "failed to resolve",
        "can't find crate",
    ];
    let message = message.to_lowercase();
    PATTERNS.iter().any(|pattern| message.contains(pattern))
        || (message.contains("package ") && message.contains(" does not exist"))
}

fn validate(ops: &[Op]) -> Result<()> {
    if ops.is_empty() {
        return Err(Failure::usage(
            "transaction has no ops; ops must list at least one edit",
        ));
    }
    for (index, op) in ops.iter().enumerate() {
        let n = index + 1;
        if op.target.trim().is_empty() {
            return Err(Failure::usage(format!("op {n}: target is empty")));
        }
        if op.hash.len() != 8 || !op.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Failure::usage(format!(
                "op {n}: hash must be 8 hex characters, got {:?}",
                op.hash
            )));
        }
        match (&op.body, op.op) {
            (Some(_), OpKind::Delete) => {
                return Err(Failure::usage(format!("op {n}: delete takes no body")));
            }
            (None, kind) if kind.takes_body() => {
                return Err(Failure::usage(format!(
                    "op {n}: {} requires a body",
                    kind_name(kind)
                )));
            }
            (Some(body), _) if body.trim().is_empty() => {
                return Err(Failure::usage(format!("op {n}: body is empty")));
            }
            _ => {}
        }
        match (&op.before, op.op) {
            (None, OpKind::InsertChild) => {
                return Err(Failure::usage(
                    "op {n}: insert_child requires before naming a direct child",
                ));
            }
            (Some(before), OpKind::InsertChild) if before.trim().is_empty() => {
                return Err(Failure::usage(format!("op {n}: before is empty")));
            }
            (Some(_), kind) if kind != OpKind::InsertChild => {
                return Err(Failure::usage(format!(
                    "op {n}: before is only valid for insert_child, not {}",
                    kind_name(kind)
                )));
            }
            _ => {}
        }
    }
    Ok(())
}

fn kind_name(kind: OpKind) -> &'static str {
    match kind {
        OpKind::Replace => "replace",
        OpKind::InsertBefore => "insert_before",
        OpKind::InsertAfter => "insert_after",
        OpKind::AppendChild => "append_child",
        OpKind::InsertChild => "insert_child",
        OpKind::Delete => "delete",
    }
}

fn plan(ops: &[Op]) -> Result<BTreeMap<PathBuf, FilePlan>> {
    let mut plans: BTreeMap<PathBuf, FilePlan> = BTreeMap::new();
    for (index, op) in ops.iter().enumerate() {
        let n = index + 1;
        let (raw, symbol) =
            handle::split_target(&op.target, None).map_err(|failure| with_op(n, failure))?;

        // Two spellings of one file must share one plan, or one edit is lost.
        // The canonical path is also what gets read and written, so a symlink
        // is written through instead of replaced.
        let path = fs::canonicalize(&raw).map_err(|err| {
            Failure::not_found(format!(
                "op {n}: cannot resolve {}: {err}\nnothing was written",
                raw.display()
            ))
        })?;

        if !plans.contains_key(&path) {
            let source = Source::load(&path)?;
            if !source.lang.supports(Capability::Apply) {
                return Err(source.lang.unsupported(Capability::Apply, "apply"));
            }
            let errors = source.error_count();
            if errors > 0 {
                return Err(Failure::new(
                    PARSE,
                    format!(
                        "{} has {errors} syntax error(s); a structural edit on a broken tree is not reliable\nnothing was written",
                        raw.display()
                    ),
                ));
            }
            plans.insert(
                path.clone(),
                FilePlan {
                    display: raw,
                    source,
                    edits: Vec::new(),
                },
            );
        }

        let plan = plans.get_mut(&path).expect("plan was just inserted");
        let edit = build_edit(&plan.source, &plan.display, &symbol, op, n)?;
        plan.edits.push(edit);
    }
    Ok(plans)
}

fn with_op(n: usize, mut failure: Failure) -> Failure {
    failure.msg = format!("op {n}: {}", failure.msg);
    failure
}

fn build_edit(src: &Source, path: &Path, symbol: &str, op: &Op, n: usize) -> Result<Edit> {
    let text = &src.text;
    let (query, line_hint) = handle::split_line_hint(symbol);
    let mut matches = handle::resolve_all(src, query, line_hint);

    if matches.is_empty() {
        return Err(missing_target(src, query, &op.hash));
    }
    if matches.len() > 1 {
        matches.sort_by_key(|(entry, _)| entry.start_byte);
        return Err(ambiguous(path, query, &matches));
    }

    let (entry, node) = &matches[0];
    let current = handle::symbol_hash(src, entry);
    let expected = op.hash.to_ascii_lowercase();
    if current != expected {
        return Err(Failure::new(
            CONFLICT,
            format!(
                "stale hash for {}::{}\nexpected {expected}\ncurrent  {current}\nnothing was written",
                path.display(),
                entry.sym
            ),
        ));
    }

    if matches!(op.op, OpKind::AppendChild | OpKind::InsertChild) {
        match src.lang.classify(node.kind()) {
            Some(decl) if decl.role == Role::Container => {}
            Some(decl) => {
                return Err(Failure::usage(format!(
                    "op {n}: {} is a {}, not a container",
                    entry.sym, decl.label
                )));
            }
            None => {
                return Err(Failure::usage(format!(
                    "op {n}: {} is not a container",
                    entry.sym
                )));
            }
        }
    }

    if matches!(
        op.op,
        OpKind::Replace | OpKind::Delete | OpKind::InsertBefore | OpKind::InsertAfter
    ) && (entry.anchor_start_byte != entry.start_byte || entry.anchor_end_byte != entry.end_byte)
    {
        return Err(Failure::usage(format!(
            "op {n}: {} shares its line with another declarator; edit the declaration as a whole",
            entry.sym
        )));
    }

    let body = op.body.as_deref().unwrap_or_default();
    let newline = line_ending(text);
    let lang = src.lang;

    let edit = match op.op {
        OpKind::Replace => Edit {
            start: declaration_start(text, entry),
            end: entry.end_byte,
            text: insert_body(body, line_indent(text, entry.start_byte), lang, newline),
            kind: EditKind::Range,
            op: n,
        },
        OpKind::Delete => {
            let (start, end) = deletion_range(text, entry);
            Edit {
                start,
                end,
                text: String::new(),
                kind: EditKind::Range,
                op: n,
            }
        }
        OpKind::InsertBefore => {
            let point = line_start(text, entry.start_byte);
            let inserted = insert_body(body, line_indent(text, entry.start_byte), lang, newline);
            Edit {
                start: point,
                end: point,
                text: format!("{inserted}{newline}"),
                kind: EditKind::Insert,
                op: n,
            }
        }
        OpKind::InsertAfter => {
            let inserted = insert_body(body, line_indent(text, entry.start_byte), lang, newline);
            let (point, leading_break) = match text[entry.end_byte..].find('\n') {
                Some(offset) => (entry.end_byte + offset + 1, false),
                // The target's last line has no terminator: start a new line
                // instead of gluing the body to the closing brace.
                None => (text.len(), !text.ends_with('\n')),
            };
            let inserted_text = if leading_break {
                format!("{newline}{inserted}{newline}")
            } else {
                format!("{inserted}{newline}")
            };
            Edit {
                start: point,
                end: point,
                text: inserted_text,
                kind: EditKind::Insert,
                op: n,
            }
        }
        OpKind::AppendChild => append_child(text, entry, node, body, n, lang, newline)?,
        OpKind::InsertChild => {
            let before = op.before.as_deref().unwrap_or_default();
            let sibling = direct_child(src, entry, before, n)?;
            let point = line_start(text, sibling.start_byte);
            let inserted = insert_body(body, line_indent(text, sibling.start_byte), lang, newline);
            Edit {
                start: point,
                end: point,
                text: format!("{inserted}{newline}"),
                kind: EditKind::Insert,
                op: n,
            }
        }
    };
    Ok(edit)
}

fn append_child(
    text: &str,
    entry: &Entry,
    node: &Node,
    body: &str,
    n: usize,
    lang: Lang,
    newline: &str,
) -> Result<Edit> {
    let Some(body_node) = node.child_by_field_name("body") else {
        return Err(Failure::usage(format!(
            "op {n}: {} has no body to append to",
            entry.sym
        )));
    };
    let close = body_node.end_byte().saturating_sub(1);
    let open = body_node.start_byte();
    if text.as_bytes().get(open) != Some(&b'{') || text.as_bytes().get(close) != Some(&b'}') {
        return Err(Failure::usage(format!(
            "op {n}: {} does not have a braced body",
            entry.sym
        )));
    }

    let container_indent = line_indent(text, entry.start_byte);
    let child_indent = format!("{container_indent}{}", child_indent(lang));
    let body = insert_body(body, &child_indent, lang, newline);

    // When the closing brace starts its own line, the text before it is only
    // indentation. Inserting at that line start lets the existing indentation
    // keep its role as the brace's indent.
    let brace_line_start = line_start(text, close);
    let brace_own_line = text[brace_line_start..close]
        .chars()
        .all(char::is_whitespace);
    let (point, inserted) = if brace_own_line {
        (brace_line_start, format!("{body}{newline}"))
    } else {
        (close, format!("{newline}{body}{newline}{container_indent}"))
    };

    Ok(Edit {
        start: point,
        end: point,
        text: inserted,
        kind: EditKind::Insert,
        op: n,
    })
}

/// The declaration's first line start when only whitespace precedes the node,
/// so replacing the declaration also replaces its indentation.
fn declaration_start(text: &str, entry: &Entry) -> usize {
    let line = line_start(text, entry.start_byte);
    if text[line..entry.start_byte].trim().is_empty() {
        line
    } else {
        entry.start_byte
    }
}

/// Delete the declaration's own lines: the line start when only whitespace
/// precedes it, and the trailing line break when only whitespace follows it.
fn deletion_range(text: &str, entry: &Entry) -> (usize, usize) {
    let start = declaration_start(text, entry);

    let line_end = text[entry.end_byte..]
        .find('\n')
        .map_or(text.len(), |offset| entry.end_byte + offset);
    let end = if text[entry.end_byte..line_end].trim().is_empty() {
        if line_end < text.len() {
            line_end + 1
        } else {
            text.len()
        }
    } else {
        entry.end_byte
    };
    (start, end)
}

fn direct_child(src: &Source, container: &Entry, before: &str, n: usize) -> Result<Entry> {
    let (query, line_hint) = handle::split_line_hint(before);
    let matches: Vec<Entry> = handle::declarations(src)
        .into_iter()
        .map(|(entry, _)| entry)
        .filter(|entry| {
            entry.depth == container.depth + 1
                && container.start_byte <= entry.start_byte
                && entry.end_byte <= container.end_byte
                && handle::matches_symbol(&entry.sym, query)
                && line_hint.is_none_or(|line| entry.start_line <= line && line <= entry.end_line)
        })
        .collect();

    match matches.len() {
        0 => Err(Failure::not_found(format!(
            "op {n}: no direct child {before} in {}\nnothing was written",
            container.sym
        ))),
        1 => Ok(matches.into_iter().next().expect("one match")),
        _ => Err(Failure::not_found(format!(
            "op {n}: before {before} matches {} direct children\n{}\nnothing was written",
            matches.len(),
            candidate_lines(&matches)
        ))),
    }
}

fn missing_target(src: &Source, query: &str, hash: &str) -> Failure {
    let all = handle::declarations(src);
    let mut msg = format!(
        "target not found: {query}\nhash {} cannot be re-resolved\nnothing was written",
        hash.to_ascii_lowercase()
    );
    if !all.is_empty() {
        let mut paths: Vec<&str> = Vec::new();
        for (entry, _) in &all {
            if paths.last() != Some(&entry.sym.as_str()) {
                paths.push(&entry.sym);
            }
        }
        msg.push_str("\navailable:");
        for sym in paths.iter().take(12) {
            msg.push_str(&format!(" {sym}"));
        }
        if paths.len() > 12 {
            msg.push_str(&format!(" ... ({} more)", paths.len() - 12));
        }
        msg.push('\n');
    }
    Failure::new(CONFLICT, msg)
}

fn ambiguous(path: &Path, query: &str, matches: &[(Entry, Node)]) -> Failure {
    let entries: Vec<Entry> = matches.iter().map(|(entry, _)| entry.clone()).collect();
    let mut msg = format!(
        "ambiguous: {query} matches {} symbols\n{}",
        entries.len(),
        candidate_lines_with_path(path, &entries)
    );
    msg.push_str(&format!(
        "retry with a line hint, e.g. {}::{}:{}\n",
        path.display(),
        entries[0].sym,
        entries[0].start_line
    ));
    msg.push_str("nothing was written");
    Failure::not_found(msg)
}

fn candidate_lines(entries: &[Entry]) -> String {
    let mut out = String::new();
    for entry in entries.iter().take(10) {
        out.push_str(&format!(
            "  {}{:<6}  {}\n",
            entry.sym,
            entry.line_suffix(),
            entry.display
        ));
    }
    if entries.len() > 10 {
        out.push_str(&format!("  ... ({} more)\n", entries.len() - 10));
    }
    out
}

fn candidate_lines_with_path(path: &Path, entries: &[Entry]) -> String {
    let mut out = String::new();
    for entry in entries.iter().take(10) {
        out.push_str(&format!(
            "  {}::{}{:<6}  {}\n",
            path.display(),
            entry.sym,
            entry.line_suffix(),
            entry.display
        ));
    }
    if entries.len() > 10 {
        out.push_str(&format!("  ... ({} more)\n", entries.len() - 10));
    }
    out
}

fn check_overlaps(path: &Path, edits: &[Edit]) -> Result<()> {
    for (index, a) in edits.iter().enumerate() {
        for b in &edits[index + 1..] {
            let conflict = match (a.kind, b.kind) {
                (EditKind::Range, EditKind::Range) => a.start < b.end && b.start < a.end,
                (EditKind::Range, EditKind::Insert) => a.start < b.start && b.start < a.end,
                (EditKind::Insert, EditKind::Range) => b.start < a.start && a.start < b.end,
                (EditKind::Insert, EditKind::Insert) => a.start == b.start,
            };
            if conflict {
                return Err(Failure::usage(format!(
                    "ops {} and {} edit overlapping bytes in {}\nnothing was written",
                    a.op.min(b.op),
                    a.op.max(b.op),
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

fn apply_edits(text: &str, edits: &[Edit]) -> String {
    let mut order: Vec<&Edit> = edits.iter().collect();
    order.sort_by(|a, b| b.start.cmp(&a.start).then_with(|| b.end.cmp(&a.end)));

    let mut out = text.to_string();
    for edit in order {
        out.replace_range(edit.start..edit.end, &edit.text);
    }
    out
}

fn verify_parse(path: &Path, display: &Path, content: &str) -> Result<()> {
    let parsed = Source::parse(path, content.to_string())?;
    let errors = parsed.error_count();
    if errors > 0 {
        return Err(Failure::new(
            INVALID,
            format!(
                "re-parse failed for {}: {errors} syntax error(s) after apply\nnothing was written",
                display.display()
            ),
        ));
    }
    Ok(())
}

/// The configured format command for `path`, if the nearest `.codec.toml`
/// names one for that language.
fn configured_formatter(path: &Path, lang: Lang) -> Result<Option<(String, PathBuf)>> {
    let Some(located) = config::Config::find(path)? else {
        return Ok(None);
    };
    let Some(command) = located
        .config
        .command(lang, config::CommandKind::Format)
        .filter(|command| !command.trim().is_empty())
    else {
        return Ok(None);
    };
    Ok(Some((command.to_string(), located.path)))
}

/// Feed `content` to the child's stdin from a separate thread.
///
/// Writing everything before draining stdout deadlocks once both pipes fill: a
/// formatter with more than a pipe buffer of output stops reading while it
/// writes, and the writer blocks in turn. The caller drains stdout with
/// `wait_with_output` while this thread feeds stdin.
fn spawn_stdin_writer(child: &mut Child, content: &str) -> Option<JoinHandle<std::io::Result<()>>> {
    let mut stdin = child.stdin.take()?;
    let bytes = content.as_bytes().to_vec();
    Some(std::thread::spawn(move || stdin.write_all(&bytes)))
}

/// Wait for the stdin writer. A child that exits without reading all of its
/// input closes the pipe; that is not an error, because the child's status is
/// checked separately.
fn finish_stdin_writer(writer: Option<JoinHandle<std::io::Result<()>>>) -> std::io::Result<()> {
    let Some(writer) = writer else {
        return Ok(());
    };
    match writer.join() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) if err.kind() == ErrorKind::BrokenPipe => Ok(()),
        Ok(Err(err)) => Err(err),
        Err(_) => Err(std::io::Error::other("the stdin writer panicked")),
    }
}

/// Run a configured formatter: new content on stdin, formatted content on
/// stdout, in the target file's directory.
fn format_configured(
    path: &Path,
    content: &str,
    command: &str,
    config_path: &Path,
) -> Result<String> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let script = command.replace("{file}", &check::shell_word(path));
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(&script)
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            Failure::usage(format!(
                "cannot run the format command `{command}` for {}: {err}\ncheck the format command in {}",
                path.display(),
                config_path.display()
            ))
        })?;

    let writer = spawn_stdin_writer(&mut child, content);
    let output = child.wait_with_output().map_err(|err| {
        Failure::usage(format!(
            "cannot read the format command output for {}: {err}",
            path.display()
        ))
    })?;
    finish_stdin_writer(writer).map_err(|err| {
        Failure::usage(format!(
            "cannot send {} to the format command `{command}`: {err}",
            path.display()
        ))
    })?;

    if !output.status.success() {
        // The shell reports a missing or non-executable tool as 127 or 126.
        let problem = match output.status.code() {
            Some(126) => "is not executable".to_string(),
            Some(127) => "was not found".to_string(),
            _ => format!("exited with {}", output.status),
        };
        let mut message = format!(
            "format command `{command}` for {} {problem}\ncheck the format command in {}",
            path.display(),
            config_path.display()
        );
        if let Some(tail) = check::tail(&String::from_utf8_lossy(&output.stderr)) {
            message.push('\n');
            message.push_str(&tail);
        }
        return Err(Failure::usage(message));
    }

    String::from_utf8(output.stdout).map_err(|err| {
        Failure::usage(format!(
            "the format command `{command}` returned text that is not UTF-8 for {}: {err}\ncheck the format command in {}",
            path.display(),
            config_path.display()
        ))
    })
}

/// Format with the project's rustfmt. The temporary file lives beside the
/// target so rustfmt finds `rustfmt.toml` by directory search, and the edition
/// comes from the nearest `Cargo.toml`.
fn format_rust(path: &Path, content: &str) -> Result<String> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let edition = rust_edition(directory);
    let mut command = Command::new("rustfmt");
    command
        .arg("--edition")
        .arg(&edition)
        .arg("--emit")
        .arg("stdout")
        .current_dir(directory);
    if let Some(config) = find_upward(directory, &["rustfmt.toml", ".rustfmt.toml"]) {
        command.arg("--config-path").arg(config);
    }
    let mut child = match command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            return Err(Failure::usage(format!(
                "cannot run rustfmt for {}: {err}\nretry with --no-fmt",
                path.display()
            )));
        }
    };

    let writer = spawn_stdin_writer(&mut child, content);
    let output = child.wait_with_output().map_err(|err| {
        Failure::usage(format!(
            "cannot read the rustfmt output for {}: {err}",
            path.display()
        ))
    })?;
    finish_stdin_writer(writer).map_err(|err| {
        Failure::usage(format!("cannot send {} to rustfmt: {err}", path.display()))
    })?;
    if !output.status.success() {
        return Err(Failure::usage(format!(
            "rustfmt failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    String::from_utf8(output.stdout).map_err(|err| {
        Failure::usage(format!(
            "rustfmt returned text that is not UTF-8 for {}: {err}",
            path.display()
        ))
    })
}

/// The nearest ancestor directory containing one of `names`.
fn find_upward(start: &Path, names: &[&str]) -> Option<PathBuf> {
    let mut current = Some(start);
    while let Some(dir) = current {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        current = dir.parent();
    }
    None
}

/// The `[package] edition` of the nearest ancestor `Cargo.toml`.
fn rust_edition(directory: &Path) -> String {
    let mut current = Some(directory);
    while let Some(dir) = current {
        if let Ok(text) = fs::read_to_string(dir.join("Cargo.toml"))
            && let Some(edition) = package_edition(&text)
        {
            return edition;
        }
        current = dir.parent();
    }
    "2024".to_string()
}

fn package_edition(manifest: &str) -> Option<String> {
    let mut in_package = false;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_package = trimmed == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() == "edition" {
            let value = value.trim().trim_matches('"').trim_matches('\'');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn format_java(path: &Path, content: &str) -> Result<String> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let mut command = Command::new("clang-format");
    match find_clang_format_config(directory) {
        // A project style file wins, and clang-format resolves it relative to
        // the working directory set here.
        Some(_) => {
            let name = path
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
            command
                .arg(format!("-assume-filename={name}"))
                .arg("--style=file")
                .current_dir(directory);
        }
        None => {
            command
                .arg(format!("-assume-filename={}", path.display()))
                .arg(format!("-style={JAVA_STYLE}"));
        }
    }
    let mut child = match command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(Failure::usage(format!(
                "cannot run clang-format for {}: not found\ninstall clang-format or retry with --no-fmt",
                path.display()
            )));
        }
        Err(err) => {
            return Err(Failure::usage(format!(
                "cannot run clang-format for {}: {err}\nretry with --no-fmt",
                path.display()
            )));
        }
    };

    let writer = spawn_stdin_writer(&mut child, content);
    let output = child.wait_with_output().map_err(|err| {
        Failure::usage(format!(
            "cannot read the clang-format output for {}: {err}",
            path.display()
        ))
    })?;
    finish_stdin_writer(writer).map_err(|err| {
        Failure::usage(format!(
            "cannot send {} to clang-format: {err}",
            path.display()
        ))
    })?;
    if !output.status.success() {
        return Err(Failure::usage(format!(
            "clang-format failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    String::from_utf8(output.stdout).map_err(|err| {
        Failure::usage(format!(
            "clang-format returned text that is not UTF-8 for {}: {err}",
            path.display()
        ))
    })
}

/// Format with the project's prettier. The path is passed through so prettier
/// infers the parser and finds the nearest config, exactly as it would for the
/// real file; the content itself arrives on stdin.
fn format_typescript(path: &Path, content: &str) -> Result<String> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let mut child = match Command::new("prettier")
        .arg("--stdin-filepath")
        .arg(path)
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(Failure::usage(format!(
                "cannot run prettier for {}: not found\ninstall prettier or retry with --no-fmt",
                path.display()
            )));
        }
        Err(err) => {
            return Err(Failure::usage(format!(
                "cannot run prettier for {}: {err}\nretry with --no-fmt",
                path.display()
            )));
        }
    };

    let writer = spawn_stdin_writer(&mut child, content);
    let output = child.wait_with_output().map_err(|err| {
        Failure::usage(format!(
            "cannot read the prettier output for {}: {err}",
            path.display()
        ))
    })?;
    finish_stdin_writer(writer).map_err(|err| {
        Failure::usage(format!("cannot send {} to prettier: {err}", path.display()))
    })?;
    if !output.status.success() {
        return Err(Failure::usage(format!(
            "prettier failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    String::from_utf8(output.stdout).map_err(|err| {
        Failure::usage(format!(
            "prettier returned text that is not UTF-8 for {}: {err}",
            path.display()
        ))
    })
}

/// The directory holding a `.clang-format` or `_clang-format` for `start`, if
/// any. clang-format searches ancestors too, so the child runs from `start`.
fn find_clang_format_config(start: &Path) -> Option<PathBuf> {
    let mut current = Some(start);
    while let Some(dir) = current {
        for name in [".clang-format", "_clang-format"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(dir.to_path_buf());
            }
        }
        current = dir.parent();
    }
    None
}

/// String and char literal texts in source order. Formatting must not change
/// any of them; comparing the lists catches a formatter that reflows literals.
fn string_literals(src: &Source) -> Vec<String> {
    let mut out = Vec::new();
    collect_literals(src.tree.root_node(), src.bytes(), &mut out);
    out
}

fn collect_literals(node: Node, bytes: &[u8], out: &mut Vec<String>) {
    if matches!(
        node.kind(),
        "string_literal" | "raw_string_literal" | "char_literal" | "text_block" | "template_string"
    ) && let Ok(text) = node.utf8_text(bytes)
    {
        out.push(text.to_string());
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_literals(child, bytes, out);
    }
}

fn render_diff(path: &Path, old: &str, new: &str) -> String {
    let name = path.display().to_string();
    let diff = similar::TextDiff::from_lines(old, new);
    let mut out = format!("--- {name}\n+++ {name}\n");
    out.push_str(&diff.unified_diff().context_radius(3).to_string());
    out
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Bounded retries for the near-impossible case that a generated name is taken.
const TEMP_ATTEMPTS: usize = 32;

/// Create a new temporary file that did not exist before.
///
/// The name mixes the pid, a counter, and the clock, and `create_new` refuses
/// an existing path, so a planted symlink is never followed.
fn create_temp(
    directory: &Path,
    prefix: &str,
    extension: &str,
) -> std::io::Result<(PathBuf, File)> {
    for _ in 0..TEMP_ATTEMPTS {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let count = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            "{prefix}-{}-{count}-{nanos}.{extension}",
            std::process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "could not create a unique temporary file",
    ))
}

fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let permissions = fs::metadata(path)?.permissions();
    let (tmp, mut file) = create_temp(directory, ".codec", "tmp")?;

    let result = (|| {
        file.write_all(content.as_bytes())?;
        drop(file);
        fs::set_permissions(&tmp, permissions)?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Whitespace between the start of `byte`'s line and its first non-blank byte.
fn line_indent(text: &str, byte: usize) -> &str {
    let start = line_start(text, byte);
    let rest = &text[start..];
    let line = rest.split('\n').next().unwrap_or(rest);
    let end = line
        .find(|c: char| !c.is_whitespace())
        .unwrap_or(line.len());
    &line[..end]
}

fn line_start(text: &str, byte: usize) -> usize {
    text[..byte].rfind('\n').map_or(0, |index| index + 1)
}

/// The file's first line ending, so inserted text matches the file.
fn line_ending(text: &str) -> &'static str {
    match text.find('\n') {
        Some(index) if index > 0 && text.as_bytes()[index - 1] == b'\r' => "\r\n",
        _ => "\n",
    }
}

/// Prepare one op body for insertion at `indent`.
///
/// Every line is re-indented like `reindent`, except the lines a multi-line
/// literal owns: re-indenting those would change the literal's value. They are
/// copied through unchanged, and the formatter normalizes the code around them.
fn insert_body(body: &str, indent: &str, lang: Lang, newline: &str) -> String {
    let spans = multiline_literal_lines(body, lang);
    let text = if spans.is_empty() {
        reindent(body, indent)
    } else {
        reindent_around_literals(body, indent, &spans)
    };
    with_newline(&text, newline)
}

/// Re-indent `body` like `reindent`, but copy a multi-line literal's own lines
/// through unchanged.
///
/// `spans` are inclusive line ranges from `multiline_literal_lines`. The first
/// line of a span holds the opening delimiter; its leading whitespace is code,
/// so it is re-indented like any other line. The lines after it, through the
/// one holding the closing delimiter, are literal text and keep their bytes.
fn reindent_around_literals(body: &str, indent: &str, spans: &[(usize, usize)]) -> String {
    let body = strip_trailing_break(body);
    let lines: Vec<&str> = body.split('\n').collect();
    let mut verbatim = vec![false; lines.len()];
    for &(start, end) in spans {
        for flag in verbatim.iter_mut().take(end + 1).skip(start + 1) {
            *flag = true;
        }
    }

    let code: Vec<&str> = lines
        .iter()
        .enumerate()
        .filter(|(index, line)| !verbatim[*index] && !line.trim().is_empty())
        .map(|(_, line)| *line)
        .collect();
    let first_indent = code.first().map_or("", |line| leading_ws(line));
    let last_indent = code.last().map_or("", |line| leading_ws(line));
    // The `show`-copied shape from `reindent`: the first line lost its indent,
    // the last still carries it.
    let copied = first_indent.is_empty() && !last_indent.is_empty();
    let mut common: Option<&str> = if copied { Some(last_indent) } else { None };
    if !copied {
        for line in &code {
            let leading = leading_ws(line);
            common = Some(match common {
                Some(prefix) => common_prefix(prefix, leading),
                None => leading,
            });
        }
    }
    let common = common.unwrap_or("");

    let mut out = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if verbatim[index] {
            out.push_str(line);
        } else if !line.trim().is_empty() {
            out.push_str(indent);
            out.push_str(line.strip_prefix(common).unwrap_or(line));
        }
    }
    out
}

fn strip_trailing_break(body: &str) -> &str {
    let body = body.strip_suffix('\n').unwrap_or(body);
    body.strip_suffix('\r').unwrap_or(body)
}

/// Rewrite every newline in `text`, including existing `\r\n` pairs, as
/// `newline`. The body arrives from YAML with `\n` endings.
fn with_newline(text: &str, newline: &str) -> String {
    if newline == "\n" {
        return text.replace("\r\n", "\n");
    }
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            // The pair is rebuilt from the following `\n`.
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => out.push_str(newline),
            _ => out.push(ch),
        }
    }
    out
}

/// 0-based, inclusive line ranges covered by a string or char literal that
/// crosses a newline: from the line holding the opening delimiter to the line
/// holding the closing one.
///
/// The scan is deliberately conservative: it understands line and block
/// comments, escaped strings, Rust raw strings (`r"…"`, `r#"…"#`, `br#"…"#`),
/// and Java text blocks (`"""…"""`). Anything it cannot finish reading is
/// reported as a multi-line literal reaching the end of `body`, so the caller
/// takes the safe path.
fn multiline_literal_lines(body: &str, lang: Lang) -> Vec<(usize, usize)> {
    let bytes = body.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < bytes.len() && !(bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/')) {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b'"' if lang == Lang::Java && bytes[i..].starts_with(b"\"\"\"") => {
                let start = i + 3;
                let end = find_triple_quote(bytes, start);
                if body[start..end].contains('\n') {
                    spans.push((line_of(body, i), line_of(body, end)));
                }
                i = (end + 3).min(bytes.len());
            }
            b'"' => match scan_escaped_string(bytes, i) {
                Some((end, multiline)) => {
                    if multiline {
                        spans.push((line_of(body, i), line_of(body, end.saturating_sub(1))));
                    }
                    i = end;
                }
                None => {
                    spans.push((line_of(body, i), line_of(body, bytes.len())));
                    break;
                }
            },
            b'\'' => {
                // A char literal never crosses a line; when this is a Rust
                // lifetime, resume one byte later.
                i = scan_char_literal(bytes, i).unwrap_or(i + 1);
            }
            b'`' if matches!(lang, Lang::TypeScript | Lang::Tsx | Lang::JavaScript) => {
                match scan_template_string(bytes, i) {
                    Some((end, multiline)) => {
                        if multiline {
                            spans.push((line_of(body, i), line_of(body, end.saturating_sub(1))));
                        }
                        i = end;
                    }
                    None => {
                        spans.push((line_of(body, i), line_of(body, bytes.len())));
                        break;
                    }
                }
            }
            b'r' | b'b' | b'c' if lang == Lang::Rust => match scan_raw_string(bytes, i) {
                Some((end, multiline)) => {
                    if multiline {
                        spans.push((line_of(body, i), line_of(body, end.saturating_sub(1))));
                    }
                    i = end;
                }
                None => i += 1,
            },
            _ => i += 1,
        }
    }
    spans
}

/// The 0-based line holding `byte`.
fn line_of(text: &str, byte: usize) -> usize {
    text.as_bytes()[..byte.min(text.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
}

fn find_triple_quote(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"\"\"\"") {
            return i;
        }
        i += 1;
    }
    bytes.len()
}

/// `i` is at an opening `"`. Returns the index after the closing quote and
/// whether a newline appeared inside. An unterminated string reads as
/// multi-line, because a guess in that direction is safe.
fn scan_escaped_string(bytes: &[u8], mut i: usize) -> Option<(usize, bool)> {
    i += 1;
    let mut multiline = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some((i + 1, multiline)),
            b'\n' => {
                multiline = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    Some((bytes.len(), true))
}

/// `i` is at `r`, `br`, or `cr`. `None` means this is not a raw string.
fn scan_raw_string(bytes: &[u8], start: usize) -> Option<(usize, bool)> {
    let mut i = start;
    if matches!(bytes[i], b'b' | b'c') {
        if bytes.get(i + 1) != Some(&b'r') {
            return None;
        }
        i += 1;
    }
    if bytes.get(i) != Some(&b'r') {
        return None;
    }
    i += 1;
    let mut hashes = 0;
    while bytes.get(i) == Some(&b'#') {
        hashes += 1;
        i += 1;
    }
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    let content = i + 1;
    let mut j = content;
    while j < bytes.len() {
        if bytes[j] == b'"' {
            let mut closing = 0;
            while bytes.get(j + 1 + closing) == Some(&b'#') {
                closing += 1;
            }
            if closing == hashes {
                let multiline = bytes[content..j].contains(&b'\n');
                return Some((j + 1 + hashes, multiline));
            }
        }
        j += 1;
    }
    // Unterminated: treat the rest as literal text rather than guessing.
    Some((bytes.len(), true))
}

/// `i` is at a backtick. Returns the index after the closing backtick and
/// whether a newline appeared inside. `${...}` interpolation is tracked so a
/// nested template or an object literal does not end the outer literal early.
/// An unterminated template reads as the rest of the body, which is the safe
/// direction.
fn scan_template_string(bytes: &[u8], start: usize) -> Option<(usize, bool)> {
    let mut i = start + 1;
    let mut depth = 0usize;
    let mut multiline = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'\n' => {
                multiline = true;
                i += 1;
            }
            b'`' if depth == 0 => return Some((i + 1, multiline)),
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                depth += 1;
                i += 2;
            }
            b'{' if depth > 0 => {
                depth += 1;
                i += 1;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                i += 1;
            }
            b'"' | b'\'' if depth > 0 => match scan_escaped_string(bytes, i) {
                Some((end, _)) => i = end,
                None => i += 1,
            },
            _ => i += 1,
        }
    }
    Some((bytes.len(), true))
}

/// `i` is at `'`. Returns the index after a well-formed char literal, or
/// `None` when the apostrophe starts a Rust lifetime instead.
fn scan_char_literal(bytes: &[u8], i: usize) -> Option<usize> {
    let first = *bytes.get(i + 1)?;
    if first == b'\\' {
        let mut j = i + 2;
        match *bytes.get(j)? {
            b'u' => {
                j += 1;
                if bytes.get(j) == Some(&b'{') {
                    j += 1;
                    while *bytes.get(j)? != b'}' {
                        if bytes[j] == b'\n' {
                            return None;
                        }
                        j += 1;
                    }
                    j += 1;
                } else {
                    // Java's `\uXXXX` form.
                    for _ in 0..4 {
                        bytes.get(j)?;
                        j += 1;
                    }
                }
            }
            b'\n' => return None,
            _ => j += 1,
        }
        return (*bytes.get(j)? == b'\'').then_some(j + 1);
    }
    if first == b'\'' || first == b'\n' {
        return None;
    }
    let width = match first {
        byte if byte < 0x80 => 1,
        byte if byte >> 5 == 0b110 => 2,
        byte if byte >> 4 == 0b1110 => 3,
        byte if byte >> 3 == 0b11110 => 4,
        _ => return None,
    };
    let end = i + 1 + width;
    (*bytes.get(end)? == b'\'').then_some(end + 1)
}

/// Strip the body's common leading whitespace and re-indent it for `indent`.
/// A body may be written at any indentation; only the relative shape matters.
fn reindent(body: &str, indent: &str) -> String {
    let body = body.strip_suffix('\n').unwrap_or(body);
    let body = body.strip_suffix('\r').unwrap_or(body);

    let lines: Vec<&str> = body.split('\n').collect();
    let first = lines.iter().find(|line| !line.trim().is_empty());
    let last = lines.iter().rev().find(|line| !line.trim().is_empty());
    let first_indent = first.map_or("", |line| leading_ws(line));
    let last_indent = last.map_or("", |line| leading_ws(line));
    // A body copied from `show` starts at the declaration's first token,
    // with later lines still at the declaration's own indent. Its last line
    // then carries that indent; strip it instead of treating the body as
    // column-zero text.
    let copied = first_indent.is_empty() && !last_indent.is_empty();
    let mut common: Option<&str> = if copied { Some(last_indent) } else { None };
    if !copied {
        for line in &lines {
            if line.trim().is_empty() {
                continue;
            }
            let leading = leading_ws(line);
            common = Some(match common {
                Some(prefix) => common_prefix(prefix, leading),
                None => leading,
            });
        }
    }
    let common = common.unwrap_or("");

    let mut out = String::new();
    for (index, line) in body.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if line.trim().is_empty() {
            continue;
        }
        out.push_str(indent);
        out.push_str(line.strip_prefix(common).unwrap_or(line));
    }
    out
}

fn leading_ws(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

fn common_prefix<'a>(a: &'a str, b: &'a str) -> &'a str {
    let mut end = 0;
    for ((index, left), right) in a.char_indices().zip(b.chars()) {
        if left != right {
            break;
        }
        end = index + left.len_utf8();
    }
    &a[..end]
}
