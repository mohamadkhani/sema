//! Read-only access to a git revision.
//!
//! `--rev` reads blobs with `git cat-file` and file lists with `git ls-tree`.
//! Nothing here writes: no checkout, no index update, and no change to the
//! working tree.

use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};

use crate::fail::{Failure, Result};
use crate::lang::Lang;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Dir,
}

/// A resolved git revision plus the repository and directory paths needed to
/// map a command-line path onto it.
#[derive(Clone, Debug)]
pub struct Revision {
    /// The spelling the caller used, kept for error messages.
    name: String,
    /// The full commit object id.
    commit: String,
    /// Absolute repository root.
    root: PathBuf,
    /// Absolute current directory.
    cwd: PathBuf,
}

impl Revision {
    pub fn optional(name: Option<&str>) -> Result<Option<Self>> {
        name.map(Self::resolve).transpose()
    }

    /// Resolve any expression `git rev-parse` accepts. A missing revision or a
    /// directory outside a repository is a usage error (exit 2).
    pub fn resolve(name: &str) -> Result<Self> {
        let cwd = std::env::current_dir()
            .map_err(|err| Failure::usage(format!("cannot read the current directory: {err}")))?;
        let cwd = std::fs::canonicalize(&cwd).unwrap_or(cwd);

        let root = git_output(&cwd, ["rev-parse", "--show-toplevel"])
            .map_err(|err| Failure::usage(format!("cannot run git for --rev {name}: {err}")))?;
        if !root.status.success() {
            return Err(Failure::usage(format!(
                "--rev {name} needs a git repository"
            )));
        }
        let root = PathBuf::from(String::from_utf8_lossy(&root.stdout).trim());
        let root = std::fs::canonicalize(&root).unwrap_or(root);

        let spec = format!("{name}^{{commit}}");
        let commit = git_output(&root, ["rev-parse", "--verify", "--quiet", &spec])
            .map_err(|err| Failure::usage(format!("cannot run git for --rev {name}: {err}")))?;
        if !commit.status.success() {
            return Err(Failure::usage(format!("unknown revision: {name}")));
        }
        let commit = String::from_utf8_lossy(&commit.stdout).trim().to_string();

        Ok(Self {
            name: name.to_string(),
            commit,
            root,
            cwd,
        })
    }

    /// Classify a path at the revision. `None` means the path is absent.
    pub fn kind(&self, path: &Path) -> Option<Kind> {
        self.locate_kind(path).map(|(_, kind)| kind)
    }

    /// Read the blob at `path`. A path absent from the revision is exit 1.
    pub fn read(&self, path: &Path) -> Result<String> {
        let mut git_error = None;
        for repo in self.candidates(path) {
            let mut spec = OsString::from(&self.commit);
            spec.push(":");
            spec.push(repo.as_os_str());

            let output = git_output(
                &self.root,
                vec![OsString::from("cat-file"), OsString::from("blob"), spec],
            );
            match output {
                Ok(output) if output.status.success() => {
                    return String::from_utf8(output.stdout).map_err(|_| {
                        Failure::not_found(format!(
                            "cannot read {} at {}: content is not UTF-8",
                            path.display(),
                            self.name
                        ))
                    });
                }
                Ok(_) => {}
                Err(err) => git_error = Some(err),
            }
        }

        match git_error {
            Some(err) => Err(Failure::not_found(format!(
                "cannot read {} at {}: {err}",
                path.display(),
                self.name
            ))),
            None => Err(self.missing(path)),
        }
    }

