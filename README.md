# Lattice

**Deterministic Rust codebase knowledge graph for humans and autonomous agents.**

Inspired by [Graphify](https://github.com/Graphify-Labs/graphify) and engineered from scratch as a single-binary, 4-layer nano-service / microservice / microfrontend Rust workspace for the Milestones Media Group ecosystem (see [Nano-Service Architecture](docs/designs/nano-service-architecture.md)):

- **Feature-gated AST, structural & SCIP extractors:** 7 native `tree-sitter` grammars compiled in (`lang-rust`, `lang-dart`, `lang-go`, `lang-python`, `lang-js-ts`, `lang-proto`), `docs-md`, `docs-yaml`, `docs-json`, a pure-Rust [`ScipCorpusExtractor`](crates/lattice-extract/src/extractors/scip.rs) (`corpus-scip`, decodes `index.scip` / `.lattice/index.scip` with zero new external crates and AST `meta.scip_symbol` enrichment), and a [`SubprocessExtractor`](crates/lattice-extract/src/extractors/subprocess.rs) escape hatch for external plugins.
- **Parallel, incremental & fault-contained:** `.gitignore`-aware traversal (`ignore` + `rayon`), versioned SHA-256 caching (`(content_hash, extractor_id, extractor_version)`), pure-std debounced incremental watching (`lattice watch`), and [`ServiceBoundary`](crates/lattice-core/src/service.rs) panic/error containment (`INV-07`).
- **Epistemic provenance on every edge:** Every link is explicitly tagged `EXTRACTED`, `INFERRED`, or `AMBIGUOUS` with `source_file:line` and finite `0.0..=1.0` confidence score (`INV-01`).
- **Composable graph pipeline (`petgraph`):** Named presets (`default`, `fast`, `federated`, `scip`) combining pluggable `RefResolver`, `ClusteringStrategy` (Louvain Phase 1, Multi-Level Louvain, Boundary), `AnalysisPass` (god nodes, surprising bridges, Tarjan SCC import cycles, boundary audit), `SnapshotDiffStrategy`, and `QueryEngine`.
- **7 export formats & Shadow-DOM MFE explorer:** `json` (Graphify/NetworkX compatible), `markdown` (`GRAPH_REPORT.md`), `html` (zero-CDN Shadow-DOM MFE `graph.html` with `<lattice-canvas>`, `<lattice-communities>`, `<lattice-impact>`, `<lattice-diff>`, `LatticeBus`, and `.fault-boundary`), `obsidian`, `graphml`, `cypher`, and `mermaid`.
- **Composable stdio MCP server (`lattice mcp`):** JSON-RPC 2.0 (`2025-06-18` / `2025-03-26` / `2024-11-05`) with 16 typed tools across 6 `McpToolModule`s (`lattice_build`, `lattice_federate`, `lattice_status`, `lattice_query`, `lattice_explain`, `lattice_callers`, `lattice_callees`, `lattice_impact`, `lattice_path`, `lattice_communities`, `lattice_god_nodes`, `lattice_cycles`, `lattice_export`, `lattice_diff`, `lattice_verify_context`, `lattice_services`) and zero Python runtime dependencies.

## Quick Start

```bash
# Build, test, validate .context/, and dogfood-graph Lattice itself
task check

# Build a knowledge graph with a preset and additional export formats
./bin/lattice build /path/to/repo --preset default --format json,markdown,html,obsidian,graphml,cypher,mermaid

# Watch a repository and incrementally rebuild on file changes (debounced polling)
./bin/lattice watch /path/to/repo --interval-ms 500 --debounce-ms 300 --html

# Build one federated graph across a monorepo (.gitrepo discovery or --repo name=path)
./bin/lattice federate /path/to/monorepo --preset federated --html

# Query symbols, callers, impact radius, shortest paths, and structural diffs
./bin/lattice query Engine --graph /path/to/repo/.lattice/graph.json
./bin/lattice callers build_snapshot --graph /path/to/repo/.lattice/graph.json
./bin/lattice impact build_snapshot --depth 3 --graph /path/to/repo/.lattice/graph.json
./bin/lattice path run build_snapshot --graph /path/to/repo/.lattice/graph.json
./bin/lattice report --graph /path/to/repo/.lattice/graph.json --format mermaid --out /path/to/repo/.lattice
./bin/lattice diff old_graph.json new_graph.json --html /path/to/repo/.lattice/diff-view
./bin/lattice services

# Run the native stdio JSON-RPC 2.0 MCP server (16 tools)
./bin/lattice mcp --root /path/to/repo
```

## Workspace Layout (7 Crates)

| Layer | Crate | Purpose |
| --- | --- | --- |
| `L0` | [`crates/lattice-core`](crates/lattice-core/Cargo.toml) | Canonical Graph IR (`Node`, `Edge`, `GraphSnapshot`, `GraphDiff`), `ServiceDescriptor`/`ServiceRegistry`, `ServiceBoundary`, and `ExtractionCache` |
| `L1` | [`crates/lattice-extract`](crates/lattice-extract/Cargo.toml) | `ExtractorRegistry`, feature-gated `tree-sitter`, doc/config & `corpus-scip` (`ScipCorpusExtractor`) extractors, `SubprocessExtractor`, and parallel `rayon` + `ignore` extraction |
| `L1` | [`crates/lattice-graph`](crates/lattice-graph/Cargo.toml) | `GraphPipeline` presets, `RefResolver`, `ClusteringStrategy`, `AnalysisPass`, `SnapshotDiffStrategy`, and `QueryEngine` |
| `L1` | [`crates/lattice-report`](crates/lattice-report/Cargo.toml) | `ExporterRegistry` (`json`, `markdown`, `html`, `obsidian`, `graphml`, `cypher`, `mermaid`) and zero-CDN Shadow-DOM MFE `graph.html` |
| `L1` | [`crates/lattice-mcp`](crates/lattice-mcp/Cargo.toml) | Pure stdio JSON-RPC 2.0 `McpServer` router and `McpToolModule` trait |
| `L2` | [`crates/lattice-app`](crates/lattice-app/Cargo.toml) | Composition host (`LatticeApp`, `CachedGraphHost`, `federation`, `watch`, 6 `McpToolModule`s, and `verify_context`) |
| `L2` | [`crates/lattice-cli`](crates/lattice-cli/Cargo.toml) | Thin `lattice` CLI binary (`build`, `watch`, `federate`, `query`, `callers`, `callees`, `impact`, `path`, `explain`, `report`, `diff`, `services`, `mcp`, `verify-context`) |

## AI Agents

Start at [AGENTS.md](AGENTS.md), [`.context/index.md`](.context/index.md), and [`docs/designs/nano-service-architecture.md`](docs/designs/nano-service-architecture.md).
