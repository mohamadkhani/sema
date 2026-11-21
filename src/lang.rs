use std::path::Path;

use ast_grep_language::{LanguageExt, SupportLang};
use tree_sitter::Language;

use crate::fail::{Failure, USAGE};

/// A supported language.
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub enum Lang {
    Java,
    Rust,
    #[value(name = "typescript")]
    TypeScript,
    Tsx,
    #[value(name = "javascript")]
    JavaScript,
    Go,
}

/// What kind of thing a syntax node declares.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// Enters a scope: contributes a segment to the symbol path.
    Container,
    /// A leaf declaration: never contributes a segment.
    Leaf,
}

#[derive(Clone, Copy)]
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

/// A command-level capability. A language either implements one or reports a
/// usage error naming it; it never returns an empty success.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Capability {
    Inspect,
    Find,
    Apply,
    Refs,
    Calls,
}

impl Capability {
    pub fn name(self) -> &'static str {
        match self {
            Self::Inspect => "inspect",
            Self::Find => "find",
            Self::Apply => "apply",
            Self::Refs => "refs",
            Self::Calls => "calls",
        }
    }
}

/// What one language implements today.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Capabilities {
    pub inspect: bool,
    pub find: bool,
    pub apply: bool,
    pub refs: bool,
    pub calls: bool,
}

impl Capabilities {
    pub fn contains(self, capability: Capability) -> bool {
        match capability {
            Capability::Inspect => self.inspect,
            Capability::Find => self.find,
            Capability::Apply => self.apply,
            Capability::Refs => self.refs,
            Capability::Calls => self.calls,
        }
    }

    /// Enabled capability names in print order.
    pub fn names(self) -> Vec<&'static str> {
        [
            (Capability::Inspect, self.inspect),
            (Capability::Find, self.find),
            (Capability::Apply, self.apply),
            (Capability::Refs, self.refs),
            (Capability::Calls, self.calls),
        ]
        .into_iter()
        .filter(|(_, enabled)| *enabled)
        .map(|(capability, _)| capability.name())
        .collect()
    }
}

/// How a language can promote a reference from `guess` to `exact`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExactRule {
    /// No resolution step exists; every row is `guess`.
    None,
    /// The ADR 0005 same-file rule: a unique, unshadowed type or top-level
    /// free function used in its own file.
    SameFile,
    /// A static import that resolves to the target file and exported name.
    /// Same-file uses without an import stay `guess`.
    Module,
}

/// Node kinds that can carry a reference, grouped by the target's label.
#[derive(Clone, Copy)]
pub struct RefProfile {
    pub type_kinds: &'static [&'static str],
    pub function_kinds: &'static [&'static str],
    pub field_kinds: &'static [&'static str],
    pub other_kinds: &'static [&'static str],
    pub import_kinds: &'static [&'static str],
    /// The resolution step this language implements.
    pub exact: ExactRule,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DisplayStyle {
    Java,
    Rust,
    TypeScript,
    Go,
}

/// One row of the language registry.
pub struct LangSpec {
    pub lang: Lang,
    pub support: SupportLang,
    pub name: &'static str,
    pub extensions: &'static [&'static str],
    pub decls: &'static [(&'static str, Decl)],
    pub display: DisplayStyle,
    pub capabilities: Capabilities,
    pub refs: RefProfile,
    pub valid_shapes: &'static [&'static str],
}

const JAVA_DECLS: &[(&str, Decl)] = &[
    ("class_declaration", Decl::container("class")),
    ("interface_declaration", Decl::container("interface")),
    ("enum_declaration", Decl::container("enum")),
    ("record_declaration", Decl::container("record")),
    ("annotation_type_declaration", Decl::container("annotation")),
    ("method_declaration", Decl::leaf("method")),
    ("constructor_declaration", Decl::leaf("ctor")),
    ("field_declaration", Decl::leaf("field")),
    ("enum_constant", Decl::leaf("constant")),
];

const RUST_DECLS: &[(&str, Decl)] = &[
    ("function_item", Decl::leaf("fn")),
    ("function_signature_item", Decl::leaf("fn")),
    ("struct_item", Decl::container("struct")),
    ("enum_item", Decl::container("enum")),
    ("trait_item", Decl::container("trait")),
    ("impl_item", Decl::container("impl")),
    ("mod_item", Decl::container("mod")),
    ("union_item", Decl::container("union")),
    ("const_item", Decl::leaf("const")),
    ("static_item", Decl::leaf("static")),
    ("type_item", Decl::leaf("type")),
    ("macro_definition", Decl::leaf("macro")),
    ("field_declaration", Decl::leaf("field")),
    ("enum_variant", Decl::leaf("variant")),
];

