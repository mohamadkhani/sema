mod apply;
mod call;
mod check;
mod config;
mod fail;
mod find;
mod handle;
mod init;
mod lang;
mod modules;
mod outline;
mod project;
mod refs;
mod revision;
mod show;
mod source;
mod tree;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::builder::styling::{AnsiColor, Effects, Styles};
use clap::{Parser, Subcommand};

use crate::fail::Result;
use crate::lang::Lang;

/// Help and error colors. Icons stay plain; hues carry the structure.
const STYLES: Styles = Styles::styled()
    .header(AnsiColor::Cyan.on_default().effects(Effects::BOLD))
    .usage(AnsiColor::Cyan.on_default().effects(Effects::BOLD))
    .literal(AnsiColor::Yellow.on_default().effects(Effects::BOLD))
    .placeholder(AnsiColor::Green.on_default())
    .valid(AnsiColor::Green.on_default().effects(Effects::BOLD))
    .invalid(AnsiColor::Red.on_default().effects(Effects::BOLD))
    .error(AnsiColor::Red.on_default().effects(Effects::BOLD));

/// Structural code navigation for agents.
///
/// Output is line-oriented and stable: the second field is a symbol path,
/// not a line number, so it survives edits.
#[derive(Parser)]
#[command(name = "codec", version, about, long_about = None, styles = STYLES)]
struct Cli {
    /// Human-readable output (adds indentation hints and full symbol paths).
    #[arg(long, global = true)]
    pretty: bool,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List supported languages.
    Langs,

    /// Print a file's declaration skeleton.
    Outline {
        /// File to outline.
        path: PathBuf,
        /// Maximum container depth.
        #[arg(long, value_name = "N")]
        depth: Option<usize>,
        /// Only these labels, comma separated: class,method,field,fn,impl,...
        #[arg(long, value_name = "LABELS")]
        kind: Option<String>,
        /// Read the file at this git revision instead of the working tree.
        #[arg(long, value_name = "REV")]
        rev: Option<String>,
    },

    /// Print a project skeleton: files, directories, and sampled declarations.
    Tree {
        /// Directory or file to summarize.
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Declaration levels printed under each file; 0 means files only.
        #[arg(long, default_value_t = 1, value_name = "N")]
        depth: usize,
        /// Only these labels, comma separated.
        #[arg(long, value_name = "LABELS")]
        kind: Option<String>,
        /// Read the tree at this git revision instead of the working tree.
        #[arg(long, value_name = "REV")]
        rev: Option<String>,
    },

    /// Print one declaration by handle.
    Show {
        /// `<file>::<symbol>` or `<symbol>` when `--in` is given.
        /// A trailing line hint disambiguates overloads: `Foo.total:42`.
        target: String,
        /// File to read the symbol from.
        #[arg(long = "in", value_name = "FILE")]
        file: Option<PathBuf>,
        /// Signature only, without the body.
        #[arg(long)]
        sig: bool,
        /// Extra lines of surrounding context.
        #[arg(long, default_value_t = 0, value_name = "N")]
        context: usize,
        /// Read the file at this git revision instead of the working tree.
        #[arg(long, value_name = "REV")]
        rev: Option<String>,
    },

    /// Search for a structural pattern.
    Find {
        /// Pattern with metavariables, e.g. `foo($A)` or `fn $F($$$A) { $$$B }`.
        pattern: String,
        /// File or directory to search.
        #[arg(long = "in", default_value = ".", value_name = "PATH")]
        in_path: PathBuf,
        /// Only search this language.
        #[arg(long, value_name = "L")]
        lang: Option<Lang>,
        /// Stop after N matches.
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
        /// Search the files at this git revision instead of the working tree.
        #[arg(long, value_name = "REV")]
        rev: Option<String>,
    },

    /// List reference sites for a declaration, labelled exact or guess.
    Refs {
        /// `<file>::<symbol>`, with an optional `:LINE` hint.
        target: String,
        /// Directory or file to search.
        #[arg(long, default_value = ".", value_name = "PATH")]
        root: PathBuf,
        /// Read the tree at this git revision instead of the working tree.
        #[arg(long, value_name = "REV")]
        rev: Option<String>,
    },

    /// List call sites that call a declaration, following callers up to --depth hops.
    Callers {
        /// `<file>::<symbol>`, with an optional `:LINE` hint.
        target: String,
        /// Graph hops: 1 is direct callers, 2 includes callers of callers.
        #[arg(long, default_value_t = 1, value_name = "N")]
        depth: usize,
        /// Directory or file to search.
        #[arg(long, default_value = ".", value_name = "PATH")]
        root: PathBuf,
        /// Keep only call sites whose receiver is spelled as NAME.
        #[arg(long, value_name = "NAME")]
        receiver: Option<String>,
    },

