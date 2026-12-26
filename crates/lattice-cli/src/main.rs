use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};
use lattice_app::{
    federation, AdaptiveDirTreeBackend, AdaptiveWatchConfig, BuildRequest, FederationRequest,
    LatticeApp, PipelinePreset, PrImpactRequest, ScipLanguage, ScipRunRequest,
    SemanticSearchOptions, WatchConfig,
};
use lattice_core::{ExportBundle, ExportOptions, GraphSnapshot, NodeKind};
use lattice_mcp::{McpHttpConfig, McpHttpServer, DEFAULT_MAX_CONNECTIONS};
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const fn resolve_cli_version(
    override_ver: Option<&'static str>,
    pkg_ver: &'static str,
) -> &'static str {
    match override_ver {
        Some(v) if !v.is_empty() => v,
        _ => pkg_ver,
    }
}

const CLI_VERSION: &str =
    resolve_cli_version(option_env!("LATTICE_VERSION"), env!("CARGO_PKG_VERSION"));

#[derive(Parser)]
#[command(
    name = "lattice",
    version = CLI_VERSION,
    about = "Deterministic Rust codebase knowledge graph, clustering, impact analysis, and stdio MCP server"
)]
struct Cli {
    /// Emit structured JSON output
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Build or incrementally update the knowledge graph for a repository
    Build {
        /// Repository root directory to index
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Output directory for graph.json, GRAPH_REPORT.md, and cache.json
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Ignore SHA-256 extraction cache and re-parse every file
        #[arg(long)]
        no_cache: bool,
        /// Also emit a self-contained interactive graph.html explorer
        #[arg(long)]
        html: bool,
        /// Graph pipeline preset: default, fast, federated, or scip
        #[arg(long, default_value = "default")]
        preset: String,
        /// Additional exporter formats (comma-separated: json,markdown,html,obsidian,graphml,cypher,mermaid)
        #[arg(long, value_delimiter = ',')]
        format: Vec<String>,
    },

    /// Search symbols, files, and headings in a built graph
    Query {
        term: String,
        #[arg(short, long, default_value_t = 20)]
        limit: usize,
        #[arg(short, long, default_value = ".lattice/graph.json")]
        graph: PathBuf,
    },

    /// List callers, importers, and implementers of a symbol or file
    Callers {
        symbol: String,
        #[arg(short, long, default_value = ".lattice/graph.json")]
        graph: PathBuf,
    },

    /// List outgoing calls, imports, and references from a symbol or file
    Callees {
        symbol: String,
        #[arg(short, long, default_value = ".lattice/graph.json")]
        graph: PathBuf,
    },

    /// Compute transitive reverse-BFS blast radius for changing a symbol or file
    Impact {
        symbol: String,
        #[arg(short, long, default_value_t = 3)]
        depth: usize,
        #[arg(short, long, default_value = ".lattice/graph.json")]
        graph: PathBuf,
    },

    /// Find the shortest dependency/call path between two symbols
    Path {
        from: String,
        to: String,
        #[arg(short, long, default_value = ".lattice/graph.json")]
        graph: PathBuf,
    },

    /// Explain a node with incoming/outgoing edges and community membership
    Explain {
        symbol: String,
        #[arg(short, long, default_value = ".lattice/graph.json")]
        graph: PathBuf,
    },

    /// Render or export a built graph using registered exporters
    Report {
        #[arg(short, long, default_value = ".lattice/graph.json")]
        graph: PathBuf,
        /// Exporter format (json, markdown, html, obsidian, graphml, cypher, mermaid)
        #[arg(long, default_value = "markdown")]
        format: String,
        /// Output directory when writing exported artifacts to disk
        #[arg(short, long)]
        out: Option<PathBuf>,
    },

    /// Compare two graph.json snapshots and report structural diffs
    Diff {
        old_graph: PathBuf,
        new_graph: PathBuf,
        /// Optional output directory for a diff-aware interactive graph.html explorer
        #[arg(long)]
        html: Option<PathBuf>,
    },

    /// List registered Lattice nano-services and contract requirements
    Services,

