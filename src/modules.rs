//! Local TypeScript module resolution for reference labels.
//!
//! This is a real lookup, not a heuristic: a specifier is resolved through the
//! nearest `tsconfig.json` (`baseUrl` and `paths`) or relative to the importing
//! file, and the import's exported name is compared with the target
//! declaration's exports. Only a match on both promotes a row to `exact`.
//!
//! Deliberately out of reach: barrel re-exports, wildcard exports, dynamic
//! `import()`, and aliases declared outside the nearest tsconfig. A missing or
//! unparsable config disables the whole step, which leaves the run at the
//! pre-#23 behaviour: every row is `guess`.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::Value;
use tree_sitter::Node;

use crate::revision::{Kind, Revision};
use crate::source::Source;
use crate::tree::Entry;

/// The names one declaration exports from its own file.
#[derive(Default, Debug)]
pub struct Exports {
    named: BTreeSet<String>,
    default: bool,
}

impl Exports {
    fn add(&mut self, name: &str) {
        if name == "default" {
            self.default = true;
        } else {
            self.named.insert(name.to_string());
        }
    }

    fn is_empty(&self) -> bool {
        self.named.is_empty() && !self.default
    }

    fn matches(&self, imported: &str) -> bool {
        if imported == "default" {
            self.default
        } else {
            self.named.contains(imported)
        }
    }
}

/// One local binding introduced by a static `import` statement.
#[derive(Debug)]
pub struct Import {
    /// The name spelled at use sites.
    pub local: String,
    /// The exported name it binds: `default`, a named export, or `*`.
    pub imported: String,
    /// The module specifier, without quotes.
    pub source: String,
}

/// The target file's exports plus a cache of tsconfigs, one per importing
/// directory. Each importer resolves under its own nearest config: a project
/// can alias the same specifier to a different file in another directory.
pub struct ModuleGraph {
    target: PathBuf,
    exports: Exports,
    configs: RefCell<HashMap<PathBuf, Option<Rc<TsConfig>>>>,
    revision: Option<Revision>,
}

impl ModuleGraph {
    pub fn new(target: &Source, entry: &Entry, revision: Option<&Revision>) -> Option<Self> {
        let exports = exports_of(target, entry);
        if exports.is_empty() {
            return None;
        }
        Some(Self {
            target: target.path.clone(),
            exports,
            configs: RefCell::new(HashMap::new()),
            revision: revision.cloned(),
        })
    }

    /// True when the target declaration exports this name from its file.
    pub fn exports(&self, imported: &str) -> bool {
        self.exports.matches(imported)
    }

    /// True when this import resolves to the target file and the imported name
    /// is one of the target's exports.
    pub fn resolves(&self, importer: &Path, import: &Import) -> bool {
        if import.imported == "*" || !self.exports.matches(&import.imported) {
            return false;
        }
        self.config(importer)
            .and_then(|config| config.resolve(importer, &import.source, self.revision.as_ref()))
            .is_some_and(|resolved| same_file(&resolved, &self.target, self.revision.as_ref()))
    }

    fn config(&self, importer: &Path) -> Option<Rc<TsConfig>> {
        let directory = importer.parent()?;
        // A revision path is not necessarily on disk, so canonicalizing it
        // would consult the working tree and could key distinct revisions
        // through the same link. The display path is already a stable key.
        let key = if self.revision.is_some() {
            directory.to_path_buf()
        } else {
            fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf())
        };
        if let Some(cached) = self.configs.borrow().get(&key) {
            return cached.clone();
        }
        let config = TsConfig::nearest(&key, self.revision.as_ref()).map(Rc::new);
        self.configs.borrow_mut().insert(key, config.clone());
        config
    }
}

/// Every binding introduced by a top-level static import.
pub fn import_bindings(src: &Source) -> Vec<Import> {
    let bytes = src.bytes();
    let mut out = Vec::new();
    let root = src.tree.root_node();
    let mut cursor = root.walk();

    for statement in root.named_children(&mut cursor) {
        if statement.kind() != "import_statement" {
            continue;
        }
        let Some(source) = statement
            .child_by_field_name("source")
            .and_then(|source| node_text(source, bytes))
            .map(unquote)
        else {
            continue;
        };
        let mut clause_cursor = statement.walk();
        let Some(clause) = statement
            .named_children(&mut clause_cursor)
            .find(|child| child.kind() == "import_clause")
        else {
            continue;
        };
        let mut parts = clause.walk();
        for part in clause.named_children(&mut parts) {
            match part.kind() {
                "identifier" => {
                    if let Some(local) = node_text(part, bytes) {
                        out.push(Import {
                            local: local.to_string(),
                            imported: "default".into(),
                            source: source.clone(),
                        });
                    }
                }
                "namespace_import" => {
                    let mut inner = part.walk();
                    if let Some(local) = part
                        .named_children(&mut inner)
                        .find(|child| child.kind() == "identifier")
                        .and_then(|local| node_text(local, bytes))
                    {
                        out.push(Import {
                            local: local.to_string(),
                            imported: "*".into(),
                            source: source.clone(),
                        });
                    }
                }
                "named_imports" => {
                    let mut specs = part.walk();
                    for specifier in part
                        .named_children(&mut specs)
                        .filter(|child| child.kind() == "import_specifier")
                    {
                        let Some(imported) = specifier
                            .child_by_field_name("name")
                            .and_then(|name| node_text(name, bytes))
                        else {
                            continue;
                        };
                        let local = specifier
                            .child_by_field_name("alias")
                            .and_then(|alias| node_text(alias, bytes))
                            .unwrap_or(imported);
                        out.push(Import {
                            local: local.to_string(),
                            imported: imported.to_string(),
                            source: source.clone(),
                        });
                    }
                }
                _ => {}
            }
        }
    }

    out
}

