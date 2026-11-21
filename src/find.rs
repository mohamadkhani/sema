//! Structural search: match an ast-grep pattern in every supported file.
//!
//! A match is addressed by file, innermost enclosing declaration, line, and
//! byte range. The symbol column is a location address taken from the tree;
//! `find` never claims name resolution.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use ast_grep_core::Pattern;
use ast_grep_core::matcher::DumpPattern;
use ast_grep_language::LanguageExt;
use rayon::prelude::*;

use crate::fail::{Failure, Result, USAGE};
use crate::lang::Lang;
use crate::project::collect_paths;
use crate::revision::{Kind, Revision};
use crate::source::Source;
use crate::tree::{self, Entry};

/// Deeper patterns overflow ast-grep's recursive pattern conversion. Reject
/// them as usage errors instead of crashing the process.
const MAX_PATTERN_NESTING: usize = 256;

/// One match, with everything needed to render its row.
struct Hit {
    path: PathBuf,
    symbol: String,
    line: usize,
    start: usize,
    end: usize,
    text: String,
    hash: String,
}

pub fn run(
    pattern: &str,
    in_path: &Path,
    lang: Option<Lang>,
    limit: Option<usize>,
    pretty: bool,
    revision: Option<&Revision>,
) -> Result<()> {
    if pattern.trim().is_empty() {
        return Err(Failure::usage(
            "pattern is empty; pass a structural pattern such as 'fn $F($$$A)'",
        ));
    }
    if bracket_depth(pattern) > MAX_PATTERN_NESTING {
        return Err(Failure::usage(format!(
            "pattern nests deeper than {MAX_PATTERN_NESTING} levels"
        )));
    }
    if limit == Some(0) {
        return Err(Failure::usage("--limit must be at least 1"));
    }

    let kind = match revision {
        Some(revision) => revision.kind(in_path),
        None => {
            if in_path.is_file() {
                Some(Kind::File)
            } else if in_path.is_dir() {
                Some(Kind::Dir)
            } else {
                None
            }
        }
    };
    let single = kind == Some(Kind::File);
    if kind.is_none() {
        return Err(match revision {
            Some(revision) => revision.missing(in_path),
            None => Failure::not_found(format!("no such path: {}", in_path.display())),
        });
    }
    if single && Lang::from_path(in_path).is_none() {
        return Err(Failure::new(
            USAGE,
            format!(
                "unsupported file type: {}\nsupported: {}",
                in_path.display(),
                Lang::supported_extensions().join(" ")
            ),
        ));
    }
    if single
        && let (Some(only), Some(actual)) = (lang, Lang::from_path(in_path))
        && only != actual
    {
        return Err(Failure::new(
            USAGE,
            format!(
                "{} is {}, not {}; drop --lang or point --in at a {} file",
                in_path.display(),
                actual.name(),
                only.name(),
                only.name()
            ),
        ));
    }

    let mut paths = if single {
        vec![in_path.to_path_buf()]
    } else {
        match revision {
            Some(revision) => revision.list_files(in_path)?,
            None => collect_paths(in_path),
        }
    };
    if let Some(only) = lang {
        paths.retain(|path| Lang::from_path(path) == Some(only));
    }
    if paths.is_empty() {
        println!("!files: 0 supported files under {}", in_path.display());
        return Ok(());
    }

    let groups: Vec<(Lang, Vec<PathBuf>)> = Lang::ALL
        .into_iter()
        .filter(|candidate| lang.is_none_or(|only| only == *candidate))
        .map(|candidate| {
            let files: Vec<PathBuf> = paths
                .iter()
                .filter(|path| Lang::from_path(path) == Some(candidate))
                .cloned()
                .collect();
            (candidate, files)
        })
        .filter(|(_, files)| !files.is_empty())
        .collect();

    // Patterns are language specific: compile once per language present. A
    // bad pattern must fail before anything reaches stdout.
    let names: Vec<&str> = groups.iter().map(|(l, _)| l.name()).collect();
    let mut hits = Vec::new();
    let mut error_files = 0;
    let mut skipped_files = 0;
    for (group_lang, files) in &groups {
        let others: Vec<&str> = names
            .iter()
            .copied()
            .filter(|name| *name != group_lang.name())
            .collect();
        let scan = scan(*group_lang, pattern, &others, files, single, revision)?;
        hits.extend(scan.hits);
        error_files += scan.error_files;
        skipped_files += scan.skipped_files;
    }

    hits.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.start.cmp(&b.start))
            .then_with(|| a.end.cmp(&b.end))
    });

    let hints: Vec<String> = if hits.is_empty() {
        groups
            .iter()
            .filter_map(|(lang, _)| {
                zero_match_hint(pattern, *lang)
                    .map(|hint| format!("!hint ({}): {hint}\n", lang.name()))
            })
            .collect()
    } else {
        Vec::new()
    };
    render(&hits, limit, pretty, error_files, skipped_files, &hints);
    Ok(())
}

struct Scan {
    hits: Vec<Hit>,
    error_files: usize,
    skipped_files: usize,
}