    /// Run the native stdio (or HTTP/SSE) JSON-RPC 2.0 MCP server for AI agents
    Mcp {
        /// Repository root for `lattice_build`
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Default graph.json path
        #[arg(short, long)]
        graph: Option<PathBuf>,
        /// Serve JSON-RPC + SSE over HTTP on <addr> (e.g. 127.0.0.1:8787) instead of stdio
        #[arg(long)]
        http: Option<String>,
        /// Bearer token required by HTTP/SSE endpoints (required by default for --http)
        #[arg(long)]
        auth_token: Option<String>,
        /// Allow unauthenticated HTTP/SSE access on loopback addresses only (127.0.0.1 or ::1)
        #[arg(long)]
        allow_unauthenticated_loopback: bool,
    },

    /// Validate .context/ YAML files, repository path references, and Markdown links
    VerifyContext {
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },

    /// Watch a repository and incrementally rebuild the graph on change
    Watch {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long, default_value = "default")]
        preset: String,
        #[arg(long, value_delimiter = ',')]
        format: Vec<String>,
        #[arg(long)]
        html: bool,
        /// Polling interval in milliseconds
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
        /// Quiet period required before rebuilding
        #[arg(long, default_value_t = 300)]
        debounce_ms: u64,
        /// Stop after N rebuilds (0 = initial build only)
        #[arg(long)]
        max_rebuilds: Option<usize>,
        /// Use adaptive directory-tree mtime caching + exponential backoff polling
        #[arg(long)]
        adaptive: bool,
        /// Maximum adaptive polling backoff interval in milliseconds
        #[arg(long, default_value_t = 4000)]
        max_interval_ms: u64,
    },

    /// Build one federated graph across monorepo subrepos (`.gitrepo` discovery or --repo name=path)
    Federate {
        #[arg(default_value = ".")]
        root: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Explicit repo targets `name=path` (repeatable); disables discovery
        #[arg(long = "repo")]
        repos: Vec<String>,
        #[arg(long)]
        no_cache: bool,
        #[arg(long, default_value = "federated")]
        preset: String,
        #[arg(long, value_delimiter = ',')]
        format: Vec<String>,
        #[arg(long)]
        html: bool,
    },

    /// Run deterministic BM25 + structural-centrality semantic search over a built graph
    Search {
        query: String,
        #[arg(short, long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        lang: Option<String>,
        #[arg(long)]
        kind: Option<String>,
        #[arg(short, long, default_value = ".lattice/graph.json")]
        graph: PathBuf,
    },

    /// Discover and optionally invoke external SCIP indexers, merging outputs into index.scip
    Scip {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long, value_delimiter = ',')]
        lang: Vec<String>,
        /// Discover plans and binary availability without invoking indexers
        #[arg(long)]
        dry_run: bool,
        /// Continue invoking remaining language indexers if one fails
        #[arg(long)]
        continue_on_error: bool,
    },

    /// Compute PR structural blast radius, risk rating, and GFM comment between two snapshots
    PrImpact {
        old_graph: PathBuf,
        new_graph: PathBuf,
        #[arg(short, long, default_value_t = 3)]
        depth: usize,
        #[arg(long, default_value_t = 25)]
        max_items: usize,
        /// Emit GitHub-flavored Markdown PR review report
        #[arg(long)]
        markdown: bool,
    },

    /// Export blindspot dossiers and apply INFERRED-only semantic overlays (CLI-only)
    Assist {
        #[command(subcommand)]
        action: AssistCommands,
    },
}

