//! Tier 3 Generic Polyglot Fallback Strategy built on [`SyntaxStrategy`], [`AnalysisSpine`],
//! and [`LanguageProfile`]-parameterized stateful scanning.

use super::generic_scanner::FallbackScanner;
use crate::fingerprint::{profile_for_language, RidgeIdentifier};
use anyhow::Result;
use lattice_core::{
    AdapterCapability, AdapterManifest, AdapterRuntime, AnalysisBuilder, SpineInput,
    SyntaxStrategy, ADAPTER_MANIFEST_SCHEMA_VERSION,
};
use std::path::Path;

/// Curated polyglot source extensions handled out of the box by [`GenericFallbackStrategy`].
pub const GENERIC_FALLBACK_EXTENSIONS: &[(&str, &str)] = &[
    ("c", "c"),
    ("h", "c"),
    ("cc", "cpp"),
    ("cpp", "cpp"),
    ("cxx", "cpp"),
    ("hpp", "cpp"),
    ("hh", "cpp"),
    ("java", "java"),
    ("kt", "kotlin"),
    ("kts", "kotlin"),
    ("cs", "csharp"),
    ("rb", "ruby"),
    ("swift", "swift"),
    ("zig", "zig"),
    ("sql", "sql"),
    ("sh", "shell"),
    ("bash", "shell"),
    ("zsh", "shell"),
    ("hcl", "hcl"),
    ("tf", "hcl"),
    ("scala", "scala"),
    ("php", "php"),
    ("lua", "lua"),
    ("ex", "elixir"),
    ("exs", "elixir"),
    ("graphql", "graphql"),
    ("gql", "graphql"),
    ("nix", "nix"),
    ("toml", "toml"),
    ("xml", "xml"),
];

/// Look up canonical fallback language label by extension (without leading dot).
pub fn fallback_language_for_ext(ext: &str) -> Option<&'static str> {
    let lower = ext.trim_start_matches('.').to_ascii_lowercase();
    GENERIC_FALLBACK_EXTENSIONS
        .iter()
        .find_map(|&(e, lang)| (e == lower).then_some(lang))
}

/// Look up canonical fallback language label from a language name or alias.
pub fn fallback_language_for_name(name: &str) -> Option<&'static str> {
    let lower = name.trim().to_ascii_lowercase();
    if lower == "generic" {
        return Some("generic");
    }
    fallback_language_for_ext(&lower).or_else(|| {
        GENERIC_FALLBACK_EXTENSIONS
            .iter()
            .find_map(|&(_, lang)| (lang == lower).then_some(lang))
    })
}

/// Strategy implementing Tier 3 profile-driven lexical/brace/indentation fallback analysis.
#[derive(Debug, Clone)]
pub struct GenericFallbackStrategy {
    extensions: Vec<String>,
    catch_all: bool,
    priority: u32,
}

impl GenericFallbackStrategy {
    pub const ID: &'static str = "extractor.generic.fallback";
    pub const VERSION: &'static str = "0.2.0";
    pub const DEFAULT_PRIORITY: u32 = 900;

    pub fn default_polyglot() -> Self {
        Self {
            extensions: GENERIC_FALLBACK_EXTENSIONS
                .iter()
                .map(|&(ext, _)| ext.to_string())
                .collect(),
            catch_all: false,
            priority: Self::DEFAULT_PRIORITY,
        }
    }

    pub fn catch_all() -> Self {
        Self {
            extensions: Vec::new(),
            catch_all: true,
            priority: Self::DEFAULT_PRIORITY,
        }
    }

    pub fn with_extensions(extensions: Vec<String>, priority: u32) -> Self {
        let catch_all = extensions.is_empty();
        Self {
            extensions,
            catch_all,
            priority,
        }
    }
}

impl Default for GenericFallbackStrategy {
    fn default() -> Self {
        Self::default_polyglot()
    }
}

fn resolve_fallback_language(rel_path: &str, source: &str) -> String {
    let ext_opt = Path::new(rel_path)
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    match ext_opt.as_deref() {
        Some("h") | None => {
            let fused = RidgeIdentifier::builtin().identify(Some(rel_path), source);
            if fused.abstained {
                ext_opt
                    .as_deref()
                    .and_then(fallback_language_for_ext)
                    .unwrap_or("generic")
                    .to_string()
            } else {
                fused.language
            }
        }
        Some(ext) => fallback_language_for_ext(ext)
            .map(str::to_string)
            .unwrap_or_else(|| {
                RidgeIdentifier::builtin()
                    .identify(Some(rel_path), source)
                    .language
            }),
    }
}

impl SyntaxStrategy for GenericFallbackStrategy {
    fn manifest(&self) -> AdapterManifest {
        AdapterManifest {
            schema_version: ADAPTER_MANIFEST_SCHEMA_VERSION,
            id: Self::ID.to_string(),
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            runtime: AdapterRuntime::GenericFallback as i32,
            priority: self.priority,
            capabilities: vec![
                AdapterCapability::Graph as i32,
                AdapterCapability::Complexity as i32,
            ],
            extensions: self.extensions.clone(),
            languages: vec!["generic".to_string()],
            command: String::new(),
            args: Vec::new(),
            pass_env: Vec::new(),
            timeout_ms: 0,
            max_output_bytes: 0,
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        if self.catch_all {
            return true;
        }
        let Some(ext) = Path::new(rel_path).extension().and_then(|s| s.to_str()) else {
            return false;
        };
        self.extensions
            .iter()
            .any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(ext))
    }

    fn analyze_into(
        &self,
        input: &SpineInput<'_>,
        out: &mut AnalysisBuilder,
        requested: &[AdapterCapability],
    ) -> Result<()> {
        let lang = resolve_fallback_language(&input.rel_path, input.source);
        let profile = profile_for_language(&lang);
        out.set_language(&lang);
        let want_graph = requested.is_empty() || requested.contains(&AdapterCapability::Graph);
        let mut scanner = FallbackScanner::new(&lang, &input.file_id, want_graph, profile);
        let metrics = scanner.run(input.source, out);
        if requested.contains(&AdapterCapability::Complexity) {
            out.complexity = Some(metrics);
        }
        Ok(())
    }
}
