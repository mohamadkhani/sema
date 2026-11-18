//! Verification: structured diagnostics from the configured checker, or a
//! tree-sitter syntax check that needs no project configuration.
//!
//! Compilers speak many shapes. `check` turns them into one row per problem:
//! file, line range, severity, code, and a one-line message. It never prints
//! raw compiler output (which carries source snippets and box drawing), and it
//! never claims more than the tool reported.

use std::collections::BTreeSet;
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use tree_sitter::Node;

use crate::config::{self, Located};
use crate::fail::{Failure, Result, USAGE};
use crate::lang::Lang;
use crate::project::collect_paths;
use crate::source::Source;
use crate::tree;

/// One diagnostic, ready to print as a stable row.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Diagnostic {
    pub path: String,
    pub start: usize,
    pub end: usize,
    pub severity: Severity,
    pub message: String,
    pub code: Option<String>,
}

impl Diagnostic {
    /// The stable row format: `path:start-end severity code message`.
    pub fn render(&self) -> String {
        format!(
            "{}:{}-{} {} {} {}",
            self.path,
            self.start,
            self.end,
            self.severity.label(),
            self.code.as_deref().unwrap_or("-"),
            self.message
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

impl Severity {
    /// Cargo levels we accept. Anything else (`help`, `failure-note`, custom
    /// levels) is not a diagnostic the agent should branch on.
    fn from_level(level: &str) -> Option<Self> {
        match level {
            "error" => Some(Self::Error),
            "warning" => Some(Self::Warning),
            "note" => Some(Self::Note),
            _ => None,
        }
    }

    /// Whether this row means the check failed.
    pub fn is_error(&self) -> bool {
        *self == Self::Error
    }

    fn label(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Note => "note",
        }
    }
}

/// Diagnostics from one check, plus how many rows fell outside the requested
/// paths. Rendering is shared so `check` and `apply --verify` cannot drift.
pub struct Report {
    pub rows: Vec<Diagnostic>,
    pub filtered: usize,
}

impl Report {
    /// The rows followed by the `!filtered` marker when there is one.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for row in &self.rows {
            out.push_str(&row.render());
            out.push('\n');
        }
        if self.filtered > 0 {
            out.push_str(&format!(
                "!filtered: {} diagnostic(s) outside the requested paths\n",
                self.filtered
            ));
        }
        out
    }
}

/// A parsed row before its path is resolved against the project.
struct Parsed {
    file: String,
    start: usize,
    end: usize,
    severity: Severity,
    code: Option<String>,
    message: String,
}

pub fn run(paths: &[PathBuf], parse_only: bool) -> Result<()> {
    let report = collect(paths, parse_only)?;
    print!("{}", report.render());
    Ok(())
}

/// Gather diagnostics for `paths` without printing them.
///
/// This is everything after argument parsing: expand paths, find the config,
/// require commands, run them, parse, filter, sort, and dedup.
pub fn collect(paths: &[PathBuf], parse_only: bool) -> Result<Report> {
    let files = expand(paths)?;
    if parse_only {
        return collect_parse_only(&files);
    }
    collect_configured(&files, paths)
}

/// Require a check command for every language among `paths` without running
/// anything. `apply --verify` calls this before writing.
pub fn require_configured(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Err(Failure::usage(
            "no paths given; pass at least one file or directory",
        ));
    }
    let located = locate(paths)?;
    require_commands(&groups_by_language(paths), &located)
}

/// The nearest `.codec.toml` for the requested paths.
///
/// Only the paths decide where the project is. Falling back to the caller's
/// directory would let a target outside any project verify against a different
/// project's configuration.
fn locate(requested: &[PathBuf]) -> Result<Located> {
    let Some(first) = requested.first() else {
        return Err(Failure::usage(
            "no paths given; pass at least one file or directory",
        ));
    };
    let Some(located) = config::Config::find(first)? else {
        return Err(Failure::usage(format!(
            "no {} found from {}; pass --parse-only for a syntax check",
            config::FILE_NAME,
            first.display()
        )));
    };
    Ok(located)
}

