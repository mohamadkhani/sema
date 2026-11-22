//! Reference sites for one declaration, each labelled `exact` or `guess`.
//!
//! # What `exact` means
//!
//! `codec` has no name or type resolution. A row is `exact` only when all of
//! the following hold, and `guess` otherwise:
//!
//! 1. The reference is in the same file as the target declaration. A
//!    cross-file reference is always `guess`: without an index or a resolver,
//!    a text match in another file proves nothing.
//! 2. The target is type-like (`class`, `interface`, `enum`, `record`,
//!    `annotation`, `struct`, `trait`, `union`, `type`), or it is a top-level
//!    free Rust function (`fn` whose symbol path has no container). Methods,
//!    constructors, fields, constants, modules, macros, and impls are always
//!    `guess`.
//! 3. Exactly one declaration in that file carries the same last-segment
//!    name. An `impl` block has no name of its own: its symbol comes from the
//!    type it implements, so it is not counted as a second declaration.
//! 4. No binding of that name can shadow the reference. The check is
//!    conservative and scope based: a binding at or before the reference in
//!    any declaration that encloses it (including an impl's generic
//!    parameters) makes it `guess`. Bindings cover Rust `let` patterns,
//!    function and closure parameters, `for` and `match` patterns, `if let`
//!    patterns, type parameters, const generics, and local items; and Java
//!    formal parameters, local variables, enhanced-for variables, catch
//!    parameters, lambda parameters, resources, type parameters, and local
//!    classes. A binding in a sibling declaration or after the reference is
//!    unaffected. Binding sites themselves are declarations, not references,
//!    and are never listed.
//! 5. The file has no `use`/`import`/`package` statement mentioning the name
//!    and no glob import. An import is not a use site, and it can also change
//!    which symbol the name means.
//! 6. The occurrence is the right node kind for the target category and is
//!    not a declaration's own name, an import or attribute, a member access, a
//!    qualified path, or a token inside a macro.
//!
//! This rule is deliberately conservative. It cannot see overloads, trait
//! dispatch, function pointers, macros, or a field access that happens to
//! share the name, so a syntax-only call graph is approximate by nature.
//! Treat `guess` as "a text match worth checking", never as a resolved edge.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use tree_sitter::Node;

use crate::fail::{Failure, PARSE, Result, USAGE};
use crate::handle;
use crate::lang::{ExactRule, Lang};
use crate::modules::{self, ModuleGraph};
use crate::project::collect_paths;
use crate::revision::{Kind, Revision};
use crate::source::Source;
use crate::tree::{Entry, squash};

/// The confidence carried by one row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Label {
    Exact,
    Guess,
}

impl Label {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Guess => "guess",
        }
    }
}

/// One reference site, with everything needed to render it or to build a call
/// graph from it later.
#[derive(Debug, Clone)]
pub struct Ref {
    pub path: PathBuf,
    pub start: usize,
    pub end: usize,
    /// 1-based line of `start`.
    pub line: usize,
    pub enclosing: Option<Entry>,
    pub label: Label,
    /// True when the occurrence is in a call position. `callers`/`callees`
    /// filter on this; `refs` does not print it.
    pub call: bool,
    /// A qualified path (`module::name`) or a token inside a macro: the name
    /// may mean something else, so it can never be `exact`.
    pub uncertain: bool,
    /// The identifier text at `start..end`. `callees` names the callee from it
    /// without re-reading the file.
    pub name: String,
    /// The receiver spelled at a call site: `List` in `List.of(x)`, `a.b` in
    /// `a.b.of(x)`. `None` for an unqualified call or a constructor.
    pub receiver: Option<String>,
}

impl Ref {
    pub(crate) fn render(&self) -> String {
        format!(
            "{}::{}:{} @{}-{} {}",
            self.path.display(),
            self.enclosing
                .as_ref()
                .map_or("-", |entry| entry.sym.as_str()),
            self.line,
            self.start,
            self.end,
            self.label.as_str()
        )
    }
}

/// How much work one `find_refs` call did. The counts stay available to the
/// caller even though only the error and skip counts are printed today.
#[derive(Default, Debug)]
pub struct Stats {
    /// Candidate files of the target language.
    pub scanned: usize,
    /// Files that contained the name and were parsed.
    pub parsed: usize,
    /// Parsed files with syntax errors; their references may be missing.
    pub error_files: BTreeSet<PathBuf>,
    /// Files that could not be read.
    pub skipped_files: BTreeSet<PathBuf>,
}

/// A resolved target: the parsed file, its declaration entry, and the node's
/// byte range. The range is kept separate so a later command can re-find the
/// node without re-running the ambiguity checks.
pub struct Resolved {
    pub src: Source,
    pub entry: Entry,
    pub node_start: usize,
    pub node_end: usize,
}

/// Resolve `<file>::<symbol>[:line]` to exactly one declaration.
pub fn resolve(target: &str, revision: Option<&Revision>) -> Result<Resolved> {
    let (path, symbol) = handle::split_target(target, None)?;
    let src = Source::load_at(&path, revision)?;

    let errors = src.error_count();
    if errors > 0 {
        return Err(parse_failure(&src.path, errors));
    }

    let (query, line_hint) = handle::split_line_hint(&symbol);
    let mut matches = handle::resolve_all(&src, query, line_hint);
    if matches.is_empty() {
        return Err(not_found(&src, query));
    }
    if matches.len() > 1 {
        return Err(ambiguous(&src.path, query, &mut matches));
    }

    let (entry, node) = matches.into_iter().next().expect("one match");
    Ok(Resolved {
        node_start: node.start_byte(),
        node_end: node.end_byte(),
        src,
        entry,
    })
}

