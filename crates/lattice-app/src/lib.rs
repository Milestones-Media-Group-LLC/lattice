pub mod assist;
pub mod federation;
pub mod mcp_modules;
pub mod path_guard;
pub mod pr_impact;
pub mod scip_runner;
pub mod verify_context;
pub mod watch;
/// Backwards-compatibility alias for the unified [`watch`] module.
pub use watch as watch_adaptive;

pub use assist::{apply_overlay_to_graph, export_dossier_from_graph};
pub use federation::{FederationOutcome, FederationRequest, RepoTarget};
pub use lattice_graph::{PipelinePreset, SemanticSearchHit, SemanticSearchOptions};
pub use mcp_modules::*;
pub use path_guard::WorkspacePathGuard;
pub use pr_impact::{ImpactedSymbol, PrImpactReport, PrImpactRequest, RiskLevel};
pub use scip_runner::{ScipIndexerPlan, ScipLanguage, ScipRunReport, ScipRunRequest};
pub use verify_context::run_verify_context;
pub use watch::{
    AdaptiveDirTreeBackend, AdaptiveWatchConfig, PollingWatchBackend, ScanMetrics, WatchBackend,
    WatchConfig, WatchEvent,
};

use anyhow::Result;
use lattice_core::{
    safe_io, ExportBundle, ExportOptions, ExtractionCache, GraphDiff, GraphSnapshot, GraphStats,
    ServiceDescriptor, ServiceDiagnostic, ServiceKind, ServiceRegistry, VerifyContextReport,
    GRAPH_SCHEMA_VERSION,
};
use lattice_extract::{extract_corpus_with, ExtractorRegistry};
use lattice_graph::{
    DefaultDiffStrategy, GraphPipeline, QueryEngine, SemanticIndex, SnapshotDiffStrategy,
};
use lattice_mcp::McpServer;
use lattice_report::ExporterRegistry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

#[derive(Debug, Clone)]
pub struct BuildRequest {
    pub root: PathBuf,
    pub out_dir: PathBuf,
    pub no_cache: bool,
    pub preset: PipelinePreset,
    pub formats: Vec<String>,
}

