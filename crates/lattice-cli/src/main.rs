mod verify_context;

use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};
use lattice_core::{ExtractionCache, GraphSnapshot};
use lattice_extract::extract_corpus;
use lattice_graph::{build_snapshot, QueryEngine};
use lattice_report::{render_markdown_report, write_interactive_html, write_markdown_report};
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "lattice",
    version,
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

    /// Print GRAPH_REPORT.md to stdout from a built graph
    Report {
        #[arg(short, long, default_value = ".lattice/graph.json")]
        graph: PathBuf,
    },

    /// Run the native stdio JSON-RPC 2.0 MCP server for AI agents
    Mcp {
        /// Repository root for `lattice_build`
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Default graph.json path
        #[arg(short, long)]
        graph: Option<PathBuf>,
    },

    /// Validate .context/ YAML files, repository path references, and Markdown links
    VerifyContext {
        #[arg(long, default_value = ".")]
        root: PathBuf,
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
    match cli.command {
        Commands::Build {
            path,
            out,
            no_cache,
            html,
        } => {
            let root = path.canonicalize().unwrap_or(path);
            let out_dir = out.unwrap_or_else(|| root.join(".lattice"));
            let cache_path = out_dir.join("cache.json");
            let loaded_cache = (!no_cache).then(|| ExtractionCache::load(&cache_path));

            let corpus = extract_corpus(&root, loaded_cache.as_ref())?;
            let snap = build_snapshot(&root.display().to_string(), &corpus.extractions);

            let graph_path = out_dir.join("graph.json");
            let report_path = out_dir.join("GRAPH_REPORT.md");
            snap.save_json(&graph_path)?;
            write_markdown_report(&snap, &report_path)?;
            if html {
                write_interactive_html(&snap, &out_dir.join("graph.html"))?;
            }
            corpus.updated_cache.save(&cache_path)?;

            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "graph_path": graph_path,
                        "report_path": report_path,
                        "cache_hits": corpus.cache_hits,
                        "parsed_files": corpus.parsed_files,
                        "stats": snap.stats
                    }))?
                );
            } else {
                println!(
                    "Built Lattice graph: {} files ({} parsed, {} cached) -> {} nodes, {} edges ({} EXTRACTED, {} INFERRED), {} communities",
                    snap.stats.total_files,
                    corpus.parsed_files,
                    corpus.cache_hits,
                    snap.stats.total_nodes,
                    snap.stats.total_edges,
                    snap.stats.extracted_edges,
                    snap.stats.inferred_edges,
                    snap.stats.communities
                );
                println!("  graph:  {}", graph_path.display());
                println!("  report: {}", report_path.display());
                if html {
                    println!("  html:   {}", out_dir.join("graph.html").display());
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Query { term, limit, graph } => {
            let engine = load_engine(&graph)?;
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
            let engine = load_engine(&graph)?;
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
            let engine = load_engine(&graph)?;
            let rows = engine.callees(&symbol);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else if rows.is_empty() {
                println!("No callees found for '{symbol}'.");
            } else {
                for (n, e) in rows {
                    println!(
                        "{:?} ({:?})\t{}\t{}:{}",
                        e.relation, e.confidence, n.label, n.source_file, n.line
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
            let engine = load_engine(&graph)?;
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
            let engine = load_engine(&graph)?;
            let path = engine.shortest_path(&from, &to);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&path)?);
            } else if let Some(nodes) = path {
                for (i, n) in nodes.iter().enumerate() {
                    let prefix = if i == 0 { "  " } else { "→ " };
                    println!("{prefix}{} ({}:{})", n.label, n.source_file, n.line);
                }
            } else {
                println!("No directed path found from '{from}' to '{to}'.");
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Explain { symbol, graph } => {
            let engine = load_engine(&graph)?;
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
        Commands::Report { graph } => {
            let snap = GraphSnapshot::load_json(&graph)?;
            print!("{}", render_markdown_report(&snap));
            Ok(ExitCode::SUCCESS)
        }
        Commands::Mcp { root, graph } => {
            let root = root.canonicalize().unwrap_or(root);
            let default_graph = graph.unwrap_or_else(|| root.join(".lattice/graph.json"));
            let stdin = io::stdin();
            let stdout = io::stdout();
            lattice_mcp::serve_stdio(stdin.lock(), stdout.lock(), root, default_graph)?;
            Ok(ExitCode::SUCCESS)
        }
        Commands::VerifyContext { root } => {
            let root = root.canonicalize().unwrap_or(root);
            let report = verify_context::run_verify_context(&root)?;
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
    }
}

fn load_engine(path: &Path) -> Result<QueryEngine> {
    let snap = GraphSnapshot::load_json(path)?;
    Ok(QueryEngine::from_snapshot(snap))
}
