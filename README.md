# Lattice

**Deterministic Rust codebase knowledge graph for humans and autonomous agents.**

Inspired by [Graphify](https://github.com/Graphify-Labs/graphify) and engineered from scratch as a single-binary, 4-layer nano-service / microservice / microfrontend Rust workspace for the Milestones Media Group ecosystem (see [Nano-Service Architecture](docs/designs/nano-service-architecture.md)):

- **Feature-gated AST, manifest, git & SCIP extractors:** 7 native `tree-sitter` grammars compiled in (`lang-rust`, `lang-dart`, `lang-go`, `lang-python`, `lang-js-ts`, `lang-proto`), `docs-md`/`docs-yaml`/`docs-json`, [`ScipCorpusExtractor`](crates/lattice-extract/src/extractors/scip.rs) (`corpus-scip`), [`ManifestCorpusExtractor`](crates/lattice-extract/src/extractors/manifest.rs) (`corpus-manifests` for `Cargo.toml`, `pubspec.yaml`, `go.mod`, `.proto`), [`GitHistoryCorpusExtractor`](crates/lattice-extract/src/extractors/git.rs) (`corpus-git` churn + Jaccard co-change), and [`SubprocessExtractor`](crates/lattice-extract/src/extractors/subprocess.rs) external plugins — with zero new external crates.
- **Parallel, incremental & fault-contained:** `.gitignore`-aware traversal (`ignore` + `rayon`), versioned SHA-256 caching (`(content_hash, extractor_id, extractor_version)`), adaptive dir-mtime watching (`lattice watch --adaptive`), SCIP indexer orchestration (`lattice scip`), and [`ServiceBoundary`](crates/lattice-core/src/service.rs) panic/error containment (`INV-07`).
- **Epistemic provenance on every edge:** Every link is explicitly tagged `EXTRACTED`, `INFERRED`, or `AMBIGUOUS` with `source_file:line` and finite `0.0..=1.0` confidence score (`INV-01`).
- **Composable graph pipeline (`petgraph`) & BM25 search:** Named presets (`default`, `fast`, `federated`, `scip`) combining pluggable `RefResolver`s (`ScipRefResolver`, `LangAwareResolver`, `ManifestRefResolver`, `FederatedRepoResolver`, `HeuristicResolver`), `ClusteringStrategy` (Louvain Phase 1, Multi-Level Louvain, Boundary), `AnalysisPass` (god nodes, surprising bridges, Tarjan SCC import cycles, boundary audit, churn hotspots), deterministic BM25 semantic search (`SemanticIndex`), PR impact risk analysis (`pr-impact`), `SnapshotDiffStrategy`, and `QueryEngine`.
- **7 export formats & LOD Shadow-DOM MFE explorer:** `json`, `markdown` (`GRAPH_REPORT.md`), `html` (zero-CDN Shadow-DOM MFE `graph.html` with community LOD overview/drilldown, pan/zoom, repo filtering, viewport frustum culling, `LatticeBus`, and `.fault-boundary`), `obsidian`, `graphml`, `cypher`, and `mermaid`.
- **Composable stdio + HTTP/SSE MCP server (`lattice mcp`):** JSON-RPC 2.0 (`2025-06-18` / `2025-03-26` / `2024-11-05`) over stdio or pure-std HTTP/SSE (`--http`, optional `--auth-token`) with 19 typed tools across 9 `McpToolModule`s (`lattice_build`, `lattice_federate`, `lattice_search`, `lattice_scip`, `lattice_pr_impact`, `lattice_status`, `lattice_query`, `lattice_explain`, `lattice_callers`, `lattice_callees`, `lattice_impact`, `lattice_path`, `lattice_communities`, `lattice_god_nodes`, `lattice_cycles`, `lattice_export`, `lattice_diff`, `lattice_verify_context`, `lattice_services`) and zero Python runtime dependencies.

## Quick Start

```bash
# Build, test, validate .context/, and dogfood-graph Lattice itself
task check

# Build a knowledge graph with a preset and additional export formats
./bin/lattice build /path/to/repo --preset default --format json,markdown,html,obsidian,graphml,cypher,mermaid

# Discover / run external SCIP indexers (rust-analyzer, scip-dart, scip-go, scip-typescript, scip-python)
./bin/lattice scip /path/to/repo --dry-run

# Watch a repository incrementally (adaptive directory-mtime caching + backoff)
./bin/lattice watch /path/to/repo --adaptive --interval-ms 200 --max-interval-ms 4000 --html

# Build one federated graph across a monorepo (.gitrepo discovery + automatic Cargo/Dart/Go/Proto linking)
./bin/lattice federate /path/to/monorepo --preset federated --html

# Semantic search, callers, impact radius, shortest paths, and PR blast-radius risk reports
./bin/lattice search "scip protobuf decoder" --graph /path/to/repo/.lattice/graph.json
./bin/lattice callers build_snapshot --graph /path/to/repo/.lattice/graph.json
./bin/lattice impact build_snapshot --depth 3 --graph /path/to/repo/.lattice/graph.json
./bin/lattice path run build_snapshot --graph /path/to/repo/.lattice/graph.json
./bin/lattice pr-impact old_graph.json new_graph.json --markdown
./bin/lattice report --graph /path/to/repo/.lattice/graph.json --format mermaid --out /path/to/repo/.lattice
./bin/lattice diff old_graph.json new_graph.json --html /path/to/repo/.lattice/diff-view
./bin/lattice services

# Run the native MCP server over stdio or HTTP/SSE (19 tools)
./bin/lattice mcp --root /path/to/repo
./bin/lattice mcp --root /path/to/repo --http 127.0.0.1:8787
```

## Workspace Layout (7 Crates)

| Layer | Crate | Purpose |
| --- | --- | --- |
| `L0` | [`crates/lattice-core`](crates/lattice-core/Cargo.toml) | Canonical Graph IR (`Node`, `Edge`, `GraphSnapshot`, `GraphDiff`), `ServiceDescriptor`/`ServiceRegistry`, `ServiceBoundary`, and `ExtractionCache` |
| `L1` | [`crates/lattice-extract`](crates/lattice-extract/Cargo.toml) | `ExtractorRegistry`, feature-gated `tree-sitter`, docs, `corpus-scip`, `corpus-manifests`, `corpus-git` extractors, `SubprocessExtractor`, and parallel extraction |
| `L1` | [`crates/lattice-graph`](crates/lattice-graph/Cargo.toml) | `GraphPipeline` presets, `RefResolver` (`ManifestRefResolver`, `ScipRefResolver`, etc.), `ClusteringStrategy`, `AnalysisPass` (`ChurnHotspotsPass`), `SemanticIndex`, `QueryEngine` |
| `L1` | [`crates/lattice-report`](crates/lattice-report/Cargo.toml) | `ExporterRegistry` (`json`, `markdown`, `html`, `obsidian`, `graphml`, `cypher`, `mermaid`) and zero-CDN LOD Shadow-DOM MFE `graph.html` |
| `L1` | [`crates/lattice-mcp`](crates/lattice-mcp/Cargo.toml) | Pure JSON-RPC 2.0 `McpServer` router (`stdio` + pure-std HTTP/SSE transport) and `McpToolModule` trait |
| `L2` | [`crates/lattice-app`](crates/lattice-app/Cargo.toml) | Composition host (`LatticeApp`, `CachedGraphHost`, `federation`, `watch`/`watch_adaptive`, `scip_runner`, `pr_impact`, 9 `McpToolModule`s, `verify_context`) |
| `L2` | [`crates/lattice-cli`](crates/lattice-cli/Cargo.toml) | Thin `lattice` CLI binary (`build`, `watch`, `federate`, `search`, `scip`, `pr-impact`, `query`, `callers`, `callees`, `impact`, `path`, `explain`, `report`, `diff`, `services`, `mcp`, `verify-context`) |

## AI Agents

Start at [AGENTS.md](AGENTS.md), [`.context/index.md`](.context/index.md), and [`docs/designs/nano-service-architecture.md`](docs/designs/nano-service-architecture.md).
