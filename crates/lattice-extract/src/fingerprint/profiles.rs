//! Canonical built-in [`LanguageFingerprint`] definitions and [`LanguageProfile`] parser
//! specifications loaded from per-language `.textproto` files (`fingerprints/<lang>.textproto`).

use lattice_core::{
    BlockDelimiterStyle, CommentStyle, FingerprintBundle, LanguageFingerprint, LanguageProfile,
    ParamSyntaxStyle, StringDelimiterStyle, LANGUAGE_FINGERPRINT_SCHEMA_VERSION,
};
use std::sync::OnceLock;

const BUILTIN_TEXTPROTOS: &[(&str, &str)] = &[
    ("rust", include_str!("fingerprints/rust.textproto")),
    ("go", include_str!("fingerprints/go.textproto")),
    ("python", include_str!("fingerprints/python.textproto")),
    (
        "typescript",
        include_str!("fingerprints/typescript.textproto"),
    ),
    ("dart", include_str!("fingerprints/dart.textproto")),
    ("css", include_str!("fingerprints/css.textproto")),
    ("xml", include_str!("fingerprints/xml.textproto")),
    ("java", include_str!("fingerprints/java.textproto")),
    ("kotlin", include_str!("fingerprints/kotlin.textproto")),
    ("csharp", include_str!("fingerprints/csharp.textproto")),
    ("cpp", include_str!("fingerprints/cpp.textproto")),
    ("c", include_str!("fingerprints/c.textproto")),
    ("swift", include_str!("fingerprints/swift.textproto")),
    ("ruby", include_str!("fingerprints/ruby.textproto")),
    ("zig", include_str!("fingerprints/zig.textproto")),
    ("php", include_str!("fingerprints/php.textproto")),
    ("shell", include_str!("fingerprints/shell.textproto")),
];

fn cached_fingerprints() -> &'static [LanguageFingerprint] {
    static CACHE: OnceLock<Vec<LanguageFingerprint>> = OnceLock::new();
    CACHE.get_or_init(|| {
        BUILTIN_TEXTPROTOS
            .iter()
            .map(|(name, raw)| {
                LanguageFingerprint::from_textproto(raw).unwrap_or_else(|err| {
                    panic!("embedded fingerprints/{name}.textproto failed to parse: {err}")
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