impl Resolved {
    /// Rebuild a target from a declaration that is already unambiguous, such
    /// as a caller's enclosing entry. The file is reloaded and parsed, but the
    /// handle ambiguity checks are deliberately skipped: a byte range from the
    /// same scan names exactly the declaration it came from.
    pub fn from_entry(path: &Path, entry: Entry) -> Result<Self> {
        let src = Source::load(path)?;
        let errors = src.error_count();
        if errors > 0 {
            return Err(parse_failure(&src.path, errors));
        }
        Ok(Self {
            node_start: entry.start_byte,
            node_end: entry.end_byte,
            src,
            entry,
        })
    }
}

fn parse_failure(path: &Path, errors: usize) -> Failure {
    Failure::new(
        PARSE,
        format!(
            "cannot list references in {}: {errors} syntax error(s); a structural answer would be unreliable",
            path.display()
        ),
    )
}

fn not_found(src: &Source, query: &str) -> Failure {
    let all = handle::declarations(src);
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

fn ambiguous(path: &Path, query: &str, matches: &mut [(Entry, Node)]) -> Failure {
    matches.sort_by_key(|(entry, _)| entry.start_byte);
    let mut msg = format!("ambiguous: {query} matches {} symbols\n", matches.len());
    for (entry, _) in matches.iter().take(10) {
        msg.push_str(&format!(
            "  {}::{}{:<6}  {}\n",
            path.display(),
            entry.sym,
            entry.line_suffix(),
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
    Failure::not_found(msg)
}

/// Every supported file under `root` that can carry a reference in `lang`.
/// The root may be a file or a directory; a missing path is exit 1 and a file
/// of another language is exit 2, matching `refs` and `callers`.
pub(crate) fn target_paths(
    lang: Lang,
    root: &Path,
    revision: Option<&Revision>,
) -> Result<Vec<PathBuf>> {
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
    if kind.is_none() {
        return Err(match revision {
            Some(revision) => revision.missing(root),
            None => Failure::not_found(format!("no such path: {}", root.display())),
        });
    }
    if kind == Some(Kind::File) {
        match Lang::from_path(root) {
            None => {
                return Err(Failure::new(
                    USAGE,
                    format!(
                        "unsupported file type: {}\nsupported: {}",
                        root.display(),
                        Lang::supported_extensions().join(" ")
                    ),
                ));
            }
            Some(found) if found != lang => {
                return Err(Failure::new(
                    USAGE,
                    format!(
                        "{} is {}, not {}",
                        root.display(),
                        found.name(),
                        lang.name()
                    ),
                ));
            }
            _ => {}
        }
    }

    let mut paths: Vec<PathBuf> = if kind == Some(Kind::File) {
        vec![root.to_path_buf()]
    } else {
        match revision {
            Some(revision) => revision.list_files(root)?,
            None => collect_paths(root),
        }
    };
    paths.retain(|path| Lang::from_path(path) == Some(lang));
    paths.sort();
    Ok(paths)
}

/// Collect every reference to `target` under `root`, sorted by path and start
/// byte. Files of other languages are never scanned: a Rust symbol cannot be
/// referenced by Java code.
pub fn find_refs(
    target: &Resolved,
    root: &Path,
    revision: Option<&Revision>,
) -> Result<(Vec<Ref>, Stats)> {
    debug_assert!(
        target.entry.start_byte <= target.node_start && target.node_end <= target.entry.end_byte,
        "resolved node lies outside its declaration"
    );

    let lang = target.src.lang;
    let paths = target_paths(lang, root, revision)?;

    let name = last_segment(&target.entry.sym);
    let profile = lang.refs_profile();
    let allowed = allowed_kinds(profile, target.entry.label);
    // The module step is a real lookup through the target's tsconfig. When the
    // config is missing or unparsable this stays `None` and every row is
    // `guess`, which is the pre-#23 behaviour.
    let module = if profile.exact == ExactRule::Module {
        ModuleGraph::new(&target.src, &target.entry, revision)
    } else {
        None
    };

    let mut stats = Stats::default();
    let mut refs = Vec::new();

    for path in &paths {
        stats.scanned += 1;

        // The prefilter is per run, not a stored index: a file whose text does
        // not contain the name cannot contain a reference to it.
        let text = match revision {
            Some(revision) => revision.read(path).ok(),
            None => fs::read_to_string(path).ok(),
        };
        let Some(text) = text else {
            stats.skipped_files.insert(path.clone());
            continue;
        };

        let src = if text.contains(name) {
            Source::parse(path, text)?
        } else {
            // A renamed import or a renamed export can use the target without
            // spelling its declaration name. Parse files with an import and
            // keep only those whose import resolves to the target.
            let Some(module) = &module else {
                continue;
            };
            if !text.contains("import") {
                continue;
            }
            let candidate = Source::parse(path, text)?;
            let imported = modules::import_bindings(&candidate).iter().any(|import| {
                import.imported != "*"
                    && module.exports(&import.imported)
                    && module.resolves(path, import)
            });
            if !imported {
                continue;
            }
            candidate
        };
        stats.parsed += 1;
        if src.error_count() > 0 {
            stats.error_files.insert(path.clone());
            continue;
        }

        let decls: Vec<Entry> = handle::declarations(&src)
            .into_iter()
            .map(|(entry, _)| entry)
            .collect();
        let same_file = profile.exact == ExactRule::SameFile
            && match revision {
                Some(revision) => revision.same_file(path, &target.src.path),
                None => same_file(path, &target.src.path),
            };
        let imports = module
            .as_ref()
            .map(|_| modules::import_bindings(&src))
            .unwrap_or_default();

        // An import can rename the binding (`import { add as plus }`). Every
        // local name that binds one of the target's exports is a candidate
        // spelling, not only the declaration's own name.
        let mut needs = vec![name.to_string()];
        if let Some(module) = &module {
            for import in &imports {
                if import.local != name
                    && import.imported != "*"
                    && module.exports(&import.imported)
                {
                    needs.push(import.local.clone());
                }
            }
        }
        needs.sort();
        needs.dedup();

        for need in &needs {
            let facts = (profile.exact != ExactRule::None).then(|| file_facts(&src, need));
            for occurrence in occurrences(&src, need, allowed, is_type_like(target.entry.label)) {
                // A binding site (`let helper`, a parameter, a type parameter)
                // is a declaration, not a use. Listing it would invent a
                // reference.
                if facts
                    .as_ref()
                    .is_some_and(|facts| facts.is_binding(occurrence.start, occurrence.end))
                {
                    continue;
                }
                let uncertain = occurrence.uncertain;
                let enclosing = enclosing_entry(&decls, occurrence.start).cloned();
                let exact = match profile.exact {
                    ExactRule::SameFile => {
                        same_file
                            && facts.as_ref().is_some_and(|facts| {
                                facts.is_exact(&target.entry, occurrence.start, uncertain)
                            })
                    }
                    ExactRule::Module => module.as_ref().is_some_and(|module| {
                        import_resolves(module, path, need, &imports, &occurrence, facts.as_ref())
                    }),
                    ExactRule::None => false,
                };
                refs.push(Ref {
                    path: path.clone(),
                    start: occurrence.start,
                    end: occurrence.end,
                    line: occurrence.line,
                    enclosing,
                    label: if exact { Label::Exact } else { Label::Guess },
                    call: occurrence.call,
                    uncertain,
                    name: occurrence.name,
                    receiver: occurrence.receiver,
                });
            }
        }
    }

    refs.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.start.cmp(&b.start)));

    debug_assert!(stats.parsed <= stats.scanned);
    debug_assert!(
        refs.iter().all(|r| !r.call || r.enclosing.is_some()),
        "a call site always sits inside a declaration"
    );

    Ok((refs, stats))
}

/// A TypeScript reference is exact only when a single static import binds the
/// spelled name, the import resolves to the target file and exported name, the
/// occurrence is a plain identifier (not a member or property), and no local
/// binding shadows it.
fn import_resolves(
    module: &ModuleGraph,
    importer: &Path,
    name: &str,
    imports: &[modules::Import],
    occurrence: &Occurrence,
    facts: Option<&FileFacts>,
) -> bool {
    if occurrence.qualified || !matches!(occurrence.kind.as_str(), "identifier" | "type_identifier")
    {
        return false;
    }
    if facts.is_some_and(|facts| facts.is_shadowed(occurrence.start)) {
        return false;
    }
    let mut binding = imports.iter().filter(|import| import.local == name);
    let Some(import) = binding.next() else {
        return false;
    };
    if binding.next().is_some() {
        // Conflicting imports: refuse to pick one.
        return false;
    }
    module.resolves(importer, import)
}

/// Every call site inside one declaration's byte range in its own file, in
/// start-byte order. `find_refs` answers "who names this target", which cannot
/// answer "what does this declaration call": that needs every callee name, not
/// one. The rows carry the callee text in `name` and the declaration that owns
/// the call in `enclosing`.
pub(crate) fn call_sites(src: &Source, entry: &Entry) -> Vec<Ref> {
    let decls: Vec<Entry> = handle::declarations(src)
        .into_iter()
        .map(|(decl, _)| decl)
        .collect();
    let mut out = Vec::new();

    visit_all(src.tree.root_node(), &mut |node| {
        if node.start_byte() < entry.start_byte || node.start_byte() >= entry.end_byte {
            return;
        }
        if !matches!(
            node.kind(),
            "identifier" | "field_identifier" | "type_identifier"
        ) || !is_call_position(node, src.lang)
            || is_declaration_name(node, src.lang)
        {
            return;
        }
        let Some(name) = node_text(node, src.bytes()) else {
            return;
        };
        out.push(Ref {
            path: src.path.clone(),
            start: node.start_byte(),
            end: node.end_byte(),
            line: node.start_position().row + 1,
            enclosing: enclosing_entry(&decls, node.start_byte()).cloned(),
            label: Label::Guess,
            call: true,
            uncertain: is_qualified(node, src.lang) || is_inside_macro(node, src.lang),
            name: name.to_string(),
            receiver: call_receiver(node, src.bytes(), src.lang),
        });
    });

    out.sort_by_key(|reference| reference.start);
    out
}

pub fn run(target: &str, root: &Path, revision: Option<&Revision>) -> Result<()> {
    let resolved = resolve(target, revision)?;
    let (refs, stats) = find_refs(&resolved, root, revision)?;
    render(&refs, &stats, resolved.src.lang, root);
    Ok(())
}

fn render(refs: &[Ref], stats: &Stats, lang: Lang, root: &Path) {
    let mut out = String::new();
    for reference in refs {
        out.push_str(&reference.render());
        out.push('\n');
    }

    let exact = refs
        .iter()
        .filter(|reference| reference.label == Label::Exact)
        .count();
    let guess = refs.len() - exact;
    out.push_str(&format!("!refs: {exact} exact, {guess} guess\n"));
    let rule = match lang {
        Lang::Java => {
            "types can be exact under the same-file rule; methods, fields, constructors, and cross-file sites are guess until a language server resolves dispatch"
        }
        Lang::Rust => {
            "exact only for same-file, unique, unshadowed types and top-level free functions; methods, fields, and cross-file sites are guess"
        }
        Lang::TypeScript | Lang::Tsx => {
            "exact only when a static import resolves to the target file and exported name; same-file uses, barrel and wildcard re-exports, dynamic imports, and aliases outside tsconfig are guess"
        }
        _ => "every reference is guess; no resolution step is implemented for this language",
    };
    out.push_str(&format!("!labels ({}): {rule}\n", lang.name()));
    let syntax_only = match lang {
        Lang::Java | Lang::Rust => {
            "!syntax-only: exact means one same-file, unqualified declaration with no shadowing or import; everything else is guess\n"
        }
        Lang::TypeScript | Lang::Tsx => {
            "!syntax-only: exact means one static import that resolves to the target file and exported name; no type checker runs, so local uses and unresolved imports are guess\n"
        }
        _ => {
            "!syntax-only: no name resolution runs for this language; every row is a text match worth checking\n"
        }
    };
    out.push_str(syntax_only);
    scan_markers(&mut out, stats, lang, root);

    print!("{out}");
}

/// The trailing scan markers shared by `refs`, `callers`, and `callees`. A
/// call graph prints one set for the union of its hops, never one per hop.
pub(crate) fn scan_markers(out: &mut String, stats: &Stats, lang: Lang, root: &Path) {
    if !stats.error_files.is_empty() {
        out.push_str(&format!(
            "!errors: {} file(s) with syntax errors; references there may be missing\n",
            stats.error_files.len()
        ));
    }
    if !stats.skipped_files.is_empty() {
        out.push_str(&format!(
            "!skipped: {} file(s) could not be read\n",
            stats.skipped_files.len()
        ));
    }
    if stats.scanned == 0 {
        out.push_str(&format!(
            "!files: 0 supported {} files under {}\n",
            lang.name(),
            root.display()
        ));
    }
}

/// Last dot segment of a symbol path: `Display@Point.fmt` -> `fmt`.
pub(crate) fn last_segment(sym: &str) -> &str {
    sym.rsplit('.').next().unwrap_or(sym)
}

/// Node kinds that can carry a reference for one target category.
fn allowed_kinds(profile: crate::lang::RefProfile, label: &str) -> &'static [&'static str] {
    match label {
        "class" | "interface" | "enum" | "record" | "annotation" | "struct" | "trait" | "union"
        | "type" => profile.type_kinds,
        "fn" | "method" | "ctor" => profile.function_kinds,
        "field" | "const" | "static" | "variant" | "constant" | "var" => profile.field_kinds,
        _ => profile.other_kinds,
    }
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

/// A free Rust function is `fn` with no container in its symbol path. Methods
/// and trait items live under a container and are always a guess.
fn is_exact_target(entry: &Entry) -> bool {
    is_type_like(entry.label) || (entry.label == "fn" && !entry.sym.contains('.'))
}

/// Facts about the target's own file that the exact rule needs.
struct FileFacts {
    /// Declarations carrying the name. An impl block borrows the type's name
    /// but declares nothing of its own, so it does not count.
    named: usize,
    shadows: Vec<Shadow>,
    /// Every binding name range, used to exclude declaration sites from the
    /// reference list.
    bindings: Vec<Span>,
    imported: bool,
}

struct Shadow {
    start: usize,
    /// The innermost declaration that encloses the binding, as a byte range.
    scope: Option<(usize, usize)>,
    /// Rust items are visible through their whole block, even before their
    /// text. `let` and parameters only count from their position onward.
    hoisted: bool,
}

impl Shadow {
    fn reaches(&self, position: usize) -> bool {
        match self.scope {
            Some((start, end)) => start <= position && position < end,
            // A binding outside every declaration is treated as file-wide.
            None => true,
        }
    }
}

impl FileFacts {
    fn is_binding(&self, start: usize, end: usize) -> bool {
        self.bindings.contains(&(start, end))
    }

    fn is_exact(&self, target: &Entry, start: usize, uncertain: bool) -> bool {
        if uncertain || !is_exact_target(target) || self.named != 1 || self.imported {
            return false;
        }
        !self.is_shadowed(start)
    }

    fn is_shadowed(&self, start: usize) -> bool {
        self.shadows
            .iter()
            .any(|shadow| (shadow.hoisted || shadow.start <= start) && shadow.reaches(start))
    }
}

/// Apply the same exact rule to one occurrence of `target`'s name. `refs`
/// computes this while scanning; `callees` needs it for a resolved callee that
/// it found in an already-parsed file.
pub(crate) fn label_for(target: &Entry, src: &Source, start: usize, uncertain: bool) -> Label {
    let facts = file_facts(src, last_segment(&target.sym));
    if facts.is_exact(target, start, uncertain) {
        Label::Exact
    } else {
        Label::Guess
    }
}

fn file_facts(src: &Source, name: &str) -> FileFacts {
    let decls: Vec<Entry> = handle::declarations(src)
        .into_iter()
        .map(|(entry, _)| entry)
        .collect();
    let named = decls
        .iter()
        .filter(|entry| {
            entry.label != "impl" && entry.label != "ctor" && last_segment(&entry.sym) == name
        })
        .count();

    let mut shadows = Vec::new();
    let mut bindings = Vec::new();
    let mut imported = false;
    let is_ts = matches!(src.lang, Lang::TypeScript | Lang::Tsx);
    visit_all(src.tree.root_node(), &mut |node| {
        if is_import_node(node, src.lang) {
            if let Some(text) = node_text(node, src.bytes())
                && (text.contains(name) || is_glob_import(text))
            {
                imported = true;
            }
            return;
        }
        for (start, end) in binding_ranges(node, src.lang) {
            bindings.push((start, end));
            if node_text_range(src.bytes(), start, end) != Some(name) {
                continue;
            }
            // TypeScript bindings are scoped by block or function and are
            // visible through their whole scope, including before the
            // declaration. A later `let`/`var` still shadows the name.
            let (scope, hoisted) = if is_ts {
                (Some(ts_shadow_scope(node, src)), true)
            } else {
                (
                    enclosing_entry(&decls, start).map(|entry| (entry.start_byte, entry.end_byte)),
                    false,
                )
            };
            shadows.push(Shadow {
                start,
                scope,
                hoisted,
            });
        }

        // A type or function declared inside another declaration shadows the
        // outer name, but tree::walk only descends into containers, so a
        // local item is not in `decls`. Top-level items are declarations
        // (counted in `named`) and must not count as their own shadow.
        if is_local_item(node, src.lang)
            && !decls
                .iter()
                .any(|entry| entry.start_byte == node.start_byte())
            && let Some(name_node) = node.child_by_field_name("name")
        {
            let span = span(name_node);
            bindings.push(span);
            let scope = if is_ts {
                Some(ts_shadow_scope(node, src))
            } else {
                enclosing_entry(&decls, span.0).map(|entry| (entry.start_byte, entry.end_byte))
            };
            if node_text_range(src.bytes(), span.0, span.1) == Some(name) {
                shadows.push(Shadow {
                    start: span.0,
                    scope,
                    hoisted: true,
                });
            }
        }
    });

    FileFacts {
        named,
        shadows,
        bindings,
        imported,
    }
}

fn is_local_item(node: Node, lang: Lang) -> bool {
    matches!(
        (lang, node.kind()),
        (
            Lang::Rust,
            "struct_item"
                | "enum_item"
                | "union_item"
                | "trait_item"
                | "type_item"
                | "const_item"
                | "static_item"
                | "function_item"
        ) | (
            Lang::Java,
            "class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "record_declaration"
        ) | (
            Lang::TypeScript | Lang::Tsx,
            "class_declaration"
                | "abstract_class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "type_alias_declaration"
                | "function_declaration"
                | "generator_function_declaration"
        )
    )
}

/// A TypeScript binding is visible through its whole lexical scope, including
/// before its text. `let`/`const` use the enclosing block, `var` and parameters
/// use the enclosing function, and an unresolved ancestor falls back to the
/// whole file. Over-wide scopes only turn an `exact` row into `guess`.
fn ts_shadow_scope(node: Node, src: &Source) -> Span {
    let function_scoped = match node.kind() {
        "variable_declarator" => node
            .parent()
            .is_some_and(|parent| parent.kind() == "variable_declaration"),
        // A for-of/for-in head drops the declaration wrapper: `var`, `let`,
        // and `const` are anonymous children of `for_in_statement`.
        "for_in_statement" => for_head_is_var(node),
        "arrow_function" | "required_parameter" | "optional_parameter" | "type_parameter" => true,
        _ => false,
    };
    let kinds: &[&str] = if function_scoped {
        &[
            "function_declaration",
            "generator_function_declaration",
            "function_expression",
            "arrow_function",
            "method_definition",
        ]
    } else {
        &[
            "statement_block",
            "for_statement",
            "for_in_statement",
            "catch_clause",
            "switch_body",
            "class_body",
            "interface_body",
            "type_alias_declaration",
            "program",
        ]
    };
    let mut current = Some(node);
    while let Some(scope) = current {
        if kinds.contains(&scope.kind()) {
            return (scope.start_byte(), scope.end_byte());
        }
        current = scope.parent();
    }
    let root = src.tree.root_node();
    (root.start_byte(), root.end_byte())
}

fn for_head_is_var(node: Node) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|child| child.kind() == "var")
}

