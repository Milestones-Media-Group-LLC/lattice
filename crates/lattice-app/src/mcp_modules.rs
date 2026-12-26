use crate::{BuildRequest, LatticeApp, WorkspacePathGuard};
use anyhow::{anyhow, Result};
use lattice_core::{
    ExportOptions, GraphSnapshot, ServiceDescriptor, ServiceKind, GRAPH_SCHEMA_VERSION,
};
use lattice_graph::PipelinePreset;
use lattice_mcp::{opt_bool, opt_str, opt_usize, req_str, McpToolModule, ToolSpec};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn resolve_graph_path(
    guard: &WorkspacePathGuard,
    default_graph: &Path,
    args: &Value,
) -> Result<PathBuf> {
    let raw = opt_str(args, "graph")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_graph.to_path_buf());
    guard.resolve_read_path(&raw)
}

pub fn build_tools_descriptor() -> ServiceDescriptor {
    ServiceDescriptor {
        id: "mcp.tools.build".to_string(),
        kind: ServiceKind::Transport,
        version: env!("CARGO_PKG_VERSION").to_string(),
        contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
        priority: 10,
        capabilities: vec!["lattice_build".to_string()],
    }
}

pub fn query_tools_descriptor() -> ServiceDescriptor {
    ServiceDescriptor {
        id: "mcp.tools.query".to_string(),
        kind: ServiceKind::Transport,
        version: env!("CARGO_PKG_VERSION").to_string(),
        contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
        priority: 20,
        capabilities: vec![
            "lattice_status".to_string(),
            "lattice_query".to_string(),
            "lattice_explain".to_string(),
            "lattice_callers".to_string(),
            "lattice_callees".to_string(),
            "lattice_impact".to_string(),
            "lattice_path".to_string(),
            "lattice_communities".to_string(),
            "lattice_god_nodes".to_string(),
            "lattice_cycles".to_string(),
        ],
    }
}

pub fn report_tools_descriptor(formats: Vec<String>) -> ServiceDescriptor {
    ServiceDescriptor {
        id: "mcp.tools.report".to_string(),
        kind: ServiceKind::Transport,
        version: env!("CARGO_PKG_VERSION").to_string(),
        contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
        priority: 30,
        capabilities: if formats.is_empty() {
            vec!["lattice_export".to_string()]
        } else {
            let mut caps = vec!["lattice_export".to_string()];
            caps.extend(formats);
            caps
        },
    }
}

pub fn diff_tools_descriptor() -> ServiceDescriptor {
    ServiceDescriptor {
        id: "mcp.tools.diff".to_string(),
        kind: ServiceKind::Transport,
        version: env!("CARGO_PKG_VERSION").to_string(),
        contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
        priority: 40,
        capabilities: vec!["lattice_diff".to_string()],
    }
}

pub fn verify_tools_descriptor() -> ServiceDescriptor {
    ServiceDescriptor {
        id: "mcp.tools.verify".to_string(),
        kind: ServiceKind::Transport,
        version: env!("CARGO_PKG_VERSION").to_string(),
        contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
        priority: 50,
        capabilities: vec![
            "lattice_verify_context".to_string(),
            "lattice_services".to_string(),
        ],
    }
}

pub struct BuildToolsModule {
    app: Arc<LatticeApp>,
    guard: WorkspacePathGuard,
    default_graph: PathBuf,
}

impl BuildToolsModule {
    pub fn new(app: Arc<LatticeApp>, guard: WorkspacePathGuard, default_graph: PathBuf) -> Self {
        Self {
            app,
            guard,
            default_graph,
        }
    }
}

impl McpToolModule for BuildToolsModule {
    fn descriptor(&self) -> ServiceDescriptor {
        build_tools_descriptor()
    }

