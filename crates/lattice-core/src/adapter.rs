//! Canonical core contract and logic spine (`AnalysisSpine`, `SyntaxStrategy`,
//! `AnalysisBuilder`) shared across all built-in AST, generic fallback, and plugin adapters.

use crate::{
    file_node_id, normalize_rel, sha256_hex, symbol_node_id, validate_provenance, Confidence, Edge,
    EdgeKind, FileExtraction, FileInput, Node, NodeKind, PendingRef,
};
use anyhow::{anyhow, bail, Result};
pub use mmg_public_proto::graph::v1::{
    AdapterCapability, AdapterManifest, AdapterRuntime, BlockDelimiterStyle, CallableMetrics,
    CommentStyle, FileAnalysis as ProtoFileAnalysis, FileAnalysisRequest, FileComplexityMetrics,
    FingerprintBundle, LanguageFingerprint, LanguageProfile, ParamSyntaxStyle, RidgeFeature,
    RidgeKind, RidgeScoreCard, RidgeVector, SignalFusionResult, SignalLayer, StringDelimiterStyle,
    TieBreakerRule, UnknownEdgeMarker,
};
pub use mmg_public_proto::textproto::TextProtoError;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

pub const ADAPTER_MANIFEST_SCHEMA_VERSION: u32 = mmg_public_proto::ADAPTER_MANIFEST_SCHEMA_VERSION;
pub const LANGUAGE_FINGERPRINT_SCHEMA_VERSION: u32 =
    mmg_public_proto::LANGUAGE_FINGERPRINT_SCHEMA_VERSION;
pub const MAX_ADAPTER_INPUT_BYTES: usize = 2 * 1024 * 1024;
pub const DEFAULT_PLUGIN_TIMEOUT_MS: u32 = 10_000;
pub const MAX_PLUGIN_TIMEOUT_MS: u32 = 60_000;
pub const DEFAULT_PLUGIN_MAX_OUTPUT_BYTES: u32 = 2 * 1024 * 1024;
pub const MAX_PLUGIN_OUTPUT_BYTES: u32 = 4 * 1024 * 1024;
pub const FALLBACK_CONFIDENCE_CAP: f32 = 0.55;

/// Unified per-file analysis output emitted by every strategy running on [`AnalysisSpine`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileAnalysis {
    pub extraction: FileExtraction,
    pub mode: AdapterRuntime,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown_edges: Vec<UnknownEdgeMarker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complexity: Option<FileComplexityMetrics>,
}

/// Normalized, preflight-verified source input passed into a [`SyntaxStrategy`].
pub struct SpineInput<'a> {
    pub rel_path: String,
    pub file_id: String,
    pub file_label: String,
    pub content_hash: String,
    pub source: &'a str,
    pub bytes: &'a [u8],
}

/// Shared collector populated by any [`SyntaxStrategy`] inside [`AnalysisSpine::run`].
pub struct AnalysisBuilder {
    pub language: String,
    pub rel_path: String,
    pub file_id: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub pending_refs: Vec<PendingRef>,
    pub unknown_edges: Vec<UnknownEdgeMarker>,
    pub complexity: Option<FileComplexityMetrics>,
}

/// Structured metadata for emitting a symbol node + `Contains` edge via [`AnalysisBuilder`].
pub struct SymbolSpec<'a> {
    pub scope: Option<&'a str>,
    pub name: String,
    pub kind: NodeKind,
    pub line: usize,
    pub end_line: Option<usize>,
    pub signature: Option<String>,
}

impl AnalysisBuilder {
    pub fn set_language(&mut self, language: impl Into<String>) {
        let lang = language.into();
        if let Some(file_node) = self.nodes.first_mut() {
            file_node.language = lang.clone();
        }
        self.language = lang;
    }

    pub fn add_symbol(&mut self, owner_id: &str, spec: SymbolSpec<'_>) -> String {
        let line = spec.line.max(1);
        let id = symbol_node_id(&self.rel_path, spec.scope, &spec.name, line);
        self.nodes.push(Node {
            id: id.clone(),
            label: spec.name,
            kind: spec.kind,
            language: self.language.clone(),
            source_file: self.rel_path.clone(),
            line,
            end_line: spec.end_line,
            community: None,
            signature: spec.signature,
            meta: BTreeMap::new(),
        });
        self.edges.push(Edge {
            source: owner_id.to_string(),
            target: id.clone(),
            relation: EdgeKind::Contains,
            confidence: Confidence::Extracted,
            confidence_score: 1.0,
            source_file: self.rel_path.clone(),
            line,
            meta: BTreeMap::new(),
        });
        id
    }