fn is_glob_import(text: &str) -> bool {
    text.contains("::*") || text.contains(".*")
}

fn is_import_node(node: Node, lang: Lang) -> bool {
    lang.refs_profile().import_kinds.contains(&node.kind())
}

fn node_text<'a>(node: Node, src: &'a [u8]) -> Option<&'a str> {
    node_text_range(src, node.start_byte(), node.end_byte())
}

fn node_text_range(src: &[u8], start: usize, end: usize) -> Option<&str> {
    std::str::from_utf8(&src[start..end]).ok()
}

/// A binding name, or any other node range, as `(start, end)` bytes.
type Span = (usize, usize);

/// Collect the byte range of every binding name this node introduces, if any.
fn binding_ranges(node: Node, lang: Lang) -> Vec<Span> {
    let mut out = Vec::new();
    match (lang, node.kind()) {
        (Lang::Rust, "let_declaration" | "for_expression" | "match_arm" | "let_condition") => {
            if let Some(pattern) = node.child_by_field_name("pattern") {
                collect_names(pattern, &mut out);
            }
        }
        (Lang::Rust, "function_item" | "function_signature_item") => {
            if let Some(parameters) = node.child_by_field_name("parameters") {
                rust_parameter_names(parameters, &mut out);
            }
        }
        (Lang::Rust, "closure_expression") => {
            if let Some(parameters) = node.child_by_field_name("parameters") {
                rust_closure_names(parameters, &mut out);
            }
        }
        (Lang::Rust, "type_parameter" | "const_parameter") => {
            name_or_first_identifier(node, &mut out);
        }
        (Lang::Rust, "constrained_type_parameter") => {
            if let Some(left) = node.child_by_field_name("left") {
                collect_names(left, &mut out);
            }
        }

        (
            Lang::Java,
            "formal_parameter"
            | "catch_formal_parameter"
            | "enhanced_for_statement"
            | "type_parameter"
            | "resource_declaration"
            | "instanceof_expression"
            | "type_pattern"
            | "record_pattern_component",
        ) => name_or_first_identifier(node, &mut out),
        (Lang::Java, "local_variable_declaration") => {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.kind() == "variable_declarator"
                    && let Some(name) = child.child_by_field_name("name")
                {
                    out.push(span(name));
                }
            }
        }
        (Lang::Java, "lambda_expression") => {
            if let Some(parameters) = node.child_by_field_name("parameters") {
                java_lambda_names(parameters, &mut out);
            }
        }

        (Lang::TypeScript | Lang::Tsx, "variable_declarator") => {
            if let Some(name) = node.child_by_field_name("name") {
                collect_names(name, &mut out);
            }
        }
        (Lang::TypeScript | Lang::Tsx, "required_parameter" | "optional_parameter") => {
            if let Some(pattern) = node.child_by_field_name("pattern") {
                collect_names(pattern, &mut out);
            }
        }
        // A single untyped arrow parameter is an `identifier`, not a
        // `required_parameter`; without this arm it neither shadows nor gets
        // excluded from the rows.
        (Lang::TypeScript | Lang::Tsx, "arrow_function") => {
            // An untyped single parameter has no wrapper node: the grammar
            // spells it `parameter: (identifier)`, not `parameters`.
            if let Some(parameter) = node
                .child_by_field_name("parameter")
                .or_else(|| node.child_by_field_name("parameters"))
                && parameter.kind() == "identifier"
            {
                out.push(span(parameter));
            }
        }
        (Lang::TypeScript | Lang::Tsx, "catch_clause") => {
            if let Some(parameter) = node.child_by_field_name("parameter") {
                collect_names(parameter, &mut out);
            }
        }
        (Lang::TypeScript | Lang::Tsx, "for_in_statement" | "for_statement") => {
            if let Some(left) = node.child_by_field_name("left") {
                collect_names(left, &mut out);
            }
        }
        (Lang::TypeScript | Lang::Tsx, "type_parameter") => {
            name_or_first_identifier(node, &mut out);
        }
        // Conditional-type `infer` names and mapped-type keys are bindings.
        // Neither has a `name` field, so take the first type identifier.
        (Lang::TypeScript | Lang::Tsx, "infer_type" | "mapped_type_clause") => {
            name_or_first_identifier(node, &mut out);
        }
        // An index signature's key is a parameter, not a reference row.
        (Lang::TypeScript | Lang::Tsx, "index_signature") => {
            name_or_first_identifier(node, &mut out);
        }
        _ => {}
    }
    out
}

