//! Generic [`FileExtractor`] adapter running any [`SyntaxStrategy`] through [`AnalysisSpine`].

use anyhow::Result;
use lattice_core::{
    AdapterCapability, AdapterRuntime, AnalysisSpine, FileAnalysis, FileExtraction, FileExtractor,
    FileInput, ServiceDescriptor, ServiceKind, SyntaxStrategy,
};

/// Single unified [`FileExtractor`] implementation wrapping any [`SyntaxStrategy`].
///
/// Built-in AST extractors, external subprocess plugins, and the generic polyglot fallback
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
