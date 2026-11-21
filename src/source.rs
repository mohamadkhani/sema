use std::fs;
use std::path::{Path, PathBuf};

use tree_sitter::{Parser, Tree};

use crate::fail::{Failure, Result, USAGE};
use crate::lang::Lang;
use crate::revision::Revision;

/// A parsed file: text, tree, and a short content hash.
pub struct Source {
    pub path: PathBuf,
    pub text: String,
    pub lang: Lang,
    pub tree: Tree,
    pub hash: String,
}

impl Source {
    pub fn load(path: &Path) -> Result<Self> {
        ensure_supported(path)?;
        let text = fs::read_to_string(path)
            .map_err(|e| Failure::not_found(format!("cannot read {}: {e}", path.display())))?;
        Self::parse(path, text)
    }

    /// Load from the working tree, or read the blob from a git revision.
    pub fn load_at(path: &Path, revision: Option<&Revision>) -> Result<Self> {
        match revision {
            Some(revision) => {
                ensure_supported(path)?;
                let text = revision.read(path)?;
                Self::parse(path, text)
            }
            None => Self::load(path),
        }
    }

    /// Parse text that is not on disk, such as a proposed transaction result.
    pub fn parse(path: &Path, text: String) -> Result<Self> {
        let lang = ensure_supported(path)?;

        let mut parser = Parser::new();
        parser.set_language(&lang.language()).map_err(|e| {
            Failure::new(USAGE, format!("cannot load {} grammar: {e}", lang.name()))
        })?;
        let tree = parser
            .parse(&text, None)
            .ok_or_else(|| Failure::new(USAGE, "parser returned no tree"))?;

        let hash = short_hash(text.as_bytes());
        Ok(Self {
            path: path.to_path_buf(),
            text,
            lang,
            tree,
            hash,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }

    /// Number of `ERROR` / `MISSING` nodes. Zero means a clean parse.
    pub fn error_count(&self) -> usize {
        count_errors(self.tree.root_node())
    }
}

fn ensure_supported(path: &Path) -> Result<Lang> {
    Lang::from_path(path).ok_or_else(|| {
        Failure::new(
            USAGE,
            format!(
                "unsupported file type: {}\nsupported: {}",
                path.display(),
                Lang::supported_extensions().join(" ")
            ),
        )
    })
}

fn count_errors(node: tree_sitter::Node) -> usize {
    let mut count = usize::from(node.is_error() || node.is_missing());
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        count += count_errors(child);
    }
    count
}

pub fn short_hash(bytes: &[u8]) -> String {
    let digest = blake3::hash(bytes);
    digest.to_hex()[..8].to_string()
}
