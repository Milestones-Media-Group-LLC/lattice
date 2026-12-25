//! Core language-package contracts: [`SpineAdapter`] (unified [`FileExtractor`] wrapper over any
//! [`SyntaxStrategy`]) and [`LanguagePackage`] (self-contained language micro-package contract).

use crate::{
    AdapterCapability, AdapterRuntime, AnalysisSpine, FileAnalysis, FileExtraction, FileExtractor,
    FileInput, LanguageFingerprint, ServiceDescriptor, ServiceKind, SyntaxStrategy,
};
use anyhow::Result;
use std::sync::Arc;

/// Self-contained language package contract implemented by every Tier-1 AST language crate
/// (`languages/lattice-lang-*`) and third-party language package.
///
/// Each language package depends only on `lattice-core` (plus its own optional grammar crate)
/// and never cross-imports sibling language packages.
pub trait LanguagePackage: Send + Sync {
    /// Canonical lowercase language identifier (e.g., `"dart"`, `"rust"`).
    fn language(&self) -> &'static str;

    /// Optional canonical `.textproto`-backed fingerprint, profile, and Fine tie-breakers.
    fn fingerprint(&self) -> Option<LanguageFingerprint> {
        None
    }

    /// Compiled-in [`FileExtractor`] instances exported by this language package.
    fn extractors(&self) -> Vec<Arc<dyn FileExtractor>>;
}

/// Single unified [`FileExtractor`] implementation wrapping any [`SyntaxStrategy`].
///
/// Built-in AST language packages, external subprocess plugins, and the generic polyglot fallback
/// all run through `SpineAdapter<S>` so every tier shares preflight validation, provenance
/// checks, epistemic confidence caps, and deterministic ordering.
#[derive(Debug, Clone)]
pub struct SpineAdapter<S: SyntaxStrategy> {
    strategy: S,
}

impl<S: SyntaxStrategy> SpineAdapter<S> {
    pub fn new(strategy: S) -> Self {
        Self { strategy }
    }

    pub fn strategy(&self) -> &S {
        &self.strategy
    }
}

impl<S: SyntaxStrategy + 'static> FileExtractor for SpineAdapter<S> {
    fn descriptor(&self) -> ServiceDescriptor {
        let m = self.strategy.manifest();
        let contract_req = if m.contract_req.trim().is_empty() {
            "^1.0".to_string()
        } else {
            m.contract_req
        };
        ServiceDescriptor {
            id: m.id,
            kind: ServiceKind::Extractor,
            version: m.version,
            contract_req,
            priority: u16::try_from(m.priority).unwrap_or(u16::MAX),
            capabilities: m
                .extensions
                .into_iter()
                .map(|e| e.trim_start_matches('.').to_string())
                .collect(),
        }
    }

    fn runtime(&self) -> AdapterRuntime {
        let m = self.strategy.manifest();
        AdapterRuntime::try_from(m.runtime).unwrap_or(AdapterRuntime::BuiltinAst)
    }

    fn capabilities(&self) -> Vec<AdapterCapability> {
        let m = self.strategy.manifest();
        let caps: Vec<AdapterCapability> = m
            .capabilities
            .into_iter()
            .filter_map(|v| AdapterCapability::try_from(v).ok())
            .filter(|c| *c != AdapterCapability::Unspecified)
            .collect();
        if caps.is_empty() {
            vec![AdapterCapability::Graph]
        } else {
            caps
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        self.strategy.matches(rel_path)
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let analysis = AnalysisSpine::run(&self.strategy, input, &[AdapterCapability::Graph])?;
        Ok(analysis.extraction)
    }

    fn analyze(
        &self,
        input: &FileInput<'_>,
        requested: &[AdapterCapability],
    ) -> Result<FileAnalysis> {
        AnalysisSpine::run(&self.strategy, input, requested)
    }
}
