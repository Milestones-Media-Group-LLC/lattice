//! Host-shell extractor re-exports mounting self-contained `languages/lattice-lang-*`
//! Tier-1 language crates alongside document, corpus, subprocess, and Tier-3 generic adapters.

#[cfg(feature = "ast-core")]
pub mod complexity {
    pub use lattice_ts_spine::complexity::collect_tree_complexity;

    /// Convenience entry point keyed by [`crate::ast::Lang`].
    pub fn collect_ast_complexity(
        lang: crate::ast::Lang,
        tree: &lattice_ts_spine::tree_sitter::Tree,
        bytes: &[u8],
    ) -> Result<lattice_core::FileComplexityMetrics, crate::ast::AstError> {
        collect_tree_complexity(lang.name(), tree, bytes)
    }
}
#[cfg(feature = "ast-core")]
pub use lattice_ts_spine::support;
#[cfg(feature = "ast-core")]
pub use lattice_ts_spine::unknown_edges;

#[cfg(feature = "lang-css")]
pub use lattice_lang_css as css;
#[cfg(feature = "lang-dart")]
pub use lattice_lang_dart as dart;
#[cfg(feature = "lang-go")]
pub use lattice_lang_go as go;
#[cfg(feature = "lang-html")]
pub use lattice_lang_html as html;
#[cfg(feature = "lang-js-ts")]
pub use lattice_lang_js_ts as js_ts;
#[cfg(feature = "lang-proto")]
pub use lattice_lang_proto as proto;
#[cfg(feature = "lang-python")]
pub use lattice_lang_python as python;
#[cfg(feature = "lang-rust")]
pub use lattice_lang_rust as rust;

#[cfg(feature = "docs-json")]
pub mod json;
#[cfg(feature = "docs-md")]
pub mod markdown;
#[cfg(feature = "docs-yaml")]
pub mod yaml;

#[cfg(feature = "corpus-git")]
pub mod git;
#[cfg(feature = "corpus-manifests")]
pub mod manifest;
#[cfg(feature = "corpus-scip")]
pub mod scip;

#[cfg(feature = "fallback-generic")]
pub mod generic;
#[cfg(feature = "fallback-generic")]
mod generic_decls;
#[cfg(feature = "fallback-generic")]
mod generic_lexer;
#[cfg(feature = "fallback-generic")]
mod generic_scanner;
#[cfg(feature = "plugin-subprocess")]
pub mod subprocess;

use std::path::Path;

#[allow(dead_code)]
pub(crate) fn path_has_extension(rel_path: &str, exts: &[&str]) -> bool {
    let Some(ext) = Path::new(rel_path).extension().and_then(|s| s.to_str()) else {
        return false;
    };
    exts.contains(&ext)
}

#[allow(dead_code)]
pub(crate) fn file_stem_or_name(norm: &str) -> String {
    Path::new(norm)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(norm)
        .to_string()
}
