//! Canonical built-in [`LanguageFingerprint`] definitions and [`LanguageProfile`] parser
//! specifications loaded from each language language package (`languages/lattice-lang-<name>/fingerprint.textproto`)
//! and each Tier-3 pack (`languages/packs/<name>/fingerprint.textproto`).

use lattice_core::{
    BlockDelimiterStyle, CommentStyle, FingerprintBundle, LanguageFingerprint, LanguageProfile,
    ParamSyntaxStyle, StringDelimiterStyle, LANGUAGE_FINGERPRINT_SCHEMA_VERSION,
};
use std::sync::OnceLock;

const BUILTIN_TEXTPROTOS: &[(&str, &str)] = &[
    // Tier-1 AST language packages (each owns its canonical fingerprint.textproto)
    (
        "rust",
        include_str!("../../../../languages/lattice-lang-rust/fingerprint.textproto"),
    ),
    (
        "go",
        include_str!("../../../../languages/lattice-lang-go/fingerprint.textproto"),
    ),
    (
        "python",
        include_str!("../../../../languages/lattice-lang-python/fingerprint.textproto"),
    ),
    (
        "typescript",
        include_str!("../../../../languages/lattice-lang-js-ts/fingerprint.textproto"),
    ),
    (
        "dart",
        include_str!("../../../../languages/lattice-lang-dart/fingerprint.textproto"),
    ),
    (
        "css",
        include_str!("../../../../languages/lattice-lang-css/fingerprint.textproto"),
    ),
    // Tier-3 .textproto Packs (self-contained folders ready to graduate in-place to Tier-1 language crates)
    (
        "xml",
        include_str!("../../../../languages/packs/xml/fingerprint.textproto"),
    ),
    (
        "java",
        include_str!("../../../../languages/packs/java/fingerprint.textproto"),
    ),
    (
        "kotlin",
        include_str!("../../../../languages/packs/kotlin/fingerprint.textproto"),
    ),
    (
        "csharp",
        include_str!("../../../../languages/packs/csharp/fingerprint.textproto"),
    ),
    (
        "cpp",
        include_str!("../../../../languages/packs/cpp/fingerprint.textproto"),
    ),
    (
        "c",
        include_str!("../../../../languages/packs/c/fingerprint.textproto"),
    ),
    (
        "swift",
        include_str!("../../../../languages/packs/swift/fingerprint.textproto"),
    ),
    (
        "ruby",
        include_str!("../../../../languages/packs/ruby/fingerprint.textproto"),
    ),
    (
        "zig",
        include_str!("../../../../languages/packs/zig/fingerprint.textproto"),
    ),
    (
        "php",
        include_str!("../../../../languages/packs/php/fingerprint.textproto"),
    ),
    (
        "shell",
        include_str!("../../../../languages/packs/shell/fingerprint.textproto"),
    ),
];

fn cached_fingerprints() -> &'static [LanguageFingerprint] {
    static CACHE: OnceLock<Vec<LanguageFingerprint>> = OnceLock::new();
    CACHE.get_or_init(|| {
        BUILTIN_TEXTPROTOS
            .iter()
            .map(|(name, raw)| {
                LanguageFingerprint::from_textproto(raw).unwrap_or_else(|err| {
                    panic!("embedded fingerprint.textproto for '{name}' failed to parse: {err}")
                })
            })
            .collect()
    })
}

/// Built-in multi-ridge fingerprints, parser profiles, and fine tie-breakers for 17 languages.
pub fn builtin_fingerprints() -> Vec<LanguageFingerprint> {
    cached_fingerprints().to_vec()
}

/// Export all built-in fingerprints as a portable `mmg.graph.v1.FingerprintBundle`.
pub fn builtin_fingerprint_bundle() -> FingerprintBundle {
    FingerprintBundle {
        schema_version: LANGUAGE_FINGERPRINT_SCHEMA_VERSION,
        fingerprints: builtin_fingerprints(),
    }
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