fn rust_parameter_names(parameters: Node, out: &mut Vec<Span>) {
    let mut cursor = parameters.walk();
    for child in parameters.children(&mut cursor) {
        if child.kind() == "parameter"
            && let Some(pattern) = child.child_by_field_name("pattern")
        {
            collect_names(pattern, out);
        }
    }
}

fn rust_closure_names(parameters: Node, out: &mut Vec<Span>) {
    // Untyped closure parameters may be reference/mut/tuple patterns, not a
    // plain `parameter`; collect from every named child pattern.
    let mut cursor = parameters.walk();
    for child in parameters.children(&mut cursor) {
        if child.is_named() {
            collect_names(child, out);
        }
    }
}

fn java_lambda_names(parameters: Node, out: &mut Vec<Span>) {
    let mut cursor = parameters.walk();
    for child in parameters.children(&mut cursor) {
        match child.kind() {
            "identifier" => out.push(span(child)),
            "formal_parameter" => name_or_first_identifier(child, out),
            "inferred_parameters" => {
                let mut inner = child.walk();
                for parameter in child.children(&mut inner) {
                    if parameter.kind() == "identifier" {
                        out.push(span(parameter));
                    }
                }
            }
            _ => {}
        }
    }
}

fn name_or_first_identifier(node: Node, out: &mut Vec<Span>) {
    if let Some(name) = node.child_by_field_name("name") {
        out.push(span(name));
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if matches!(child.kind(), "identifier" | "type_identifier") {
            out.push(span(child));
            return;
        }
    }
}