    /// Every supported file at or below `path`, with the path spelled the way
    /// the caller asked. A file yields itself; a directory is listed through
    /// `git ls-tree`, so ignored and untracked files never appear.
    pub fn list_files(&self, path: &Path) -> Result<Vec<PathBuf>> {
        let (repo, kind) = self.locate_kind(path).ok_or_else(|| self.missing(path))?;
        match kind {
            Kind::File => return Ok(vec![path.to_path_buf()]),
            Kind::Dir => {}
        }

        let mut args = vec![
            OsString::from("ls-tree"),
            OsString::from("-r"),
            OsString::from("--name-only"),
            OsString::from("-z"),
            OsString::from(&self.commit),
        ];
        if !repo.as_os_str().is_empty() {
            args.push(OsString::from("--"));
            args.push(repo.as_os_str().to_owned());
        }

        let output = git_output(&self.root, args).map_err(|err| {
            Failure::not_found(format!(
                "cannot list {} at {}: {err}",
                path.display(),
                self.name
            ))
        })?;
        if !output.status.success() {
            return Err(self.missing(path));
        }

        let mut files = Vec::new();
        for raw in output.stdout.split(|byte| *byte == 0) {
            if raw.is_empty() {
                continue;
            }
            let file = PathBuf::from(String::from_utf8_lossy(raw).as_ref());
            let suffix = if repo.as_os_str().is_empty() {
                file.as_path()
            } else {
                file.strip_prefix(&repo).unwrap_or(&file)
            };
            let display = path.join(suffix);
            if Lang::from_path(&display).is_some() {
                files.push(display);
            }
        }
        files.sort();
        Ok(files)
    }

    /// True when both spellings name the same file at this revision.
    pub fn same_file(&self, a: &Path, b: &Path) -> bool {
        match (self.locate(a), self.locate(b)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    /// A path relative to the current directory wins; otherwise the same path
    /// is tried relative to the repository root.
    fn locate(&self, path: &Path) -> Option<PathBuf> {
        self.locate_kind(path).map(|(repo, _)| repo)
    }

    fn locate_kind(&self, path: &Path) -> Option<(PathBuf, Kind)> {
        self.candidates(path)
            .into_iter()
            .find_map(|repo| self.kind_of(&repo).map(|kind| (repo, kind)))
    }

    /// Repository-relative spellings to try, in order, without checking which
    /// one exists. `read` uses this directly so a common file costs one git
    /// process instead of a type probe followed by a blob read.
    fn candidates(&self, path: &Path) -> Vec<PathBuf> {
        if path.is_absolute() {
            return self.absolute_path(path).into_iter().collect();
        }

        let mut out = Vec::new();
        let cwd = self.cwd.strip_prefix(&self.root).unwrap_or(Path::new(""));
        if let Some(local) = normalize(&cwd.join(path)) {
            out.push(local);
        }
        if let Some(at_root) = normalize(path)
            && !out.contains(&at_root)
        {
            out.push(at_root);
        }
        out
    }

    fn absolute_path(&self, path: &Path) -> Option<PathBuf> {
        let absolute = normalize(path)?;
        absolute
            .strip_prefix(&self.root)
            .ok()
            .map(Path::to_path_buf)
    }

    fn kind_of(&self, repo: &Path) -> Option<Kind> {
        if repo.as_os_str().is_empty() {
            return Some(Kind::Dir);
        }
        let mut spec = OsString::from(&self.commit);
        spec.push(":");
        spec.push(repo.as_os_str());

        let output = git_output(
            &self.root,
            vec![OsString::from("cat-file"), OsString::from("-t"), spec],
        )
        .ok()?;
        if !output.status.success() {
            return None;
        }
        match String::from_utf8_lossy(&output.stdout).trim() {
            "blob" => Some(Kind::File),
            "tree" => Some(Kind::Dir),
            _ => None,
        }
    }

    fn missing(&self, path: &Path) -> Failure {
        Failure::not_found(format!("no such path at {}: {}", self.name, path.display()))
    }
}

/// Lexical normalization. `..` may not climb above the path's starting point,
/// so a caller cannot escape the repository with a relative path.
fn normalize(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::Normal(part) => out.push(part),
            Component::RootDir | Component::Prefix(_) => out.push(component.as_os_str()),
        }
    }
    Some(out)
}

fn git_output<I, S>(dir: &Path, args: I) -> std::io::Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        // Read-only commands must not take the index lock either.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
}
