//! Project-level skeleton: every supported file under a path, grouped by
//! directory, with an optional sample of its declarations.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;
use rayon::prelude::*;

use crate::fail::{Failure, Result};
use crate::lang::Lang;
use crate::revision::{Kind, Revision};
use crate::source::Source;
use crate::tree::{self, Entry};

pub struct Options<'a> {
    /// How many declaration levels to print under each file. `0` means files
    /// only. Counts include declarations below the printed depth.
    pub depth: usize,
    /// Labels to keep, e.g. `method,fn`. Counts follow the filter.
    pub kinds: Option<Vec<&'a str>>,
    pub pretty: bool,
}

pub fn run(root: &Path, opts: &Options, revision: Option<&Revision>) -> Result<()> {
    let kind = match revision {
        Some(revision) => revision.kind(root),
        None => {
            if root.is_file() {
                Some(Kind::File)
            } else if root.is_dir() {
                Some(Kind::Dir)
            } else {
                None
            }
        }
    };
    let single = kind == Some(Kind::File);
    if kind.is_none() {
        return Err(match revision {
            Some(revision) => revision.missing(root),
            None => Failure::not_found(format!("no such path: {}", root.display())),
        });
    }

    let paths: Vec<PathBuf> = if single {
        vec![root.to_path_buf()]
    } else {
        match revision {
            Some(revision) => revision.list_files(root)?,
            None => collect_paths(root),
        }
    };

    // Parsing dominates the cost, and files are independent.
    let rows: Vec<(PathBuf, Vec<Entry>, usize, usize)> = paths
        .par_iter()
        .filter_map(|path| {
            let src = Source::load_at(path, revision).ok()?;
            let errors = src.error_count();
            let mut shown = Vec::new();
            let mut count = 0;
            tree::walk(
                src.tree.root_node(),
                src.bytes(),
                src.lang,
                None,
                &mut |entry, _| {
                    if let Some(kinds) = &opts.kinds
                        && !kinds.contains(&entry.label)
                    {
                        return;
                    }
                    count += 1;
                    if entry.depth < opts.depth {
                        shown.push(entry.clone());
                    }
                },
            );
            Some((path.clone(), shown, count, errors))
        })
        .collect();

    let mut root_dir = Dir::default();
    let root_label = root.display().to_string();
    for (path, decls, count, errors) in rows {
        let base = if single {
            path.parent().unwrap_or(Path::new(""))
        } else {
            root
        };
        let rel = path.strip_prefix(base).unwrap_or(&path);
        insert(&mut root_dir, rel, decls, count, errors);
    }

    let totals = root_dir.totals();
    let mut out = String::new();
    out.push_str(&format!("{} @ {}\n", root_label, totals.summary()));
    render_dir(&root_dir, 1, opts, &mut out);
    print!("{out}");
    Ok(())
}

pub(crate) fn collect_paths(root: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for entry in WalkBuilder::new(root).build() {
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let path = entry.into_path();
        if Lang::from_path(&path).is_none() {
            continue;
        }
        paths.push(path);
    }
    paths.sort();
    paths
}

#[derive(Default)]
struct Dir {
    dirs: BTreeMap<String, Dir>,
    files: Vec<FileRow>,
}

struct FileRow {
    name: String,
    /// Declarations printed under this file, already limited by `--depth`.
    decls: Vec<Entry>,
    /// Every declaration in the file, including those below the printed depth.
    count: usize,
    errors: usize,
}

#[derive(Default, Clone, Copy)]
struct Totals {
    files: usize,
    decls: usize,
    errors: usize,
}

impl Totals {
    fn summary(&self) -> String {
        let mut out = format!(
            "{} {}, {} {}",
            self.files,
            plural(self.files, "file", "files"),
            self.decls,
            plural(self.decls, "decl", "decls"),
        );
        if self.errors > 0 {
            out.push_str(&format!(
                ", {} {}",
                self.errors,
                plural(self.errors, "error", "errors")
            ));
        }
        out
    }
}

fn plural(count: usize, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 { one } else { many }
}

impl Dir {
    fn totals(&self) -> Totals {
        let mut totals = Totals::default();
        for file in &self.files {
            totals.files += 1;
            totals.decls += file.count;
            totals.errors += file.errors;
        }
        for dir in self.dirs.values() {
            let nested = dir.totals();
            totals.files += nested.files;
            totals.decls += nested.decls;
            totals.errors += nested.errors;
        }
        totals
    }
}

fn insert(dir: &mut Dir, rel: &Path, decls: Vec<Entry>, count: usize, errors: usize) {
    let Some(name) = rel.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let parent = rel.parent().unwrap_or(Path::new(""));

    let mut current = dir;
    for component in parent.components() {
        let key = component.as_os_str().to_string_lossy().to_string();
        current = current.dirs.entry(key).or_default();
    }

    current.files.push(FileRow {
        name: name.to_string(),
        decls,
        count,
        errors,
    });
}

fn render_dir(dir: &Dir, level: usize, opts: &Options, out: &mut String) {
    let indent = "  ".repeat(level);
    for (name, sub) in &dir.dirs {
        out.push_str(&format!("{indent}{name}/ @ {}\n", sub.totals().summary()));
        render_dir(sub, level + 1, opts, out);
    }
    let mut files: Vec<&FileRow> = dir.files.iter().collect();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    for file in files {
        let mut line = format!(
            "{indent}{} ({} {}",
            file.name,
            file.count,
            plural(file.count, "decl", "decls")
        );
        if file.errors > 0 {
            line.push_str(&format!(", !{}", file.errors));
        }
        line.push_str(")\n");
        out.push_str(&line);
        for decl in &file.decls {
            out.push_str(&decl.render_indented(level + 1 + decl.depth, opts.pretty));
            out.push('\n');
        }
    }
}