    fn tools(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "lattice_build".to_string(),
            description: "Build or incrementally update the deterministic AST knowledge graph (graph.json + GRAPH_REPORT.md + optional formats).".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "out": { "type": "string" },
                    "no_cache": { "type": "boolean" },
                    "html": { "type": "boolean" },
                    "preset": { "type": "string", "enum": ["default", "fast", "federated", "scip"] },
                    "formats": { "type": "array", "items": { "type": "string" } }
                }
            }),
        }]
    }

    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name != "lattice_build" {
            return Err(anyhow!("unknown tool '{name}' in BuildToolsModule"));
        }
        let target = match opt_str(args, "path") {
            Some(p) => self.guard.resolve_read_path(Path::new(p))?,
            None => self.guard.root().to_path_buf(),
        };
        let raw_out = opt_str(args, "out").map(PathBuf::from).unwrap_or_else(|| {
            self.default_graph
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| target.join(".lattice"))
        });
        let out_dir = self.guard.resolve_write_path(&raw_out)?;
        let preset = match opt_str(args, "preset") {
            Some(p) => p.parse()?,
            None => self.app.default_preset(),
        };

        let mut formats = Vec::new();
        if opt_bool(args, "html", false) {
            formats.push("html".to_string());
        }
        if let Some(arr) = args.get("formats").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    formats.push(s.to_string());
                }
            }
        }

        let outcome = self.app.build(&BuildRequest {
            root: target,
            out_dir,
            no_cache: opt_bool(args, "no_cache", false),
            preset,
            formats,
        })?;

        Ok(json!({
            "graph_path": outcome.graph_path.display().to_string(),
            "report_path": outcome.report_path.map(|p| p.display().to_string()),
            "written_files": outcome.written_files.into_iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            "cache_hits": outcome.cache_hits,
            "parsed_files": outcome.parsed_files,
            "diagnostics": outcome.diagnostics,
            "stats": outcome.stats
        }))
    }
}

pub struct QueryToolsModule {
    app: Arc<LatticeApp>,
    guard: WorkspacePathGuard,
    default_graph: PathBuf,
}

impl QueryToolsModule {
    pub fn new(app: Arc<LatticeApp>, guard: WorkspacePathGuard, default_graph: PathBuf) -> Self {
        Self {
            app,
            guard,
            default_graph,
        }
    }
}

impl McpToolModule for QueryToolsModule {
    fn descriptor(&self) -> ServiceDescriptor {
        query_tools_descriptor()
    }

