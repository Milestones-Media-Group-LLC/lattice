#![forbid(unsafe_code)]

pub mod adapter;
mod adapter_proto;
pub mod overlay;
pub mod safe_io;
pub mod service;
pub mod spine;

pub use adapter::*;
pub use overlay::*;
pub use service::*;
pub use spine::*;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub const GRAPH_SCHEMA_VERSION: &str = "1.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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

impl Confidence {
    const fn rank(self) -> u8 {
        match self {
            Self::Ambiguous => 0,
            Self::Inferred => 1,
            Self::Extracted => 2,
        }
    }
}

impl PartialOrd for Confidence {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Confidence {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank().cmp(&other.rank())
    }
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta: BTreeMap<String, serde_json::Value>,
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta: BTreeMap<String, serde_json::Value>,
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
    #[serde(default)]
    pub extractor_id: String,
    #[serde(default)]
    pub extractor_version: String,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ServiceDiagnostic>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta: BTreeMap<String, serde_json::Value>,
}

impl GraphSnapshot {
    pub fn to_json_pretty(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json_str(raw: &str) -> Result<Self> {
        Ok(serde_json::from_str(raw)?)
    }

    pub fn save_json(&self, path: &Path) -> Result<()> {
        let encoded = self.to_json_pretty()?;
        safe_io::write_file_atomic(path, encoded.as_bytes())
            .with_context(|| format!("failed to write graph JSON to {}", path.display()))
    }

    pub fn load_json(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read graph JSON from {}", path.display()))?;
        Self::from_json_str(&raw)
            .with_context(|| format!("failed to parse graph JSON {}", path.display()))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphDiff {
    pub old_root: String,
    pub new_root: String,
    pub added_nodes: Vec<Node>,
    pub removed_nodes: Vec<Node>,
    pub added_edges: Vec<Edge>,
    pub removed_edges: Vec<Edge>,
    pub added_cycles: Vec<Vec<String>>,
    pub resolved_cycles: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyContextReport {
    pub ok: bool,
    pub yaml_files_checked: usize,
    pub markdown_files_checked: usize,
    pub errors: Vec<String>,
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
        if let Ok(Some(raw)) = safe_io::read_non_symlink_to_string(path) {
            if let Ok(cache) = serde_json::from_str::<Self>(&raw) {
                if cache.schema_version == GRAPH_SCHEMA_VERSION {
                    return cache;
                }
            }
        }
        Self::new()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let encoded = serde_json::to_string(self)?;
        safe_io::write_file_atomic(path, encoded.as_bytes())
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
                extractor_id: "extractor.ast.rust".to_string(),
                extractor_version: "0.1.0".to_string(),
                nodes: vec![],
                edges: vec![],
                pending_refs: vec![],
            },
        );
        cache.save(&cache_path).unwrap();
        let loaded = ExtractionCache::load(&cache_path);
        assert!(loaded.files.contains_key("src/lib.rs"));
    }

    #[test]
    fn confidence_orders_strictly_by_epistemic_strength() {
        assert!(Confidence::Extracted > Confidence::Inferred);
        assert!(Confidence::Inferred > Confidence::Ambiguous);
    }

    #[test]
    fn contract_version_matching_and_registry_validation() {
        assert!(contract_version_satisfies("1.0", "^1.0"));
        assert!(contract_version_satisfies("1.0", ">=1.0"));
        assert!(contract_version_satisfies("1.0", "1.0"));
        assert!(!contract_version_satisfies("1.0", "^2.0"));
        assert!(!contract_version_satisfies("1.0", ">=1.1"));

        let mut reg = ServiceRegistry::new();
        let desc = ServiceDescriptor {
            id: "extractor.ast.rust".to_string(),
            kind: ServiceKind::Extractor,
            version: "0.1.0".to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["rs".to_string()],
        };
        reg.register(desc.clone()).unwrap();
        assert!(reg.register(desc).is_err());

        let incompatible = ServiceDescriptor {
            id: "extractor.future".to_string(),
            kind: ServiceKind::Extractor,
            version: "2.0.0".to_string(),
            contract_req: "^2.0".to_string(),
            priority: 10,
            capabilities: vec![],
        };
        assert!(reg.register(incompatible).is_err());
    }

    #[test]
    fn service_boundary_captures_errors_and_panics() {
        let ok_res: std::result::Result<usize, ServiceDiagnostic> =
            ServiceBoundary::run("svc.test", Some("a.rs"), || Ok(42));
        assert_eq!(ok_res.unwrap(), 42);

        let err_res: std::result::Result<(), ServiceDiagnostic> =
            ServiceBoundary::run("svc.test", Some("b.rs"), || {
                Err(anyhow::anyhow!("bad syntax"))
            });
        let err_diag = err_res.unwrap_err();
        assert_eq!(err_diag.service_id, "svc.test");
        assert_eq!(err_diag.source_file.as_deref(), Some("b.rs"));
        assert!(err_diag.message.contains("bad syntax"));

        let panic_res: std::result::Result<(), ServiceDiagnostic> =
            ServiceBoundary::run("svc.panic", Some("c.rs"), || -> Result<()> {
                panic!("boom in grammar");
            });
        let panic_diag = panic_res.unwrap_err();
        assert_eq!(panic_diag.service_id, "svc.panic");
        assert!(panic_diag.message.contains("boom in grammar"));
    }

    #[test]
    fn validate_provenance_enforces_inv01() {
        let valid = Edge {
            source: "a".into(),
            target: "b".into(),
            relation: EdgeKind::Calls,
            confidence: Confidence::Extracted,
            confidence_score: 0.9,
            source_file: "src/lib.rs".into(),
            line: 12,
            meta: BTreeMap::new(),
        };
        assert!(validate_provenance(&valid).is_ok());

        let mut bad_file = valid.clone();
        bad_file.source_file = "   ".into();
        assert!(validate_provenance(&bad_file).is_err());

        let mut bad_line = valid.clone();
        bad_line.line = 0;
        assert!(validate_provenance(&bad_line).is_err());

        let mut bad_score = valid;
        bad_score.confidence_score = 1.5;
        assert!(validate_provenance(&bad_score).is_err());
    }

    #[test]
    fn deserializes_legacy_extraction_and_snapshot_json() {
        let legacy_ext = r#"{
            "source_file": "src/a.rs",
            "language": "rust",
            "content_hash": "abc",
            "nodes": [{
                "id": "file:src/a.rs",
                "label": "a.rs",
                "kind": "file",
                "language": "rust",
                "source_file": "src/a.rs",
                "line": 1
            }],
            "edges": [{
                "source": "a",
                "target": "b",
                "relation": "calls",
                "confidence": "EXTRACTED",
                "confidence_score": 1.0,
                "source_file": "src/a.rs",
                "line": 2
            }],
            "pending_refs": []
        }"#;
        let parsed_ext: FileExtraction = serde_json::from_str(legacy_ext).unwrap();
        assert_eq!(parsed_ext.extractor_id, "");
        assert!(parsed_ext.nodes[0].meta.is_empty());
        assert!(parsed_ext.edges[0].meta.is_empty());

        let legacy_snap = r#"{
            "directed": true,
            "multigraph": false,
            "schema_version": "1.0",
            "root": ".",
            "stats": {
                "total_files": 0,
                "total_nodes": 0,
                "total_edges": 0,
                "extracted_edges": 0,
                "inferred_edges": 0,
                "ambiguous_edges": 0,
                "communities": 0,
                "languages": {}
            },
            "nodes": [],
            "links": [],
            "communities": [],
            "god_nodes": [],
            "surprising_bridges": [],
            "import_cycles": []
        }"#;
        let parsed_snap = GraphSnapshot::from_json_str(legacy_snap).unwrap();
        assert!(parsed_snap.diagnostics.is_empty());
        assert!(parsed_snap.extensions.is_empty());
        assert!(parsed_snap.meta.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn save_json_and_cache_reject_symlink_targets_without_modifying_external_files() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let repo = dir.path().join("repo");
        let outside = dir.path().join("outside");
        fs::create_dir_all(repo.join(".lattice")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let graph_canary = outside.join("graph_target.txt");
        let cache_canary = outside.join("cache_target.txt");
        fs::write(&graph_canary, "ORIGINAL_GRAPH_CANARY\n").unwrap();
        fs::write(&cache_canary, "ORIGINAL_CACHE_CANARY\n").unwrap();

        let graph_link = repo.join(".lattice/graph.json");
        let cache_link = repo.join(".lattice/cache.json");
        symlink(&graph_canary, &graph_link).unwrap();
        symlink(&cache_canary, &cache_link).unwrap();

        let snap = GraphSnapshot {
            directed: true,
            multigraph: false,
            schema_version: GRAPH_SCHEMA_VERSION.to_string(),
            root: ".".to_string(),
            stats: GraphStats {
                total_files: 0,
                total_nodes: 0,
                total_edges: 0,
                extracted_edges: 0,
                inferred_edges: 0,
                ambiguous_edges: 0,
                communities: 0,
                languages: BTreeMap::new(),
            },
            nodes: vec![],
            links: vec![],
            communities: vec![],
            god_nodes: vec![],
            surprising_bridges: vec![],
            import_cycles: vec![],
            diagnostics: vec![],
            extensions: BTreeMap::new(),
            meta: BTreeMap::new(),
        };

        let err = snap.save_json(&graph_link).unwrap_err();
        assert!(format!("{err:#}").contains("symlink"));
        assert_eq!(
            fs::read_to_string(&graph_canary).unwrap(),
            "ORIGINAL_GRAPH_CANARY\n"
        );

        let cache = ExtractionCache::new();
        let err = cache.save(&cache_link).unwrap_err();
        assert!(format!("{err:#}").contains("symlink"));
        assert_eq!(
            fs::read_to_string(&cache_canary).unwrap(),
            "ORIGINAL_CACHE_CANARY\n"
        );

        // ExtractionCache::load should also ignore symlinked cache files.
        let loaded = ExtractionCache::load(&cache_link);
        assert!(loaded.files.is_empty());

        // Symlinked output directory must also be rejected.
        let linked_dir = repo.join("linked_out");
        symlink(&outside, &linked_dir).unwrap();
        let err = snap.save_json(&linked_dir.join("graph.json")).unwrap_err();
        assert!(format!("{err:#}").contains("symlink"));
        assert!(!outside.join("graph.json").exists());
    }
}
