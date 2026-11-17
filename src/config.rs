//! Project configuration from `.codec.toml`.
//!
//! The file names the per-language check and format commands. Every field is
//! optional; an unknown key is a usage error so a typo never silently disables
//! a command. Discovery walks up from a starting directory, so a command can
//! be run from anywhere inside the project.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::fail::{Failure, Result, USAGE};
use crate::lang::Lang;

pub const FILE_NAME: &str = ".codec.toml";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub rust: Option<LanguageConfig>,
    #[serde(default)]
    pub java: Option<LanguageConfig>,
    #[serde(default)]
    pub typescript: Option<LanguageConfig>,
    #[serde(default)]
    pub tsx: Option<LanguageConfig>,
    #[serde(default)]
    pub javascript: Option<LanguageConfig>,
    #[serde(default)]
    pub go: Option<LanguageConfig>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageConfig {
    /// Command that reports diagnostics, e.g. `cargo check --message-format=json`.
    #[serde(default)]
    pub check: Option<String>,
    /// Command that formats one file, e.g. `rustfmt --emit stdout`.
    #[serde(default)]
    pub format: Option<String>,
}

impl Config {
    /// Walk up from `start` to the filesystem root and return the first
    /// `.codec.toml`, together with the directory that anchors its relative
    /// paths.
    pub fn find(start: &Path) -> Result<Option<Located>> {
        // Relative paths are relative to the process cwd; canonicalize before
        // walking so `src/a.rs` does not produce an empty directory at the top
        // of the walk.
        let directory = if start.is_dir() {
            start
        } else {
            start.parent().unwrap_or_else(|| Path::new("."))
        };
        let directory = fs::canonicalize(directory).unwrap_or_else(|_| {
            std::env::current_dir()
                .map(|cwd| cwd.join(directory))
                .unwrap_or_else(|_| directory.to_path_buf())
        });
        let mut current = Some(directory);

        while let Some(dir) = current {
            let candidate = dir.join(FILE_NAME);
            if candidate.is_file() {
                return Ok(Some(load(&dir, &candidate)?));
            }
            current = dir.parent().map(Path::to_path_buf);
        }
        Ok(None)
    }

    pub fn language(&self, lang: Lang) -> Option<&LanguageConfig> {
        match lang {
            Lang::Java => self.java.as_ref(),
            Lang::Rust => self.rust.as_ref(),
            Lang::TypeScript => self.typescript.as_ref(),
            Lang::Tsx => self.tsx.as_ref(),
            Lang::JavaScript => self.javascript.as_ref(),
            Lang::Go => self.go.as_ref(),
        }
    }

    /// The configured command for one language and one job. `check` reads the
    /// check command today; `apply --verify` will read the format command.
    pub fn command(&self, lang: Lang, kind: CommandKind) -> Option<&str> {
        let config = self.language(lang)?;
        match kind {
            CommandKind::Check => config.check.as_deref(),
            CommandKind::Format => config.format.as_deref(),
        }
    }
}

#[derive(Clone, Copy)]
pub enum CommandKind {
    Check,
    Format,
}

/// A parsed configuration and the directory it lives in.
pub struct Located {
    pub config: Config,
    /// Absolute directory holding the file; relative command paths resolve here.
    pub dir: PathBuf,
    /// The `.codec.toml` path itself.
    pub path: PathBuf,
}

fn load(dir: &Path, candidate: &Path) -> Result<Located> {
    let text = fs::read_to_string(candidate).map_err(|err| {
        Failure::new(USAGE, format!("cannot read {}: {err}", candidate.display()))
    })?;
    let config: Config = toml::from_str(&text)
        .map_err(|err| Failure::new(USAGE, format!("invalid {}: {err}", candidate.display())))?;

    // Commands run with this directory as their working directory, and
    // diagnostics are made relative to it, so an absolute spelling keeps both
    // independent of the caller's current directory.
    let dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let path = dir.join(FILE_NAME);
    Ok(Located { config, dir, path })
}