/// Every identifier-like name inside a pattern. Over-collecting is safe here:
/// a false binding only turns an `exact` row into `guess`.
fn collect_names(node: Node, out: &mut Vec<Span>) {
    // A scoped path inside a pattern (`Thing::A`) is a path, not a binding.
    if matches!(node.kind(), "scoped_identifier" | "scoped_type_identifier") {
        return;
    }
    // `S { helper: x }` uses the field `helper` and binds `x`. In the
    // shorthand `S { helper }` the field name is also the binding.
    if node.kind() == "field_pattern" {
        if let Some(pattern) = node.child_by_field_name("pattern") {
            collect_names(pattern, out);
        } else if let Some(name) = node.child_by_field_name("name") {
            out.push(span(name));
        } else {
            name_or_first_identifier(node, out);
        }
        return;
    }
    if matches!(
        node.kind(),
        "identifier"
            | "field_identifier"
            | "shorthand_field_identifier"
            | "shorthand_property_identifier_pattern"
    ) {
        out.push(span(node));
        return;
    }
    let mut cursor = node.walk();
    let children: Vec<Node> = node.children(&mut cursor).collect();
    for child in children {
        collect_names(child, out);
    }
}

fn span(node: Node) -> Span {
    (node.start_byte(), node.end_byte())
}