    pub fn add_ref(&mut self, from_id: &str, target: &str, relation: EdgeKind, line: usize) {
        let clean = target.trim().trim_matches(['"', '\'', ';']);
        if clean.is_empty() {
            return;
        }
        self.pending_refs.push(PendingRef {
            from_id: from_id.to_string(),
            target_name: clean.to_string(),
            relation,
            source_file: self.rel_path.clone(),
            line: line.max(1),
        });
    }

    pub fn add_unknown_edge(
        &mut self,
        kind: impl Into<String>,
        detail: impl Into<String>,
        line: u32,
    ) {
        self.unknown_edges.push(UnknownEdgeMarker {
            kind: kind.into(),
            detail: detail.into(),
            line: line.max(1),
        });
    }
}

/// Strategy Pattern contract implemented by every built-in AST, fallback, and plugin adapter.
pub trait SyntaxStrategy: Send + Sync {
    fn manifest(&self) -> AdapterManifest;
    fn matches(&self, rel_path: &str) -> bool;
    fn analyze_into(
        &self,
        input: &SpineInput<'_>,
        out: &mut AnalysisBuilder,
        requested: &[AdapterCapability],
    ) -> Result<()>;
}

/// Core logic spine enforcing preflight, provenance, epistemic ceiling, and determinism.
pub struct AnalysisSpine;

impl AnalysisSpine {
    pub fn run<S: SyntaxStrategy>(
        strategy: &S,
        input: &FileInput<'_>,
        requested: &[AdapterCapability],
    ) -> Result<FileAnalysis> {
        let manifest = strategy.manifest();
        let mode = AdapterRuntime::try_from(manifest.runtime).unwrap_or(AdapterRuntime::BuiltinAst);
        let spine_in = preflight_input(input)?;
        let mut builder = seed_builder(&spine_in, &manifest);
        strategy.analyze_into(&spine_in, &mut builder, requested)?;
        finalize_analysis(builder, &spine_in, &manifest, mode)
    }
}

fn preflight_input<'a>(input: &FileInput<'a>) -> Result<SpineInput<'a>> {
    if input.bytes.len() > MAX_ADAPTER_INPUT_BYTES {
        bail!(
            "file {} exceeds {} byte adapter limit",
            input.rel_path,
            MAX_ADAPTER_INPUT_BYTES
        );
    }
    if input.bytes.contains(&0) {
        bail!("binary NUL byte rejected in {}", input.rel_path);
    }
    let source = std::str::from_utf8(input.bytes)
        .map_err(|_| anyhow!("non-UTF-8 source file {}", input.rel_path))?;
    let rel_path = normalize_rel(input.rel_path);
    let file_id = file_node_id(&rel_path);
    let file_label = Path::new(&rel_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&rel_path)
        .to_string();
    let content_hash = if input.content_hash.trim().is_empty() {
        sha256_hex(input.bytes)
    } else {
        input.content_hash.to_string()
    };
    Ok(SpineInput {
        rel_path,
        file_id,
        file_label,
        content_hash,
        source,
        bytes: input.bytes,
    })
}

fn seed_builder(input: &SpineInput<'_>, manifest: &AdapterManifest) -> AnalysisBuilder {
    let default_lang = manifest
        .languages
        .first()
        .cloned()
        .unwrap_or_else(|| "generic".to_string());
    let mut meta = BTreeMap::new();
    meta.insert("content_hash".to_string(), json!(input.content_hash));
    let file_node = Node {
        id: input.file_id.clone(),
        label: input.file_label.clone(),
        kind: NodeKind::File,
        language: default_lang.clone(),
        source_file: input.rel_path.clone(),
        line: 1,
        end_line: Some(input.source.lines().count().max(1)),
        community: None,
        signature: None,
        meta,
    };
    AnalysisBuilder {
        language: default_lang,
        rel_path: input.rel_path.clone(),
        file_id: input.file_id.clone(),
        nodes: vec![file_node],
        edges: Vec::new(),
        pending_refs: Vec::new(),
        unknown_edges: Vec::new(),
        complexity: None,
    }
}