/// The grammar spells `export default` as an anonymous `default` child. Check
/// the child kind instead of matching source text, so comments and formatting
/// cannot change the answer.
fn is_default_export(statement: Node) -> bool {
    let mut cursor = statement.walk();
    statement
        .children(&mut cursor)
        .any(|child| child.kind() == "default")
}

/// The exported names of `entry`'s declaration. A member (`Entry.sym` with a
/// dot) is never importable, so it exports nothing.
fn exports_of(src: &Source, entry: &Entry) -> Exports {
    let mut exports = Exports::default();
    if entry.sym.contains('.') {
        return exports;
    }
    let name = entry.sym.as_str();
    let bytes = src.bytes();
    let root = src.tree.root_node();
    let mut cursor = root.walk();

    for statement in root.named_children(&mut cursor) {
        if statement.kind() != "export_statement" {
            continue;
        }
        // A re-export from another module names a different declaration. That
        // is the barrel case: it stays guess by design.
        if statement.child_by_field_name("source").is_some() {
            continue;
        }
        if is_default_export(statement) {
            let from_declaration = statement
                .child_by_field_name("declaration")
                .is_some_and(|declaration| contains(declaration, entry));
            let from_value = statement.child_by_field_name("value").is_some_and(|value| {
                value.kind() == "identifier" && node_text(value, bytes) == Some(name)
            });
            if from_declaration || from_value {
                exports.default = true;
            }
            continue;
        }
        if let Some(declaration) = statement.child_by_field_name("declaration") {
            if contains(declaration, entry) {
                for exported in declaration_names(declaration, bytes) {
                    exports.add(&exported);
                }
            }
            continue;
        }
        let mut inner = statement.walk();
        for child in statement.named_children(&mut inner) {
            if child.kind() == "export_clause" {
                collect_export_clause(child, name, bytes, &mut exports);
            }
        }
    }

    exports
}

fn declaration_names(declaration: Node, bytes: &[u8]) -> Vec<String> {
    if matches!(
        declaration.kind(),
        "lexical_declaration" | "variable_declaration"
    ) {
        let mut out = Vec::new();
        let mut cursor = declaration.walk();
        for declarator in declaration
            .named_children(&mut cursor)
            .filter(|child| child.kind() == "variable_declarator")
        {
            if let Some(name) = declarator
                .child_by_field_name("name")
                .and_then(|name| node_text(name, bytes))
            {
                out.push(name.to_string());
            }
        }
        return out;
    }
    declaration
        .child_by_field_name("name")
        .and_then(|name| node_text(name, bytes))
        .map(|name| vec![name.to_string()])
        .unwrap_or_default()
}

fn collect_export_clause(clause: Node, local: &str, bytes: &[u8], exports: &mut Exports) {
    let mut cursor = clause.walk();
    for specifier in clause
        .named_children(&mut cursor)
        .filter(|child| child.kind() == "export_specifier")
    {
        let Some(name) = specifier
            .child_by_field_name("name")
            .and_then(|name| node_text(name, bytes))
        else {
            continue;
        };
        if name != local {
            continue;
        }
        let exported = specifier
            .child_by_field_name("alias")
            .and_then(|alias| node_text(alias, bytes))
            .unwrap_or(name);
        exports.add(exported);
    }
}

/// The nearest `tsconfig.json` at or above the target file, with `extends`
/// merged. A missing or unparsable file yields `None`; callers then keep every
/// reference at `guess`.
struct TsConfig {
    base_url: Option<PathBuf>,
    paths: Vec<(String, Vec<PathBuf>)>,
}