fn visit_all<F: FnMut(Node)>(node: Node, f: &mut F) {
    f(node);
    let mut cursor = node.walk();
    let children: Vec<Node> = node.children(&mut cursor).collect();
    for child in children {
        visit_all(child, f);
    }
}

struct Occurrence {
    start: usize,
    end: usize,
    line: usize,
    kind: String,
    name: String,
    call: bool,
    /// The occurrence is part of a qualified path. Kept separate from
    /// `uncertain`: `uncertain` is true for every type-like identifier, while
    /// this must reject only an actually qualified spelling.
    qualified: bool,
    uncertain: bool,
    receiver: Option<String>,
}

fn occurrences(src: &Source, name: &str, allowed: &[&str], type_like: bool) -> Vec<Occurrence> {
    let mut out = Vec::new();
    visit_occurrences(
        src.tree.root_node(),
        src.bytes(),
        src.lang,
        name,
        allowed,
        type_like,
        &mut out,
    );
    out
}

fn visit_occurrences(
    node: Node,
    src: &[u8],
    lang: Lang,
    name: &str,
    allowed: &[&str],
    type_like: bool,
    out: &mut Vec<Occurrence>,
) {
    // Imports, package names, and attributes are not use sites.
    if is_import_node(node, lang)
        || matches!(node.kind(), "attribute_item" | "inner_attribute_item")
    {
        return;
    }

    if allowed.contains(&node.kind())
        && node_text(node, src) == Some(name)
        && !is_declaration_name(node, lang)
        && !is_intrinsic_jsx_tag(node, src)
    {
        let call = is_call_position(node, lang);
        let qualified = is_qualified(node, lang);
        out.push(Occurrence {
            start: node.start_byte(),
            end: node.end_byte(),
            line: node.start_position().row + 1,
            kind: node.kind().to_string(),
            name: name.to_string(),
            call,
            qualified,
            uncertain: qualified
                || is_inside_macro(node, lang)
                || (type_like && node.kind() == "identifier"),
            receiver: call.then(|| call_receiver(node, src, lang)).flatten(),
        });
    }

    let mut cursor = node.walk();
    let children: Vec<Node> = node.children(&mut cursor).collect();
    for child in children {
        visit_occurrences(child, src, lang, name, allowed, type_like, out);
    }
}