const TYPESCRIPT_DECLS: &[(&str, Decl)] = &[
    ("interface_declaration", Decl::container("interface")),
    ("class_declaration", Decl::container("class")),
    ("abstract_class_declaration", Decl::container("class")),
    ("enum_declaration", Decl::container("enum")),
    ("type_alias_declaration", Decl::leaf("type")),
    ("function_declaration", Decl::leaf("fn")),
    ("generator_function_declaration", Decl::leaf("fn")),
    ("function_signature", Decl::leaf("fn")),
    ("method_definition", Decl::leaf("method")),
    ("method_signature", Decl::leaf("method")),
    ("property_signature", Decl::leaf("field")),
    ("public_field_definition", Decl::leaf("field")),
    ("field_definition", Decl::leaf("field")),
    ("variable_declarator", Decl::leaf("const")),
];

const JAVASCRIPT_DECLS: &[(&str, Decl)] = &[
    ("class_declaration", Decl::container("class")),
    ("function_declaration", Decl::leaf("fn")),
    ("generator_function_declaration", Decl::leaf("fn")),
    ("method_definition", Decl::leaf("method")),
    ("field_definition", Decl::leaf("field")),
    ("public_field_definition", Decl::leaf("field")),
    ("variable_declarator", Decl::leaf("const")),
];

const GO_DECLS: &[(&str, Decl)] = &[
    ("type_spec", Decl::container("type")),
    ("function_declaration", Decl::leaf("fn")),
    ("method_declaration", Decl::leaf("method")),
    ("method_elem", Decl::leaf("method")),
    ("field_declaration", Decl::leaf("field")),
    ("const_spec", Decl::leaf("const")),
    ("var_spec", Decl::leaf("var")),
];

const ALL_CAPABILITIES: Capabilities = Capabilities {
    inspect: true,
    find: true,
    apply: true,
    refs: true,
    calls: true,
};

const READ_CAPABILITIES: Capabilities = Capabilities {
    inspect: true,
    find: true,
    apply: false,
    refs: true,
    calls: false,
};

const EDIT_CAPABILITIES: Capabilities = Capabilities {
    inspect: true,
    find: true,
    apply: true,
    refs: true,
    calls: false,
};

const JAVA_REFS: RefProfile = RefProfile {
    type_kinds: &["type_identifier", "identifier"],
    function_kinds: &["identifier", "field_identifier"],
    field_kinds: &["identifier", "field_identifier"],
    other_kinds: &["identifier", "type_identifier", "field_identifier"],
    import_kinds: &["import_declaration", "package_declaration"],
    exact: ExactRule::SameFile,
};

const RUST_REFS: RefProfile = RefProfile {
    type_kinds: &["type_identifier", "identifier"],
    function_kinds: &["identifier", "field_identifier"],
    field_kinds: &["identifier", "field_identifier"],
    other_kinds: &["identifier", "type_identifier", "field_identifier"],
    import_kinds: &["use_declaration", "extern_crate_declaration"],
    exact: ExactRule::SameFile,
};

const TYPESCRIPT_REFS: RefProfile = RefProfile {
    type_kinds: &["type_identifier", "identifier"],
    function_kinds: &["identifier", "property_identifier"],
    field_kinds: &["identifier", "property_identifier"],
    other_kinds: &["identifier", "type_identifier", "property_identifier"],
    // A re-export clause names another module's symbol, not a use site.
    import_kinds: &["import_statement", "export_clause", "namespace_export"],
    exact: ExactRule::Module,
};

const JAVASCRIPT_REFS: RefProfile = RefProfile {
    exact: ExactRule::None,
    ..TYPESCRIPT_REFS
};

const GO_REFS: RefProfile = RefProfile {
    type_kinds: &["type_identifier"],
    function_kinds: &["identifier", "field_identifier"],
    field_kinds: &["identifier", "field_identifier"],
    other_kinds: &["identifier", "type_identifier", "field_identifier"],
    import_kinds: &["import_declaration"],
    exact: ExactRule::None,
};