    fn tools(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "lattice_status".to_string(),
                description: "Return graph summary statistics, language breakdown, and edge provenance counts.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "graph": { "type": "string" } }
                }),
            },
            ToolSpec {
                name: "lattice_query".to_string(),
                description: "Search nodes by symbol name, ID, or file path.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string" },
                        "limit": { "type": "integer" },
                        "graph": { "type": "string" }
                    }
                }),
            },
            ToolSpec {
                name: "lattice_explain".to_string(),
                description: "Explain a node with all incoming/outgoing edges and its community membership.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "required": ["symbol"],
                    "properties": {
                        "symbol": { "type": "string" },
                        "graph": { "type": "string" }
                    }
                }),
            },
            ToolSpec {
                name: "lattice_callers".to_string(),
                description: "Find all callers, importers, or implementers referencing a symbol or file.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "required": ["symbol"],
                    "properties": {
                        "symbol": { "type": "string" },
                        "graph": { "type": "string" }
                    }
                }),
            },
            ToolSpec {
                name: "lattice_callees".to_string(),
                description: "Find all symbols or modules called/imported by a node.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "required": ["symbol"],
                    "properties": {
                        "symbol": { "type": "string" },
                        "graph": { "type": "string" }
                    }
                }),
            },
            ToolSpec {
                name: "lattice_impact".to_string(),
                description: "Compute transitive reverse-BFS blast radius for modifying a symbol or file.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "required": ["symbol"],
                    "properties": {
                        "symbol": { "type": "string" },
                        "depth": { "type": "integer" },
                        "graph": { "type": "string" }
                    }
                }),
            },
            ToolSpec {
                name: "lattice_path".to_string(),
                description: "Find the shortest dependency/call path between two symbols or files.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "required": ["from", "to"],
                    "properties": {
                        "from": { "type": "string" },
                        "to": { "type": "string" },
                        "graph": { "type": "string" }
                    }
                }),
            },
            ToolSpec {
                name: "lattice_communities".to_string(),
                description: "List detected subsystem communities and their cohesion scores.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "graph": { "type": "string" } }
                }),
            },
            ToolSpec {
                name: "lattice_god_nodes".to_string(),
                description: "List highest-connectivity god nodes across the codebase.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "graph": { "type": "string" } }
                }),
            },
            ToolSpec {
                name: "lattice_cycles".to_string(),
                description: "List circular import strongly-connected components.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "graph": { "type": "string" } }
                }),
            },
        ]
    }

    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        let graph_path = resolve_graph_path(&self.guard, &self.default_graph, args)?;
        let engine = self.app.load_engine(&graph_path)?;

        match name {
            "lattice_status" => Ok(json!({
                "root": engine.snapshot().root,
                "schema_version": engine.snapshot().schema_version,
                "stats": engine.snapshot().stats
            })),
            "lattice_query" => {
                let term = req_str(args, "query")?;
                let limit = opt_usize(args, "limit", 20);
                let hits = engine.query(term, limit);
                Ok(json!({ "hits": hits }))
            }
            "lattice_explain" => {
                let sym = req_str(args, "symbol")?;
                let report = engine
                    .explain(sym)
                    .ok_or_else(|| anyhow!("symbol '{sym}' not found in graph"))?;
                let mut value = serde_json::to_value(report)?;
                if let (Some(cid), Some(briefs), Some(obj)) = (
                    value
                        .get("node")
                        .and_then(|n| n.get("community"))
                        .and_then(Value::as_u64),
                    engine
                        .snapshot()
                        .extensions
                        .get("community_briefs")
                        .and_then(Value::as_object),
                    value.as_object_mut(),
                ) {
                    if let Some(brief) = briefs.get(&cid.to_string()) {
                        obj.insert("assisted_brief".to_string(), brief.clone());
                    }
                }
                Ok(value)
            }
            "lattice_callers" => {
                let sym = req_str(args, "symbol")?;
                let callers: Vec<Value> = engine
                    .callers(sym)
                    .into_iter()
                    .map(|(node, edge)| json!({ "node": node, "edge": edge }))
                    .collect();
                Ok(json!({ "symbol": sym, "callers": callers }))
            }
            "lattice_callees" => {
                let sym = req_str(args, "symbol")?;
                let callees: Vec<Value> = engine
                    .callees(sym)
                    .into_iter()
                    .map(|(node, edge)| json!({ "node": node, "edge": edge }))
                    .collect();
                Ok(json!({ "symbol": sym, "callees": callees }))
            }
            "lattice_impact" => {
                let sym = req_str(args, "symbol")?;
                let depth = opt_usize(args, "depth", 3);
                let report = engine
                    .impact(sym, depth)
                    .ok_or_else(|| anyhow!("symbol '{sym}' not found in graph"))?;
                Ok(serde_json::to_value(report)?)
            }
            "lattice_path" => {
                let from = req_str(args, "from")?;
                let to = req_str(args, "to")?;
                let path = engine.shortest_path(from, to);
                Ok(json!({ "from": from, "to": to, "path": path }))
            }
            "lattice_communities" => {
                let briefs = engine
                    .snapshot()
                    .extensions
                    .get("community_briefs")
                    .and_then(Value::as_object);
                let communities: Vec<Value> = engine
                    .snapshot()
                    .communities
                    .iter()
                    .map(|c| {
                        let mut v = serde_json::to_value(c).unwrap_or(Value::Null);
                        if let (Some(map), Some(obj)) = (briefs, v.as_object_mut()) {
                            if let Some(brief) = map.get(&c.id.to_string()) {
                                obj.insert("assisted_brief".to_string(), brief.clone());
                            }
                        }
                        v
                    })
                    .collect();
                Ok(json!({ "communities": communities }))
            }
            "lattice_god_nodes" => Ok(json!({ "god_nodes": engine.snapshot().god_nodes })),
            "lattice_cycles" => Ok(json!({ "import_cycles": engine.snapshot().import_cycles })),
            _ => Err(anyhow!("unknown tool '{name}' in QueryToolsModule")),
        }
    }
}

