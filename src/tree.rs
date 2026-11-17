//! Turning a syntax tree into a flat, addressable list of declarations.
//!
//! Every declaration gets a symbol path (`Foo.total`) built from the
//! containers it lives in. The path, not a line number, is the stable handle.

use tree_sitter::Node;

use crate::lang::{DisplayStyle, Lang, Role};

/// One outline row.
#[derive(Debug, Clone)]
pub struct Entry {
    pub depth: usize,
    pub label: &'static str,
    /// Stable address, e.g. `Foo.total`.
    pub sym: String,
    /// Human-facing text, e.g. `total(List<Integer> items):int`.
    pub display: String,
    pub start_line: usize,
    pub end_line: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    /// The declaration's own address inside a node that declares several
    /// names at once, such as Java `String name, label;`. It equals the
    /// whole node for every other declaration.
    pub anchor_start_byte: usize,
    pub anchor_end_byte: usize,
}

impl Entry {
    /// `:14` or `:14-20`, used wherever a candidate needs a line hint.
    pub fn line_suffix(&self) -> String {
        if self.start_line == self.end_line {
            format!(":{}", self.start_line)
        } else {
            format!(":{}-{}", self.start_line, self.end_line)
        }
    }

    /// `Foo.total:24-60`
    pub fn render(&self, pretty: bool) -> String {
        self.render_indented(self.depth, pretty)
    }

    /// Same, but with extra leading indentation so the row can sit under a
    /// directory or file heading.
    pub fn render_indented(&self, base: usize, pretty: bool) -> String {
        let indent = if pretty {
            "  ".repeat(base)
        } else {
            " ".repeat(base * 2)
        };
        let lines = if self.start_line == self.end_line {
            format!("{}", self.start_line)
        } else {
            format!("{}-{}", self.start_line, self.end_line)
        };
        let sym = if pretty {
            format!(" [{}]", self.sym)
        } else {
            String::new()
        };
        format!(
            "{indent}{label} {display}{sym}:{lines}",
            label = self.label,
            display = self.display,
            sym = sym,
            lines = lines,
        )
    }
}

/// Walk the tree and report every declaration, along with the node itself.
///
/// `max_depth` limits how deep into containers we descend; `None` is unlimited.
pub fn walk<'t, F>(root: Node<'t>, src: &[u8], lang: Lang, max_depth: Option<usize>, f: &mut F)
where
    F: FnMut(&Entry, Node<'t>),
{
    let mut ctx = Ctx {
        path: Vec::new(),
        lang,
        src,
        max_depth,
    };
    visit(root, &mut ctx, f);
}

struct Ctx<'a> {
    path: Vec<String>,
    lang: Lang,
    src: &'a [u8],
    max_depth: Option<usize>,
}