/// Expand directories with the same walked, gitignore-aware rules as `tree`,
/// and reject a directly named unsupported file.
fn expand(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    if paths.is_empty() {
        return Err(Failure::usage(
            "no paths given; pass at least one file or directory",
        ));
    }

    let mut files = Vec::new();
    for path in paths {
        if path.is_file() {
            if Lang::from_path(path).is_none() {
                return Err(unsupported(path));
            }
            files.push(path.clone());
        } else if path.is_dir() {
            files.extend(collect_paths(path));
        } else {
            return Err(Failure::not_found(format!(
                "no such path: {}",
                path.display()
            )));
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}

fn unsupported(path: &Path) -> Failure {
    Failure::new(
        USAGE,
        format!(
            "unsupported file type: {}\nsupported: {}",
            path.display(),
            Lang::supported_extensions().join(" ")
        ),
    )
}

fn collect_parse_only(files: &[PathBuf]) -> Result<Report> {
    let mut diagnostics = Vec::new();
    for path in files {
        let source = Source::load(path)?;
        collect_parse_problems(source.tree.root_node(), path, &mut diagnostics);
    }
    diagnostics.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.start.cmp(&b.start))
            .then_with(|| a.message.cmp(&b.message))
    });
    Ok(Report {
        rows: diagnostics,
        filtered: 0,
    })
}

fn collect_parse_problems(node: Node, path: &Path, out: &mut Vec<Diagnostic>) {
    let message = if node.is_error() {
        Some("syntax error".to_string())
    } else if node.is_missing() {
        Some(format!("missing {}", node.kind()))
    } else {
        None
    };
    if let Some(message) = message {
        let (start, end) = tree::line_range(node);
        out.push(Diagnostic {
            path: path.display().to_string(),
            start,
            end,
            severity: Severity::Error,
            message,
            code: Some("parse".to_string()),
        });
        // Nested error nodes describe the same broken region; one row is
        // enough, and it keeps the output from multiplying.
        return;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_parse_problems(child, path, out);
    }
}

fn collect_configured(files: &[PathBuf], requested: &[PathBuf]) -> Result<Report> {
    let located = locate(requested)?;

    let groups = groups_by_language(files);
    require_commands(&groups, &located)?;

    let cwd = env::current_dir()
        .map_err(|err| Failure::usage(format!("cannot determine current directory: {err}")))?;
    let wanted: BTreeSet<PathBuf> = files.iter().map(|path| absolute(path)).collect();
    let mut diagnostics = Vec::new();
    let mut filtered = 0usize;

    for (lang, group) in &groups {
        let Some(command) = located.config.command(*lang, config::CommandKind::Check) else {
            continue;
        };

        let invocations: Vec<Option<&Path>> = if command.contains("{file}") {
            group.iter().map(|path| Some(path.as_path())).collect()
        } else {
            vec![None]
        };

        for file in invocations {
            let output = run_command(command, file, &located)?;
            let mut parsed = parse_output(&output.stdout);
            parsed.extend(parse_output(&output.stderr));

            // A non-zero exit is a tool failure unless the tool also reported
            // an error row. Warnings alone mean the check itself did not run.
            let reported_error = parsed.iter().any(|row| row.severity.is_error());
            if !output.status.success() && !reported_error {
                return Err(command_failed(command, &output, file, &located));
            }

            for row in parsed {
                match resolve(row, &located, &wanted, &cwd) {
                    Some(diagnostic) => diagnostics.push(diagnostic),
                    None => filtered += 1,
                }
            }
        }
    }

    let diagnostics: BTreeSet<Diagnostic> = diagnostics.into_iter().collect();
    Ok(Report {
        rows: diagnostics.into_iter().collect(),
        filtered,
    })
}

fn groups_by_language(files: &[PathBuf]) -> Vec<(Lang, Vec<PathBuf>)> {
    Lang::ALL
        .into_iter()
        .filter_map(|lang| {
            let group: Vec<PathBuf> = files
                .iter()
                .filter(|path| Lang::from_path(path) == Some(lang))
                .cloned()
                .collect();
            (!group.is_empty()).then_some((lang, group))
        })
        .collect()
}