struct FileScan {
    hits: Vec<Hit>,
    has_errors: bool,
}

/// Patterns are parsed as a complete fragment. A trailing newline terminates
/// the fragment for grammars that otherwise read an end-of-input call as a type
/// conversion (Go is one). It applies to every language and never reaches the
/// matched text.
fn pattern_source(pattern: &str) -> Cow<'_, str> {
    if pattern.ends_with('\n') {
        Cow::Borrowed(pattern)
    } else {
        Cow::Owned(format!("{pattern}\n"))
    }
}

fn scan(
    lang: Lang,
    pattern: &str,
    others: &[&str],
    files: &[PathBuf],
    strict: bool,
    revision: Option<&Revision>,
) -> Result<Scan> {
    let support = lang.support_lang();
    let source = pattern_source(pattern);
    let query = Pattern::try_new(source.as_ref(), support)
        .map_err(|err| pattern_failure(lang, others, pattern, err))?;
    if pattern_has_error(&query, &support) {
        return Err(pattern_failure(
            lang,
            others,
            pattern,
            "the pattern contains syntax errors",
        ));
    }

    let rows: Vec<Result<Option<FileScan>>> = files
        .par_iter()
        .map(|path| {
            let src = match Source::load_at(path, revision) {
                Ok(src) => src,
                Err(err) if strict => return Err(err),
                Err(_) => return Ok(None),
            };
            let has_errors = src.error_count() > 0;

            let mut decls = Vec::new();
            tree::walk(
                src.tree.root_node(),
                src.bytes(),
                src.lang,
                None,
                &mut |entry, _| decls.push(entry.clone()),
            );

            let grep = support.ast_grep(&src.text);
            let mut found = Vec::new();
            for node in grep.root().find_all(&query) {
                let range = node.range();
                found.push(Hit {
                    path: path.clone(),
                    symbol: enclosing(&decls, range.start)
                        .map_or_else(|| "-".to_string(), |entry| entry.sym.clone()),
                    line: node.start_pos().line() + 1,
                    start: range.start,
                    end: range.end,
                    text: node.text().into_owned(),
                    hash: src.hash.clone(),
                });
            }
            Ok(Some(FileScan {
                hits: found,
                has_errors,
            }))
        })
        .collect();

    let mut scan = Scan {
        hits: Vec::new(),
        error_files: 0,
        skipped_files: 0,
    };
    for row in rows {
        match row? {
            Some(file) => {
                scan.hits.extend(file.hits);
                scan.error_files += usize::from(file.has_errors);
            }
            None => scan.skipped_files += 1,
        }
    }
    Ok(scan)
}

/// `Pattern::has_error` only inspects the root. A pattern such as
/// `let $A = ;` parses with an `ERROR` node below a valid root and would
/// otherwise match nothing, passing a mistake off as a negative answer.
fn pattern_has_error<L: LanguageExt>(query: &Pattern, lang: &L) -> bool {
    let ts = lang.get_ts_language();
    let Some(dump) = query.dump(&|id| {
        ts.node_kind_for_id(id)
            .map(|kind| Cow::Owned(kind.to_owned()))
    }) else {
        return query.has_error();
    };
    dump_has_error(&dump)
}

fn dump_has_error(dump: &DumpPattern<'_>) -> bool {
    dump.kind.as_deref() == Some("ERROR") || dump.children.iter().any(dump_has_error)
}