/// A declaration's own name is not a reference. The parent check is limited to
/// nodes that actually declare something: a Rust struct literal and a Java
/// method invocation also have a `name` field, but they are uses.
fn is_declaration_name(node: Node, lang: Lang) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let Some(name) = parent.child_by_field_name("name") else {
        return false;
    };
    if name.start_byte() != node.start_byte() || name.end_byte() != node.end_byte() {
        return false;
    }
    if lang.classify(parent.kind()).is_some() {
        return true;
    }
    // A Java field's name sits on the variable_declarator below the
    // field_declaration; for a local variable the same node is a binding, not
    // a declaration, and stays a row.
    parent.kind() == "variable_declarator"
        && parent
            .parent()
            .is_some_and(|owner| owner.kind() == "field_declaration")
}

/// A lowercase JSX tag is an intrinsic element (`<div>`, `<my-widget>`), not a
/// reference to a binding named `div`. Uppercase and member tags stay
/// references.
fn is_intrinsic_jsx_tag(node: Node, src: &[u8]) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    if !matches!(
        parent.kind(),
        "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
    ) {
        return false;
    }
    node.kind() == "identifier"
        && node_text(node, src)
            .and_then(|text| text.chars().next())
            .is_some_and(|first| first.is_ascii_lowercase())
}

/// Innermost declaration whose byte range contains `start`.
fn enclosing_entry(decls: &[Entry], start: usize) -> Option<&Entry> {
    decls
        .iter()
        .filter(|entry| {
            if entry.anchor_start_byte != entry.start_byte
                || entry.anchor_end_byte != entry.end_byte
            {
                entry.anchor_start_byte <= start && start < entry.anchor_end_byte
            } else {
                entry.start_byte <= start && start < entry.end_byte
            }
        })
        .max_by(|a, b| {
            a.start_byte
                .cmp(&b.start_byte)
                .then_with(|| b.end_byte.cmp(&a.end_byte))
                // A Java multi-declarator field shares one range across its
                // entries; the anchor keeps the innermost declarator.
                .then_with(|| a.anchor_start_byte.cmp(&b.anchor_start_byte))
                .then_with(|| b.anchor_end_byte.cmp(&a.anchor_end_byte))
        })
}

