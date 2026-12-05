# Agent Matrix

| Role | Layer | Ownership | Primary Crates |
| --- | --- | --- | --- |
| **Core Contracts & Graph Algorithms SME** | `L0` / `L1` | Graph IR, `ServiceDescriptor`/`ServiceBoundary`, `GraphPipeline` presets, `RefResolver`, `ClusteringStrategy`, `AnalysisPass`, `SnapshotDiffStrategy`, `QueryEngine` | `crates/lattice-core`, `crates/lattice-graph` |
| **AST & Plugin Extractor SME** | `L1` | `ExtractorRegistry`, feature-gated `tree-sitter` extractors, Markdown/YAML/JSON extractors, `SubprocessExtractor`, SHA-256 + versioned `ExtractionCache` | `crates/lattice-extract` |
| **Exporters & Static MFE SME** | `L1` / `L3` | `ExporterRegistry` (`json`, `markdown`, `html`, `obsidian`, `graphml`, `cypher`, `mermaid`), Shadow-DOM `graph.html` shell (`LatticeBus`, `.fault-boundary`) | `crates/lattice-report` |
| **MCP Transport SME** | `L1` | Pure stdio JSON-RPC 2.0 `McpServer` router, `McpToolModule` trait, `ToolSpec`, `ServiceBoundary` dispatch | `crates/lattice-mcp` |
| **Host Composition & CLI SME** | `L2` | `LatticeApp`, `CachedGraphHost`, 5 `McpToolModule`s (15 tools), `verify_context`, thin `lattice` CLI shell, `Taskfile.yml` | `crates/lattice-app`, `crates/lattice-cli` |
