# Context index

| Topic | Reference | Purpose |
| --- | --- | --- |
| Architectural invariants (`INV-01..INV-08`) | [standards/invariants.md](standards/invariants.md) | Epistemic provenance, determinism, strict L1 sibling isolation, `ServiceBoundary` fault containment, and versioned cache keys |
| Coding standards | [standards/coding-standards.md](standards/coding-standards.md) | Rust workspace rules, tree-sitter extractor conventions, `.scratch/` hygiene |
| Nano-service & MFE architecture | [../docs/designs/nano-service-architecture.md](../docs/designs/nano-service-architecture.md) | 4-layer (`L0`–`L3`) design, "One Shortcut" guardrail, registries, presets, and Shadow-DOM MFE shell |
| Platform overview | [system/platform-overview.md](system/platform-overview.md) | Seven-crate architecture, feature-gated extraction (`corpus-*`), `GraphPipeline`, exporters, and 19-tool stdio/HTTP MCP surface |
| Verification commands | [system/verification.md](system/verification.md) | `task check`, feature-isolated tests, `build`, `watch`, `federate`, `search`, `scip`, `pr-impact`, `diff`, `services`, and `mcp` |
| Knowledge graph ontology | [graph/knowledge_graph.yaml](graph/knowledge_graph.yaml) | Crate topology, files, tests, and contracts |
| Contract registry | [contracts/registry.yaml](contracts/registry.yaml) | Graph IR schema, extractor pipeline, graph pipeline, exporter registry, MCP router, and app shell contracts |
| Roles & ownership | [orchestration/agent-matrix.md](orchestration/agent-matrix.md) | Specialist SME boundaries across `L0`–`L3` crates |
| Branch, CI/CD & microreleases | [orchestration/workflow.md](orchestration/workflow.md) | Two-trunk Modified Git Flow (`integration` → `main`), production hardening, microreleases, and binary publishing |
| Guarded Kanban lifecycle | [orchestration/kanban-lifecycle.md](orchestration/kanban-lifecycle.md) | State transitions, DoR, and DoD (`task check`) |
| Session handoff schema | [orchestration/handoff-template.md](orchestration/handoff-template.md) | Standardized board card format |
| Authoritative task board | [kanban/board.yaml](kanban/board.yaml) | Milestone status, verification evidence, and roadmap cards |
| Agent-enhanced graph ADR | [../docs/decisions/adr-agent-enhanced-graphs.md](../docs/decisions/adr-agent-enhanced-graphs.md) | `INFERRED`-only semantic overlay and blindspot dossier contract (`LAT-011`) |
