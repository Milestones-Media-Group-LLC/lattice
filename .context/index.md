# Context index

| Topic | Reference | Purpose |
| --- | --- | --- |
| Architectural invariants (`INV-01..INV-06`) | [standards/invariants.md](standards/invariants.md) | Epistemic provenance, determinism, crate boundaries, and zero-Python single-binary rules |
| Coding standards | [standards/coding-standards.md](standards/coding-standards.md) | Rust workspace rules, tree-sitter extractor conventions, `.scratch/` hygiene |
| Platform overview | [system/platform-overview.md](system/platform-overview.md) | Six-crate architecture, extraction pipeline, Louvain clustering, and MCP surface |
| Verification commands | [system/verification.md](system/verification.md) | `task check`, `task test`, `task dogfood`, and CLI/MCP smoke checks |
| Knowledge graph ontology | [graph/knowledge_graph.yaml](graph/knowledge_graph.yaml) | Crate topology, files, tests, and contracts |
| Contract registry | [contracts/registry.yaml](contracts/registry.yaml) | Graph IR schema, extractor contract, clustering/query API, and MCP stdio contract |
| Roles & ownership | [orchestration/agent-matrix.md](orchestration/agent-matrix.md) | Specialist SME boundaries across crates |
| Guarded Kanban lifecycle | [orchestration/kanban-lifecycle.md](orchestration/kanban-lifecycle.md) | State transitions, DoR, and DoD (`task check`) |
| Session handoff schema | [orchestration/handoff-template.md](orchestration/handoff-template.md) | Standardized board card format |
| Authoritative task board | [kanban/board.yaml](kanban/board.yaml) | Milestone 1 status, verification evidence, and roadmap cards |
