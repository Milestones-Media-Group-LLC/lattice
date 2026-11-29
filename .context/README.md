# Shared agent context

`.context` is the canonical home for `lattice` repository guidance, architecture navigation, contracts, architectural invariants, task state, and session handoff evidence. It follows the indexed context, knowledge graph, contract registry, and guarded Kanban lifecycle model shared across Milestones Media Group repositories (`SHAmen`, `dart_build_engine`, `flutter_mfe`, `rivet`, `monorepo`).

Read [the index](index.md) and [the board](kanban/board.yaml) before substantial work. Root agent files ([AGENTS.md](../AGENTS.md), [CLAUDE.md](../CLAUDE.md), [GEMINI.md](../GEMINI.md)) are thin discovery entrypoints; maintain shared instructions here.

The board is authoritative for task state and session continuity. Update `.context/` alongside changes to crate boundaries, graph IR schemas, extractors, MCP tools, or verification commands, and run `task verify:context`.
