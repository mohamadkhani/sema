//! Handle parsing and resolution, shared by every command that takes a
//! `<file>::<symbol>` target.
//!
//! A handle is only a query: resolution always re-parses the file, so no
//! session state is needed. The content hash printed by `show` pins the
//! declaration a later `apply` was aimed at.

use std::path::{Path, PathBuf};

use tree_sitter::Node;

use crate::fail::{Failure, Result};
use crate::source::{self, Source};
use crate::tree::{self, Entry};

pub fn split_target<'a>(target: &'a str, file: Option<&'a Path>) -> Result<(PathBuf, String)> {
    match file {
        Some(path) => Ok((path.to_path_buf(), target.to_string())),
        None => target.split_once("::").map_or_else(
            || {
                Err(Failure::usage(
                    "expected <file>::<symbol>, or --in <file> <symbol>",
                ))
            },
            |(path, symbol)| Ok((PathBuf::from(path), symbol.to_string())),
        ),
    }
}

/// `Foo.total:42` -> (`Foo.total`, Some(42))
pub fn split_line_hint(symbol: &str) -> (&str, Option<usize>) {
    if let Some((head, tail)) = symbol.rsplit_once(':')
        && let Ok(line) = tail.parse::<usize>()
        && !head.is_empty()
    {
        return (head, Some(line));
    }
    (symbol, None)
}

pub fn matches_symbol(sym: &str, query: &str) -> bool {
    sym == query || sym.ends_with(&format!(".{query}"))
}

/// Every declaration in the file, in walk order.
pub fn declarations<'t>(src: &'t Source) -> Vec<(Entry, Node<'t>)> {
    let mut all: Vec<(Entry, Node)> = Vec::new();
    tree::walk(
        src.tree.root_node(),
        src.bytes(),
        src.lang,
        None,
        &mut |entry, node| all.push((entry.clone(), node)),
    );
    all
}

/// Declarations matching `query`, narrowed by `line_hint` when given.
///
/// The result keeps walk order; no sorting or deduplication happens here
/// because callers report ambiguity and ordering differently.
pub fn resolve_all<'t>(
    src: &'t Source,
    query: &str,
    line_hint: Option<usize>,
) -> Vec<(Entry, Node<'t>)> {
    declarations(src)
        .into_iter()
        .filter(|(entry, _)| matches_symbol(&entry.sym, query))
        .filter(|(entry, _)| match line_hint {
            Some(line) => entry.start_line <= line && line <= entry.end_line,
            None => true,
        })
        .collect()
}

/// Content hash of the whole declaration, independent of `--sig` and
/// `--context`, so it stays the stable identity of the target across edits.
pub fn symbol_hash(src: &Source, entry: &Entry) -> String {
    source::short_hash(&src.bytes()[entry.start_byte..entry.end_byte])
}