impl TsConfig {
    fn nearest(start: &Path, revision: Option<&Revision>) -> Option<Self> {
        let mut directory = if is_dir(start, revision) {
            start.to_path_buf()
        } else {
            start.parent()?.to_path_buf()
        };
        loop {
            let candidate = directory.join("tsconfig.json");
            if is_file(&candidate, revision) {
                return Self::load(&candidate, 0, revision);
            }
            if !directory.pop() {
                return None;
            }
        }
    }

    fn load(path: &Path, depth: usize, revision: Option<&Revision>) -> Option<Self> {
        if depth > 8 {
            return None;
        }
        let text = read_text(path, revision)?;
        let value = parse_jsonc(&text)?;
        let directory = path.parent()?.to_path_buf();
        let options = value.get("compilerOptions");

        let parent = value
            .get("extends")
            .and_then(Value::as_str)
            .and_then(|specifier| extend_path(specifier, &directory, revision))
            .and_then(|parent| Self::load(&parent, depth + 1, revision));

        let base_url = options
            .and_then(|options| options.get("baseUrl"))
            .and_then(Value::as_str)
            .map(|base| directory.join(base))
            .or_else(|| parent.as_ref().and_then(|parent| parent.base_url.clone()));

        // compilerOptions.paths is an object, not a merge: a child that
        // declares it replaces every inherited mapping. A child without it
        // inherits the parent's maps, already resolved against the parent's
        // baseUrl.
        let paths = match options
            .and_then(|options| options.get("paths"))
            .and_then(Value::as_object)
        {
            Some(map) => {
                let root = base_url.as_deref().unwrap_or(&directory);
                let mut paths = Vec::new();
                for (pattern, targets) in map {
                    let Some(targets) = targets.as_array() else {
                        continue;
                    };
                    let resolved: Vec<PathBuf> = targets
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|target| root.join(target))
                        .collect();
                    paths.push((pattern.clone(), resolved));
                }
                paths
            }
            None => parent.map(|parent| parent.paths).unwrap_or_default(),
        };

        Some(Self { base_url, paths })
    }

    fn resolve(
        &self,
        importer: &Path,
        specifier: &str,
        revision: Option<&Revision>,
    ) -> Option<PathBuf> {
        if specifier.starts_with('.') {
            return resolve_file(&importer.parent()?.join(specifier), revision);
        }
        if specifier.starts_with('/') {
            return None;
        }

        // TypeScript chooses exactly one paths pattern. If that pattern's
        // targets do not resolve, it does not fall back to a less specific
        // pattern: a miss is a miss, which keeps the label conservative.
        if let Some((pattern, targets)) = self.best_path(specifier) {
            let capture = path_match(pattern, specifier).expect("the pattern matched");
            for target in targets {
                let candidate = substitute(target, &capture);
                if let Some(found) = resolve_file(&candidate, revision) {
                    return Some(found);
                }
            }
            return None;
        }

        self.base_url
            .as_ref()
            .and_then(|base_url| resolve_file(&base_url.join(specifier), revision))
    }

    fn best_path(&self, specifier: &str) -> Option<&(String, Vec<PathBuf>)> {
        // An exact key wins outright, even over a wildcard with the same
        // prefix.
        if let Some(exact) = self
            .paths
            .iter()
            .find(|(pattern, _)| !pattern.contains('*') && pattern == specifier)
        {
            return Some(exact);
        }
        let mut best: Option<&(String, Vec<PathBuf>)> = None;
        for entry in &self.paths {
            let (pattern, _) = entry;
            let Some((prefix, _)) = pattern.split_once('*') else {
                continue;
            };
            if path_match(pattern, specifier).is_none() {
                continue;
            }
            // Longest literal prefix first, then the longest key.
            let key = (prefix.len(), pattern.len());
            let replace = best.is_none_or(|(current, _)| {
                let current_prefix = current
                    .split_once('*')
                    .map_or(current.len(), |(prefix, _)| prefix.len());
                key > (current_prefix, current.len())
            });
            if replace {
                best = Some(entry);
            }
        }
        best
    }
}

fn extend_path(specifier: &str, directory: &Path, revision: Option<&Revision>) -> Option<PathBuf> {
    if !specifier.starts_with('.') && !Path::new(specifier).is_absolute() {
        // Package-provided configs (`@tsconfig/...`) are outside this slice.
        return None;
    }
    let base = if Path::new(specifier).is_absolute() {
        PathBuf::from(specifier)
    } else {
        directory.join(specifier)
    };
    if is_file(&base, revision) {
        return Some(base);
    }
    if base.extension().is_none() {
        let mut with_json = base.as_os_str().to_owned();
        with_json.push(".json");
        let with_json = PathBuf::from(with_json);
        if is_file(&with_json, revision) {
            return Some(with_json);
        }
    }
    let nested = base.join("tsconfig.json");
    is_file(&nested, revision).then_some(nested)
}