fn visit<'t, F>(node: Node<'t>, ctx: &mut Ctx, f: &mut F)
where
    F: FnMut(&Entry, Node<'t>),
{
    let mut cursor = node.walk();
    let children: Vec<Node<'t>> = node.children(&mut cursor).collect();

    for child in children {
        if !child.is_named() {
            continue;
        }

        let Some(decl) = ctx.lang.classify(child.kind()) else {
            visit(child, ctx, f);
            continue;
        };

        let names = describe(child, ctx.lang, ctx.src, decl.label);

        for (display, segment) in &names {
            let mut path = ctx.path.clone();
            let sym = match decl.role {
                Role::Container => {
                    path.push(segment.clone());
                    path.join(".")
                }
                Role::Leaf => {
                    let mut s = path.join(".");
                    if s.is_empty() {
                        segment.clone()
                    } else {
                        s.push('.');
                        s.push_str(segment);
                        s
                    }
                }
            };
            let (start_line, end_line) = line_range(child);
            let (anchor_start_byte, anchor_end_byte) =
                anchor_range(child, ctx.lang, decl.label, segment, ctx.src);
            f(
                &Entry {
                    depth: ctx.path.len(),
                    label: decl.label,
                    sym,
                    display: display.clone(),
                    start_line,
                    end_line,
                    start_byte: child.start_byte(),
                    end_byte: child.end_byte(),
                    anchor_start_byte,
                    anchor_end_byte,
                },
                child,
            );
        }

        if decl.role == Role::Container {
            let Some((_, segment)) = names.first() else {
                continue;
            };
            if !descend_allowed(ctx, ctx.path.len() + 1) {
                continue;
            }
            ctx.path.push(segment.clone());
            visit(child, ctx, f);
            ctx.path.pop();
        }
    }
}

fn descend_allowed(ctx: &Ctx, next_depth: usize) -> bool {
    match ctx.max_depth {
        Some(max) => next_depth <= max,
        None => true,
    }
}

/// 1-based line numbers. A node that ends at column 0 ends on the previous line.
pub fn line_range(node: Node) -> (usize, usize) {
    let start = node.start_position().row + 1;
    let mut end = node.end_position().row + 1;
    if node.end_position().column == 0 && end > start {
        end -= 1;
    }
    (start, end)
}

/// A Java `field_declaration` can declare several variables. Its outline rows
/// share the declaration's range, so a caller locating a byte inside one
/// declarator cannot tell which name it belongs to. Only in that case does
/// each row anchor to its own `variable_declarator`; a single-declarator field
/// keeps the whole node, exactly like every other declaration, so an edit that
/// replaces the declaration is not mistaken for a shared line.
fn anchor_range(node: Node, lang: Lang, label: &str, segment: &str, src: &[u8]) -> (usize, usize) {
    if lang == Lang::Java && label == "field" {
        let mut cursor = node.walk();
        let declarators: Vec<Node> = node
            .children(&mut cursor)
            .filter(|child| child.kind() == "variable_declarator")
            .collect();
        if declarators.len() > 1 {
            for child in declarators {
                let Some(name) = field_text(child, "name", src) else {
                    continue;
                };
                if squash(&name) == segment {
                    return (child.start_byte(), child.end_byte());
                }
            }
        }
    }
    (node.start_byte(), node.end_byte())
}

/// `(display, path_segment)` pairs. Most declarations have exactly one.
fn describe(node: Node, lang: Lang, src: &[u8], label: &'static str) -> Vec<(String, String)> {
    let name = || field_text(node, "name", src).map(|n| squash(&n));
    let params = || {
        field_text(node, "parameters", src)
            .map(|p| squash(&p))
            .unwrap_or_else(|| "()".into())
    };
    let typed = |type_field: &str| {
        field_text(node, type_field, src)
            .map(|t| squash(&t))
            .unwrap_or_else(|| "?".into())
    };

    match (lang.spec().display, label) {
        (DisplayStyle::Java, "field") => {
            let ty = typed("type");
            let mut out = Vec::new();
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.kind() != "variable_declarator" {
                    continue;
                }
                if let Some(child_name) = field_text(child, "name", src) {
                    let child_name = squash(&child_name);
                    out.push((format!("{child_name}: {ty}"), child_name));
                }
            }
            out
        }
        (DisplayStyle::Java, "method") => match name() {
            Some(name) => {
                let params = params();
                let display = match field_text(node, "type", src).map(|t| squash(&t)) {
                    Some(ret) => format!("{name}{params}:{ret}"),
                    None => format!("{name}{params}"),
                };
                vec![(display, name)]
            }
            None => Vec::new(),
        },
        (DisplayStyle::Java, "ctor") => match name() {
            Some(name) => {
                let params = params();
                vec![(format!("{name}{params}"), name)]
            }
            None => Vec::new(),
        },

        (DisplayStyle::Rust, "fn") => match name() {
            Some(name) => {
                let params = params();
                let display = match field_text(node, "return_type", src).map(|t| squash(&t)) {
                    Some(ret) => format!("{name}{params} -> {ret}"),
                    None => format!("{name}{params}"),
                };
                vec![(display, name)]
            }
            None => Vec::new(),
        },
        // An impl block has no name: the type it implements is its identity.
        // A trait impl is addressed as `Trait@Type` so inherent and trait
        // methods never collide.
        (DisplayStyle::Rust, "impl") => {
            let Some(ty) = field_text(node, "type", src).map(|t| squash(&t)) else {
                return Vec::new();
            };
            match field_text(node, "trait", src).map(|t| squash(&t)) {
                Some(tr) if !tr.is_empty() => {
                    // `fmt::Display` -> `Display` keeps symbol paths short
                    // and avoids a second `::` inside a handle.
                    let short = tr.rsplit("::").next().unwrap_or(&tr).to_string();
                    vec![(format!("{tr} for {ty}"), format!("{short}@{ty}"))]
                }
                _ => vec![(ty.clone(), ty)],
            }
        }
        (DisplayStyle::Rust, "field") => match name() {
            Some(name) => {
                let ty = typed("type");
                vec![(format!("{name}: {ty}"), name)]
            }
            None => Vec::new(),
        },

        // TypeScript, Tsx, and JavaScript share a display style. JavaScript
        // fields spell their name under `property` instead of `name`.
        (DisplayStyle::TypeScript, "field") => match member_name(node, src) {
            Some(name) => {
                let display = match annotation(node, "type", src) {
                    Some(ty) => format!("{name}: {ty}"),
                    None => name.clone(),
                };
                vec![(display, name)]
            }
            None => Vec::new(),
        },
        (DisplayStyle::TypeScript, "fn" | "method") => match name() {
            Some(name) => {
                let params = params();
                let display = match annotation(node, "return_type", src) {
                    Some(ret) => format!("{name}{params}: {ret}"),
                    None => format!("{name}{params}"),
                };
                vec![(display, name)]
            }
            None => Vec::new(),
        },

        (DisplayStyle::Go, "method") => match name() {
            Some(name) => {
                let segment = match go_receiver(node, src) {
                    Some(receiver) => format!("{receiver}.{name}"),
                    None => name.clone(),
                };
                vec![(go_signature(&name, node, src), segment)]
            }
            None => Vec::new(),
        },
        (DisplayStyle::Go, "fn") => match name() {
            Some(name) => vec![(go_signature(&name, node, src), name)],
            None => Vec::new(),
        },
        (DisplayStyle::Go, "field") => {
            let ty = field_text(node, "type", src).map(|t| squash(&t));
            match name() {
                Some(name) => {
                    let display = match &ty {
                        Some(ty) => format!("{name}: {ty}"),
                        None => name.clone(),
                    };
                    vec![(display, name)]
                }
                // An embedded field has no name of its own.
                None => ty
                    .map(|ty| (ty.clone(), ty))
                    .into_iter()
                    .collect::<Vec<_>>(),
            }
        }

        _ => match name() {
            Some(name) => vec![(name.clone(), name)],
            None => Vec::new(),
        },
    }
}

