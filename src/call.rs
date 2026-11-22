//! Callers and callees: the reference scan restricted to call positions.
//!
//! A call graph built from syntax alone is approximate. Overloads, trait
//! dispatch, function pointers, and macros can all produce an edge the parser
//! cannot see; every result says so. Cross-file callee resolution is a
//! deliberate non-goal for M4, so a callee declared in another file stays a
//! bare `guess` name instead of an invented handle.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::fail::{Failure, Result};
use crate::handle;
use crate::lang::{Capability, Lang};
use crate::refs::{self, Label, Ref, Resolved, Stats};
use crate::source::Source;
use crate::tree::Entry;

const SYNTAX_ONLY: &str = "!syntax-only: call edges are approximate; overloads, trait or interface dispatch, function pointers, inheritance, and macros can break them";

/// `codec callers <target> [--depth N] [--root PATH] [--receiver NAME]`.
pub fn run_callers(target: &str, depth: usize, root: &Path, receiver: Option<&str>) -> Result<()> {
    check_depth(depth)?;
    if receiver.is_some_and(|name| name.trim().is_empty()) {
        return Err(Failure::usage("--receiver must not be empty"));
    }
    let start = refs::resolve(target, None)?;
    let lang = start.src.lang;
    require_calls(lang, "callers")?;

    let mut queue: VecDeque<(usize, Resolved)> = VecDeque::new();
    let mut expanded: HashSet<(PathBuf, usize)> = HashSet::new();
    let mut rows: BTreeMap<(PathBuf, usize), Row> = BTreeMap::new();
    let mut stats = Stats::default();

    expanded.insert(key(&start.src.path, start.entry.start_byte));
    queue.push_back((0, start));

    while let Some((hop, resolved)) = queue.pop_front() {
        let (refs, scan) = refs::find_refs(&resolved, root, None)?;
        stats.scanned += scan.scanned;
        stats.parsed += scan.parsed;
        stats.error_files.extend(scan.error_files);
        stats.skipped_files.extend(scan.skipped_files);

        for reference in refs {
            if !reference.call {
                continue;
            }
            let next = if hop + 1 < depth {
                reference
                    .enclosing
                    .clone()
                    .map(|enclosing| (reference.path.clone(), enclosing))
            } else {
                None
            };

            rows.entry((reference.path.clone(), reference.start))
                .or_insert(Row { hop, reference });

            if let Some((path, enclosing)) = next
                && expanded.insert(key(&path, enclosing.start_byte))
            {
                queue.push_back((hop + 1, Resolved::from_entry(&path, enclosing)?));
            }
        }
    }

    let mut rows: Vec<Row> = rows.into_values().collect();
    rows.sort_by(|a, b| {
        a.hop
            .cmp(&b.hop)
            .then_with(|| a.reference.path.cmp(&b.reference.path))
            .then_with(|| a.reference.start.cmp(&b.reference.start))
    });

    // The graph matches callee names, so a `--receiver` filter is what makes a
    // name like `of` answerable; it reports how much it dropped.
    let total = rows.len();
    if let Some(name) = receiver {
        rows.retain(|row| row.reference.receiver.as_deref() == Some(name));
    }
    let dropped = total - rows.len();

    let (exact, guess) = count_labels(rows.iter().map(|row| row.reference.label));
    let mut out = String::new();
    for row in &rows {
        out.push_str(&"  ".repeat(row.hop));
        out.push_str(&row.reference.render());
        if let Some(receiver) = &row.reference.receiver {
            out.push_str(" on ");
            out.push_str(receiver);
        }
        out.push('\n');
    }
    let mut summary = format!("!callers: {exact} exact, {guess} guess");
    match receiver {
        Some(name) => summary.push_str(&format!("; {dropped} dropped by --receiver {name}")),
        None => {
            let grouped = group_receivers(&rows);
            if !grouped.is_empty() {
                summary.push_str(&format!("; receivers: {grouped}"));
            }
        }
    }
    out.push_str(&summary);
    out.push('\n');
    out.push_str(SYNTAX_ONLY);
    out.push('\n');
    refs::scan_markers(&mut out, &stats, lang, root);

    print!("{out}");
    Ok(())
}