/// Highest bracket nesting in the pattern. A cheap guard against patterns
/// that would overflow ast-grep's recursive conversion.
fn bracket_depth(pattern: &str) -> usize {
    let mut depth = 0usize;
    let mut max = 0usize;
    for ch in pattern.chars() {
        match ch {
            '(' | '[' | '{' => {
                depth += 1;
                max = max.max(depth);
            }
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}

fn pattern_failure(
    lang: Lang,
    others: &[&str],
    pattern: &str,
    err: impl std::fmt::Display,
) -> Failure {
    let mut msg = format!("pattern is not valid for {}: {err}", lang.name());
    msg.push_str(&format!("\n  {}", construct_hint(pattern, lang)));
    msg.push_str(&format!("\n  valid shapes for {}:", lang.name()));
    for shape in lang.valid_shapes() {
        msg.push_str(&format!("\n    {shape}"));
    }
    msg.push_str("\nsee README \"Pattern dialect\"");
    if !others.is_empty() {
        msg.push_str(&format!(
            "\npatterns are language specific; if this pattern is {} code, retry with --lang {}",
            others.join(" or "),
            others.join(" or ")
        ));
    }
    Failure::new(USAGE, msg)
}

/// A short diagnosis of the common invalid shapes. It does not try to repair
/// the pattern: an invalid fragment stays a usage error.
fn construct_hint(pattern: &str, lang: Lang) -> &'static str {
    if unbalanced(pattern) {
        return "unbalanced braces, brackets, or parentheses";
    }
    let trimmed = pattern.trim_start();
    let starts_declaration = match lang {
        Lang::Java => {
            trimmed.starts_with("class ")
                || trimmed.starts_with("interface ")
                || trimmed.starts_with("enum ")
                || trimmed.starts_with("record ")
                || trimmed.starts_with("public ")
                || trimmed.starts_with("private ")
                || trimmed.starts_with("protected ")
                || trimmed.starts_with("static ")
                || trimmed.starts_with("final ")
                || trimmed.starts_with("abstract ")
        }
        Lang::Rust => {
            trimmed.starts_with("fn ")
                || trimmed.starts_with("struct ")
                || trimmed.starts_with("enum ")
                || trimmed.starts_with("trait ")
                || trimmed.starts_with("impl ")
                || trimmed.starts_with("mod ")
                || trimmed.starts_with("pub fn ")
                || trimmed.starts_with("pub struct ")
        }
        _ => false,
    };
    let method_like = trimmed.starts_with('$') && trimmed.contains('(');
    if (starts_declaration || method_like) && !pattern.contains('{') && !pattern.contains(';') {
        "a declaration pattern needs its body (`{ $$$B }`) or a terminating `;`"
    } else {
        "the pattern does not parse as one complete node"
    }
}

fn unbalanced(pattern: &str) -> bool {
    let mut parens = 0isize;
    let mut braces = 0isize;
    let mut brackets = 0isize;
    for ch in pattern.chars() {
        match ch {
            '(' => parens += 1,
            ')' => parens -= 1,
            '{' => braces += 1,
            '}' => braces -= 1,
            '[' => brackets += 1,
            ']' => brackets -= 1,
            _ => {}
        }
    }
    parens != 0 || braces != 0 || brackets != 0
}

/// A bare declaration pattern is the common trap: modifiers are part of the
/// pattern, so `class $C { $$$B }` does not match `public class Foo`.
fn zero_match_hint(pattern: &str, lang: Lang) -> Option<String> {
    let trimmed = pattern.trim_start();
    let first = trimmed.split_whitespace().next()?;
    let example = match (lang, first) {
        (Lang::Java, "class") => "public class $C { $$$B }",
        (Lang::Java, "interface") => "public interface $C { $$$B }",
        (Lang::Java, "enum") => "public enum $C { $$$B }",
        (Lang::Java, "record") => "public record $C($$$A) { $$$B }",
        (Lang::Rust, "fn") => "pub fn $F($$$A) { $$$B }",
        (Lang::Rust, "struct") => "pub struct $S { $$$B }",
        (Lang::Rust, "enum") => "pub enum $E { $$$A }",
        (Lang::Rust, "trait") => "pub trait $T { $$$B }",
        (Lang::TypeScript | Lang::Tsx | Lang::JavaScript, "class") => "export class $C { $$$B }",
        (Lang::TypeScript | Lang::Tsx | Lang::JavaScript, "interface") => {
            "export interface $C { $$$B }"
        }
        (Lang::TypeScript | Lang::Tsx | Lang::JavaScript, "function") => {
            "export function $F($$$A) { $$$B }"
        }
        (Lang::Go, "func") => "func ($R) $M($$$A) { $$$B }",
        _ => return None,
    };
    Some(format!(
        "patterns include modifiers and wrappers, so `{trimmed}` does not match a declaration that has one. Add it, e.g. `{example}`."
    ))
}

/// Innermost declaration containing `start`: latest anchor, then narrowest.
fn enclosing(decls: &[Entry], start: usize) -> Option<&Entry> {
    decls
        .iter()
        .filter(|entry| entry.anchor_start_byte <= start && start < entry.anchor_end_byte)
        .max_by(|a, b| {
            a.anchor_start_byte
                .cmp(&b.anchor_start_byte)
                .then_with(|| b.anchor_end_byte.cmp(&a.anchor_end_byte))
        })
}

fn render(
    hits: &[Hit],
    limit: Option<usize>,
    pretty: bool,
    error_files: usize,
    skipped_files: usize,
    hints: &[String],
) {
    let total = hits.len();
    let shown = limit.map_or(total, |n| n.min(total));

    let mut out = String::new();
    for hit in hits.iter().take(shown) {
        out.push_str(&format!(
            "{}::{}:{} @{}-{}",
            hit.path.display(),
            hit.symbol,
            hit.line,
            hit.start,
            hit.end
        ));
        if pretty {
            out.push_str(&format!(" #{}", hit.hash));
        }
        out.push('\n');
        for line in hit.text.lines() {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
    }
    if let Some(limit) = limit
        && total > limit
    {
        out.push_str(&format!(
            "!truncated: {shown} of {total} matches; raise --limit for the rest\n"
        ));
    }
    if error_files > 0 {
        out.push_str(&format!(
            "!errors: {error_files} file(s) with syntax errors; matches there may be incomplete\n"
        ));
    }
    if skipped_files > 0 {
        out.push_str(&format!(
            "!skipped: {skipped_files} file(s) could not be read; matches there are missing\n"
        ));
    }
    if total == 0 {
        for hint in hints {
            out.push_str(hint);
        }
    }
    print!("{out}");
}
