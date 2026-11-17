//! `codec init`: write a starter `.codec.toml` for the languages under a path.
//!
//! Configuration is optional for every command except `check` and
//! `apply --verify`; this command only removes the guesswork of writing the
//! first file. It never creates or modifies anything else.

use std::fs;
use std::path::{Path, PathBuf};

use crate::fail::{Failure, IO, Result, USAGE};
use crate::lang::Lang;
use crate::project::collect_paths;

const HEADER: &str = "\
# codec configuration.
#
# Every other command works without this file. `check` and `apply --verify`
# need a `check` command; `apply` uses `format` when present, otherwise its
# built-in formatter.
#
# Commands run through `sh -c` from this directory. `{file}` is replaced with
# the file being checked or formatted.
";

const JAVA_STYLE: &str = "clang-format '-style={BasedOnStyle: LLVM, IndentWidth: 4, ColumnLimit: 100}' -assume-filename={file}";

pub fn run(path: &Path, force: bool) -> Result<()> {
    let root = if path.is_file() {
        path.parent().unwrap_or_else(|| Path::new("."))
    } else if path.is_dir() {
        path
    } else {
        return Err(Failure::not_found(format!(
            "no such path: {}",
            path.display()
        )));
    };

    let files: Vec<PathBuf> = if path.is_file() {
        vec![path.to_path_buf()]
    } else {
        collect_paths(root)
    };
    let detected: Vec<(Lang, usize)> = Lang::ALL
        .into_iter()
        .map(|lang| {
            let count = files
                .iter()
                .filter(|file| Lang::from_path(file) == Some(lang))
                .count();
            (lang, count)
        })
        .filter(|(_, count)| *count > 0)
        .collect();

    if detected.is_empty() {
        return Err(Failure::not_found(format!(
            "no supported files under {}; nothing written",
            path.display()
        )));
    }

    let config_path = root.join(".codec.toml");
    if config_path.exists() && !force {
        return Err(Failure::new(
            USAGE,
            format!(
                "{} already exists; pass --force to overwrite\nnothing was written",
                config_path.display()
            ),
        ));
    }

    let mut text = String::from(HEADER);
    let mut names = Vec::new();

    for (lang, count) in detected {
        let name = lang.name();
        let (check, format) = match lang {
            Lang::Rust => (
                "cargo check --quiet --message-format=json".to_string(),
                "rustfmt --edition 2024 --emit stdout".to_string(),
            ),
            Lang::Java => {
                let style = if root.join(".clang-format").is_file() {
                    "clang-format -style=file -assume-filename={file}"
                } else {
                    JAVA_STYLE
                };
                (
                    "javac -Xlint:all -d target/codec-check {file}".to_string(),
                    style.to_string(),
                )
            }
            Lang::TypeScript | Lang::Tsx => (
                "npx tsc --noEmit".to_string(),
                "prettier --stdin-filepath {file}".to_string(),
            ),
            Lang::JavaScript => (
                "npx eslint .".to_string(),
                "prettier --stdin-filepath {file}".to_string(),
            ),
            Lang::Go => ("go vet ./...".to_string(), "gofmt".to_string()),
        };
        text.push_str(&format!(
            "\n# Detected: {count} {name} file(s).\n# Replace these with the project's own commands if needed.\n[{name}]\ncheck = \"{check}\"\nformat = \"{format}\"\n"
        ));
        names.push(name);
    }

    fs::write(&config_path, text).map_err(|err| {
        Failure::new(
            IO,
            format!(
                "cannot write {}: {err}\nnothing was written",
                config_path.display()
            ),
        )
    })?;

    println!("wrote {} ({})", config_path.display(), names.join(", "));
    Ok(())
}