pub struct ReportToolsModule {
    app: Arc<LatticeApp>,
    guard: WorkspacePathGuard,
    default_graph: PathBuf,
}

impl ReportToolsModule {
    pub fn new(app: Arc<LatticeApp>, guard: WorkspacePathGuard, default_graph: PathBuf) -> Self {
        Self {
            app,
            guard,
            default_graph,
        }
    }
}

impl McpToolModule for ReportToolsModule {
    fn descriptor(&self) -> ServiceDescriptor {
        let formats: Vec<String> = self
            .app
            .exporters()
            .ids()
            .into_iter()
            .map(str::to_string)
            .collect();
        report_tools_descriptor(formats)
    }

    fn tools(&self) -> Vec<ToolSpec> {
        let format_ids = self.app.exporters().ids();
        let format_list = format_ids.join(", ");
        vec![ToolSpec {
            name: "lattice_export".to_string(),
            description: format!(
                "Export a built graph snapshot using registered exporters ({format_list})."
            ),
            input_schema: json!({
                "type": "object",
                "required": ["format"],
                "properties": {
                    "format": { "type": "string", "enum": format_ids },
                    "graph": { "type": "string" },
                    "out": { "type": "string" },
                    "diff_with": { "type": "string" }
                }
            }),
        }]
    }

    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name != "lattice_export" {
            return Err(anyhow!("unknown tool '{name}' in ReportToolsModule"));
        }
        let format = req_str(args, "format")?;
        let graph_path = resolve_graph_path(&self.guard, &self.default_graph, args)?;
        let raw_out = opt_str(args, "out")
            .map(PathBuf::from)
            .or_else(|| graph_path.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| self.guard.root().join(".lattice"));
        let out_dir = self.guard.resolve_write_path(&raw_out)?;

        let diff = if let Some(old_path) = opt_str(args, "diff_with") {
            let old_resolved = self.guard.resolve_read_path(Path::new(old_path))?;
            Some(self.app.diff(&old_resolved, &graph_path)?)
        } else {
            None
        };

        let opts = ExportOptions {
            max_html_nodes: None,
            diff,
        };
        let written = self.app.export(&graph_path, format, &out_dir, &opts)?;
        Ok(json!({
            "format": format,
            "written_files": written.into_iter().map(|p| p.display().to_string()).collect::<Vec<_>>()
        }))
    }
}

pub struct DiffToolsModule {
    app: Arc<LatticeApp>,
    guard: WorkspacePathGuard,
}

impl DiffToolsModule {
    pub fn new(app: Arc<LatticeApp>, guard: WorkspacePathGuard) -> Self {
        Self { app, guard }
    }
}

impl McpToolModule for DiffToolsModule {
    fn descriptor(&self) -> ServiceDescriptor {
        diff_tools_descriptor()
    }

    fn tools(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "lattice_diff".to_string(),
            description: "Compare two graph.json snapshots and return added/removed nodes, edges, and import cycles.".to_string(),
            input_schema: json!({
                "type": "object",
                "required": ["old", "new"],
                "properties": {
                    "old": { "type": "string" },
                    "new": { "type": "string" },
                    "html_out": { "type": "string" }
                }
            }),
        }]
    }

    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name != "lattice_diff" {
            return Err(anyhow!("unknown tool '{name}' in DiffToolsModule"));
        }
        let old = self
            .guard
            .resolve_read_path(Path::new(req_str(args, "old")?))?;
        let new = self
            .guard
            .resolve_read_path(Path::new(req_str(args, "new")?))?;
        let html_out = match opt_str(args, "html_out") {
            Some(html_dir) => Some(self.guard.resolve_write_path(Path::new(html_dir))?),
            None => None,
        };
        let diff = self.app.diff(&old, &new)?;

        let mut written_html = Vec::new();
        if let Some(html_dir) = html_out {
            let new_snap = GraphSnapshot::load_json(&new)?;
            let opts = ExportOptions {
                max_html_nodes: None,
                diff: Some(diff.clone()),
            };
            let files = self
                .app
                .export_snapshot(&new_snap, "html", &html_dir, &opts)?;
            written_html = files.into_iter().map(|p| p.display().to_string()).collect();
        }

        let mut payload = serde_json::to_value(&diff)?;
        if !written_html.is_empty() {
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("written_files".to_string(), json!(written_html));
            }
        }
        Ok(payload)
    }
}

