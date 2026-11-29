# Platform Overview

`lattice` is a single-binary Rust codebase knowledge-graph engine designed for the Milestones Media Group polyglot monorepo and standalone repositories.

## Pipeline

1. **Discovery & Parallel Extraction (`lattice-extract`):**
   - Walks the workspace honoring `.gitignore` via `ignore::WalkBuilder`, skipping build/cache trees (`target`, `node_modules`, `.dart_tool`, `.venv`, `.lattice`, etc.).
   - Hashes each file with SHA-256 and reuses cached `FileExtraction` entries when unchanged.
   - Parses changed files in parallel via `rayon` using 7 compiled native `tree-sitter` grammars (Rust, Dart, Go, Python, TypeScript/JS, Protobuf) plus structural Markdown, YAML, and JSON extractors.
2. **Resolution, Clustering & Analysis (`lattice-graph`):**
   - Resolves cross-file imports, call sites, inheritance, and documentation links with explicit `EXTRACTED` / `INFERRED` / `AMBIGUOUS` confidence tags.
   - Runs greedy modularity optimization (Louvain Phase 1) to group nodes into cohesive subsystem communities.
   - Computes god nodes, surprising cross-community bridges, Tarjan SCC import cycles, callers/callees, shortest paths, and reverse-BFS blast-radius impact reports.
3. **Artifacts & Agent Serving (`lattice-report`, `lattice-mcp`, `lattice-cli`):**
   - Emits `graph.json`, `GRAPH_REPORT.md`, and optional zero-CDN interactive `graph.html`.
   - Serves 11 typed tools over native stdio JSON-RPC 2.0 MCP (`lattice mcp`).