fn finalize_analysis(
    mut b: AnalysisBuilder,
    input: &SpineInput<'_>,
    manifest: &AdapterManifest,
    mode: AdapterRuntime,
) -> Result<FileAnalysis> {
    if mode == AdapterRuntime::GenericFallback {
        for edge in &mut b.edges {
            if edge.confidence == Confidence::Extracted {
                edge.confidence = Confidence::Inferred;
            }
            edge.confidence_score = edge.confidence_score.min(FALLBACK_CONFIDENCE_CAP);
        }
        if let Some(file_node) = b.nodes.first_mut() {
            file_node.meta.insert("fallback".to_string(), json!(true));
        }
        if !b
            .unknown_edges
            .iter()
            .any(|u| u.kind == "generic_fallback_parser")
        {
            b.unknown_edges.push(UnknownEdgeMarker {
                kind: "generic_fallback_parser".to_string(),
                detail: b.language.clone(),
                line: 1,
            });
        }
    }
    for edge in &b.edges {
        validate_provenance(edge)?;
    }
    for pr in &mut b.pending_refs {
        pr.target_name = pr.target_name.trim().trim_matches(['"', '\'']).to_string();
    }
    b.pending_refs.retain(|pr| !pr.target_name.is_empty());
    b.unknown_edges.sort();
    b.unknown_edges.dedup();
    if let Some(c) = &mut b.complexity {
        c.mode = mode as i32;
        if c.language.is_empty() {
            c.language = b.language.clone();
        }
    }
    Ok(FileAnalysis {
        extraction: FileExtraction {
            source_file: input.rel_path.clone(),
            language: b.language,
            content_hash: input.content_hash.clone(),
            extractor_id: manifest.id.clone(),
            extractor_version: manifest.version.clone(),
            nodes: b.nodes,
            edges: b.edges,
            pending_refs: b.pending_refs,
        },
        mode,
        unknown_edges: b.unknown_edges,
        complexity: b.complexity,
    })
}

fn looks_like_inline_secret(s: &str) -> bool {
    let lower = s.trim().to_ascii_lowercase();
    lower.starts_with("bearer ")
        || lower.starts_with("basic ")
        || lower.contains("sk-")
        || lower.contains("xai-")
        || lower.contains("ghp_")
        || lower.contains("github_pat_")
}

fn valid_env_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=64).contains(&bytes.len())
        && (bytes[0].is_ascii_uppercase() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}

fn is_unsafe_command(cmd: &str) -> bool {
    cmd.is_empty()
        || cmd.len() > 256
        || cmd.contains("..")
        || cmd.chars().any(char::is_whitespace)
        || cmd.contains([';', '|', '&', '$', '`', '>', '<'])
        || looks_like_inline_secret(cmd)
}

fn is_valid_adapter_id(id: &str) -> bool {
    (2..=64).contains(&id.len())
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_')
        })
}

fn validate_subprocess_manifest(m: &AdapterManifest) -> Result<()> {
    if is_unsafe_command(&m.command) {
        bail!("unsafe subprocess adapter command in '{}'", m.id);
    }
    if m.args.len() > 32 || m.pass_env.len() > 32 {
        bail!("subprocess adapter args/pass_env exceed limit");
    }
    if m.args
        .iter()
        .any(|a| a.len() > 256 || looks_like_inline_secret(a))
    {
        bail!("unsafe subprocess adapter arg in '{}'", m.id);
    }
    if m.pass_env.iter().any(|e| !valid_env_name(e)) {
        bail!("invalid pass_env identifier in '{}'", m.id);
    }
    Ok(())
}

fn validate_manifest_limits(m: &AdapterManifest) -> Result<()> {
    if m.timeout_ms != 0 && !(100..=MAX_PLUGIN_TIMEOUT_MS).contains(&m.timeout_ms) {
        bail!("adapter timeout_ms {} out of bounds", m.timeout_ms);
    }
    if m.max_output_bytes != 0 && !(1024..=MAX_PLUGIN_OUTPUT_BYTES).contains(&m.max_output_bytes) {
        bail!(
            "adapter max_output_bytes {} out of bounds",
            m.max_output_bytes
        );
    }
    Ok(())
}

/// Fail-closed validation of an [`AdapterManifest`] before factory instantiation.
pub fn validate_adapter_manifest(m: &AdapterManifest) -> Result<()> {
    if m.schema_version != ADAPTER_MANIFEST_SCHEMA_VERSION {
        bail!(
            "unsupported adapter manifest schema_version {}",
            m.schema_version
        );
    }
    if !is_valid_adapter_id(&m.id) || m.version.trim().is_empty() || m.extensions.len() > 64 {
        bail!("invalid adapter manifest id/version/extensions");
    }
    let runtime = AdapterRuntime::try_from(m.runtime)
        .map_err(|_| anyhow!("invalid adapter runtime {}", m.runtime))?;
    if runtime == AdapterRuntime::Unspecified {
        bail!("adapter runtime must not be unspecified");
    }
    validate_manifest_limits(m)?;
    if runtime == AdapterRuntime::Subprocess {
        validate_subprocess_manifest(m)?;
    }
    Ok(())
}