pub struct VerifyToolsModule {
    app: Arc<LatticeApp>,
    guard: WorkspacePathGuard,
}

impl VerifyToolsModule {
    pub fn new(app: Arc<LatticeApp>, guard: WorkspacePathGuard) -> Self {
        Self { app, guard }
    }
}

impl McpToolModule for VerifyToolsModule {
    fn descriptor(&self) -> ServiceDescriptor {
        verify_tools_descriptor()
    }

    fn tools(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "lattice_verify_context".to_string(),
                description: "Validate .context/ YAML files, repository paths, and Markdown links."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": { "root": { "type": "string" } }
                }),
            },
            ToolSpec {
                name: "lattice_services".to_string(),
                description:
                    "List registered Lattice nano-service descriptors and contract versions."
                        .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {}
                }),
            },
        ]
    }

    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        match name {
            "lattice_verify_context" => {
                let target = match opt_str(args, "root") {
                    Some(p) => self.guard.resolve_read_path(Path::new(p))?,
                    None => self.guard.root().to_path_buf(),
                };
                let report = self.app.verify_context(&target)?;
                Ok(serde_json::to_value(report)?)
            }
            "lattice_services" => Ok(json!({ "services": self.app.services() })),
            _ => Err(anyhow!("unknown tool '{name}' in VerifyToolsModule")),
        }
    }
}

pub fn federation_tools_descriptor() -> ServiceDescriptor {
    ServiceDescriptor {
        id: "mcp.tools.federation".to_string(),
        kind: ServiceKind::Transport,
        version: env!("CARGO_PKG_VERSION").to_string(),
        contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
        priority: 60,
        capabilities: vec!["lattice_federate".to_string()],
    }
}

/// MCP surface for multi-repo monorepo federation (`lattice_federate`).
pub struct FederationToolsModule {
    app: Arc<LatticeApp>,
    guard: WorkspacePathGuard,
}

impl FederationToolsModule {
    pub fn new(app: Arc<LatticeApp>, guard: WorkspacePathGuard) -> Self {
        Self { app, guard }
    }
}

impl McpToolModule for FederationToolsModule {
    fn descriptor(&self) -> ServiceDescriptor {
        federation_tools_descriptor()
    }

    fn tools(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "lattice_federate".to_string(),
            description: "Build one federated knowledge graph across monorepo subrepos (auto-discovered via .gitrepo, or explicit name=path repos) with repo-prefixed IDs and cross-repo resolution.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "root": { "type": "string" },
                    "out": { "type": "string" },
                    "repos": { "type": "array", "items": { "type": "string" }, "description": "Explicit `name=path` targets; overrides discovery." },
                    "no_cache": { "type": "boolean" },
                    "html": { "type": "boolean" },
                    "preset": { "type": "string", "enum": ["default", "fast", "federated", "scip"] },
                    "formats": { "type": "array", "items": { "type": "string" } }
                }
            }),
        }]
    }

    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name != "lattice_federate" {
            return Err(anyhow!("unknown tool '{name}' in FederationToolsModule"));
        }
        let root = match opt_str(args, "root") {
            Some(p) => self.guard.resolve_read_path(Path::new(p))?,
            None => self.guard.root().to_path_buf(),
        };
        let raw_out = opt_str(args, "out")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join(".lattice").join("federated"));
        let out_dir = self.guard.resolve_write_path(&raw_out)?;
        let preset = match opt_str(args, "preset") {
            Some(p) => p.parse()?,
            None => PipelinePreset::Federated,
        };
        let mut repos = Vec::new();
        if let Some(arr) = args.get("repos").and_then(|v| v.as_array()) {
            for item in arr.iter().filter_map(|v| v.as_str()) {
                let mut target = crate::federation::parse_repo_spec(item, &root)?;
                target.root = self.guard.resolve_read_path(&target.root)?;
                repos.push(target);
            }
        }
        let mut formats = Vec::new();
        if let Some(arr) = args.get("formats").and_then(|v| v.as_array()) {
            formats.extend(arr.iter().filter_map(|v| v.as_str()).map(str::to_string));
        }
        let outcome = self.app.federate(
            &root,
            crate::federation::FederationRequest {
                repos,
                out_dir,
                use_cache: !opt_bool(args, "no_cache", false),
                preset,
                formats,
                html: opt_bool(args, "html", false),
            },
        )?;
        Ok(serde_json::to_value(outcome)?)
    }
}

