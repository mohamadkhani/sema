use std::path::Path;

use tree_sitter::Language;

/// A supported language.
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub enum Lang {
    Java,
    Rust,
}

/// What kind of thing a syntax node declares.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// Enters a scope: contributes a segment to the symbol path.
    Container,
    /// A leaf declaration: never contributes a segment.
    Leaf,
}

pub struct Decl {
    /// Short label printed in the outline, e.g. `method`.
    pub label: &'static str,
    pub role: Role,
}

impl Decl {
    const fn container(label: &'static str) -> Self {
        Self {
            label,
            role: Role::Container,
        }
    }

    const fn leaf(label: &'static str) -> Self {
        Self {
            label,
            role: Role::Leaf,
        }
    }
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::Java, Lang::Rust];

    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()? {
            "java" => Some(Lang::Java),
            "rs" => Some(Lang::Rust),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::Java => "java",
            Lang::Rust => "rust",
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Lang::Java => &["java"],
            Lang::Rust => &["rs"],
        }
    }

    pub fn language(self) -> Language {
        match self {
            Lang::Java => tree_sitter_java::LANGUAGE.into(),
            Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
        }
    }

    /// Classify a node kind, if it declares something worth listing.
    pub fn classify(self, kind: &str) -> Option<Decl> {
        let decl = match (self, kind) {
            (Lang::Java, "class_declaration") => Decl::container("class"),
            (Lang::Java, "interface_declaration") => Decl::container("interface"),
            (Lang::Java, "enum_declaration") => Decl::container("enum"),
            (Lang::Java, "record_declaration") => Decl::container("record"),
            (Lang::Java, "annotation_type_declaration") => Decl::container("annotation"),
            (Lang::Java, "method_declaration") => Decl::leaf("method"),
            (Lang::Java, "constructor_declaration") => Decl::leaf("ctor"),
            (Lang::Java, "field_declaration") => Decl::leaf("field"),
            (Lang::Java, "enum_constant") => Decl::leaf("constant"),

            (Lang::Rust, "function_item") => Decl::leaf("fn"),
            (Lang::Rust, "function_signature_item") => Decl::leaf("fn"),
            (Lang::Rust, "struct_item") => Decl::container("struct"),
            (Lang::Rust, "enum_item") => Decl::container("enum"),
            (Lang::Rust, "trait_item") => Decl::container("trait"),
            (Lang::Rust, "impl_item") => Decl::container("impl"),
            (Lang::Rust, "mod_item") => Decl::container("mod"),
            (Lang::Rust, "union_item") => Decl::container("union"),
            (Lang::Rust, "const_item") => Decl::leaf("const"),
            (Lang::Rust, "static_item") => Decl::leaf("static"),
            (Lang::Rust, "type_item") => Decl::leaf("type"),
            (Lang::Rust, "macro_definition") => Decl::leaf("macro"),
            (Lang::Rust, "field_declaration") => Decl::leaf("field"),
            (Lang::Rust, "enum_variant") => Decl::leaf("variant"),

            _ => return None,
        };
        Some(decl)
    }
}
