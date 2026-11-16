use std::path::Path;

use tree_sitter::Node;

use crate::fail::{Failure, Result};
use crate::handle;
use crate::source::Source;
use crate::tree::Entry;

pub fn run(
    target: &str,
    file: Option<&Path>,
    sig: bool,
    context: usize,
    pretty: bool,
) -> Result<()> {
    let (path, symbol) = handle::split_target(target, file)?;
    let src = Source::load(&path)?;

    let (query, line_hint) = handle::split_line_hint(&symbol);

    let mut matches = handle::resolve_all(&src, query, line_hint);

    if matches.is_empty() {
        let errors = src.error_count();
        if errors > 0 {
            return Err(Failure::new(
                crate::fail::PARSE,
                format!(
                    "symbol not found: {query}\nfile has {errors} syntax error(s); structural lookup is unreliable"
                ),
            ));
        }
        return Err(not_found(query, &handle::declarations(&src)));
    }
    if matches.len() > 1 {
        matches.sort_by_key(|(entry, _)| entry.start_byte);
        let mut msg = format!("ambiguous: {query} matches {} symbols\n", matches.len());
        for (entry, _) in matches.iter().take(10) {
            msg.push_str(&format!(
                "  {}::{}{:<6}  {}\n",
                path.display(),
                entry.sym,
                line_suffix(entry),
                entry.display
            ));
        }
        msg.push_str("retry with a line hint, e.g. ");
        msg.push_str(&format!(
            "{}::{}:{}",
            path.display(),
            matches[0].0.sym,
            matches[0].0.start_line
        ));
        return Err(Failure::not_found(msg));
    }

    let (entry, node) = &matches[0];

    let (start_byte, end_byte) = if sig {
        // Keep the opening brace so the line reads like real code.
        let end = node
            .child_by_field_name("body")
            .map(|body| {
                let brace = body.start_byte();
                if src.bytes().get(brace) == Some(&b'{') {
                    brace + 1
                } else {
                    brace
                }
            })
            .unwrap_or(entry.end_byte);
        (entry.start_byte, end)
    } else {
        (entry.start_byte, entry.end_byte)
    };

    let (start_byte, end_byte) = if context > 0 {
        expand_lines(src.bytes(), start_byte, end_byte, context)
    } else {
        (start_byte, end_byte)
    };

    let text = &src.text[start_byte..end_byte];
    let start_line = byte_to_line(src.bytes(), start_byte);

    let mut out = String::new();
    out.push_str(&format!(
        "{}::{}:{} @{}-{} #{}\n",
        src.path.display(),
        entry.sym,
        entry_range(start_line, text),
        start_byte,
        end_byte,
        handle::symbol_hash(&src, entry)
    ));

    if pretty {
        for (offset, line) in text.lines().enumerate() {
            out.push_str(&format!("{:>5} | {}\n", start_line + offset, line));
        }
    } else {
        out.push_str(text);
        if !text.ends_with('\n') {
            out.push('\n');
        }
    }

    print!("{out}");
    Ok(())
}

fn line_suffix(entry: &Entry) -> String {
    if entry.start_line == entry.end_line {
        format!(":{}", entry.start_line)
    } else {
        format!(":{}-{}", entry.start_line, entry.end_line)
    }
}

fn entry_range(start_line: usize, text: &str) -> String {
    let end_line = start_line + text.lines().count().saturating_sub(1);
    if start_line == end_line {
        format!("{start_line}")
    } else {
        format!("{start_line}-{end_line}")
    }
}

fn not_found(query: &str, all: &[(Entry, Node)]) -> Failure {
    let mut msg = format!("symbol not found: {query}\n");
    if !all.is_empty() {
        msg.push_str("available:");
        for (entry, _) in all.iter().take(12) {
            msg.push_str(&format!(" {}", entry.sym));
        }
        msg.push('\n');
    }
    Failure::not_found(msg)
}

fn byte_to_line(bytes: &[u8], byte: usize) -> usize {
    bytes[..byte].iter().filter(|&&b| b == b'\n').count() + 1
}

/// Grow `[start, end)` to whole lines, plus `pad` extra lines on each side.
fn expand_lines(bytes: &[u8], start: usize, end: usize, pad: usize) -> (usize, usize) {
    let mut new_start = start;
    for _ in 0..=pad {
        if new_start == 0 {
            break;
        }
        match bytes[..new_start - 1].iter().rposition(|&b| b == b'\n') {
            Some(pos) => new_start = pos + 1,
            None => {
                new_start = 0;
                break;
            }
        }
    }

    let mut new_end = end;
    for _ in 0..=pad {
        match bytes[new_end..].iter().position(|&b| b == b'\n') {
            Some(pos) => new_end += pos + 1,
            None => {
                new_end = bytes.len();
                break;
            }
        }
    }

    (new_start, new_end)
}
