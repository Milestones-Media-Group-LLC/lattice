#[cfg(feature = "ast-core")]
pub mod complexity;
#[cfg(feature = "ast-core")]
mod complexity_helpers;
#[cfg(feature = "ast-core")]
pub mod support;
pub mod unknown_edges;

#[cfg(feature = "lang-css")]
pub mod css;
#[cfg(feature = "lang-dart")]
pub mod dart;
#[cfg(feature = "lang-go")]
pub mod go;
#[cfg(feature = "lang-html")]
pub mod html;
#[cfg(feature = "lang-js-ts")]
pub mod js_ts;
#[cfg(feature = "lang-proto")]
pub mod proto;
#[cfg(feature = "lang-python")]
pub mod python;
#[cfg(feature = "lang-rust")]
pub mod rust;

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
