# Agent Matrix

| Role | Ownership | Primary Crates |
| --- | --- | --- |
| **Graph Core & Algorithms SME** | Graph IR, symbol resolution, Louvain clustering, Tarjan cycles, query engine | `crates/lattice-core`, `crates/lattice-graph` |
| **AST Extractor SME** | `tree-sitter` language extractors, Markdown/YAML/JSON extractors, SHA-256 cache | `crates/lattice-extract` |
| **CLI, Report & MCP SME** | `lattice` CLI, `GRAPH_REPORT.md`, `graph.html`, native stdio MCP server, `Taskfile.yml` | `crates/lattice-report`, `crates/lattice-mcp`, `crates/lattice-cli` |