pub fn semantic_tools_descriptor() -> ServiceDescriptor {
    ServiceDescriptor {
        id: "mcp.tools.semantic".to_string(),
        kind: ServiceKind::Transport,
        version: env!("CARGO_PKG_VERSION").to_string(),
        contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
        priority: 70,
        capabilities: vec!["lattice_search".to_string()],
    }
}

pub fn pr_impact_tools_descriptor() -> ServiceDescriptor {
    ServiceDescriptor {
        id: "mcp.tools.pr_impact".to_string(),
        kind: ServiceKind::Transport,
        version: env!("CARGO_PKG_VERSION").to_string(),
        contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
        priority: 80,
        capabilities: vec!["lattice_pr_impact".to_string()],
    }
}

pub fn scip_tools_descriptor() -> ServiceDescriptor {
    ServiceDescriptor {
        id: "mcp.tools.scip".to_string(),
        kind: ServiceKind::Transport,
        version: env!("CARGO_PKG_VERSION").to_string(),
        contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
        priority: 90,
        capabilities: vec!["lattice_scip".to_string()],
    }
}

fn parse_node_kind_opt(raw: Option<&str>) -> Result<Option<lattice_core::NodeKind>> {
    match raw {
        None => Ok(None),
        Some(s) => {
            let norm = s.trim().to_ascii_lowercase();
            let kind: lattice_core::NodeKind = serde_json::from_value(Value::String(norm.clone()))
                .map_err(|_| anyhow!("unknown node kind '{s}'"))?;
            Ok(Some(kind))
        }
    }
}

/// MCP surface for deterministic BM25 + structural-centrality semantic search (`lattice_search`).
pub struct SemanticToolsModule {
    app: Arc<LatticeApp>,
    guard: WorkspacePathGuard,
    default_graph: PathBuf,
}

impl SemanticToolsModule {
    pub fn new(app: Arc<LatticeApp>, guard: WorkspacePathGuard, default_graph: PathBuf) -> Self {
        Self {
            app,
            guard,
            default_graph,
        }
    }
}

impl McpToolModule for SemanticToolsModule {
    fn descriptor(&self) -> ServiceDescriptor {
        semantic_tools_descriptor()
    }

    fn tools(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "lattice_search".to_string(),
            description: "Run deterministic BM25 + centrality semantic search over identifiers, paths, signatures, SCIP symbols, and manifests in a built graph.".to_string(),
            input_schema: json!({
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1 },
                    "repo": { "type": "string" },
                    "language": { "type": "string" },
                    "kind": { "type": "string" },
                    "graph": { "type": "string" }
                }
            }),
        }]
    }

    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name != "lattice_search" {
            return Err(anyhow!("unknown tool '{name}' in SemanticToolsModule"));
        }
        let query = req_str(args, "query")?;
        let graph_path = resolve_graph_path(&self.guard, &self.default_graph, args)?;
        let opts = lattice_graph::SemanticSearchOptions {
            limit: opt_usize(args, "limit", 20),
            repo: opt_str(args, "repo").map(str::to_string),
            language: opt_str(args, "language").map(str::to_string),
            kind: parse_node_kind_opt(opt_str(args, "kind"))?,
        };
        let hits = self.app.search_semantic(&graph_path, query, &opts)?;
        Ok(json!({ "hits": hits }))
    }
}

