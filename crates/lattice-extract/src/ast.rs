//! Bounded Tree-sitter parsing and iterative AST walking for library consumers,
//! delegating to `lattice-ts-spine` and the enabled `languages/lattice-lang-*` MFE crates.
pub use lattice_ts_spine::{
    parse_with_grammar, parse_with_grammar_limit, tree_sitter, walk, walk_tree, AstError,
    WalkLimits, WalkStats, MAX_AST_DEPTH, MAX_AST_VISITED, MAX_PARSE_BYTES,
};

use tree_sitter::Tree;

/// Grammars compiled into this build. Variants are gated by `lang-*` features.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Lang {
    #[cfg(feature = "lang-rust")]
    Rust,
    #[cfg(feature = "lang-python")]
    Python,
    #[cfg(feature = "lang-js-ts")]
    JavaScript,
    #[cfg(feature = "lang-js-ts")]
    TypeScript,
    #[cfg(feature = "lang-js-ts")]
    Tsx,
    #[cfg(feature = "lang-go")]
    Go,
    #[cfg(feature = "lang-dart")]
    Dart,
    #[cfg(feature = "lang-proto")]
    Proto,
    #[cfg(feature = "lang-html")]
    Html,
    #[cfg(feature = "lang-css")]
    Css,
}

impl Lang {
    /// Every language enabled in this build, in declaration order.
    pub const ALL: &'static [Lang] = &[
        #[cfg(feature = "lang-rust")]
        Lang::Rust,
        #[cfg(feature = "lang-python")]
        Lang::Python,
        #[cfg(feature = "lang-js-ts")]
        Lang::JavaScript,
        #[cfg(feature = "lang-js-ts")]
        Lang::TypeScript,
        #[cfg(feature = "lang-js-ts")]
        Lang::Tsx,
        #[cfg(feature = "lang-go")]
        Lang::Go,
        #[cfg(feature = "lang-dart")]
        Lang::Dart,
        #[cfg(feature = "lang-proto")]
        Lang::Proto,
        #[cfg(feature = "lang-html")]
        Lang::Html,
        #[cfg(feature = "lang-css")]
        Lang::Css,
    ];

    /// Stable lowercase identifier.
    pub fn name(self) -> &'static str {
        match self {
            #[cfg(feature = "lang-rust")]
            Lang::Rust => "rust",
            #[cfg(feature = "lang-python")]
            Lang::Python => "python",
            #[cfg(feature = "lang-js-ts")]
            Lang::JavaScript => "javascript",
            #[cfg(feature = "lang-js-ts")]
            Lang::TypeScript => "typescript",
            #[cfg(feature = "lang-js-ts")]
            Lang::Tsx => "tsx",
            #[cfg(feature = "lang-go")]
            Lang::Go => "go",
            #[cfg(feature = "lang-dart")]
            Lang::Dart => "dart",
            #[cfg(feature = "lang-proto")]
            Lang::Proto => "proto",
            #[cfg(feature = "lang-html")]
            Lang::Html => "html",
            #[cfg(feature = "lang-css")]
            Lang::Css => "css",
        }
    }

    /// Map a file extension (without the dot) to an enabled language.
    pub fn from_extension(ext: &str) -> Option<Lang> {
        Self::ALL
            .iter()
            .copied()
            .find(|lang| lang.extensions().contains(&ext))
    }

    /// File extensions (without the dot) handled by this language.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            #[cfg(feature = "lang-rust")]
            Lang::Rust => &["rs"],
            #[cfg(feature = "lang-python")]
            Lang::Python => &["py", "pyi"],
            #[cfg(feature = "lang-js-ts")]
            Lang::JavaScript => &["js", "jsx", "mjs", "cjs"],
            #[cfg(feature = "lang-js-ts")]
            Lang::TypeScript => &["ts", "mts", "cts"],
            #[cfg(feature = "lang-js-ts")]
            Lang::Tsx => &["tsx"],
            #[cfg(feature = "lang-go")]
            Lang::Go => &["go"],
            #[cfg(feature = "lang-dart")]
            Lang::Dart => &["dart"],
            #[cfg(feature = "lang-proto")]
            Lang::Proto => &["proto"],
            #[cfg(feature = "lang-html")]
            Lang::Html => &["html", "htm", "svg"],
            #[cfg(feature = "lang-css")]
            Lang::Css => &["css"],
        }
    }

    /// The compiled Tree-sitter grammar provided by the corresponding language MFE crate.
    pub fn language(self) -> tree_sitter::Language {
        match self {
            #[cfg(feature = "lang-rust")]
            Lang::Rust => lattice_lang_rust::language(),
            #[cfg(feature = "lang-python")]
            Lang::Python => lattice_lang_python::language(),
            #[cfg(feature = "lang-js-ts")]
            Lang::JavaScript => lattice_lang_js_ts::language_javascript(),
            #[cfg(feature = "lang-js-ts")]
            Lang::TypeScript => lattice_lang_js_ts::language_typescript(),
            #[cfg(feature = "lang-js-ts")]
            Lang::Tsx => lattice_lang_js_ts::language_tsx(),
            #[cfg(feature = "lang-go")]
            Lang::Go => lattice_lang_go::language(),
            #[cfg(feature = "lang-dart")]
            Lang::Dart => lattice_lang_dart::language(),
            #[cfg(feature = "lang-proto")]
            Lang::Proto => lattice_lang_proto::language(),
            #[cfg(feature = "lang-html")]
            Lang::Html => lattice_lang_html::language(),
            #[cfg(feature = "lang-css")]
            Lang::Css => lattice_lang_css::language(),
        }
    }
}

/// Parse `source` with the default [`MAX_PARSE_BYTES`] cap.
pub fn parse(lang: Lang, source: &[u8]) -> Result<Tree, AstError> {
    parse_with_grammar(&lang.language(), source)
}

/// Parse `source`, rejecting inputs longer than `max_bytes` before touching the parser.
pub fn parse_with_limit(lang: Lang, source: &[u8], max_bytes: usize) -> Result<Tree, AstError> {
    parse_with_grammar_limit(&lang.language(), source, max_bytes)
}
