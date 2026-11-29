# Lattice

**Deterministic Rust codebase knowledge graph for humans and autonomous agents.**

Inspired by [Graphify](https://github.com/Graphify-Labs/graphify) and engineered from scratch as a single-binary Rust workspace for the Milestones Media Group ecosystem:

- **7 native `tree-sitter` AST grammars compiled in:** Rust, Dart, Go, Python, TypeScript/JavaScript, and Protobuf — plus structural Markdown, YAML, and JSON extractors.
- **Parallel & incremental:** `.gitignore`-aware traversal (`ignore` + `rayon`) with SHA-256 content-hash caching (`cache.json`).
- **Epistemic provenance on every edge:** Every link is explicitly tagged `EXTRACTED`, `INFERRED`, or `AMBIGUOUS` with `source_file:line` and confidence score.
- **Graph intelligence (`petgraph`):** Louvain modularity community clustering, cohesion scores, god-node ranking, cross-community bridges, Tarjan SCC import-cycle detection, callers/callees, shortest paths, and reverse-BFS blast-radius impact analysis.
- **Graphify-compatible outputs:** `graph.json` (NetworkX node-link compatible), `GRAPH_REPORT.md`, and a zero-CDN interactive `graph.html` explorer.
- **Native stdio MCP server (`lattice mcp`):** JSON-RPC 2.0 (`2025-06-18` / `2025-03-26` / `2024-11-05`) with 11 typed tools and zero Python runtime dependencies.

## Quick Start

```bash
# Build, test, validate .context/, and dogfood-graph Lattice itself
task check

# Build a knowledge graph for any repository
./bin/lattice build /path/to/repo --html

# Query symbols, callers, impact radius, and shortest paths
./bin/lattice query Engine --graph /path/to/repo/.lattice/graph.json
./bin/lattice callers build_snapshot --graph /path/to/repo/.lattice/graph.json
./bin/lattice impact build_snapshot --depth 3 --graph /path/to/repo/.lattice/graph.json
./bin/lattice path run build_snapshot --graph /path/to/repo/.lattice/graph.json

# Run the native stdio MCP server
./bin/lattice mcp --root /path/to/repo
```

## Workspace Layout

| Crate | Purpose |
| --- | --- |
| [`crates/lattice-core`](crates/lattice-core/Cargo.toml) | Canonical Graph IR (`Node`, `Edge`, `Confidence`, `GraphSnapshot`) and SHA-256 `ExtractionCache` |
| [`crates/lattice-extract`](crates/lattice-extract/Cargo.toml) | Parallel `rayon` + `ignore` walker, 7 native `tree-sitter` AST extractors, and Markdown/YAML/JSON extractors |
| [`crates/lattice-graph`](crates/lattice-graph/Cargo.toml) | `petgraph` builder, cross-file symbol resolver, Louvain community detection, god nodes, cycles & `QueryEngine` |
| [`crates/lattice-report`](crates/lattice-report/Cargo.toml) | `GRAPH_REPORT.md` generator and self-contained interactive `graph.html` canvas viewer |
| [`crates/lattice-mcp`](crates/lattice-mcp/Cargo.toml) | Native stdio JSON-RPC 2.0 MCP server (11 tools) |
| [`crates/lattice-cli`](crates/lattice-cli/Cargo.toml) | Single `lattice` CLI binary (`build`, `query`, `callers`, `callees`, `impact`, `path`, `explain`, `report`, `mcp`, `verify-context`) |

## AI Agents

Start at [AGENTS.md](AGENTS.md) and [`.context/index.md`](.context/index.md).
