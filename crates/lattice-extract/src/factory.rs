//! Factory Pattern (`AdapterFactory`) instantiating built-in AST, generic fallback, and
//! manifest-driven plugin adapters onto [`SpineAdapter`].

#[allow(unused_imports)]
use crate::extractors;
use crate::ExtractorRegistry;
use anyhow::{anyhow, bail, Result};
use lattice_core::{
    validate_adapter_manifest, AdapterManifest, AdapterRuntime, CorpusExtractor, FileExtractor,
};
use std::sync::Arc;

#[cfg(any(feature = "fallback-generic", feature = "plugin-subprocess"))]
use crate::spine::SpineAdapter;

/// Central factory instantiating [`FileExtractor`] instances from validated manifests or
/// compiled-in feature flags.
pub struct AdapterFactory;

impl AdapterFactory {
    /// Validate `manifest` fail-closed and instantiate the corresponding [`FileExtractor`].
    pub fn from_manifest(manifest: AdapterManifest) -> Result<Arc<dyn FileExtractor>> {
        validate_adapter_manifest(&manifest)?;
        let runtime = AdapterRuntime::try_from(manifest.runtime)
            .map_err(|_| anyhow!("invalid adapter runtime {}", manifest.runtime))?;
        match runtime {
            AdapterRuntime::Subprocess => build_subprocess(manifest),
            AdapterRuntime::GenericFallback => build_generic(manifest),
            AdapterRuntime::BuiltinAst => build_builtin(&manifest.id),
            AdapterRuntime::TreeSitterQuery => {
                bail!(
                    "adapter '{}' uses tree-sitter-query runtime which is not enabled in this build",
                    manifest.id
                )
            }
            AdapterRuntime::Wasm => {
                bail!(
                    "adapter '{}' uses wasm runtime which is not enabled in this build",
                    manifest.id
                )
            }
            AdapterRuntime::Unspecified => bail!("adapter runtime must not be unspecified"),
        }
    }

    /// Build the default [`ExtractorRegistry`] populated with every compiled-in Tier 1 AST,
    /// document, corpus, and Tier 3 Generic Fallback adapter.
    pub fn default_registry() -> ExtractorRegistry {
        #[allow(unused_mut)]
        let mut reg = ExtractorRegistry::new();
        register_builtin_ast(&mut reg);
        register_builtin_docs(&mut reg);
        register_builtin_corpus(&mut reg);
        #[cfg(feature = "fallback-generic")]
        add_builtin_file(
            &mut reg,
            Arc::new(SpineAdapter::new(
                extractors::generic::GenericFallbackStrategy::default_polyglot(),
            )),
        );
        reg
    }
}

#[allow(dead_code)]
fn add_builtin_file(reg: &mut ExtractorRegistry, ext: Arc<dyn FileExtractor>) {
    let res = reg.register_file(ext);
    debug_assert!(
        res.is_ok(),
        "built-in file extractor failed registration: {res:?}"
    );
}

#[allow(dead_code)]
fn add_builtin_corpus(reg: &mut ExtractorRegistry, ext: Arc<dyn CorpusExtractor>) {
    let res = reg.register_corpus(ext);
    debug_assert!(
        res.is_ok(),
        "built-in corpus extractor failed registration: {res:?}"
    );
}

fn build_subprocess(manifest: AdapterManifest) -> Result<Arc<dyn FileExtractor>> {
    #[cfg(feature = "plugin-subprocess")]
    {
        let strat = extractors::subprocess::SubprocessPluginStrategy::from_manifest(manifest)?;
        Ok(Arc::new(SpineAdapter::new(strat)))
    }
    #[cfg(not(feature = "plugin-subprocess"))]
    {
        bail!(
            "cannot instantiate subprocess adapter '{}': `plugin-subprocess` feature is disabled",
            manifest.id
        )
    }
}

fn build_generic(manifest: AdapterManifest) -> Result<Arc<dyn FileExtractor>> {
    #[cfg(feature = "fallback-generic")]
    {
        let prio = if manifest.priority == 0 {
            extractors::generic::GenericFallbackStrategy::DEFAULT_PRIORITY
        } else {
            manifest.priority
        };
        let strat = extractors::generic::GenericFallbackStrategy::with_extensions(
            manifest.extensions,
            prio,
        );
        Ok(Arc::new(SpineAdapter::new(strat)))
    }
    #[cfg(not(feature = "fallback-generic"))]
    {
        bail!(
            "cannot instantiate generic fallback adapter '{}': `fallback-generic` feature is disabled",
            manifest.id
        )
    }
}

fn build_builtin(id: &str) -> Result<Arc<dyn FileExtractor>> {
    let reg = AdapterFactory::default_registry();
    reg.file_extractors()
        .iter()
        .find(|ext| ext.descriptor().id == id)
        .cloned()
        .ok_or_else(|| anyhow!("unknown built-in adapter id '{id}'"))
}

#[allow(dead_code)]
fn mount_language_package(reg: &mut ExtractorRegistry, pkg: &dyn lattice_core::LanguagePackage) {
    for ext in pkg.extractors() {
        add_builtin_file(reg, ext);
    }
}

fn register_builtin_ast(reg: &mut ExtractorRegistry) {
    let _ = reg;
    #[cfg(feature = "lang-rust")]
    mount_language_package(reg, &extractors::rust::RustLanguagePackage);
    #[cfg(feature = "lang-dart")]
    mount_language_package(reg, &extractors::dart::DartLanguagePackage);
    #[cfg(feature = "lang-go")]
    mount_language_package(reg, &extractors::go::GoLanguagePackage);
    #[cfg(feature = "lang-python")]
    mount_language_package(reg, &extractors::python::PythonLanguagePackage);
    #[cfg(feature = "lang-js-ts")]
    mount_language_package(reg, &extractors::js_ts::JsTsLanguagePackage);
    #[cfg(feature = "lang-proto")]
    mount_language_package(reg, &extractors::proto::ProtoLanguagePackage);
    #[cfg(feature = "lang-html")]
    mount_language_package(reg, &extractors::html::HtmlLanguagePackage);
    #[cfg(feature = "lang-css")]
    mount_language_package(reg, &extractors::css::CssLanguagePackage);
}

fn register_builtin_docs(reg: &mut ExtractorRegistry) {
    let _ = reg;
    #[cfg(feature = "docs-md")]
    add_builtin_file(reg, Arc::new(extractors::markdown::MarkdownExtractor));
    #[cfg(feature = "docs-yaml")]
    add_builtin_file(reg, Arc::new(extractors::yaml::YamlExtractor));
    #[cfg(feature = "docs-json")]
    add_builtin_file(reg, Arc::new(extractors::json::JsonExtractor));
}

fn register_builtin_corpus(reg: &mut ExtractorRegistry) {
    let _ = reg;
    #[cfg(feature = "corpus-scip")]
    add_builtin_corpus(
        reg,
        Arc::new(extractors::scip::ScipCorpusExtractor::default()),
    );
    #[cfg(feature = "corpus-manifests")]
    add_builtin_corpus(reg, Arc::new(extractors::manifest::ManifestCorpusExtractor));
    #[cfg(feature = "corpus-git")]
    add_builtin_corpus(
        reg,
        Arc::new(extractors::git::GitHistoryCorpusExtractor::default()),
    );
}