#[derive(Subcommand)]
enum AssistCommands {
    /// Export deterministic blindspot dossier (AMBIGUOUS edges and unlabeled communities)
    Dossier {
        #[arg(short, long, default_value = ".lattice/graph.json")]
        graph: PathBuf,
        #[arg(long, default_value_t = 20)]
        max_items: usize,
        #[arg(long, default_value_t = 16384)]
        max_bytes: usize,
    },
    /// Apply an INFERRED-only semantic overlay JSON file onto a built graph snapshot
    Apply {
        overlay: PathBuf,
        #[arg(short, long, default_value = ".lattice/graph.json")]
        graph: PathBuf,
    },
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode> {
    let cli = Cli::parse();
    let app = Arc::new(LatticeApp::default_builtin()?);

    match cli.command {
        Commands::Build {
            path,
            out,
            no_cache,
            html,
            preset,
            mut format,
        } => {
            let root = path.canonicalize().unwrap_or(path);
            let out_dir = out.unwrap_or_else(|| root.join(".lattice"));
            let preset: PipelinePreset = preset.parse()?;
            if html {
                format.push("html".to_string());
            }

            let outcome = app.build(&BuildRequest {
                root,
                out_dir: out_dir.clone(),
                no_cache,
                preset,
                formats: format,
            })?;

            if cli.json {
                println!("{}", serde_json::to_string_pretty(&outcome)?);
            } else {
                println!(
                    "Built Lattice graph: {} files ({} parsed, {} cached) -> {} nodes, {} edges ({} EXTRACTED, {} INFERRED), {} communities",
                    outcome.stats.total_files,
                    outcome.parsed_files,
                    outcome.cache_hits,
                    outcome.stats.total_nodes,
                    outcome.stats.total_edges,
                    outcome.stats.extracted_edges,
                    outcome.stats.inferred_edges,
                    outcome.stats.communities
                );
                println!("  graph:  {}", outcome.graph_path.display());
                if let Some(report_path) = &outcome.report_path {
                    println!("  report: {}", report_path.display());
                }
                for written in &outcome.written_files {
                    if *written != outcome.graph_path
                        && outcome.report_path.as_ref() != Some(written)
                    {
                        println!("  output: {}", written.display());
                    }
                }
                if !outcome.diagnostics.is_empty() {
                    println!("  diagnostics: {}", outcome.diagnostics.len());
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Query { term, limit, graph } => {
            let engine = app.load_engine(&graph)?;
            let hits = engine.query(&term, limit);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&hits)?);
            } else if hits.is_empty() {
                println!("No matches for '{term}'.");
            } else {
                for h in hits {
                    println!(
                        "[{:>3}] {:?}\t{}\t{}:{}",
                        h.score, h.node.kind, h.node.label, h.node.source_file, h.node.line
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Callers { symbol, graph } => {
            let engine = app.load_engine(&graph)?;
            let rows = engine.callers(&symbol);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else if rows.is_empty() {
                println!("No callers found for '{symbol}'.");
            } else {
                for (n, e) in rows {
                    println!(
                        "{:?} ({:?})\t{}\t{}:{}",
                        e.relation, e.confidence, n.label, e.source_file, e.line
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Callees { symbol, graph } => {
            let engine = app.load_engine(&graph)?;
            let rows = engine.callees(&symbol);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else if rows.is_empty() {
                println!("No callees found for '{symbol}'.");
            } else {
                for (n, e) in rows {
                    println!(
                        "{:?} ({:?})\t{}\t{}:{}",
                        e.relation, e.confidence, n.label, e.source_file, e.line
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Impact {
            symbol,
            depth,
            graph,
        } => {
            let engine = app.load_engine(&graph)?;
            let report = engine
                .impact(&symbol, depth)
                .ok_or_else(|| anyhow!("symbol '{symbol}' not found"))?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Impact for {} ({}:{}, max depth {}):",
                    report.target.label, report.target.source_file, report.target.line, depth
                );
                println!(
                    "  Direct dependents:     {}",
                    report.directly_affected.len()
                );
                println!(
                    "  Transitive dependents: {}",
                    report.transitively_affected.len()
                );
                println!("  Affected files ({}):", report.affected_files.len());
                for f in &report.affected_files {
                    println!("    - {f}");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Path { from, to, graph } => {
            let engine = app.load_engine(&graph)?;
            let path = engine.shortest_path(&from, &to);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&path)?);
            } else if let Some(nodes) = path {
                for (i, n) in nodes.iter().enumerate() {
                    let prefix = if i == 0 { "  " } else { "→ " };
                    println!("{prefix}{} ({}:{})", n.label, n.source_file, n.line);
                }
            } else {
                println!("No path found from '{from}' to '{to}'.");
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Explain { symbol, graph } => {
            let engine = app.load_engine(&graph)?;
            let report = engine
                .explain(&symbol)
                .ok_or_else(|| anyhow!("symbol '{symbol}' not found"))?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "{} [{:?}] ({}:{})",
                    report.node.label, report.node.kind, report.node.source_file, report.node.line
                );
                if let Some(c) = &report.community {
                    println!(
                        "  Community: C{} '{}' ({} nodes, cohesion {:.2})",
                        c.id,
                        c.label,
                        c.node_ids.len(),
                        c.cohesion
                    );
                }
                println!("  Incoming edges: {}", report.incoming.len());
                println!("  Outgoing edges: {}", report.outgoing.len());
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Report { graph, format, out } => {
            let opts = ExportOptions::default();
            if let Some(out_dir) = out {
                let written = app.export(&graph, &format, &out_dir, &opts)?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&written)?);
                } else {
                    for p in written {
                        println!("wrote {}", p.display());
                    }
                }
            } else {
                let snap = GraphSnapshot::load_json(&graph)?;
                let bundle = app.render_bundle(&snap, &format, &opts)?;
                match bundle {
                    ExportBundle::Single { bytes, .. } => {
                        let text = String::from_utf8(bytes)
                            .map_err(|e| anyhow!("export '{format}' produced non-UTF-8: {e}"))?;
                        print!("{text}");
                    }
                    ExportBundle::Multi(_) => {
                        return Err(anyhow!(
                            "exporter '{format}' writes multiple files; specify --out <dir>"
                        ));
                    }
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Diff {
            old_graph,
            new_graph,
            html,
        } => {
            let diff = app.diff(&old_graph, &new_graph)?;
            let mut html_files = Vec::new();
            if let Some(out_dir) = html {
                let new_snap = GraphSnapshot::load_json(&new_graph)?;
                let opts = ExportOptions {
                    max_html_nodes: None,
                    diff: Some(diff.clone()),
                };
                html_files = app.export_snapshot(&new_snap, "html", &out_dir, &opts)?;
            }
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&diff)?);
            } else {
                println!("Diff {} -> {}:", diff.old_root, diff.new_root);
                println!("  +nodes: {}", diff.added_nodes.len());
                println!("  -nodes: {}", diff.removed_nodes.len());
                println!("  +edges: {}", diff.added_edges.len());
                println!("  -edges: {}", diff.removed_edges.len());
                println!("  +cycles: {}", diff.added_cycles.len());
                println!("  resolved cycles: {}", diff.resolved_cycles.len());
                for p in html_files {
                    println!("  html: {}", p.display());
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Services => {
            let services = app.services();
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&services)?);
            } else {
                println!("Registered Lattice nano-services ({}):", services.len());
                for s in services {
                    println!(
                        "  {:<36} [{:?}] v{} req={} caps=[{}]",
                        s.id,
                        s.kind,
                        s.version,
                        s.contract_req,
                        s.capabilities.join(", ")
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Mcp {
            root,
            graph,
            http,
            auth_token,
            allow_unauthenticated_loopback,
        } => {
            let root = root.canonicalize().unwrap_or(root);
            let default_graph = graph.unwrap_or_else(|| root.join(".lattice/graph.json"));
            let server = app.mcp_server(root, default_graph)?;
            if let Some(bind_addr) = http {
                let http_server = McpHttpServer::new(
                    Arc::new(server),
                    McpHttpConfig {
                        bind_addr: bind_addr.clone(),
                        auth_token,
                        cors_origin: None,
                        allow_unauthenticated_loopback,
                        max_connections: DEFAULT_MAX_CONNECTIONS,
                    },
                );
                let (listener, bound_addr) = http_server.bind()?;
                eprintln!(
                    "Serving Lattice MCP HTTP/SSE on http://{bound_addr} (/mcp, /rpc, /sse, /health)"
                );
                http_server.serve_until(listener, Arc::new(AtomicBool::new(false)))?;
            } else {
                let stdin = io::stdin();
                let stdout = io::stdout();
                server.serve_stdio(stdin.lock(), stdout.lock())?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::VerifyContext { root } => {
            let report = app.verify_context(&root)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else if report.ok {
                println!(
                    "Context verified: {} YAML files and {} Markdown files passed.",
                    report.yaml_files_checked, report.markdown_files_checked
                );
            } else {
                for e in &report.errors {
                    eprintln!("FAIL: {e}");
                }
            }
            Ok(if report.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Commands::Watch {
            path,
            out,
            preset,
            mut format,
            html,
            interval_ms,
            debounce_ms,
            max_rebuilds,
            adaptive,
            max_interval_ms,
        } => {
            let root = path.canonicalize().unwrap_or(path);
            let out_dir = out.unwrap_or_else(|| root.join(".lattice"));
            if html {
                format.push("html".to_string());
            }
            let req = BuildRequest {
                root,
                out_dir,
                no_cache: false,
                preset: preset.parse()?,
                formats: format,
            };
            let json = cli.json;
            let emit = |ev: &lattice_app::WatchEvent| -> bool {
                if json {
                    if let Ok(line) = serde_json::to_string(&serde_json::json!({
                        "rebuild_index": ev.rebuild_index,
                        "changed_files": ev.changed_files,
                        "outcome": ev.outcome,
                    })) {
                        println!("{line}");
                    }
                } else {
                    println!(
                        "[watch #{}] {} changed -> {} nodes, {} edges ({} parsed, {} cached)",
                        ev.rebuild_index,
                        ev.changed_files.len(),
                        ev.outcome.stats.total_nodes,
                        ev.outcome.stats.total_edges,
                        ev.outcome.parsed_files,
                        ev.outcome.cache_hits
                    );
                    for f in &ev.changed_files {
                        println!("  ~ {f}");
                    }
                }
                true
            };
            if adaptive {
                let cfg = AdaptiveWatchConfig {
                    min_interval_ms: interval_ms,
                    max_interval_ms,
                    debounce_ms,
                    max_rebuilds,
                };
                let mut backend = AdaptiveDirTreeBackend::new();
                app.watch_adaptive(&req, &cfg, &mut backend, emit)?;
            } else {
                let cfg = WatchConfig {
                    interval_ms,
                    debounce_ms,
                    max_rebuilds,
                };
                app.watch(&req, &cfg, emit)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Federate {
            root,
            out,
            repos,
            no_cache,
            preset,
            mut format,
            html,
        } => {
            let root = root.canonicalize().unwrap_or(root);
            let out_dir = out.unwrap_or_else(|| root.join(".lattice").join("federated"));
            if html {
                format.push("html".to_string());
            }
            let repos = repos
                .iter()
                .map(|s| federation::parse_repo_spec(s, &root))
                .collect::<Result<Vec<_>>>()?;
            let outcome = app.federate(
                &root,
                FederationRequest {
                    repos,
                    out_dir: out_dir.clone(),
                    use_cache: !no_cache,
                    preset: preset.parse()?,
                    formats: format,
                    html,
                },
            )?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&outcome)?);
            } else {
                println!(
                    "Federated Lattice graph: {} repos -> {} nodes, {} edges ({} parsed, {} cached, {} diagnostics)",
                    outcome.repos.len(),
                    outcome.total_nodes,
                    outcome.total_edges,
                    outcome.parsed_files,
                    outcome.cache_hits,
                    outcome.diagnostics_count
                );
                for r in &outcome.repos {
                    println!("  {:<28} {:>6} files {:>7} nodes", r.name, r.files, r.nodes);
                }
                println!("  out: {}", out_dir.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Search {
            query,
            limit,
            repo,
            lang,
            kind,
            graph,
        } => {
            let parsed_kind = match kind {
                Some(raw) => {
                    let k: NodeKind = serde_json::from_value(serde_json::Value::String(
                        raw.trim().to_ascii_lowercase(),
                    ))
                    .map_err(|_| anyhow!("unknown node kind '{raw}'"))?;
                    Some(k)
                }
                None => None,
            };
            let hits = app.search_semantic(
                &graph,
                &query,
                &SemanticSearchOptions {
                    limit,
                    repo,
                    language: lang,
                    kind: parsed_kind,
                },
            )?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&hits)?);
            } else if hits.is_empty() {
                println!("No semantic matches for '{query}'.");
            } else {
                println!("Semantic matches ({}):", hits.len());
                for h in hits {
                    println!(
                        "  [{:.2}] {:?} {} ({}:{}) deg={} matched=[{}]",
                        h.score,
                        h.kind,
                        h.label,
                        h.source_file,
                        h.line,
                        h.degree,
                        h.matched_terms.join(",")
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Scip {
            path,
            out,
            lang,
            dry_run,
            continue_on_error,
        } => {
            let root = path.canonicalize().unwrap_or(path);
            let out_dir = out.unwrap_or_else(|| root.join(".lattice"));
            let languages = lang
                .iter()
                .map(|s| s.parse::<ScipLanguage>())
                .collect::<Result<Vec<_>>>()?;
            let report = app.scip_run(&ScipRunRequest {
                root,
                out_dir,
                languages,
                dry_run,
                continue_on_error,
            })?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "SCIP orchestrator: {} plan(s), {} generated, {} skipped, {} error(s)",
                    report.plans.len(),
                    report.generated_indexes.len(),
                    report.skipped_missing.len(),
                    report.errors.len()
                );
                for p in &report.plans {
                    let status = if p.available { "ready" } else { "missing" };
                    println!(
                        "  {:<10} [{}] bin={} markers={} hint={}",
                        p.language.as_str(),
                        status,
                        p.binary,
                        p.detected_markers.join(","),
                        p.install_hint
                    );
                }
                if let Some(merged) = &report.merged_index {
                    println!("  merged: {}", merged.display());
                }
                for e in &report.errors {
                    eprintln!("  error: {e}");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::PrImpact {
            old_graph,
            new_graph,
            depth,
            max_items,
            markdown,
        } => {
            let report = app.pr_impact(&PrImpactRequest {
                old_graph,
                new_graph,
                depth,
                max_items,
            })?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else if markdown {
                print!("{}", report.render_markdown());
            } else {
                println!(
                    "PR Impact Risk: {} ({} blast radius, cross-boundary delta {:+}, +{} / -{} nodes, +{} / -{} edges)",
                    report.risk.as_str(),
                    report.blast_radius_count,
                    report.cross_boundary_delta,
                    report.added_nodes,
                    report.removed_nodes,
                    report.added_edges,
                    report.removed_edges
                );
                for reason in &report.risk_reasons {
                    println!("  reason: {reason}");
                }
                for item in &report.top_impacted {
                    println!(
                        "  [d={}] {} ({})",
                        item.distance, item.label, item.source_file
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Assist { action } => match action {
            AssistCommands::Dossier {
                graph,
                max_items,
                max_bytes,
            } => {
                let dossier = lattice_app::export_dossier_from_graph(&graph, max_items, max_bytes)?;
                println!("{}", serde_json::to_string_pretty(&dossier)?);
                Ok(ExitCode::SUCCESS)
            }
            AssistCommands::Apply { overlay, graph } => {
                let report = lattice_app::apply_overlay_to_graph(&graph, &overlay)?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                } else {
                    println!(
                        "Applied semantic overlay: accepted_edges={} rejected_edges={} accepted_briefs={} rejected_briefs={}",
                        report.accepted_edges,
                        report.rejected_edges,
                        report.accepted_briefs,
                        report.rejected_briefs
                    );
                }
                Ok(ExitCode::SUCCESS)
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{resolve_cli_version, Cli, Commands};
    use clap::Parser;
    use lattice_mcp::{McpHttpConfig, DEFAULT_MAX_CONNECTIONS};

    #[test]
    fn resolve_cli_version_prefers_non_empty_override() {
        assert_eq!(
            resolve_cli_version(Some("0.1.0-rc.1"), "0.1.0"),
            "0.1.0-rc.1"
        );
        assert_eq!(resolve_cli_version(Some(""), "0.1.0"), "0.1.0");
        assert_eq!(resolve_cli_version(None, "0.1.0"), "0.1.0");
    }

    #[test]
    fn mcp_cli_parses_loopback_override_and_validates_http_config() {
        let cli = Cli::try_parse_from([
            "lattice",
            "mcp",
            "--http",
            "127.0.0.1:8787",
            "--allow-unauthenticated-loopback",
        ])
        .unwrap();
        let Commands::Mcp {
            http,
            auth_token,
            allow_unauthenticated_loopback,
            ..
        } = cli.command
        else {
            panic!("expected Commands::Mcp");
        };
        assert_eq!(http.as_deref(), Some("127.0.0.1:8787"));
        assert!(auth_token.is_none());
        assert!(allow_unauthenticated_loopback);

        let cfg = McpHttpConfig {
            bind_addr: http.unwrap(),
            auth_token,
            cors_origin: None,
            allow_unauthenticated_loopback,
            max_connections: DEFAULT_MAX_CONNECTIONS,
        };
        assert!(cfg.validate().is_ok());

        let unauth_default =
            Cli::try_parse_from(["lattice", "mcp", "--http", "127.0.0.1:8787"]).unwrap();
        let Commands::Mcp {
            http,
            auth_token,
            allow_unauthenticated_loopback,
            ..
        } = unauth_default.command
        else {
            panic!("expected Commands::Mcp");
        };
        let bad_cfg = McpHttpConfig {
            bind_addr: http.unwrap(),
            auth_token,
            cors_origin: None,
            allow_unauthenticated_loopback,
            max_connections: DEFAULT_MAX_CONNECTIONS,
        };
        assert!(bad_cfg.validate().is_err());
    }
}