    /// List calls made inside a declaration, following same-file callees up to --depth hops.
    Callees {
        /// `<file>::<symbol>`, with an optional `:LINE` hint.
        target: String,
        /// Graph hops: 1 is direct calls, 2 includes calls made by those callees.
        #[arg(long, default_value_t = 1, value_name = "N")]
        depth: usize,
        /// Directory or file to search.
        #[arg(long, default_value = ".", value_name = "PATH")]
        root: PathBuf,
    },

    /// Run the configured check, or a tree-sitter syntax check with --parse-only.
    Check {
        /// Files or directories to check.
        paths: Vec<PathBuf>,
        /// Report tree-sitter syntax errors without reading .codec.toml.
        #[arg(long)]
        parse_only: bool,
    },

    /// Write a starter .codec.toml for the languages under PATH.
    Init {
        /// Directory or file to inspect.
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Overwrite an existing .codec.toml.
        #[arg(long)]
        force: bool,
    },

    /// Apply a YAML transaction of structural edits as one atomic change.
    Apply {
        /// Transaction file; `-` reads stdin.
        #[arg(default_value = "-")]
        path: PathBuf,
        /// Print a unified diff and write nothing.
        #[arg(long)]
        dry_run: bool,
        /// Skip the language formatter.
        #[arg(long)]
        no_fmt: bool,
        /// Run the configured check after writing and roll back on errors.
        #[arg(long)]
        verify: bool,
        /// Rejected: `apply` edits the working tree only.
        #[arg(long, value_name = "REV")]
        rev: Option<String>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.cmd {
        Cmd::Langs => run_langs(cli.pretty),
        Cmd::Outline {
            path,
            depth,
            kind,
            rev,
        } => revision::Revision::optional(rev.as_deref())
            .and_then(|rev| outline::run(&path, depth, kind.as_deref(), cli.pretty, rev.as_ref())),
        Cmd::Tree {
            path,
            depth,
            kind,
            rev,
        } => revision::Revision::optional(rev.as_deref()).and_then(|rev| {
            let kinds = kind.as_deref().map(|k| {
                k.split(',')
                    .map(str::trim)
                    .filter(|k| !k.is_empty())
                    .collect::<Vec<_>>()
            });
            let options = project::Options {
                depth,
                kinds,
                pretty: cli.pretty,
            };
            project::run(&path, &options, rev.as_ref())
        }),
        Cmd::Show {
            target,
            file,
            sig,
            context,
            rev,
        } => revision::Revision::optional(rev.as_deref()).and_then(|rev| {
            show::run(
                &target,
                file.as_deref(),
                sig,
                context,
                cli.pretty,
                rev.as_ref(),
            )
        }),
        Cmd::Find {
            pattern,
            in_path,
            lang,
            limit,
            rev,
        } => revision::Revision::optional(rev.as_deref())
            .and_then(|rev| find::run(&pattern, &in_path, lang, limit, cli.pretty, rev.as_ref())),
        Cmd::Refs { target, root, rev } => revision::Revision::optional(rev.as_deref())
            .and_then(|rev| refs::run(&target, &root, rev.as_ref())),
        Cmd::Callers {
            target,
            depth,
            root,
            receiver,
        } => call::run_callers(&target, depth, &root, receiver.as_deref()),
        Cmd::Callees {
            target,
            depth,
            root,
        } => call::run_callees(&target, depth, &root),
        Cmd::Check { paths, parse_only } => check::run(&paths, parse_only),
        Cmd::Init { path, force } => init::run(&path, force),
        Cmd::Apply {
            path,
            dry_run,
            no_fmt,
            verify,
            rev,
        } => apply::run(&path, dry_run, no_fmt, verify, rev.as_deref()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            // `apply --verify` reports on stdout; an empty message would print
            // a stray blank line on stderr.
            if !err.msg.is_empty() {
                eprintln!("{err}");
            }
            ExitCode::from(err.code as u8)
        }
    }
}

fn run_langs(pretty: bool) -> Result<()> {
    for lang in Lang::ALL {
        let capabilities = lang.capabilities().names().join(",");
        if pretty {
            println!(
                "{:<12} {:<14} {}",
                lang.name(),
                lang.extensions().join(","),
                capabilities
            );
        } else {
            println!(
                "{}:{} {}",
                lang.name(),
                lang.extensions().join(","),
                capabilities
            );
        }
    }
    Ok(())
}