/// MCP surface for PR blast-radius risk analysis between two graph snapshots (`lattice_pr_impact`).
pub struct PrImpactToolsModule {
    app: Arc<LatticeApp>,
    guard: WorkspacePathGuard,
}

impl PrImpactToolsModule {
    pub fn new(app: Arc<LatticeApp>, guard: WorkspacePathGuard) -> Self {
        Self { app, guard }
    }
}

impl McpToolModule for PrImpactToolsModule {
    fn descriptor(&self) -> ServiceDescriptor {
        pr_impact_tools_descriptor()
    }

    fn tools(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "lattice_pr_impact".to_string(),
            description: "Compute PR structural blast radius, risk level, cross-boundary delta, new import cycles, and impacted repos between old and new graph.json snapshots.".to_string(),
            input_schema: json!({
                "type": "object",
                "required": ["old", "new"],
                "properties": {
                    "old": { "type": "string" },
                    "new": { "type": "string" },
                    "depth": { "type": "integer", "minimum": 1 },
                    "max_items": { "type": "integer", "minimum": 1 },
                    "markdown": { "type": "boolean" }
                }
            }),
        }]
    }

    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name != "lattice_pr_impact" {
            return Err(anyhow!("unknown tool '{name}' in PrImpactToolsModule"));
        }
        let req = crate::pr_impact::PrImpactRequest {
            old_graph: self
                .guard
                .resolve_read_path(Path::new(req_str(args, "old")?))?,
            new_graph: self
                .guard
                .resolve_read_path(Path::new(req_str(args, "new")?))?,
            depth: opt_usize(args, "depth", 3),
            max_items: opt_usize(args, "max_items", 25),
        };
        let report = self.app.pr_impact(&req)?;
        let mut payload = serde_json::to_value(&report)?;
        if opt_bool(args, "markdown", false) {
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("markdown".to_string(), json!(report.render_markdown()));
            }
        }
        Ok(payload)
    }
}

/// MCP surface for discovering and orchestrating external SCIP indexers (`lattice_scip`).
pub struct ScipToolsModule {
    app: Arc<LatticeApp>,
    guard: WorkspacePathGuard,
    default_out: PathBuf,
}

impl ScipToolsModule {
    pub fn new(app: Arc<LatticeApp>, guard: WorkspacePathGuard, default_graph: PathBuf) -> Self {
        let default_out = default_graph
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| guard.root().join(".lattice"));
        Self {
            app,
            guard,
            default_out,
        }
    }
}

impl McpToolModule for ScipToolsModule {
    fn descriptor(&self) -> ServiceDescriptor {
        scip_tools_descriptor()
    }

    fn tools(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "lattice_scip".to_string(),
            description: "Discover project SCIP indexers (rust-analyzer, scip-dart, scip-go, scip-typescript, scip-python), check availability, and optionally run + merge into index.scip (dry_run defaults true).".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "root": { "type": "string" },
                    "out": { "type": "string" },
                    "languages": { "type": "array", "items": { "type": "string" } },
                    "dry_run": { "type": "boolean" },
                    "continue_on_error": { "type": "boolean" }
                }
            }),
        }]
    }

    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name != "lattice_scip" {
            return Err(anyhow!("unknown tool '{name}' in ScipToolsModule"));
        }
        let root = match opt_str(args, "root") {
            Some(p) => self.guard.resolve_read_path(Path::new(p))?,
            None => self.guard.root().to_path_buf(),
        };
        let raw_out = opt_str(args, "out")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.default_out.clone());
        let out_dir = self.guard.resolve_write_path(&raw_out)?;
        let mut languages = Vec::new();
        if let Some(arr) = args.get("languages").and_then(|v| v.as_array()) {
            for item in arr.iter().filter_map(|v| v.as_str()) {
                languages.push(item.parse()?);
            }
        }
        let report = self.app.scip_run(&crate::scip_runner::ScipRunRequest {
            root,
            out_dir,
            languages,
            dry_run: opt_bool(args, "dry_run", true),
            continue_on_error: opt_bool(args, "continue_on_error", true),
        })?;
        Ok(serde_json::to_value(report)?)
    }
}
