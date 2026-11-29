use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub const GRAPH_SCHEMA_VERSION: &str = "1.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    File,
    Module,
    Class,
    Struct,
    Enum,
    Trait,
    Interface,
    Function,
    Method,
    Message,
    Service,
    Rpc,
    Document,
    Heading,
    ConfigKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    Contains,
    Imports,
    Calls,
    Inherits,
    Implements,
    References,
    Documents,
}

/// Edge provenance tag matching Graphify's epistemic contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Confidence {
    Extracted,
    Inferred,
    Ambiguous,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    pub language: String,
    pub source_file: String,
    pub line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub community: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub source: String,
    pub target: String,
    pub relation: EdgeKind,
    pub confidence: Confidence,
    pub confidence_score: f32,
    pub source_file: String,
    pub line: usize,
}

/// Unresolved symbol/import/call reference emitted per file and linked globally by `lattice-graph`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRef {
    pub from_id: String,
    pub target_name: String,
    pub relation: EdgeKind,
    pub source_file: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileExtraction {
    pub source_file: String,
    pub language: String,
    pub content_hash: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub pending_refs: Vec<PendingRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Community {
    pub id: usize,
    pub label: String,
    pub node_ids: Vec<String>,
    pub cohesion: f32,
    pub languages: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GodNode {
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    pub source_file: String,
    pub degree: usize,
    pub in_degree: usize,
    pub out_degree: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SurprisingBridge {
    pub source: String,
    pub source_label: String,
    pub target: String,
    pub target_label: String,
    pub source_community: usize,
    pub target_community: usize,
    pub relation: EdgeKind,
    pub confidence: Confidence,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphStats {
    pub total_files: usize,
    pub total_nodes: usize,
    pub total_edges: usize,
    pub extracted_edges: usize,
    pub inferred_edges: usize,
    pub ambiguous_edges: usize,
    pub communities: usize,
    pub languages: BTreeMap<String, usize>,
}

/// Persistent Graphify/NetworkX node-link compatible knowledge graph snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphSnapshot {
    pub directed: bool,
    pub multigraph: bool,
    pub schema_version: String,
    pub root: String,
    pub stats: GraphStats,
    pub nodes: Vec<Node>,
    pub links: Vec<Edge>,
    pub communities: Vec<Community>,
    pub god_nodes: Vec<GodNode>,
    pub surprising_bridges: Vec<SurprisingBridge>,
    pub import_cycles: Vec<Vec<String>>,
}

impl GraphSnapshot {
    pub fn save_json(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let encoded = serde_json::to_string_pretty(self)?;
        fs::write(path, encoded)
            .with_context(|| format!("failed to write graph JSON to {}", path.display()))
    }

    pub fn load_json(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read graph JSON from {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse graph JSON {}", path.display()))
    }
}

/// Content-hash incremental extraction cache keyed by repository-relative file path.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ExtractionCache {
    pub schema_version: String,
    pub files: BTreeMap<String, FileExtraction>,
}

impl ExtractionCache {
    pub fn new() -> Self {
        Self {
            schema_version: GRAPH_SCHEMA_VERSION.to_string(),
            files: BTreeMap::new(),
        }
    }

    pub fn load(path: &Path) -> Self {
        if let Ok(raw) = fs::read_to_string(path) {
            if let Ok(cache) = serde_json::from_str::<Self>(&raw) {
                if cache.schema_version == GRAPH_SCHEMA_VERSION {
                    return cache;
                }
            }
        }
        Self::new()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let encoded = serde_json::to_string(self)?;
        fs::write(path, encoded)
            .with_context(|| format!("failed to write cache to {}", path.display()))
    }
}

/// Compute lowercase hex SHA-256 of bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Build a stable, deterministic canonical node ID relative to repository root.
pub fn file_node_id(rel_path: &str) -> String {
    format!("file:{}", normalize_rel(rel_path))
}

/// Build a deterministic symbol node ID scoped to its file (and optional container).
pub fn symbol_node_id(rel_path: &str, scope: Option<&str>, name: &str, line: usize) -> String {
    let norm = normalize_rel(rel_path);
    match scope {
        Some(s) if !s.is_empty() => format!("sym:{norm}::{s}.{name}@{line}"),
        _ => format!("sym:{norm}::{name}@{line}"),
    }
}

pub fn normalize_rel(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn deterministic_ids_and_cache_roundtrip() {
        assert_eq!(file_node_id("./crates/a/lib.rs"), "file:crates/a/lib.rs");
        assert_eq!(
            symbol_node_id("src/main.rs", Some("Engine"), "run", 42),
            "sym:src/main.rs::Engine.run@42"
        );
        assert_eq!(sha256_hex(b"hello").len(), 64);

        let dir = tempdir().unwrap();
        let cache_path = dir.path().join("cache.json");
        let mut cache = ExtractionCache::new();
        cache.files.insert(
            "src/lib.rs".to_string(),
            FileExtraction {
                source_file: "src/lib.rs".to_string(),
                language: "rust".to_string(),
                content_hash: sha256_hex(b"fn a() {}"),
                nodes: vec![],
                edges: vec![],
                pending_refs: vec![],
            },
        );
        cache.save(&cache_path).unwrap();
        let loaded = ExtractionCache::load(&cache_path);
        assert!(loaded.files.contains_key("src/lib.rs"));
    }
}
