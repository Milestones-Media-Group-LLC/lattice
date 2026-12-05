# Architectural Invariants

| ID | Invariant | Rule |
| --- | --- | --- |
| **INV-01** | **Epistemic Edge Provenance** | Every edge in `GraphSnapshot` must declare `Confidence` (`EXTRACTED`, `INFERRED`, or `AMBIGUOUS`), a finite `0.0..=1.0` `confidence_score`, and exact `source_file` + `line >= 1`. Never emit unprovenanced edges; validate via `validate_provenance`. |
| **INV-02** | **Deterministic Builds** | Given identical files, `lattice build` must produce deterministic node IDs, canonical `BTreeMap`/`BTreeSet` sorted node/edge/community/diagnostic ordering, and stable SHA-256 content hashes independent of `rayon` thread scheduling. |
| **INV-03** | **Local-First, Zero-Vector Core** | Core AST extraction, graph construction, community detection, impact analysis, report generation, and MCP serving must work 100% locally with zero LLM calls, zero embeddings, zero CDN assets, and zero Python runtime dependencies. |
| **INV-04** | **Strict L1 Sibling Isolation & Acyclic DAG** | Crate dependencies flow strictly upward across 3 Rust layers: `lattice-core` (L0) → `{lattice-extract, lattice-graph, lattice-report, lattice-mcp}` (L1 crates must depend ONLY on `lattice-core`, never on sibling L1 crates) → `lattice-app` (L2 host) → `lattice-cli` (L2 thin CLI shell). |
| **INV-05** | **Graphify-Compatible Node-Link Schema** | `graph.json` preserves `directed`, `multigraph`, `nodes`, and `links` keys for interoperability with Graphify tooling and NetworkX consumers. |
| **INV-06** | **Warnings-Free & Context-Verified** | Every change must pass `task check` (`cargo fmt --check`, `RUSTFLAGS="-D warnings" cargo test --workspace`, `lattice verify-context`, and `task dogfood`). |
| **INV-07** | **Fault Containment Boundaries** | Extractor, pipeline pass, exporter, and MCP tool module invocations run inside `ServiceBoundary` (`catch_unwind` + typed `ServiceDiagnostic`), preventing grammar/plugin panics from crashing builds or stdio loops and prohibiting silent error drops. |
| **INV-08** | **Versioned Contract Descriptors & Cache Keys** | Every service declares a `ServiceDescriptor` validated against `GRAPH_SCHEMA_VERSION`, and `ExtractionCache` hits require `(content_hash, extractor_id, extractor_version)` parity. |
