//! Canonical built-in [`LanguageFingerprint`] ridge matrices and [`LanguageProfile`] parser
//! specifications loaded from the embedded `mmg.graph.v1.FingerprintBundle` wire payload.

use lattice_core::{
    BlockDelimiterStyle, CommentStyle, FingerprintBundle, LanguageFingerprint, LanguageProfile,
    ParamSyntaxStyle, StringDelimiterStyle,
};
use std::sync::OnceLock;

const BUILTIN_BUNDLE_JSON: &str = include_str!("builtin_fingerprints.json");

fn cached_fingerprints() -> &'static [LanguageFingerprint] {
    static CACHE: OnceLock<Vec<LanguageFingerprint>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let bundle: FingerprintBundle = serde_json::from_str(BUILTIN_BUNDLE_JSON)
            .expect("embedded builtin_fingerprints.json must match mmg.graph.v1.FingerprintBundle");
        bundle.fingerprints
    })
}

/// Built-in 5-ridge prototype matrices + parser profiles for 17 languages.
pub fn builtin_fingerprints() -> Vec<LanguageFingerprint> {
    cached_fingerprints().to_vec()
}

/// Return the canonical [`LanguageProfile`] for `lang`, falling back to a safe C-style profile.
pub fn profile_for_language(lang: &str) -> LanguageProfile {
    let lower = lang.trim().to_ascii_lowercase();
    cached_fingerprints()
        .iter()
        .find(|fp| fp.language == lower)
        .and_then(|fp| fp.profile.clone())
        .unwrap_or_else(default_generic_profile)
}

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn default_generic_profile() -> LanguageProfile {
    LanguageProfile {
        comment_style: CommentStyle::CStyle as i32,
        preprocessor_hash: false,
        string_style: StringDelimiterStyle::DoubleAndSingle as i32,
        block_style: BlockDelimiterStyle::Braces as i32,
        param_style: ParamSyntaxStyle::Unspecified as i32,
        catch_keywords: sv(&["catch", "except", "rescue"]),
        fn_keywords: sv(&["fn", "fun", "func", "function", "def"]),
        type_keywords: sv(&["class", "struct", "enum", "interface", "trait", "table"]),
        import_prefixes: sv(&["import ", "use ", "using ", "require ", "#include "]),
    }
}
