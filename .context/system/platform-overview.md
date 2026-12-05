# Platform Overview

`lattice` is a single-binary Rust codebase knowledge-graph engine designed for the Milestones Media Group polyglot monorepo and standalone repositories. It is organized as a 4-layer nano-service / microservice / microfrontend architecture across 7 workspace crates (see [Nano-Service Architecture](../../docs/designs/nano-service-architecture.md) and [Architectural Invariants](../standards/invariants.md)).

## Workspace Layers (`L0`–`L3`)

- **`L0` (`lattice-core`):** Pure Graph IR (`Node`, `Edge`, `GraphSnapshot`, `GraphDiff`, `ExtractionCache`), service contract traits (`FileExtractor`, `CorpusExtractor`, `GraphExporter`), `ServiceDescriptor` / `ServiceRegistry` (`GRAPH_SCHEMA_VERSION`), `validate_provenance` (`INV-01`), and `ServiceBoundary` (`INV-07`).
- **`L1` (Isolated Domain Nano-Services — depend ONLY on `lattice-core`; `INV-04`):**
  1. **`lattice-extract`:** `.gitignore`-aware parallel `rayon` + `ignore` walker, `ExtractorRegistry` with Cargo feature-gated native `tree-sitter` grammars (`lang-rust`, `lang-dart`, `lang-go`, `lang-python`, `lang-js-ts`, `lang-proto`) plus structural `docs-md`, `docs-yaml`, and `docs-json` extractors, `SubprocessExtractor` external plugin escape hatch, the default-on `corpus-scip` `ScipCorpusExtractor` (`extractor.corpus.scip`; pure-Rust `decode_scip_index` over `index.scip` / `.lattice/index.scip`, `meta.scip_symbol` enrichment, zero new deps), and `(content_hash, extractor_id, extractor_version)` cache key validation (`INV-08`).
  2. **`lattice-graph`:** Composable `GraphPipeline` (`PipelinePreset`: `default`, `fast`, `federated`, `scip`), `RefResolver` strategies (`ScipRefResolver`, `LangAwareResolver`, `FederatedRepoResolver`, `HeuristicResolver`), `ClusteringStrategy` implementations (`LouvainPhase1Strategy`, `MultiLevelLouvainStrategy`, `BoundaryClusteringStrategy`), `AnalysisPass` plugins (`GodNodesPass`, `SurprisingBridgesPass`, `ImportCyclesPass`, `BoundaryAuditPass`), `SnapshotDiffStrategy` (`DefaultDiffStrategy`), and `QueryEngine`.
  3. **`lattice-report`:** Zero-I/O `ExporterRegistry` supporting 7 formats (`json`, `markdown`, `html`, `obsidian`, `graphml`, `cypher`, `mermaid`), path-traversal-safe bundle writer, and zero-CDN Shadow-DOM MFE `graph.html`.
  4. **`lattice-mcp`:** Pure stdio JSON-RPC 2.0 `McpServer` router and `McpToolModule` trait executing every tool call inside `ServiceBoundary::run` with zero coupling to sibling L1 crates.
- **`L2` (Host Composition & Thin CLI Shell):**
  - **`lattice-app`:** `LatticeApp` unified host wiring all L1 nano-services into `ServiceRegistry`, `CachedGraphHost` (`canonical_path`, `modified`, `len` invalidation), `verify_context::run_verify_context`, `federation` (`discover_monorepo_subrepos`, `parse_repo_spec`, `run_federated_build`), pure-std debounced polling `watch` (`WatchConfig`, `scan_fingerprint`, `run_watch`), and 6 `McpToolModule`s exposing 16 typed MCP tools.
  - **`lattice-cli`:** Thin `clap` shell (`build`, `watch`, `federate`, `query`, `callers`, `callees`, `impact`, `path`, `explain`, `report`, `diff`, `services`, `mcp`, `verify-context`).
- **`L3` (Microfrontends):**
  - **Static Shadow-DOM MFE (`graph.html`):** Thin host shell + `LatticeBus` (`select-node`, `focus-community`, `show-impact`, `show-diff`) + 4 isolated Shadow-DOM panels (`<lattice-canvas>`, `<lattice-communities>`, `<lattice-impact>`, `<lattice-diff>`), each wrapped in a `.fault-boundary`.
  - **External `flutter_mfe` Integration:** Headless `lattice mcp` / `graph.json` data plane for external Flutter host applications.

## Continuous Integration

- [`ci.yml`](../../.github/workflows/ci.yml) (`Lattice CI`): `cargo fmt --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `lattice-extract` feature matrix (`lang-rust`, `docs-md`, `corpus-scip`), `INV-04` L1 isolation via `cargo tree`, and dogfood (`verify-context` + self-graph artifact).
- [`pr-policy.yml`](../../.github/workflows/pr-policy.yml) (`PR Branch Policy`): Modified Git Flow promotion-source validation.