/// `List 39, Map 10, - 2` in descending count order for the summary line.
/// Empty when no call site spells a receiver; `-` counts unqualified calls.
fn group_receivers(rows: &[Row]) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for row in rows {
        *counts
            .entry(row.reference.receiver.as_deref().unwrap_or("-"))
            .or_default() += 1;
    }
    if counts.keys().all(|name| *name == "-") {
        return String::new();
    }
    let mut grouped: Vec<(&str, usize)> = counts.into_iter().collect();
    grouped.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    grouped
        .iter()
        .map(|(name, count)| format!("{name} {count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `codec callees <target> [--depth N] [--root PATH]`.
pub fn run_callees(target: &str, depth: usize, root: &Path) -> Result<()> {
    check_depth(depth)?;
    let start = refs::resolve(target, None)?;
    let lang = start.src.lang;
    require_calls(lang, "callees")?;
    // The root still validates the same way as `refs`. Callees run on the
    // target's own file, so the scan count is that file, not the root's size.
    refs::target_paths(lang, root, None)?;
    let mut stats = Stats {
        scanned: 1,
        ..Stats::default()
    };

    let mut cache = Cache::default();
    let mut queue: VecDeque<(usize, PathBuf, Entry)> = VecDeque::new();
    let mut expanded: HashSet<(PathBuf, usize)> = HashSet::new();
    let mut rows: BTreeMap<(PathBuf, usize, String), CalleeRow> = BTreeMap::new();

    let Resolved { src, entry, .. } = start;
    let start_path = src.path.clone();
    expanded.insert(key(&start_path, entry.start_byte));
    cache.sources.insert(start_path.clone(), src);
    queue.push_back((0, start_path, entry));

    while let Some((hop, path, entry)) = queue.pop_front() {
        if !cache.ensure(&path, &mut stats) {
            continue;
        }
        if cache
            .sources
            .get(&path)
            .is_some_and(|src| src.error_count() > 0)
        {
            continue;
        }

        let calls = {
            let src = cache.sources.get(&path).expect("source was loaded");
            refs::call_sites(src, &entry)
        };
        let decls = cache.declarations(&path);

        for call in calls {
            let src = cache.sources.get(&path).expect("source was loaded");
            let constructor = is_constructor(src, call.start, call.end);
            let mut matches: Vec<&Entry> = decls
                .iter()
                .filter(|decl| decl.label != "impl" && refs::last_segment(&decl.sym) == call.name)
                .collect();
            if constructor {
                // A Java class and its constructor share a name. The call
                // names the type, so keep the type-like declaration.
                matches.retain(|decl| is_type_like(decl.label));
            } else {
                matches.retain(|decl| decl.label != "ctor");
            }
            // A type-like declaration only names a callee when the call is a
            // constructor (`new Thing()`); a plain call named like a type is
            // not a resolved edge.
            let resolved = if matches.len() == 1 && callable(matches[0].label) {
                let decl = Entry::clone(matches[0]);
                (!is_type_like(decl.label) || constructor).then_some(decl)
            } else {
                None
            };

            let src = cache.sources.get(&path).expect("source was loaded");
            let (label, callee) = match &resolved {
                Some(decl) => (
                    refs::label_for(decl, src, call.start, call.uncertain),
                    format!("{}::{}:{}", path.display(), decl.sym, decl.start_line),
                ),
                None => (Label::Guess, call.name.clone()),
            };

            let next = if hop + 1 < depth { resolved } else { None };

            let mut call = call;
            call.label = label;
            rows.entry((call.path.clone(), call.start, callee.clone()))
                .or_insert(CalleeRow {
                    hop,
                    reference: call,
                    callee,
                });

            if let Some(next) = next {
                let next_path = path.clone();
                if expanded.insert(key(&next_path, next.start_byte)) {
                    queue.push_back((hop + 1, next_path, next));
                }
            }
        }
    }

    let mut rows: Vec<CalleeRow> = rows.into_values().collect();
    rows.sort_by(|a, b| {
        a.hop
            .cmp(&b.hop)
            .then_with(|| a.reference.path.cmp(&b.reference.path))
            .then_with(|| a.reference.start.cmp(&b.reference.start))
            .then_with(|| a.callee.cmp(&b.callee))
    });

    let (exact, guess) = count_labels(rows.iter().map(|row| row.reference.label));
    let mut out = String::new();
    for row in &rows {
        out.push_str(&"  ".repeat(row.hop));
        out.push_str(&row.reference.render());
        out.push_str(" -> ");
        out.push_str(&row.callee);
        out.push('\n');
    }
    out.push_str(&format!("!callees: {exact} exact, {guess} guess\n"));
    out.push_str(SYNTAX_ONLY);
    out.push('\n');
    refs::scan_markers(&mut out, &stats, lang, root);

    print!("{out}");
    Ok(())
}

struct Row {
    hop: usize,
    reference: Ref,
}

struct CalleeRow {
    hop: usize,
    reference: Ref,
    callee: String,
}

fn check_depth(depth: usize) -> Result<()> {
    if depth == 0 {
        return Err(Failure::usage("--depth must be at least 1"));
    }
    Ok(())
}

/// A language without call positions cannot answer a call-graph question. Fail
/// loudly and point at the command that does work, instead of printing an
/// empty graph.
fn require_calls(lang: Lang, command: &str) -> Result<()> {
    if lang.supports(Capability::Calls) {
        return Ok(());
    }
    let mut failure = lang.unsupported(Capability::Calls, command);
    failure
        .msg
        .push_str("\nuse `codec refs <target>` for syntax-only reference sites in this language");
    Err(failure)
}

fn count_labels(labels: impl Iterator<Item = Label>) -> (usize, usize) {
    let mut exact = 0;
    let mut guess = 0;
    for label in labels {
        match label {
            Label::Exact => exact += 1,
            Label::Guess => guess += 1,
        }
    }
    (exact, guess)
}

/// Canonical file plus start byte identifies a declaration across hops, even
/// when the walker spelled the same path differently.
fn key(path: &Path, start: usize) -> (PathBuf, usize) {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    (canonical, start)
}

fn is_type_like(label: &str) -> bool {
    matches!(
        label,
        "class"
            | "interface"
            | "enum"
            | "record"
            | "annotation"
            | "struct"
            | "trait"
            | "union"
            | "type"
    )
}

fn callable(label: &str) -> bool {
    matches!(label, "fn" | "method" | "ctor") || is_type_like(label)
}

/// True when the call at `start..end` is a constructor expression, the only
/// call position where a type-like declaration is the callee.
fn is_constructor(src: &Source, start: usize, end: usize) -> bool {
    let mut node = src
        .tree
        .root_node()
        .descendant_for_byte_range(start, end)
        .unwrap_or_else(|| src.tree.root_node());
    loop {
        let Some(parent) = node.parent() else {
            return false;
        };
        match (src.lang, parent.kind()) {
            (Lang::Java, "object_creation_expression") => {
                return parent
                    .child_by_field_name("type")
                    .is_some_and(|ty| ty.start_byte() <= start && end <= ty.end_byte());
            }
            (Lang::Java, "method_invocation" | "field_access")
            | (Lang::Rust, "call_expression" | "field_expression" | "scoped_identifier") => {
                return false;
            }
            _ => node = parent,
        }
    }
}

/// Parsed files, kept for the whole run. A file is parsed at most once and its
/// declarations are collected at most once.
#[derive(Default)]
struct Cache {
    sources: HashMap<PathBuf, Source>,
    failed: HashSet<PathBuf>,
    declarations: HashMap<PathBuf, Vec<Entry>>,
}

impl Cache {
    /// Load one file, counting a syntax error or read failure exactly once.
    fn ensure(&mut self, path: &Path, stats: &mut Stats) -> bool {
        if self.sources.contains_key(path) || self.failed.contains(path) {
            return self.sources.contains_key(path);
        }
        match Source::load(path) {
            Ok(src) => {
                if src.error_count() > 0 {
                    stats.error_files.insert(path.to_path_buf());
                }
                self.sources.insert(path.to_path_buf(), src);
                true
            }
            Err(_) => {
                stats.skipped_files.insert(path.to_path_buf());
                self.failed.insert(path.to_path_buf());
                false
            }
        }
    }

    fn declarations(&mut self, path: &Path) -> Vec<Entry> {
        if !self.declarations.contains_key(path) {
            let decls = self
                .sources
                .get(path)
                .map(|src| {
                    handle::declarations(src)
                        .into_iter()
                        .map(|(entry, _)| entry)
                        .collect()
                })
                .unwrap_or_default();
            self.declarations.insert(path.to_path_buf(), decls);
        }
        self.declarations.get(path).cloned().unwrap_or_default()
    }
}
