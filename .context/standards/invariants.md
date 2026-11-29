# Architectural Invariants

| ID | Invariant | Rule |
| --- | --- | --- |
| **INV-01** | **Epistemic Edge Provenance** | Every edge in `GraphSnapshot` must declare `Confidence` (`EXTRACTED`, `INFERRED`, or `AMBIGUOUS`), a `confidence_score`, and exact `source_file` + `line`. Never emit unprovenanced edges. |
| **INV-02** | **Deterministic Builds** | Given identical files, `lattice build` must produce deterministic node IDs, sorted node/edge/community ordering, and stable SHA-256 content hashes independent of `rayon` thread scheduling. |
| **INV-03** | **Local-First, Zero-Vector Core** | Core AST extraction, graph construction, community detection, impact analysis, and MCP serving must work 100% locally with zero LLM calls, zero embeddings, and zero Python runtime dependencies. |
| **INV-04** | **Acyclic Crate DAG** | Crate dependencies flow strictly upward: `lattice-core` → `lattice-extract` / `lattice-graph` / `lattice-report` → `lattice-mcp` → `lattice-cli`. |
| **INV-05** | **Graphify-Compatible Node-Link Schema** | `graph.json` preserves `directed`, `multigraph`, `nodes`, and `links` keys for interoperability with Graphify tooling and NetworkX consumers. |
| **INV-06** | **Warnings-Free & Context-Verified** | Every change must pass `task check` (`cargo fmt --check`, `RUSTFLAGS="-D warnings" cargo test --workspace`, `lattice verify-context`, and `task dogfood`). |