fn require_commands(groups: &[(Lang, Vec<PathBuf>)], located: &Located) -> Result<()> {
    for (lang, _) in groups {
        let command = located.config.command(*lang, config::CommandKind::Check);
        if command.is_none_or(|command| command.trim().is_empty()) {
            // A configured formatter is worth mentioning: the two commands are
            // separate on purpose, so formatting alone is not a check.
            let has_format = located
                .config
                .command(*lang, config::CommandKind::Format)
                .is_some_and(|command| !command.trim().is_empty());
            let mut message = format!(
                "no check command for {} in {}; add check = \"...\" under [{}]",
                lang.name(),
                located.path.display(),
                lang.name()
            );
            if has_format {
                message.push_str(" (a format command is configured; check needs its own)");
            }
            return Err(Failure::usage(message));
        }
    }
    Ok(())
}

struct Output {
    status: std::process::ExitStatus,
    stdout: String,
    stderr: String,
}

fn run_command(command: &str, file: Option<&Path>, located: &Located) -> Result<Output> {
    let script = match file {
        Some(file) => command.replace("{file}", &shell_word(&absolute(file))),
        None => command.to_string(),
    };

    let output = Command::new("sh")
        .arg("-c")
        .arg(&script)
        .current_dir(&located.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("NO_COLOR", "1")
        .env("CLICOLOR", "0")
        .output()
        .map_err(|err| {
            Failure::usage(format!(
                "cannot run `{script}` from {}: {err}\ncheck the check command in {}",
                located.dir.display(),
                located.path.display()
            ))
        })?;

    Ok(Output {
        status: output.status,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn command_failed(
    command: &str,
    output: &Output,
    file: Option<&Path>,
    located: &Located,
) -> Failure {
    let target = file.map_or_else(String::new, |file| format!(" for {}", file.display()));
    let tail = tail(&output.stderr).or_else(|| tail(&output.stdout));
    // The shell reports a missing or non-executable tool as 127 or 126. Say so
    // directly instead of surfacing a bare exit status.
    let problem = match output.status.code() {
        Some(126) => format!(
            "cannot run `{command}` from {}: not executable",
            located.dir.display()
        ),
        Some(127) => format!(
            "cannot run `{command}` from {}: command not found",
            located.dir.display()
        ),
        _ => format!(
            "check command failed{target}: `{command}` exited with {}",
            output.status
        ),
    };
    let mut message = format!(
        "{problem}\ncheck the check command in {}",
        located.path.display()
    );
    if let Some(tail) = tail {
        message.push('\n');
        message.push_str(&tail);
    }
    Failure::usage(message)
}

/// The last few non-empty lines, for a failure message that stays readable.
pub(crate) fn tail(text: &str) -> Option<String> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let start = lines.len().saturating_sub(5);
    Some(lines[start..].join("\n"))
}

/// Resolve a diagnostic's file against the project, keep it only when it is
/// one of the requested files, and make its path relative to the project.
///
/// A checker may spell the file relative to the config directory, to the
/// caller's directory, or to a workspace root above both. The first two are
/// tried directly; the workspace form is accepted only when exactly one
/// requested path ends with the reported one.
fn resolve(
    row: Parsed,
    located: &Located,
    wanted: &BTreeSet<PathBuf>,
    cwd: &Path,
) -> Option<Diagnostic> {
    // A cargo message without spans has no file of its own: a linker failure
    // is still an error the transaction must be able to roll back on.
    if row.file == "-" {
        return Some(row_at(row, "-".to_string()));
    }

    let raw = Path::new(&row.file);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if raw.is_absolute() {
        candidates.push(raw.to_path_buf());
    } else {
        candidates.push(located.dir.join(raw));
        candidates.push(cwd.join(raw));
    }
    let mut path = candidates
        .into_iter()
        .map(|candidate| std::fs::canonicalize(&candidate).unwrap_or(candidate))
        .find(|candidate| wanted.contains(candidate));

    if path.is_none() && !raw.is_absolute() {
        // Cargo in a workspace reports member files relative to the workspace
        // root, which sits above the config directory. A unique suffix is the
        // one requested file the checker can mean.
        let matches: Vec<&PathBuf> = wanted
            .iter()
            .filter(|candidate| candidate.ends_with(raw))
            .collect();
        if matches.len() == 1 {
            path = Some(matches[0].clone());
        }
    }

    let path = path?;
    let display = path
        .strip_prefix(&located.dir)
        .unwrap_or(&path)
        .display()
        .to_string();
    Some(row_at(row, display))
}

/// A diagnostic row with its resolved path applied.
fn row_at(row: Parsed, path: String) -> Diagnostic {
    Diagnostic {
        path,
        start: row.start,
        end: row.end,
        severity: row.severity,
        message: row.message,
        code: row.code,
    }
}

fn absolute(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    std::fs::canonicalize(&absolute).unwrap_or(absolute)
}

/// Quote a path for `sh` only when it contains characters the shell would
/// split or expand. Ordinary project paths pass through unchanged.
pub(crate) fn shell_word(path: &Path) -> String {
    let text = path.display().to_string();
    let safe = text
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '_' | '-'));
    if safe {
        return text;
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Parse the checker's stdout or stderr. Cargo JSON is preferred; every other
/// line is tried as the generic `path:line[:col]: severity[code]: message`
/// form. Lines that continue a diagnostic append to its message.
fn parse_output(text: &str) -> Vec<Parsed> {
    let mut out: Vec<Parsed> = Vec::new();
    let mut last: Option<usize> = None;

    for raw in text.lines() {
        let line = strip_ansi(raw);
        if line.trim().is_empty() {
            continue;
        }

        if line.trim_start().starts_with('{')
            && let Ok(value) = serde_json::from_str::<Value>(&line)
        {
            last = None;
            if let Some(row) = cargo_diagnostic(&value) {
                out.push(row);
                last = Some(out.len() - 1);
            }
            continue;
        }

        if let Some(row) = tsc_diagnostic(&line) {
            out.push(row);
            last = Some(out.len() - 1);
            continue;
        }

        if let Some(row) = generic_diagnostic(&line) {
            out.push(row);
            last = Some(out.len() - 1);
            continue;
        }

        // A heading such as cargo's `error: could not compile ...` has a
        // severity but no location. It is not a diagnostic and must not be
        // folded into the previous one.
        if bare_severity(&line) {
            last = None;
            continue;
        }

        if let Some(index) = last {
            let detail = line.trim();
            if !detail.is_empty() && !summary_line(detail) {
                out[index].message.push(' ');
                out[index].message.push_str(detail);
            }
        }
    }

    for row in &mut out {
        row.message = squash(&row.message);
    }
    out
}

fn cargo_diagnostic(value: &Value) -> Option<Parsed> {
    if value.get("reason")?.as_str()? != "compiler-message" {
        return None;
    }
    let message = value.get("message")?;
    let severity = Severity::from_level(message.get("level")?.as_str()?)?;

    let code = message
        .get("code")
        .and_then(|code| code.get("code"))
        .and_then(Value::as_str)
        .filter(|code| !code.is_empty())
        .map(str::to_string);
    let text = message
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    // A driver or linker failure arrives without spans. The row still carries
    // the only error of the run, so it is reported at a placeholder location
    // instead of being dropped.
    let span = message
        .get("spans")
        .and_then(Value::as_array)
        .and_then(|spans| {
            spans
                .iter()
                .find(|span| span.get("is_primary").and_then(Value::as_bool) == Some(true))
                .or_else(|| spans.first())
        });
    let Some(span) = span else {
        return Some(Parsed {
            file: "-".to_string(),
            start: 0,
            end: 0,
            severity,
            code,
            message: text,
        });
    };

    let file = span.get("file_name")?.as_str()?.to_string();
    let start = span.get("line_start")?.as_u64()? as usize;
    let end = span
        .get("line_end")
        .and_then(Value::as_u64)
        .map_or(start, |end| (end as usize).max(start));

    Some(Parsed {
        file,
        start,
        end,
        severity,
        code,
        message: text,
    })
}

fn generic_diagnostic(line: &str) -> Option<Parsed> {
    let (path, number, rest) = split_location(line.trim_start())?;
    let (token, message) = rest.trim_start().split_once(':')?;
    let (base, code) = split_severity(token.trim())?;
    let severity = match base {
        "error" => Severity::Error,
        "warning" => Severity::Warning,
        "note" => Severity::Note,
        // `help` points at a fix, not at a problem; rendering it as a row
        // would invent a diagnostic the checker did not report.
        _ => return None,
    };
    Some(Parsed {
        file: path.to_string(),
        start: number,
        end: number,
        severity,
        code,
        message: message.trim().to_string(),
    })
}

/// TypeScript's checker prints `path(line,col): severity CODE: message`.
/// The column is dropped, because codec rows are line ranges.
fn tsc_diagnostic(line: &str) -> Option<Parsed> {
    let (path, rest) = line.trim_start().split_once('(')?;
    let (position, rest) = rest.split_once("): ")?;
    let (line_number, column) = position.split_once(',')?;
    let start = line_number.parse().ok()?;
    let _: usize = column.parse().ok()?;
    let (token, message) = rest.split_once(':')?;
    let mut words = token.split_whitespace();
    let severity = match words.next()? {
        "error" => Severity::Error,
        "warning" => Severity::Warning,
        _ => return None,
    };
    Some(Parsed {
        file: path.to_string(),
        start,
        end: start,
        severity,
        code: words.next().map(str::to_string),
        message: message.trim().to_string(),
    })
}

/// `path:line:` followed by either `col:` or the severity token.
fn split_location(line: &str) -> Option<(&str, usize, &str)> {
    let mut search = 0;
    while let Some(offset) = line[search..].find(':') {
        let colon = search + offset;
        let path = &line[..colon];
        if !path.is_empty() {
            let rest = &line[colon + 1..];
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0
                && let Some(after) = rest[digits..].strip_prefix(':')
            {
                let number = rest[..digits].parse().ok()?;
                let columns = after.bytes().take_while(u8::is_ascii_digit).count();
                let remainder = if columns > 0 {
                    after[columns..].strip_prefix(':').unwrap_or(after)
                } else {
                    after
                };
                return Some((path, number, remainder));
            }
        }
        search = colon + 1;
    }
    None
}

/// Split `error` or `error[E0308]` into the level and the optional code.
fn split_severity(token: &str) -> Option<(&str, Option<String>)> {
    let Some(open) = token.find('[') else {
        return Some((token, None));
    };
    let close = token[open..].find(']')? + open;
    if close != token.len() - 1 {
        return None;
    }
    let base = &token[..open];
    let code = &token[open + 1..close];
    if base.is_empty() || code.is_empty() {
        return None;
    }
    Some((base, Some(code.to_string())))
}

fn bare_severity(line: &str) -> bool {
    let trimmed = line.trim_start();
    let Some((token, _)) = trimmed.split_once(':') else {
        return false;
    };
    let base = token.split('[').next().unwrap_or(token);
    matches!(base, "error" | "warning" | "note" | "help" | "failure-note")
}

/// javac ends a run with a bare count such as `1 error` or `2 warnings`, and
/// tsc with `Found 1 error in path:12`. Those lines summarize the run; they
/// are not part of the last diagnostic's message.
fn summary_line(line: &str) -> bool {
    if let Some(rest) = line.strip_prefix("Found ") {
        let mut words = rest.split_whitespace();
        let count = words.next().unwrap_or_default();
        if count.bytes().all(|byte| byte.is_ascii_digit())
            && matches!(
                words.next(),
                Some("error" | "errors" | "warning" | "warnings")
            )
        {
            return true;
        }
    }
    let mut words = line.split_whitespace();
    let Some(count) = words.next() else {
        return false;
    };
    if !count.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    matches!(
        words.next(),
        Some("error" | "errors" | "warning" | "warnings")
    ) && words.next().is_none()
}

/// ANSI SGR sequences have no place in agent output. Tools are told not to
/// color, but a wrapper script can still force them.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.next() == Some('[') {
                for next in chars.by_ref() {
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

fn squash(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(ch);
    }
    out
}