const SPECS: [LangSpec; 6] = [
    LangSpec {
        lang: Lang::Java,
        support: SupportLang::Java,
        name: "java",
        extensions: &["java"],
        decls: JAVA_DECLS,
        display: DisplayStyle::Java,
        capabilities: ALL_CAPABILITIES,
        refs: JAVA_REFS,
        valid_shapes: &["public class $C { $$$B }", "public int $M($$$A) { $$$B }"],
    },
    LangSpec {
        lang: Lang::Rust,
        support: SupportLang::Rust,
        name: "rust",
        extensions: &["rs"],
        decls: RUST_DECLS,
        display: DisplayStyle::Rust,
        capabilities: ALL_CAPABILITIES,
        refs: RUST_REFS,
        valid_shapes: &["pub fn $F($$$A) { $$$B }", "pub struct $S { $$$B }"],
    },
    LangSpec {
        lang: Lang::TypeScript,
        support: SupportLang::TypeScript,
        name: "typescript",
        extensions: &["ts", "mts", "cts"],
        decls: TYPESCRIPT_DECLS,
        display: DisplayStyle::TypeScript,
        capabilities: EDIT_CAPABILITIES,
        refs: TYPESCRIPT_REFS,
        valid_shapes: &[
            "public class $C { $$$B }",
            "public function $F($$$A) { $$$B }",
        ],
    },
    LangSpec {
        lang: Lang::Tsx,
        support: SupportLang::Tsx,
        name: "tsx",
        extensions: &["tsx"],
        decls: TYPESCRIPT_DECLS,
        display: DisplayStyle::TypeScript,
        capabilities: EDIT_CAPABILITIES,
        refs: TYPESCRIPT_REFS,
        valid_shapes: &[
            "public class $C { $$$B }",
            "public function $F($$$A) { $$$B }",
        ],
    },
    LangSpec {
        lang: Lang::JavaScript,
        support: SupportLang::JavaScript,
        name: "javascript",
        extensions: &["js", "mjs", "cjs"],
        decls: JAVASCRIPT_DECLS,
        display: DisplayStyle::TypeScript,
        capabilities: READ_CAPABILITIES,
        refs: JAVASCRIPT_REFS,
        valid_shapes: &["export function $F($$$A) { $$$B }"],
    },
    LangSpec {
        lang: Lang::Go,
        support: SupportLang::Go,
        name: "go",
        extensions: &["go"],
        decls: GO_DECLS,
        display: DisplayStyle::Go,
        capabilities: READ_CAPABILITIES,
        refs: GO_REFS,
        valid_shapes: &["func $F($$$A) { $$$B }", "type $T struct { $$$B }"],
    },
];

impl Lang {
    pub const ALL: [Lang; 6] = [
        Lang::Java,
        Lang::Rust,
        Lang::TypeScript,
        Lang::Tsx,
        Lang::JavaScript,
        Lang::Go,
    ];

    pub fn spec(self) -> &'static LangSpec {
        SPECS
            .iter()
            .find(|spec| spec.lang == self)
            .expect("every language has a registry row")
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        SPECS
            .iter()
            .find(|spec| spec.extensions.contains(&extension))
            .map(|spec| spec.lang)
    }

    pub fn name(self) -> &'static str {
        self.spec().name
    }

    pub fn extensions(self) -> &'static [&'static str] {
        self.spec().extensions
    }

    /// The grammar used for parsing, patterns, and node kinds. `SupportLang`
    /// is the single grammar source; no direct tree-sitter crate is needed.
    pub fn language(self) -> Language {
        self.support_lang().get_ts_language()
    }

    pub fn support_lang(self) -> SupportLang {
        self.spec().support
    }

    /// Classify a node kind, if it declares something worth listing.
    pub fn classify(self, kind: &str) -> Option<Decl> {
        self.spec()
            .decls
            .iter()
            .find(|(candidate, _)| *candidate == kind)
            .map(|(_, decl)| *decl)
    }

    pub fn capabilities(self) -> Capabilities {
        self.spec().capabilities
    }

    pub fn supports(self, capability: Capability) -> bool {
        self.capabilities().contains(capability)
    }

    pub fn refs_profile(self) -> RefProfile {
        self.spec().refs
    }

    pub fn valid_shapes(self) -> &'static [&'static str] {
        self.spec().valid_shapes
    }

    /// The flat extension list used in unsupported-file errors.
    pub fn supported_extensions() -> Vec<String> {
        SPECS
            .iter()
            .flat_map(|spec| {
                spec.extensions
                    .iter()
                    .map(|extension| format!(".{extension}"))
            })
            .collect()
    }

    /// A usage error for a command this language does not implement. It names
    /// the command, the missing capability, and the languages that have it.
    pub fn unsupported(self, capability: Capability, command: &str) -> Failure {
        let supported: Vec<&str> = SPECS
            .iter()
            .filter(|spec| spec.capabilities.contains(capability))
            .map(|spec| spec.name)
            .collect();
        Failure::new(
            USAGE,
            format!(
                "{} is not supported for {} (missing capability: {})\nsupported for {}: {}",
                command,
                self.name(),
                capability.name(),
                capability.name(),
                supported.join(", ")
            ),
        )
    }
}
