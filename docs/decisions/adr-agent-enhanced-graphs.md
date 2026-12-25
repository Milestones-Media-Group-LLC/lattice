# ADR: Agent-Enhanced, Not Driven Graphs (`INFERRED`-Only Semantic Overlays)

Status: Accepted (2026-12-25). Implemented in `LAT-011`.

## Context

Lattice extracts deterministic structural graphs using Tree-sitter ASTs, binary SCIP indexes, package manifests, Markdown/YAML/JSON docs, and BM25 search (`INV-01..INV-08`). Core builds run 100% locally with zero LLM calls, embeddings, or network access (`INV-03`).

Static extraction still has real blind spots: dynamic dispatch, reflection, dependency-injection wiring, cross-language RPC strings, and unlabeled Louvain communities that force coding agents to open dozens of files just to grasp a module's role.

## Decision

Adopt the **"Agent-Enhanced, Not Driven"** boundary across Lattice:

1. **Deterministic core remains sole `EXTRACTED` truth:** `lattice-core`, `lattice-extract`, `lattice-graph`, `lattice-report`, and `lattice-mcp` perform zero LLM calls and carry zero vendor SDKs.
2. **Canonical public overlay contract:** Optional enrichments arrive strictly as `SemanticOverlay` documents matching `mmg.graph.v1` from `protos-public` (`mmg-public-proto` pure-Rust types, zero build-time `protoc`).
3. **Blindspot dossier export (CLI-only):** `lattice assist dossier` deterministically exports a bounded, `BTree*`-sorted snapshot of `AMBIGUOUS` edges and the largest unlabeled Louvain communities (`INV-02`).
4. **Fail-closed `INFERRED`-only admission:** `lattice assist apply` validates overlays against the target `GraphSnapshot`:
   - Rejects unknown schema versions, control/BiDi Unicode overrides, oversized strings (`> 256` bytes), self-loops, dangling node IDs, and stale `file_content_hash` / `members_sha256` digests.
   - Never overwrites or downgrades an existing `EXTRACTED` edge.
   - Unconditionally stamps `Confidence::Inferred`, clamps finite `confidence_score` to `0.10..=0.75`, and sets `meta["provenance"] = "assisted_overlay"`.
   - Stores accepted `CommunityBrief` entries in `GraphSnapshot.extensions["community_briefs"]`, keyed deterministically and surfaced as read-only `[INFERRED]` context in `lattice_communities` and `lattice_explain`.

## Consequences

- Running `lattice build`, `search`, `impact`, or `mcp` with no overlay remains 100% deterministic and offline (`INV-03`).
- External agents or optional routing harnesses can invest bounded tokens once per changed content hash to annotate modules and dynamic links, and stale annotations drop automatically on source drift.
- MCP remains strictly read-only; dossier export and overlay application stay CLI-only.