impl Default for BuildRequest {
    fn default() -> Self {
        Self {
            root: PathBuf::from("."),
            out_dir: PathBuf::from(".lattice"),
            no_cache: false,
            preset: PipelinePreset::Default,
            formats: vec!["json".to_string(), "markdown".to_string()],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildOutcome {
    pub graph_path: PathBuf,
    pub report_path: Option<PathBuf>,
    pub written_files: Vec<PathBuf>,
    pub cache_hits: usize,
    pub parsed_files: usize,
    pub diagnostics: Vec<ServiceDiagnostic>,
    pub stats: GraphStats,
}

struct EngineCacheEntry {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    engine: Arc<QueryEngine>,
    semantic_index: Arc<OnceLock<Arc<SemanticIndex>>>,
}

type CachedEngineHandle = (Arc<QueryEngine>, Arc<OnceLock<Arc<SemanticIndex>>>);

/// In-memory `graph.json` query cache keyed by canonical path, file length, and modification time.
#[derive(Default)]
pub struct CachedGraphHost {
    entry: Mutex<Option<EngineCacheEntry>>,
    reloads: AtomicUsize,
    semantic_builds: AtomicUsize,
}

impl CachedGraphHost {
    pub fn new() -> Self {
        Self::default()
    }

    fn load_entry(&self, path: &Path) -> Result<CachedEngineHandle> {
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let meta = fs::metadata(&canonical).ok();
        let modified = meta.as_ref().and_then(|m| m.modified().ok());
        let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);

        {
            let guard = self.entry.lock().expect("CachedGraphHost mutex poisoned");
            if let Some(cached) = guard.as_ref() {
                if cached.path == canonical
                    && cached.modified.is_some()
                    && cached.modified == modified
                    && cached.len == len
                {
                    return Ok((
                        Arc::clone(&cached.engine),
                        Arc::clone(&cached.semantic_index),
                    ));
                }
            }
        }

        let snap = GraphSnapshot::load_json(&canonical)?;
        let engine = Arc::new(QueryEngine::from_snapshot(snap));
        let semantic_index = Arc::new(OnceLock::new());
        self.reloads.fetch_add(1, Ordering::Relaxed);

        let mut guard = self.entry.lock().expect("CachedGraphHost mutex poisoned");
        *guard = Some(EngineCacheEntry {
            path: canonical,
            modified,
            len,
            engine: Arc::clone(&engine),
            semantic_index: Arc::clone(&semantic_index),
        });
        Ok((engine, semantic_index))
    }

    pub fn load(&self, path: &Path) -> Result<Arc<QueryEngine>> {
        self.load_entry(path).map(|(engine, _)| engine)
    }

    pub fn load_semantic_index(&self, path: &Path) -> Result<Arc<SemanticIndex>> {
        let (engine, slot) = self.load_entry(path)?;
        let index = slot.get_or_init(|| {
            self.semantic_builds.fetch_add(1, Ordering::Relaxed);
            Arc::new(SemanticIndex::build(engine.snapshot()))
        });
        Ok(Arc::clone(index))
    }

    pub fn invalidate(&self) {
        let mut guard = self.entry.lock().expect("CachedGraphHost mutex poisoned");
        *guard = None;
    }

    pub fn reload_count(&self) -> usize {
        self.reloads.load(Ordering::Relaxed)
    }

    pub fn semantic_index_build_count(&self) -> usize {
        self.semantic_builds.load(Ordering::Relaxed)
    }
}

/// L2 composition shell wiring all isolated L1 nano-services (`extract`, `graph`, `report`, `mcp`)
/// under a unified [`ServiceRegistry`] validated against [`GRAPH_SCHEMA_VERSION`].
pub struct LatticeApp {
    registry: ServiceRegistry,
    extractors: ExtractorRegistry,
    exporters: ExporterRegistry,
    default_preset: PipelinePreset,
    graph_cache: CachedGraphHost,
}

impl LatticeApp {
    pub fn default_builtin() -> Result<Self> {
        let extractors = ExtractorRegistry::default_builtin();
        let exporters = ExporterRegistry::default_builtin();
        let mut registry = ServiceRegistry::new();

        registry.register(ServiceDescriptor {
            id: "app.lattice_host".to_string(),
            kind: ServiceKind::Host,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 0,
            capabilities: vec![
                "build".to_string(),
                "query".to_string(),
                "export".to_string(),
                "diff".to_string(),
                "verify_context".to_string(),
                "watch".to_string(),
                "federate".to_string(),
                "scip".to_string(),
                "search".to_string(),
                "pr_impact".to_string(),
                "mcp_http".to_string(),
            ],
        })?;

        for desc in extractors.descriptors() {
            registry.register(desc)?;
        }

        for preset in [
            PipelinePreset::Default,
            PipelinePreset::Fast,
            PipelinePreset::Federated,
            PipelinePreset::Scip,
        ] {
            for desc in GraphPipeline::preset(preset).descriptors() {
                if registry.get(&desc.id).is_none() {
                    registry.register(desc)?;
                }
            }
        }
        let diff_desc = DefaultDiffStrategy.descriptor();
        if registry.get(&diff_desc.id).is_none() {
            registry.register(diff_desc)?;
        }

        for desc in exporters.descriptors() {
            registry.register(desc)?;
        }

        registry.register(McpServer::new().descriptor())?;
        registry.register(McpServer::new().http_descriptor())?;
        registry.register(build_tools_descriptor())?;
        registry.register(query_tools_descriptor())?;
        let exporter_ids = exporters.ids().into_iter().map(str::to_string).collect();
        registry.register(report_tools_descriptor(exporter_ids))?;
        registry.register(diff_tools_descriptor())?;
        registry.register(verify_tools_descriptor())?;
        registry.register(federation_tools_descriptor())?;
        registry.register(semantic_tools_descriptor())?;
        registry.register(pr_impact_tools_descriptor())?;
        registry.register(scip_tools_descriptor())?;

        Ok(Self {
            registry,
            extractors,
            exporters,
            default_preset: PipelinePreset::Default,
            graph_cache: CachedGraphHost::new(),
        })
    }

    pub fn default_preset(&self) -> PipelinePreset {
        self.default_preset
    }

    pub fn extractors(&self) -> &ExtractorRegistry {
        &self.extractors
    }

    pub fn exporters(&self) -> &ExporterRegistry {
        &self.exporters
    }

    pub fn services(&self) -> Vec<ServiceDescriptor> {
        self.registry.descriptors().into_iter().cloned().collect()
    }

    pub fn engine_reload_count(&self) -> usize {
        self.graph_cache.reload_count()
    }

    pub fn semantic_index_build_count(&self) -> usize {
        self.graph_cache.semantic_index_build_count()
    }

    pub fn build(&self, req: &BuildRequest) -> Result<BuildOutcome> {
        let root = req.root.canonicalize().unwrap_or_else(|_| req.root.clone());
        let cache_path = req.out_dir.join("cache.json");
        let loaded_cache = (!req.no_cache).then(|| ExtractionCache::load(&cache_path));

        let corpus = extract_corpus_with(&root, loaded_cache.as_ref(), &self.extractors)?;
        let pipeline = GraphPipeline::preset(req.preset);
        let snap = pipeline.build_with_diagnostics(
            &root.display().to_string(),
            &corpus.extractions,
            corpus.diagnostics.clone(),
        );

        let mut selected_formats = BTreeSet::new();
        selected_formats.insert("json".to_string());
        selected_formats.insert("markdown".to_string());
        for fmt in &req.formats {
            let trimmed = fmt.trim();
            if !trimmed.is_empty() {
                selected_formats.insert(trimmed.to_string());
            }
        }

        if let Ok(rel_out) = req
            .out_dir
            .strip_prefix(&req.root)
            .or_else(|_| req.out_dir.strip_prefix(&root))
        {
            safe_io::ensure_safe_dir_under(&root, rel_out)?;
        } else {
            safe_io::ensure_safe_dir(&req.out_dir)?;
        }

        let opts = ExportOptions::default();
        let mut written_files = Vec::new();
        for fmt in &selected_formats {
            let bundle = self.exporters.export(fmt, &snap, &opts)?;
            let mut paths = ExporterRegistry::write_bundle(&bundle, &req.out_dir)?;
            written_files.append(&mut paths);
        }
        written_files.sort();
        written_files.dedup();

        corpus.updated_cache.save(&cache_path)?;
        self.graph_cache.invalidate();

        Ok(BuildOutcome {
            graph_path: req.out_dir.join("graph.json"),
            report_path: Some(req.out_dir.join("GRAPH_REPORT.md")),
            written_files,
            cache_hits: corpus.cache_hits,
            parsed_files: corpus.parsed_files,
            diagnostics: snap.diagnostics,
            stats: snap.stats,
        })
    }

    pub fn load_engine(&self, graph_path: &Path) -> Result<Arc<QueryEngine>> {
        self.graph_cache.load(graph_path)
    }

    pub fn render_bundle(
        &self,
        snap: &GraphSnapshot,
        format: &str,
        opts: &ExportOptions,
    ) -> Result<ExportBundle> {
        self.exporters.export(format, snap, opts)
    }

    pub fn export_snapshot(
        &self,
        snap: &GraphSnapshot,
        format: &str,
        out_dir: &Path,
        opts: &ExportOptions,
    ) -> Result<Vec<PathBuf>> {
        let bundle = self.exporters.export(format, snap, opts)?;
        ExporterRegistry::write_bundle(&bundle, out_dir)
    }

    pub fn export(
        &self,
        graph_path: &Path,
        format: &str,
        out_dir: &Path,
        opts: &ExportOptions,
    ) -> Result<Vec<PathBuf>> {
        let snap = GraphSnapshot::load_json(graph_path)?;
        self.export_snapshot(&snap, format, out_dir, opts)
    }

    pub fn diff(&self, old_graph: &Path, new_graph: &Path) -> Result<GraphDiff> {
        let old = GraphSnapshot::load_json(old_graph)?;
        let new = GraphSnapshot::load_json(new_graph)?;
        Ok(DefaultDiffStrategy.diff(&old, &new))
    }

    pub fn verify_context(&self, root: &Path) -> Result<VerifyContextReport> {
        let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        run_verify_context(&canonical)
    }

    pub fn mcp_server(
        self: &Arc<Self>,
        root: PathBuf,
        default_graph: PathBuf,
    ) -> Result<McpServer> {
        let guard = WorkspacePathGuard::new(&root)?;
        let default_graph = guard.resolve_write_path(&default_graph)?;
        let mut server = McpServer::new();
        server.register(Arc::new(BuildToolsModule::new(
            Arc::clone(self),
            guard.clone(),
            default_graph.clone(),
        )))?;
        server.register(Arc::new(QueryToolsModule::new(
            Arc::clone(self),
            guard.clone(),
            default_graph.clone(),
        )))?;
        server.register(Arc::new(ReportToolsModule::new(
            Arc::clone(self),
            guard.clone(),
            default_graph.clone(),
        )))?;
        server.register(Arc::new(DiffToolsModule::new(
            Arc::clone(self),
            guard.clone(),
        )))?;
        server.register(Arc::new(VerifyToolsModule::new(
            Arc::clone(self),
            guard.clone(),
        )))?;
        server.register(Arc::new(FederationToolsModule::new(
            Arc::clone(self),
            guard.clone(),
        )))?;
        server.register(Arc::new(SemanticToolsModule::new(
            Arc::clone(self),
            guard.clone(),
            default_graph.clone(),
        )))?;
        server.register(Arc::new(PrImpactToolsModule::new(
            Arc::clone(self),
            guard.clone(),
        )))?;
        server.register(Arc::new(ScipToolsModule::new(
            Arc::clone(self),
            guard,
            default_graph,
        )))?;
        Ok(server)
    }

    /// Federated multi-repo build. When `req.repos` is empty, subrepos are discovered under
    /// `monorepo_root` via `.gitrepo` markers.
    pub fn federate(
        &self,
        monorepo_root: &Path,
        mut req: FederationRequest,
    ) -> Result<FederationOutcome> {
        if req.repos.is_empty() {
            req.repos = federation::discover_monorepo_subrepos(monorepo_root)?;
        }
        if req.repos.is_empty() {
            anyhow::bail!(
                "no subrepos found under '{}' (no .gitrepo markers); pass explicit name=path repos",
                monorepo_root.display()
            );
        }
        let outcome = federation::run_federated_build(&self.extractors, &self.exporters, &req)?;
        self.graph_cache.invalidate();
        Ok(outcome)
    }

    /// Debounced incremental watch loop (initial build + cached rebuilds on change).
    pub fn watch(
        &self,
        req: &BuildRequest,
        cfg: &WatchConfig,
        on_event: impl FnMut(&WatchEvent) -> bool,
    ) -> Result<usize> {
        watch::run_watch(self, req, cfg, on_event)
    }

    /// Debounced incremental watch loop backed by a pluggable [`WatchBackend`] (e.g. [`AdaptiveDirTreeBackend`]).
    pub fn watch_adaptive(
        &self,
        req: &BuildRequest,
        cfg: &AdaptiveWatchConfig,
        backend: &mut dyn WatchBackend,
        on_event: impl FnMut(&WatchEvent) -> bool,
    ) -> Result<usize> {
        watch::run_watch_with_backend(self, req, cfg, backend, on_event)
    }

    /// Deterministic BM25 + structural-centrality semantic search over a persisted `graph.json`.
    pub fn search_semantic(
        &self,
        graph_path: &Path,
        query: &str,
        opts: &SemanticSearchOptions,
    ) -> Result<Vec<SemanticSearchHit>> {
        let index = self.graph_cache.load_semantic_index(graph_path)?;
        Ok(index.search(query, opts))
    }

    /// Compare two `graph.json` snapshots to produce a PR blast-radius and risk report.
    pub fn pr_impact(&self, req: &PrImpactRequest) -> Result<PrImpactReport> {
        pr_impact::compute_pr_impact(req)
    }

    /// Discover and optionally invoke external SCIP indexers (`rust-analyzer`, `scip-dart`, etc.)
    /// and merge generated `.scip` outputs into `<out_dir>/index.scip`.
    pub fn scip_run(&self, req: &ScipRunRequest) -> Result<ScipRunReport> {
        scip_runner::run_scip_indexers(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::io::Cursor;
    use tempfile::tempdir;

    #[test]
    fn end_to_end_mcp_builds_queries_exports_diffs_and_caches_by_mtime() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("app.rs"),
            "pub fn entry() { worker(); }\npub fn worker() {}\n",
        )
        .unwrap();

        let app = Arc::new(LatticeApp::default_builtin().unwrap());
        let graph_path = root.join(".lattice/graph.json");
        let server = app
            .mcp_server(root.to_path_buf(), graph_path.clone())
            .unwrap();

        let reqs = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"lattice_build","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"lattice_callers","arguments":{"symbol":"worker"}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"lattice_impact","arguments":{"symbol":"worker"}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"lattice_status","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"lattice_export","arguments":{"format":"obsidian"}}}),
            json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"lattice_export","arguments":{"format":"graphml"}}}),
            json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"lattice_export","arguments":{"format":"cypher"}}}),
            json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"lattice_services","arguments":{}}}),
        ];
        let input: String = reqs
            .iter()
            .map(|r| format!("{}\n", serde_json::to_string(r).unwrap()))
            .collect();

        let mut output = Vec::new();
        server
            .serve_stdio(Cursor::new(input.as_bytes()), &mut output)
            .unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();

        assert_eq!(lines.len(), 10);

        let tool_names: Vec<&str> = lines[1]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        for expected in [
            "lattice_build",
            "lattice_callees",
            "lattice_callers",
            "lattice_communities",
            "lattice_cycles",
            "lattice_diff",
            "lattice_explain",
            "lattice_export",
            "lattice_federate",
            "lattice_god_nodes",
            "lattice_impact",
            "lattice_path",
            "lattice_pr_impact",
            "lattice_query",
            "lattice_scip",
            "lattice_search",
            "lattice_services",
            "lattice_status",
            "lattice_verify_context",
        ] {
            assert!(
                tool_names.contains(&expected),
                "missing expected MCP tool {expected}"
            );
        }
        assert_eq!(tool_names.len(), 19);

        assert_eq!(lines[2]["result"]["isError"], false);
        assert_eq!(
            lines[3]["result"]["structuredContent"]["callers"][0]["node"]["label"],
            "entry"
        );
        assert_eq!(lines[4]["result"]["isError"], false);
        assert_eq!(lines[5]["result"]["isError"], false);
        // Repeated read queries must reuse cached QueryEngine without reloading disk.
        assert_eq!(app.engine_reload_count(), 1);

        assert!(root.join(".lattice/obsidian/INDEX.md").is_file());
        assert!(root.join(".lattice/graph.graphml").is_file());
        assert!(root.join(".lattice/graph.cypher").is_file());
        assert!(!lines[9]["result"]["structuredContent"]["services"]
            .as_array()
            .unwrap()
            .is_empty());

        // Snapshot diff between v1 and v2
        let old_graph = root.join("old_graph.json");
        fs::copy(&graph_path, &old_graph).unwrap();
        fs::write(
            root.join("app.rs"),
            "pub fn entry() { worker(); added_helper(); }\npub fn worker() {}\npub fn added_helper() {}\n",
        )
        .unwrap();

        let diff_req = json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": { "name": "lattice_build", "arguments": {} }
        });
        let diff_call = json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "lattice_diff",
                "arguments": {
                    "old": old_graph.display().to_string(),
                    "new": graph_path.display().to_string(),
                    "html_out": root.join("diff_html").display().to_string()
                }
            }
        });
        let input2 = format!(
            "{}\n{}\n",
            serde_json::to_string(&diff_req).unwrap(),
            serde_json::to_string(&diff_call).unwrap()
        );
        let mut out2 = Vec::new();
        server
            .serve_stdio(Cursor::new(input2.as_bytes()), &mut out2)
            .unwrap();
        let lines2: Vec<Value> = String::from_utf8(out2)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines2.len(), 2);
        assert_eq!(lines2[1]["result"]["isError"], false);
        assert!(lines2[1]["result"]["structuredContent"]["added_nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["label"] == "added_helper"));
        assert!(root.join("diff_html/graph.html").is_file());
    }

    #[test]
    fn mcp_lattice_federate_builds_cross_repo_graph() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        for (repo, body) in [
            (
                "apps/alpha",
                "# Alpha\nSee [beta](../../libs/beta/README.md).\n",
            ),
            ("libs/beta", "# Beta\n## API\n"),
        ] {
            let p = root.join(repo);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join(".gitrepo"), "[subrepo]\n").unwrap();
            fs::write(p.join("README.md"), body).unwrap();
        }

        let app = Arc::new(LatticeApp::default_builtin().unwrap());
        let server = app
            .mcp_server(root.to_path_buf(), root.join(".lattice/graph.json"))
            .unwrap();
        let req = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "lattice_federate", "arguments": {} }
        });
        let mut out = Vec::new();
        server
            .serve_stdio(
                Cursor::new(format!("{}\n", serde_json::to_string(&req).unwrap()).into_bytes()),
                &mut out,
            )
            .unwrap();
        let line: Value = serde_json::from_str(String::from_utf8(out).unwrap().trim()).unwrap();
        assert_eq!(line["result"]["isError"], false, "{line}");
        let sc = &line["result"]["structuredContent"];
        let names: Vec<&str> = sc["repos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["apps/alpha", "libs/beta"]);
        assert!(sc["total_nodes"].as_u64().unwrap() >= 4);
        assert!(root.join(".lattice/federated/graph.json").is_file());
        assert!(app
            .services()
            .iter()
            .any(|d| d.id == "mcp.tools.federation"));
    }

    type TestScipOccurrence<'a> = (i32, &'a str, i32);
    type TestScipDoc<'a> = (&'a str, &'a [TestScipOccurrence<'a>]);

    /// Minimal protobuf writer for an `index.scip` (official field numbers) used only in tests.
    fn scip_bytes(docs: &[TestScipDoc<'_>]) -> Vec<u8> {
        fn varint(mut v: u64, out: &mut Vec<u8>) {
            while v >= 0x80 {
                out.push((v as u8) | 0x80);
                v >>= 7;
            }
            out.push(v as u8);
        }
        fn ld(field: u32, payload: &[u8], out: &mut Vec<u8>) {
            varint(((field as u64) << 3) | 2, out);
            varint(payload.len() as u64, out);
            out.extend_from_slice(payload);
        }
        let mut index = Vec::new();
        for (path, occs) in docs {
            let mut doc = Vec::new();
            ld(1, path.as_bytes(), &mut doc);
            for (line, symbol, roles) in occs.iter() {
                let mut occ = Vec::new();
                let mut range = Vec::new();
                for v in [*line, 0, 4] {
                    varint(v as u64, &mut range);
                }
                ld(1, &range, &mut occ);
                ld(2, symbol.as_bytes(), &mut occ);
                varint(3 << 3, &mut occ);
                varint(*roles as u64, &mut occ);
                ld(2, &occ, &mut doc);
            }
            ld(2, &doc, &mut index);
        }
        index
    }

    #[test]
    fn scip_index_resolves_cross_file_reference_with_extracted_confidence() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("a.rs"), "pub fn helper() {}\n").unwrap();
        fs::write(root.join("b.rs"), "pub fn caller() {\n    renamed();\n}\n").unwrap();
        let helper = "rust-analyzer cargo demo 0.1.0 a/helper().";
        let caller = "rust-analyzer cargo demo 0.1.0 b/caller().";
        fs::write(
            root.join("index.scip"),
            scip_bytes(&[
                ("a.rs", &[(0, helper, 1)]),
                ("b.rs", &[(0, caller, 1), (1, helper, 8)]),
            ]),
        )
        .unwrap();

        let app = LatticeApp::default_builtin().unwrap();
        let outcome = app
            .build(&BuildRequest {
                root: root.to_path_buf(),
                out_dir: root.join(".lattice"),
                no_cache: true,
                preset: PipelinePreset::Scip,
                formats: vec!["json".to_string()],
            })
            .unwrap();
        assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
        let snap = GraphSnapshot::load_json(&outcome.graph_path).unwrap();
        let helper_node = snap
            .nodes
            .iter()
            .find(|n| n.meta.get("scip_symbol") == Some(&serde_json::json!(helper)))
            .expect("helper enriched with scip_symbol");
        let edge = snap
            .links
            .iter()
            .find(|e| e.target == helper_node.id && e.source.contains("caller"))
            .expect("caller -> helper resolved via SCIP symbol");
        assert_eq!(edge.confidence, lattice_core::Confidence::Extracted);
        assert!((edge.confidence_score - 1.0).abs() < f32::EPSILON);
        assert_eq!(edge.line, 2);
    }

    #[test]
    fn lat004_mcp_tools_and_cross_repo_manifest_federation_work_end_to_end() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        let app_repo = root.join("apps/web_app");
        let lib_repo = root.join("libs/shared");
        fs::create_dir_all(app_repo.join("lib")).unwrap();
        fs::create_dir_all(app_repo.join("src")).unwrap();
        fs::create_dir_all(lib_repo.join("lib")).unwrap();
        fs::create_dir_all(lib_repo.join("src")).unwrap();

        fs::write(app_repo.join(".gitrepo"), "[subrepo]\n").unwrap();
        fs::write(lib_repo.join(".gitrepo"), "[subrepo]\n").unwrap();

        fs::write(
            lib_repo.join("pubspec.yaml"),
            "name: shared_ui\ndependencies:\n  flutter:\n    sdk: flutter\n",
        )
        .unwrap();
        fs::write(lib_repo.join("lib/bus.dart"), "class SharedBus {}\n").unwrap();
        fs::write(
            lib_repo.join("Cargo.toml"),
            "[package]\nname = \"shared-core\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(lib_repo.join("src/lib.rs"), "pub fn shared_init() {}\n").unwrap();

        fs::write(
            app_repo.join("pubspec.yaml"),
            "name: web_app\ndependencies:\n  shared_ui: ^1.0.0\n",
        )
        .unwrap();
        fs::write(
            app_repo.join("lib/main.dart"),
            "import 'package:shared_ui/bus.dart';\nvoid runApp() {}\n",
        )
        .unwrap();
        fs::write(
            app_repo.join("Cargo.toml"),
            "[package]\nname = \"web-app\"\nversion = \"0.1.0\"\n[dependencies]\nshared-core = \"0.1\"\n",
        )
        .unwrap();
        fs::write(
            app_repo.join("src/main.rs"),
            "use shared_core::shared_init;\nfn main() { shared_init(); }\n",
        )
        .unwrap();

        let app = Arc::new(LatticeApp::default_builtin().unwrap());
        let outcome = app
            .federate(
                root,
                FederationRequest {
                    repos: Vec::new(),
                    out_dir: root.join(".lattice/federated"),
                    use_cache: false,
                    preset: PipelinePreset::Federated,
                    formats: vec!["json".to_string(), "html".to_string()],
                    html: true,
                },
            )
            .unwrap();
        assert_eq!(outcome.repos.len(), 2);

        let fed_graph = root.join(".lattice/federated/graph.json");
        let snap = GraphSnapshot::load_json(&fed_graph).unwrap();
        let node_repo: std::collections::BTreeMap<&str, &str> = snap
            .nodes
            .iter()
            .filter_map(|n| {
                n.meta
                    .get("repo")
                    .and_then(|v| v.as_str())
                    .map(|r| (n.id.as_str(), r))
            })
            .collect();

        let has_cross_repo_manifest_edge = snap.links.iter().any(|e| {
            e.confidence == lattice_core::Confidence::Extracted
                && matches!(
                    (
                        node_repo.get(e.source.as_str()),
                        node_repo.get(e.target.as_str())
                    ),
                    (Some(&"apps/web_app"), Some(&"libs/shared"))
                )
        });
        assert!(
            has_cross_repo_manifest_edge,
            "expected cross-repo EXTRACTED edges from manifest/package linking without SCIP"
        );

        let html = fs::read_to_string(root.join(".lattice/federated/graph.html")).unwrap();
        assert!(html.contains("\"community_graph\""));
        assert!(html.contains("\"repos\""));

        let server = app
            .mcp_server(root.to_path_buf(), fed_graph.clone())
            .unwrap();
        let reqs = [
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {
                    "name": "lattice_search",
                    "arguments": { "query": "shared_ui", "repo": "libs/shared", "limit": 5 }
                }
            }),
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {
                    "name": "lattice_scip",
                    "arguments": { "root": app_repo.display().to_string(), "dry_run": true }
                }
            }),
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {
                    "name": "lattice_pr_impact",
                    "arguments": {
                        "old": fed_graph.display().to_string(),
                        "new": fed_graph.display().to_string(),
                        "markdown": true
                    }
                }
            }),
        ];
        let input: String = reqs
            .iter()
            .map(|r| format!("{}\n", serde_json::to_string(r).unwrap()))
            .collect();
        let mut out = Vec::new();
        server
            .serve_stdio(Cursor::new(input.as_bytes()), &mut out)
            .unwrap();
        let resps: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(resps.len(), 3);
        for (idx, resp) in resps.iter().enumerate() {
            assert_eq!(resp["result"]["isError"], false, "resp {idx}: {resp}");
        }
        assert!(!resps[0]["result"]["structuredContent"]["hits"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(!resps[1]["result"]["structuredContent"]["plans"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(
            resps[2]["result"]["structuredContent"]["risk"],
            json!("LOW")
        );
        assert!(resps[2]["result"]["structuredContent"]["markdown"]
            .as_str()
            .unwrap()
            .contains("Risk"));
    }

    #[test]
    fn mcp_tools_reject_out_of_workspace_paths_and_symlinks_across_all_modules() {
        let dir = tempdir().unwrap();
        let ws = dir.path().join("workspace");
        let outside = dir.path().join("outside");
        let outside_out = dir.path().join("outside-out");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&outside_out).unwrap();

        fs::write(ws.join("app.rs"), "pub fn inside() {}\n").unwrap();
        fs::write(outside.join("canary.yaml"), "secret: canary\n").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(&outside, ws.join("escape_link")).unwrap();
        }

        let app = Arc::new(LatticeApp::default_builtin().unwrap());
        let graph_path = ws.join(".lattice/graph.json");
        let server = app.mcp_server(ws.clone(), graph_path.clone()).unwrap();

        // Build a valid in-workspace graph first so read/diff tools have a valid baseline.
        let build_ok = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "lattice_build", "arguments": {} }
        });
        let mut out = Vec::new();
        server
            .serve_stdio(
                Cursor::new(
                    format!("{}\n", serde_json::to_string(&build_ok).unwrap()).into_bytes(),
                ),
                &mut out,
            )
            .unwrap();
        let build_resp: Value =
            serde_json::from_str(String::from_utf8(out).unwrap().trim()).unwrap();
        assert_eq!(build_resp["result"]["isError"], false, "{build_resp}");

        // Copy graph outside workspace to test read confinement on existing external files.
        let outside_graph = outside.join("graph.json");
        fs::copy(&graph_path, &outside_graph).unwrap();

        let outside_str = outside.display().to_string();
        let outside_out_str = outside_out.display().to_string();
        let outside_graph_str = outside_graph.display().to_string();
        let inside_graph_str = graph_path.display().to_string();

        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut bad_calls = vec![
            // BuildToolsModule
            (
                "lattice_build",
                json!({ "path": outside_str, "out": outside_out_str }),
            ),
            ("lattice_build", json!({ "path": "../outside" })),
            ("lattice_build", json!({ "out": "../outside-out" })),
            // QueryToolsModule
            ("lattice_status", json!({ "graph": outside_graph_str })),
            (
                "lattice_query",
                json!({ "query": "inside", "graph": "../outside/graph.json" }),
            ),
            // ReportToolsModule
            (
                "lattice_export",
                json!({ "format": "json", "graph": outside_graph_str }),
            ),
            (
                "lattice_export",
                json!({ "format": "json", "out": outside_out_str }),
            ),
            (
                "lattice_export",
                json!({ "format": "json", "diff_with": outside_graph_str }),
            ),
            // DiffToolsModule
            (
                "lattice_diff",
                json!({ "old": outside_graph_str, "new": inside_graph_str }),
            ),
            (
                "lattice_diff",
                json!({ "old": inside_graph_str, "new": outside_graph_str }),
            ),
            (
                "lattice_diff",
                json!({ "old": inside_graph_str, "new": inside_graph_str, "html_out": outside_out_str }),
            ),
            // VerifyToolsModule
            ("lattice_verify_context", json!({ "root": outside_str })),
            // FederationToolsModule
            ("lattice_federate", json!({ "root": outside_str })),
            ("lattice_federate", json!({ "out": outside_out_str })),
            (
                "lattice_federate",
                json!({ "repos": [format!("evil={outside_str}")] }),
            ),
            ("lattice_federate", json!({ "repos": ["evil=../outside"] })),
            // SemanticToolsModule
            (
                "lattice_search",
                json!({ "query": "inside", "graph": outside_graph_str }),
            ),
            // PrImpactToolsModule
            (
                "lattice_pr_impact",
                json!({ "old": outside_graph_str, "new": inside_graph_str }),
            ),
            (
                "lattice_pr_impact",
                json!({ "old": inside_graph_str, "new": outside_graph_str }),
            ),
            // ScipToolsModule
            (
                "lattice_scip",
                json!({ "root": outside_str, "dry_run": true }),
            ),
            (
                "lattice_scip",
                json!({ "out": outside_out_str, "dry_run": true }),
            ),
        ];

        #[cfg(unix)]
        {
            bad_calls.push(("lattice_build", json!({ "path": "escape_link" })));
            bad_calls.push(("lattice_build", json!({ "out": "escape_link/sub" })));
            bad_calls.push((
                "lattice_scip",
                json!({ "root": "escape_link", "dry_run": true }),
            ));
        }

        let canonical_ws = fs::canonicalize(&ws).unwrap().display().to_string();
        let canonical_outside = fs::canonicalize(&outside).unwrap().display().to_string();

        let input: String = bad_calls
            .iter()
            .enumerate()
            .map(|(idx, (name, args))| {
                let req = json!({
                    "jsonrpc": "2.0",
                    "id": idx + 10,
                    "method": "tools/call",
                    "params": { "name": name, "arguments": args }
                });
                format!("{}\n", serde_json::to_string(&req).unwrap())
            })
            .collect();

        let mut resp_buf = Vec::new();
        server
            .serve_stdio(Cursor::new(input.as_bytes()), &mut resp_buf)
            .unwrap();
        let resps: Vec<Value> = String::from_utf8(resp_buf)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(resps.len(), bad_calls.len());

        for ((name, _), resp) in bad_calls.iter().zip(resps.iter()) {
            assert_eq!(
                resp["result"]["isError"], true,
                "expected {name} to reject out-of-workspace path, got: {resp}"
            );
            let err_text = resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default();
            assert!(
                !err_text.contains(&canonical_ws) && !err_text.contains(&canonical_outside),
                "{name} leaked host filesystem path in error: {err_text}"
            );
        }

        // Verify external output directory remained untouched.
        assert!(!outside_out.join("graph.json").exists());
        assert!(!outside_out.join("graph.html").exists());
    }

    #[test]
    fn semantic_index_is_cached_per_graph_revision_and_invalidated_on_build() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("lib.rs"),
            "pub fn alpha_handler() {}\npub fn beta_worker() {}\n",
        )
        .unwrap();

        let app = Arc::new(LatticeApp::default_builtin().unwrap());
        let graph_path = root.join(".lattice/graph.json");
        let server = app
            .mcp_server(root.to_path_buf(), graph_path.clone())
            .unwrap();

        let build_req = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "lattice_build", "arguments": {} }
        });
        let search_1 = json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "lattice_search", "arguments": { "query": "alpha_handler" } }
        });
        let search_2 = json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "lattice_search", "arguments": { "query": "beta_worker" } }
        });
        let input = format!(
            "{}\n{}\n{}\n",
            serde_json::to_string(&build_req).unwrap(),
            serde_json::to_string(&search_1).unwrap(),
            serde_json::to_string(&search_2).unwrap(),
        );
        let mut out = Vec::new();
        server
            .serve_stdio(Cursor::new(input.as_bytes()), &mut out)
            .unwrap();
        let resps: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(resps.len(), 3);
        assert_eq!(resps[1]["result"]["isError"], false);
        assert_eq!(resps[2]["result"]["isError"], false);

        // Repeated lattice_search calls on unchanged graph.json build SemanticIndex once.
        assert_eq!(app.engine_reload_count(), 1);
        assert_eq!(app.semantic_index_build_count(), 1);

        // Rebuilding invalidates CachedGraphHost; next search builds a fresh SemanticIndex once.
        fs::write(
            root.join("lib.rs"),
            "pub fn alpha_handler() {}\npub fn gamma_helper() {}\n",
        )
        .unwrap();
        app.build(&BuildRequest {
            root: root.to_path_buf(),
            out_dir: root.join(".lattice"),
            no_cache: false,
            preset: PipelinePreset::Default,
            formats: vec!["json".to_string()],
        })
        .unwrap();

        let hits = app
            .search_semantic(
                &graph_path,
                "gamma_helper",
                &SemanticSearchOptions::default(),
            )
            .unwrap();
        assert!(!hits.is_empty());
        assert_eq!(app.semantic_index_build_count(), 2);

        // Calling again on the same rebuilt graph reuses the cached SemanticIndex.
        let _ = app
            .search_semantic(
                &graph_path,
                "alpha_handler",
                &SemanticSearchOptions::default(),
            )
            .unwrap();
        assert_eq!(app.semantic_index_build_count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn build_and_export_reject_symlinks_without_leaking_or_overwriting_canaries() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let outside = dir.path().join("outside");
        let repo = dir.path().join("repo");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(repo.join(".lattice")).unwrap();

        let canary_yaml = outside.join("canary.yaml");
        let overwrite_target = outside.join("overwrite_target.txt");
        let cache_target = outside.join("cache_target.txt");
        fs::write(&canary_yaml, "CANARY_MARKER_KEY: inert_value\n").unwrap();
        fs::write(&overwrite_target, "ORIGINAL_CANARY_CONTENT\n").unwrap();
        fs::write(&cache_target, "ORIGINAL_CACHE_CANARY\n").unwrap();

        fs::write(repo.join("real.rs"), "pub fn safe_fn() {}\n").unwrap();
        symlink(&canary_yaml, repo.join("link.yaml")).unwrap();
        symlink(&overwrite_target, repo.join(".lattice/graph.json")).unwrap();
        symlink(&cache_target, repo.join(".lattice/cache.json")).unwrap();

        let app = LatticeApp::default_builtin().unwrap();

        // 1. Poisoned .lattice/graph.json symlink causes build to fail without overwriting canaries
        let err = app
            .build(&BuildRequest {
                root: repo.clone(),
                out_dir: repo.join(".lattice"),
                no_cache: false,
                preset: PipelinePreset::Default,
                formats: vec!["json".to_string(), "markdown".to_string()],
            })
            .unwrap_err();
        assert!(format!("{err:#}").contains("symlink"));
        assert_eq!(
            fs::read_to_string(&overwrite_target).unwrap(),
            "ORIGINAL_CANARY_CONTENT\n"
        );
        assert_eq!(
            fs::read_to_string(&cache_target).unwrap(),
            "ORIGINAL_CACHE_CANARY\n"
        );

        // 2. Clean .lattice directory succeeds while skipping link.yaml
        let clean_out = repo.join(".lattice-clean");
        let outcome = app
            .build(&BuildRequest {
                root: repo.clone(),
                out_dir: clean_out.clone(),
                no_cache: false,
                preset: PipelinePreset::Default,
                formats: vec!["json".to_string(), "markdown".to_string()],
            })
            .unwrap();
        let graph_raw = fs::read_to_string(&outcome.graph_path).unwrap();
        let report_raw = fs::read_to_string(outcome.report_path.unwrap()).unwrap();
        assert!(!graph_raw.contains("CANARY_MARKER_KEY"));
        assert!(!report_raw.contains("CANARY_MARKER_KEY"));
        assert!(graph_raw.contains("safe_fn"));

        // 3. export_snapshot rejects symlinked output directory
        let snap = GraphSnapshot::load_json(&outcome.graph_path).unwrap();
        let linked_export_dir = repo.join("linked_export");
        symlink(&outside, &linked_export_dir).unwrap();
        let err = app
            .export_snapshot(
                &snap,
                "markdown",
                &linked_export_dir,
                &ExportOptions::default(),
            )
            .unwrap_err();
        assert!(format!("{err:#}").contains("symlink"));
        assert!(!outside.join("GRAPH_REPORT.md").exists());
    }
}