/// A member name. JavaScript class fields use `property`; every other
/// declaration uses `name`.
fn member_name(node: Node, src: &[u8]) -> Option<String> {
    field_text(node, "name", src)
        .or_else(|| field_text(node, "property", src))
        .map(|name| squash(&name))
}

/// A TypeScript type annotation with the leading `:` removed.
fn annotation(node: Node, field: &str, src: &[u8]) -> Option<String> {
    let text = field_text(node, field, src).map(|t| squash(&t))?;
    let text = text.trim_start_matches(':').trim_start();
    (!text.is_empty()).then(|| text.to_string())
}

/// `name(params) result` for a Go function or method.
fn go_signature(name: &str, node: Node, src: &[u8]) -> String {
    let params = field_text(node, "parameters", src)
        .map(|p| squash(&p))
        .unwrap_or_else(|| "()".into());
    match field_text(node, "result", src).map(|r| squash(&r)) {
        Some(result) if !result.is_empty() => format!("{name}{params} {result}"),
        _ => format!("{name}{params}"),
    }
}

/// The receiver type of a Go method: `(p *Point)` -> `Point`.
fn go_receiver(node: Node, src: &[u8]) -> Option<String> {
    let receiver = node.child_by_field_name("receiver")?;
    let mut cursor = receiver.walk();
    let parameter = receiver
        .children(&mut cursor)
        .find(|child| child.kind() == "parameter_declaration")?;
    let ty = field_text(parameter, "type", src).map(|t| squash(&t))?;
    let ty = ty.strip_prefix('*').unwrap_or(&ty).trim_start();
    let ty = ty.split('[').next().unwrap_or(ty);
    let ty = ty.rsplit('.').next().unwrap_or(ty);
    (!ty.is_empty()).then(|| ty.to_string())
}

fn field_text(node: Node, field: &str, src: &[u8]) -> Option<String> {
    let child = node.child_by_field_name(field)?;
    let text = child.utf8_text(src).ok()?;
    Some(text.to_string())
}

/// Collapse every whitespace run into a single space, then tighten the
/// parentheses so multi-line signatures stay readable on one line.
pub fn squash(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() && !matches!(ch, ')' | ']' | '>') && !out.ends_with('(') {
            out.push(' ');
        }
        space = false;
        out.push(ch);
    }
    out
}