/// True when `node` is the callee of a call, including a method call or a
/// scoped call. A later `callers`/`callees` command filters references on it.
pub(crate) fn is_call_position(node: Node, lang: Lang) -> bool {
    let mut current = node;
    loop {
        let Some(parent) = current.parent() else {
            return false;
        };
        match (lang, parent.kind()) {
            (Lang::Rust, "call_expression") => {
                return parent
                    .child_by_field_name("function")
                    .is_some_and(|function| same_range(function, current));
            }
            (Lang::Rust, "field_expression")
                if !parent
                    .child_by_field_name("field")
                    .is_some_and(|field| same_range(field, current)) =>
            {
                return false;
            }
            (Lang::Rust, "scoped_identifier")
                if !parent
                    .child_by_field_name("name")
                    .is_some_and(|name| same_range(name, current)) =>
            {
                return false;
            }
            (Lang::Java, "method_invocation") => {
                return parent
                    .child_by_field_name("name")
                    .is_some_and(|name| same_range(name, current));
            }
            (Lang::Java, "object_creation_expression") => {
                return parent.child_by_field_name("type").is_some_and(|ty| {
                    ty.start_byte() <= current.start_byte() && current.end_byte() <= ty.end_byte()
                });
            }
            // Walk through wrappers such as `generic_type` and
            // `type_arguments`; the call arms above decide by containment.
            _ => {}
        }
        current = parent;
    }
}

/// The receiver spelled at a call site: `List` in `List.of(x)`, `a.b` in
/// `a.b.of(x)`. `None` for an unqualified call (`of(x)`) or a constructor
/// (`new Foo()`), where no receiver token exists. The text is squashed to one
/// line so a row stays readable.
pub(crate) fn call_receiver(node: Node, src: &[u8], lang: Lang) -> Option<String> {
    let parent = node.parent()?;
    let receiver = match (lang, parent.kind()) {
        (Lang::Java, "method_invocation") => parent.child_by_field_name("object")?,
        (Lang::Rust, "field_expression") => parent.child_by_field_name("value")?,
        (Lang::Rust, "scoped_identifier") => parent.child_by_field_name("path")?,
        _ => return None,
    };
    node_text(receiver, src).map(squash)
}

/// True when the name is part of a qualified path (`module::name`,
/// `other.Type`). The qualifier can select a different declaration, so the
/// row is never `exact`.
fn is_qualified(node: Node, lang: Lang) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent() {
        match (lang, parent.kind()) {
            // Only the member name is qualified. A call used as the receiver
            // of `.method()` is the value of a field_expression, not a member.
            (Lang::Rust, "field_expression")
                if parent
                    .child_by_field_name("field")
                    .is_some_and(|field| same_range(field, current)) =>
            {
                return true;
            }
            (Lang::Rust, "field_initializer" | "field_pattern")
                if parent
                    .child_by_field_name("field")
                    .or_else(|| parent.child_by_field_name("name"))
                    .is_some_and(|field| same_range(field, current)) =>
            {
                return true;
            }
            (Lang::Rust, "shorthand_field_initializer") => return true,
            (Lang::Rust, "scoped_identifier" | "scoped_type_identifier")
            | (Lang::Java, "scoped_type_identifier") => return true,
            (Lang::Java, "method_invocation")
                if parent
                    .child_by_field_name("name")
                    .is_some_and(|name| same_range(name, current)) =>
            {
                return true;
            }
            (Lang::Java, "field_access")
                if parent
                    .child_by_field_name("field")
                    .is_some_and(|field| same_range(field, current)) =>
            {
                return true;
            }
            // `Foo.Bar` as a type is a nested type name; `foo.Bar` as a value
            // is a member expression. Only the right-hand name is qualified.
            (Lang::TypeScript | Lang::Tsx, "nested_type_identifier")
                if parent
                    .child_by_field_name("name")
                    .is_some_and(|name| same_range(name, current)) =>
            {
                return true;
            }
            (Lang::TypeScript | Lang::Tsx, "member_expression")
                if parent
                    .child_by_field_name("property")
                    .is_some_and(|property| same_range(property, current)) =>
            {
                return true;
            }
            (
                _,
                "function_item"
                | "function_declaration"
                | "method_declaration"
                | "class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "struct_item"
                | "impl_item"
                | "trait_item"
                | "mod_item",
            ) => return false,
            _ => {}
        }
        current = parent;
    }
    false
}

/// Macro bodies are tokens, not resolved syntax. A name inside one may or may
/// not survive expansion, so it stays a guess.
fn is_inside_macro(node: Node, lang: Lang) -> bool {
    if lang != Lang::Rust {
        return false;
    }
    let mut current = node;
    while let Some(parent) = current.parent() {
        if matches!(
            parent.kind(),
            "macro_invocation" | "token_tree" | "macro_definition"
        ) {
            return true;
        }
        current = parent;
    }
    false
}

fn same_range(a: Node, b: Node) -> bool {
    a.start_byte() == b.start_byte() && a.end_byte() == b.end_byte()
}

/// The walker may spell the same file differently (`src/a.rs` vs
/// `./src/a.rs`). Compare canonical paths when possible.
fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}
