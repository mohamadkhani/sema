//! `codec init`: write a starter `.codec.toml` for the languages under a path.
//!
//! Configuration is optional for every command except `check` and
//! `apply --verify`; this command only removes the guesswork of writing the
//! first file. It never creates or modifies anything else.
//!
//! Every `check` and `format` it writes is a guess from the build files it
//! finds: a Gradle or Maven build drives the Java check when one exists, a
//! configured Java formatter wins over the clang-format fallback, and every
//! guess is labelled in a comment saying what to edit.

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

/// Java's build tool, from the build files at or above the root.
enum BuildTool {
    Gradle,
    Maven,
}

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

    // Build-tool and formatter detection is shared by the languages that need
    // it; `canonicalize` so an ancestor search works from any root spelling.
    let search_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let build = find_build(&search_root);

    let mut text = String::from(HEADER);
    let mut names = Vec::new();
    let mut detections: Vec<String> = Vec::new();

    for (lang, count) in detected {
        let name = lang.name();
        let mut notes: Vec<String> = Vec::new();
        let (check, format) = match lang {
            Lang::Rust => {
                notes.push(
                    "Guess: cargo is the build tool; rustfmt reads the nearest rustfmt.toml."
                        .to_string(),
                );
                (
                    "cargo check --quiet --message-format=json".to_string(),
                    "rustfmt --edition 2024 --emit stdout".to_string(),
                )
            }
            Lang::Java => {
                let (check, check_note, check_tag) = java_check(&search_root, build.as_ref());
                let (format, format_note, format_tag) = java_format(&search_root, build.as_ref());
                notes.extend(check_note);
                notes.extend(format_note);
                detections.extend([check_tag, format_tag]);
                (check, format)
            }
            Lang::TypeScript | Lang::Tsx => {
                notes.push(
                    "Guess: tsc uses the project's tsconfig; it is a whole-project check."
                        .to_string(),
                );
                notes.push("Guess: prettier reads the project's prettier config.".to_string());
                (
                    "npx tsc --noEmit".to_string(),
                    "prettier --stdin-filepath {file}".to_string(),
                )
            }
            Lang::JavaScript => {
                notes.push(
                    "Guess: eslint uses the project's config; it is a whole-project check."
                        .to_string(),
                );
                notes.push("Guess: prettier reads the project's prettier config.".to_string());
                (
                    "npx eslint .".to_string(),
                    "prettier --stdin-filepath {file}".to_string(),
                )
            }
            Lang::Go => {
                notes.push("Guess: go vet runs over the whole module.".to_string());
                ("go vet ./...".to_string(), "gofmt".to_string())
            }
        };
        text.push_str(&format!("\n# Detected: {count} {name} file(s).\n"));
        for note in &notes {
            text.push_str(&format!("# {note}\n"));
        }
        text.push_str(&format!(
            "[{name}]\ncheck = {}\nformat = {}\n",
            toml_string(&check),
            toml_string(&format)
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
    if detections.is_empty() {
        println!(
            "check and format are guesses (generic tool defaults); edit them in {}",
            config_path.display()
        );
    } else {
        println!(
            "check and format are guesses (detected: {}); edit them in {}",
            detections.join(", "),
            config_path.display()
        );
    }
    Ok(())
}

/// The Java `check` command and the comment above it: the project's own build
/// tool when one exists, javac without a classpath otherwise.
fn java_check(root: &Path, build: Option<&(PathBuf, BuildTool)>) -> (String, Vec<String>, String) {
    let Some((dir, tool)) = build else {
        return (
            "javac -Xlint:all -d target/codec-check {file}".to_string(),
            vec![
                "Guess: no Gradle or Maven build was found. javac on one file cannot see"
                    .to_string(),
                "the project's dependencies: add the classpath (-cp ...) or replace this"
                    .to_string(),
                "with the project's build command. Without it every import fails and".to_string(),
                "`apply --verify` rolls the edit back.".to_string(),
            ],
            "no build tool (javac fallback, needs -cp)".to_string(),
        );
    };

    let prefix = match relative_up(root, dir) {
        Some(rel) => format!("cd {rel} && "),
        None => String::new(),
    };
    let (tool_name, command) = match tool {
        BuildTool::Gradle => {
            let wrapper = if dir.join("gradlew").is_file() {
                "./gradlew"
            } else {
                "gradle"
            };
            (
                "Gradle",
                format!("{prefix}{wrapper} compileJava --console=plain -q"),
            )
        }
        BuildTool::Maven => {
            let wrapper = if dir.join("mvnw").is_file() {
                "./mvnw"
            } else {
                "mvn"
            };
            ("Maven", format!("{prefix}{wrapper} -q compile"))
        }
    };
    let build_file = ["build.gradle.kts", "build.gradle", "pom.xml"]
        .iter()
        .find(|name| dir.join(name).is_file())
        .copied()
        .unwrap_or("the build file");
    (
        command,
        vec![
            format!("Guess: the project builds with {tool_name} ({build_file}); check is the"),
            "whole-project compile and cannot use `{file}`. Replace it with the project's"
                .to_string(),
            "own verification task if it has one.".to_string(),
        ],
        format!("{tool_name} build ({build_file})"),
    )
}

/// google-java-format reads a file, so a body is staged through a temp file;
/// the formatted copy is the result.
const GOOGLE_JAVA_FORMAT: &str = "t=\"${TMPDIR:-/tmp}/codec-format-$$.java\"; cat > \"$t\" && google-java-format \"$t\"; s=$?; rm -f \"$t\"; exit $s";

/// The Java `format` command and the comment above it: the project's own
/// formatter when one is configured, clang-format only as a fallback.
fn java_format(root: &Path, build: Option<&(PathBuf, BuildTool)>) -> (String, Vec<String>, String) {
    let config_files: Vec<PathBuf> = build
        .map(|(dir, _)| {
            ["build.gradle.kts", "build.gradle", "pom.xml"]
                .iter()
                .map(|name| dir.join(name))
                .collect()
        })
        .unwrap_or_default();
    let build_text: String = config_files
        .iter()
        .filter_map(|file| fs::read_to_string(file).ok())
        .collect::<Vec<_>>()
        .join("\n");

    if ["google-java-format", "googleJavaFormat", "fmt-maven-plugin"]
        .iter()
        .any(|marker| build_text.contains(marker))
    {
        return (
            GOOGLE_JAVA_FORMAT.to_string(),
            vec![
                "Guess: the build configures google-java-format, so the clang-format".to_string(),
                "fallback is not used. google-java-format reads a file, so the body is".to_string(),
                "staged through a temp file; its CLI must be on PATH (edit this to the".to_string(),
                "`java -jar ...` form if you run the jar).".to_string(),
            ],
            "google-java-format".to_string(),
        );
    }
    if build_text.contains("spotless") {
        return (
            "cat".to_string(),
            vec![
                "Guess: the build configures Spotless, which reformats in place and".to_string(),
                "cannot run as codec's stdin/stdout `format`. `cat` passes the body".to_string(),
                "through unchanged, so `apply` never runs clang-format over".to_string(),
                "Spotless-owned code. Format with the project's spotless task after".to_string(),
                "`apply`, or use `apply --no-fmt`.".to_string(),
            ],
            "spotless".to_string(),
        );
    }
    if find_upward(root, &[".clang-format", "_clang-format"]).is_some() {
        return (
            "clang-format -style=file -assume-filename={file}".to_string(),
            vec!["Guess: a project .clang-format was found; clang-format reads it.".to_string()],
            ".clang-format".to_string(),
        );
    }
    (
        "clang-format '-style={BasedOnStyle: LLVM, IndentWidth: 4, ColumnLimit: 100}' -assume-filename={file}".to_string(),
        vec![
            "Guess: no project formatter was found, so this falls back to clang-format"
                .to_string(),
            "with codec's built-in 4-space Java style. Replace it with the project's"
                .to_string(),
            "formatter if there is one: a fallback rewrite will not match it.".to_string(),
        ],
        "clang-format fallback".to_string(),
    )
}

/// The nearest ancestor directory holding a build file, with its tool.
fn find_build(start: &Path) -> Option<(PathBuf, BuildTool)> {
    let mut current = Some(start);
    while let Some(dir) = current {
        if ["gradlew", "build.gradle.kts", "build.gradle"]
            .iter()
            .any(|name| dir.join(name).is_file())
        {
            return Some((dir.to_path_buf(), BuildTool::Gradle));
        }
        if ["mvnw", "pom.xml"]
            .iter()
            .any(|name| dir.join(name).is_file())
        {
            return Some((dir.to_path_buf(), BuildTool::Maven));
        }
        current = dir.parent();
    }
    None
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

/// The `..`-style path from `root` up to its ancestor `ancestor`, or `None`
/// when they are the same directory.
fn relative_up(root: &Path, ancestor: &Path) -> Option<String> {
    let rest = root.strip_prefix(ancestor).ok()?;
    let depth = rest.components().count();
    if depth == 0 {
        return None;
    }
    Some("../".repeat(depth).trim_end_matches('/').to_string())
}

/// A TOML basic string.
fn toml_string(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}