fn path_match(pattern: &str, specifier: &str) -> Option<String> {
    match pattern.split_once('*') {
        Some((prefix, suffix)) => {
            if specifier.len() < prefix.len() + suffix.len()
                || !specifier.starts_with(prefix)
                || !specifier.ends_with(suffix)
            {
                return None;
            }
            Some(specifier[prefix.len()..specifier.len() - suffix.len()].to_string())
        }
        None => (pattern == specifier).then(String::new),
    }
}

fn substitute(target: &Path, capture: &str) -> PathBuf {
    let text = target.to_string_lossy();
    if text.contains('*') {
        PathBuf::from(text.replace('*', capture))
    } else {
        target.to_path_buf()
    }
}

/// Resolve one path against the TypeScript suffixes. The first existing
/// candidate wins, matching the compiler's file-before-directory order.
fn resolve_file(base: &Path, revision: Option<&Revision>) -> Option<PathBuf> {
    if is_file(base, revision) {
        return Some(base.to_path_buf());
    }
    if base.extension().is_none() {
        for extension in ["ts", "tsx", "mts", "cts", "d.ts"] {
            let candidate = with_extension(base, extension);
            if is_file(&candidate, revision) {
                return Some(candidate);
            }
        }
    }
    for index in ["index.ts", "index.tsx", "index.mts", "index.cts"] {
        let candidate = base.join(index);
        if is_file(&candidate, revision) {
            return Some(candidate);
        }
    }
    None
}

fn with_extension(base: &Path, extension: &str) -> PathBuf {
    let mut text = base.as_os_str().to_owned();
    text.push(".");
    text.push(extension);
    PathBuf::from(text)
}

fn contains(outer: Node, entry: &Entry) -> bool {
    outer.start_byte() <= entry.start_byte && entry.end_byte <= outer.end_byte()
}

fn node_text<'a>(node: Node, bytes: &'a [u8]) -> Option<&'a str> {
    std::str::from_utf8(&bytes[node.start_byte()..node.end_byte()]).ok()
}

fn unquote(text: &str) -> String {
    text.trim_matches(|ch| matches!(ch, '"' | '\'' | '`'))
        .to_string()
}

fn same_file(a: &Path, b: &Path, revision: Option<&Revision>) -> bool {
    if a == b {
        return true;
    }
    match revision {
        Some(revision) => revision.same_file(a, b),
        None => match (fs::canonicalize(a), fs::canonicalize(b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        },
    }
}

fn is_file(path: &Path, revision: Option<&Revision>) -> bool {
    match revision {
        Some(revision) => revision.kind(path) == Some(Kind::File),
        None => path.is_file(),
    }
}

fn is_dir(path: &Path, revision: Option<&Revision>) -> bool {
    match revision {
        Some(revision) => revision.kind(path) == Some(Kind::Dir),
        None => path.is_dir(),
    }
}

fn read_text(path: &Path, revision: Option<&Revision>) -> Option<String> {
    match revision {
        Some(revision) => revision.read(path).ok(),
        None => fs::read_to_string(path).ok(),
    }
}

/// tsconfig.json allows comments and trailing commas; serde_json does not.
/// Parse strictly first, then retry after removing both.
fn parse_jsonc(text: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str(text) {
        return Some(value);
    }
    let stripped = strip_comments(text);
    let compact = strip_trailing_commas(&stripped);
    serde_json::from_str(&compact).ok()
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut string = false;
    let mut escape = false;

    while let Some(ch) = chars.next() {
        if string {
            out.push(ch);
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                string = false;
            }
            continue;
        }
        if ch == '"' {
            string = true;
            out.push(ch);
            continue;
        }
        if ch == '/' {
            match chars.peek() {
                Some('/') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if next == '\n' {
                            out.push('\n');
                            break;
                        }
                    }
                }
                Some('*') => {
                    chars.next();
                    let mut previous = '\0';
                    for next in chars.by_ref() {
                        if previous == '*' && next == '/' {
                            break;
                        }
                        previous = next;
                    }
                }
                _ => out.push(ch),
            }
            continue;
        }
        out.push(ch);
    }

    out
}

fn strip_trailing_commas(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut string = false;
    let mut escape = false;

    while let Some(ch) = chars.next() {
        if string {
            out.push(ch);
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                string = false;
            }
            continue;
        }
        if ch == '"' {
            string = true;
            out.push(ch);
            continue;
        }
        if ch == ',' {
            let mut look = chars.clone();
            while let Some(&next) = look.peek() {
                if next.is_whitespace() {
                    look.next();
                } else {
                    break;
                }
            }
            if matches!(look.peek(), Some('}') | Some(']')) {
                continue;
            }
        }
        out.push(ch);
    }

    out
}
