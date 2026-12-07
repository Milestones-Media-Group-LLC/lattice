# Lattice Nano-Service, Microservice & Microfrontend Architecture

> **Status:** Active (`LAT-002`, `LAT-003`, `LAT-004`)
> **Schema Authority:** [`GRAPH_SCHEMA_VERSION`](../../crates/lattice-core/src/lib.rs) (`1.0`) · [`ServiceRegistry`](../../crates/lattice-core/src/service.rs) · [Invariants](../../.context/standards/invariants.md)

## 1. Architectural Thesis & "One Shortcut" Guardrail

`lattice` is structured as an in-process **nano-service / microservice / microfrontend (MFE)** architecture compiled into a single deterministic Rust binary (`INV-03`).

### The "One Shortcut" Guardrail

- **Default Hot Path — In-Process Trait & Cargo-Feature Isolation:** High-frequency AST extraction (`tree-sitter`), parallel directory walks (`rayon`), graph resolution/clustering (`petgraph`), and snapshot exporting execute **in-process** behind explicit trait boundaries (`FileExtractor`, `RefResolver`, `ClusteringStrategy`, `AnalysisPass`, `SnapshotDiffStrategy`, `GraphExporter`, `McpToolModule`) and Cargo feature flags (`lang-*`, `docs-*`, `corpus-*`). This avoids IPC serialization overhead inside tight AST/edge loops while preserving strict L1 crate isolation (`INV-04`).
- **Coarse Plugin Escape Hatch — `SubprocessExtractor`:** External or non-Rust/WASM-hosted language plugins cross an out-of-process stdio JSON-lines boundary via [`SubprocessExtractor`](../../crates/lattice-extract/src/extractors/subprocess.rs) at the per-file granularity (never per-AST-node). Outputs are normalized, checked by [`validate_provenance`](../../crates/lattice-core/src/service.rs) (`INV-01`), and isolated by [`ServiceBoundary`](../../crates/lattice-core/src/service.rs) (`INV-07`).

---

## 2. Four-Layer Architecture (`L0`–`L3`)

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ L3 — Microfrontends (MFE)                                                    │
│  • Tier 1: Zero-CDN Shadow-DOM `graph.html` shell (`LatticeBus` + 4 panels,  │
│            LOD community overview/drilldown + pan/zoom + viewport culling)   │
│  • Tier 2: External `flutter_mfe` host consuming `lattice mcp` / `graph.json`│
├──────────────────────────────────────────────────────────────────────────────┤
│ L2 — Orchestration Host & Thin CLI Shell                                     │
│  • `lattice-app`: `LatticeApp`, `CachedGraphHost`, 9 `McpToolModule`s (19)   │
│    plus `watch`/`watch_adaptive`, `federation`, `scip_runner`, `pr_impact`   │
│  • `lattice-cli`: thin `clap` shell delegating to `LatticeApp` / `McpHttp`   │
├──────────────────────────────────────────────────────────────────────────────┤
│ L1 — Isolated Domain Nano-Services (depend ONLY on L0 `lattice-core`; INV-04)│
│  • `lattice-extract`  • `lattice-graph`  • `lattice-report`  • `lattice-mcp` │
├──────────────────────────────────────────────────────────────────────────────┤
│ L0 — Pure Contracts, IR & Fault Containment                                  │
│  • `lattice-core`: Graph IR, `ServiceDescriptor`, `ServiceRegistry`,         │
│    `ServiceBoundary`, `ExtractionCache`, provenance & semver validators      │
└──────────────────────────────────────────────────────────────────────────────┘
```

### `L0`: `lattice-core` — Pure IR, Descriptors & Fault Boundaries

Files: [`crates/lattice-core/src/lib.rs`](../../crates/lattice-core/src/lib.rs), [`crates/lattice-core/src/service.rs`](../../crates/lattice-core/src/service.rs)

- **Zero heavy dependencies:** No `tree-sitter`, `petgraph`, `ignore`, `rayon`, or `clap`.
- **Canonical Graph IR:** `Node`, `NodeKind`, `Edge`, `EdgeKind`, `Confidence` (`EXTRACTED` > `INFERRED` > `AMBIGUOUS`), `PendingRef`, `FileExtraction`, `Community`, `GodNode`, `SurprisingBridge`, `GraphStats`, `GraphSnapshot`, `GraphDiff`, `VerifyContextReport`, and `ExtractionCache`.
- **Contract Descriptors (`INV-08`):** `ServiceKind`, `ServiceDescriptor` (`id`, `kind`, `version`, `contract_req`, `priority`, `capabilities`), `contract_version_satisfies` (`^M.m.p`, `>=M.m.p`, exact), and `ServiceRegistry` validated against `GRAPH_SCHEMA_VERSION`.
- **Fault Containment (`INV-07`):** `ServiceBoundary::run` wraps service calls in `catch_unwind(AssertUnwindSafe(...))` and converts both `Err(anyhow::Error)` and panics into typed `ServiceDiagnostic` entries (`DiagnosticSeverity::Warning | Error`).
- **Provenance Gate (`INV-01`):** `validate_provenance` rejects empty `source_file`, `line == 0`, or non-finite / out-of-range `confidence_score` values.

### `L1`: Isolated Domain Nano-Service Crates (`INV-04`)

Every L1 crate depends **only** on `lattice-core` within the workspace—never on sibling L1 crates.

#### 1. `lattice-extract` — Feature-Gated Parallel Extractors
Files: [`crates/lattice-extract/src/lib.rs`](../../crates/lattice-extract/src/lib.rs), [`crates/lattice-extract/src/extractors/mod.rs`](../../crates/lattice-extract/src/extractors/mod.rs)

- **Traits:** `FileExtractor` (`descriptor`, `matches`, `extract`) and `CorpusExtractor` (`descriptor`, `extract_corpus`).
- **Registry:** `ExtractorRegistry` sorts registered extractors deterministically by `(descriptor.priority, descriptor.id)` (`INV-02`) and enforces unique IDs and `GRAPH_SCHEMA_VERSION` contract compatibility (`INV-08`).
- **Cargo Feature Isolation:** `ExtractorRegistry::default_builtin()` composes only enabled features:
  - AST (`ast-core`): `lang-rust`, `lang-dart`, `lang-go`, `lang-python`, `lang-js-ts` (TS, TSX, JS), `lang-proto`, `lang-html` (HTML, SVG), `lang-css`
  - Docs/Config: `docs-md`, `docs-yaml`, `docs-json`
  - Corpus (all default-on, zero new external crates): `corpus-scip`, `corpus-manifests`, `corpus-git`
- **SCIP Ingestion — [`ScipCorpusExtractor`](../../crates/lattice-extract/src/extractors/scip.rs)** (`extractor.corpus.scip`, `0.1.0`, priority `50`): a pure-Rust protobuf decoder (`decode_scip_index`) reads `index.scip` or `.lattice/index.scip`, enriches matching AST nodes with `meta.scip_symbol` (same-id meta merge in `merge_extraction`), and emits `Implements` / `References` edges plus `Imports` / `Calls` / `References` `PendingRef`s that `ScipRefResolver` resolves at `EXTRACTED` `1.0` (`INV-01`).
- **Manifest Ingestion — [`ManifestCorpusExtractor`](../../crates/lattice-extract/src/extractors/manifest.rs)** (`extractor.corpus.manifests`, `0.1.0`, priority `40`): pure-Rust parsers for `Cargo.toml`, `pubspec.yaml`, `go.mod`, and `.proto` files emit package `Node`s tagged with `meta.package_ecosystem`, `meta.package_name_norm`, and `meta.package_root` plus `PendingRef` dependency links across repos.
- **Git History Ingestion — [`GitHistoryCorpusExtractor`](../../crates/lattice-extract/src/extractors/git.rs)** (`extractor.corpus.git`, `0.1.0`, priority `60`): invokes `git log --relative --no-renames --name-only` cleanly (returning empty on non-git/unborn trees), enriches file nodes with `meta.git_commits` and `meta.git_last_commit_ts`, and emits Jaccard-weighted co-change edges (`Confidence::Inferred`).
- **External Plugin Escape Hatch:** [`SubprocessExtractor`](../../crates/lattice-extract/src/extractors/subprocess.rs) spawns an external command per matched file, sends `{rel_path, content_hash, source}` JSON on stdin, parses `FileExtraction` on stdout, and normalizes/validates provenance.
- **Cache & Isolation (`INV-07`, `INV-08`):** `extract_corpus_with` traverses files via `ignore::WalkBuilder`, hashes bytes with SHA-256, reuses `ExtractionCache` entries only when `(content_hash, extractor_id, extractor_version)` all match, and runs every file/corpus extraction inside `ServiceBoundary::run`.

#### 2. `lattice-graph` — Composable Graph Pipeline & Query Engine
Files: [`crates/lattice-graph/src/lib.rs`](../../crates/lattice-graph/src/lib.rs), [`pipeline.rs`](../../crates/lattice-graph/src/pipeline.rs), [`resolvers.rs`](../../crates/lattice-graph/src/resolvers.rs), [`manifest_resolver.rs`](../../crates/lattice-graph/src/manifest_resolver.rs), [`clustering.rs`](../../crates/lattice-graph/src/clustering.rs), [`passes.rs`](../../crates/lattice-graph/src/passes.rs), [`semantic.rs`](../../crates/lattice-graph/src/semantic.rs), [`diff.rs`](../../crates/lattice-graph/src/diff.rs), [`index.rs`](../../crates/lattice-graph/src/index.rs), [`query.rs`](../../crates/lattice-graph/src/query.rs)

- **`RefResolver` Strategies:**
  - `ScipRefResolver` (`graph.resolver.scip`, priority `10`): exact `Node.meta["scip_symbol"]` links (`EXTRACTED`).
  - `LangAwareResolver` (`graph.resolver.lang_aware`, priority `20`): language-specific import path resolution for Dart, Rust, JS/TS, Python, Go, Proto, HTML, and CSS.
  - `ManifestRefResolver` (`graph.resolver.manifest`, priority `25`): package/manifest-aware resolution linking `Cargo.toml`, Dart `package:<pkg>/...`, Go modules, and `.proto` imports across federated subrepos.
  - `FederatedRepoResolver` (`graph.resolver.federated`, priority `30`): cross-package/repo prefix resolution for monorepo layouts.
  - `HeuristicResolver` (`graph.resolver.heuristic`, priority `40`): canonical symbol/path fallback (`INFERRED` / `AMBIGUOUS`).
- **`ClusteringStrategy` Implementations:**
  - `LouvainPhase1Strategy` (`graph.cluster.louvain_phase1`): deterministic greedy modularity pass.
  - `MultiLevelLouvainStrategy` (`graph.cluster.louvain_multilevel`): iterative coarsening rounds while modularity improves.
  - `BoundaryClusteringStrategy` (`graph.cluster.boundary`): fast directory/crate boundary partitioning.
- **`AnalysisPass` Plugins & Semantic Search:**
  - `GodNodesPass` (`graph.analysis.god_nodes`): top-degree non-configuration nodes.
  - `SurprisingBridgesPass` (`graph.analysis.surprising_bridges`): non-containment cross-community edges.
  - `ImportCyclesPass` (`graph.analysis.import_cycles`): Tarjan SCC cycle detection on `EdgeKind::Imports`.
  - `BoundaryAuditPass` (`graph.analysis.boundary_audit`): cross-boundary edge audit stored in `GraphSnapshot.extensions["boundary_audit"]`.
  - `ChurnHotspotsPass` (`graph.analysis.churn_hotspots`): ranks files by `(commits * ln(2 + degree))` in `GraphSnapshot.extensions["churn_hotspots"]`.
  - `Bm25Index<K>` & `SemanticIndex` (`semantic.rs`): deterministic pure-Rust BM25 (`k1=1.2, b=0.75`) with camelCase/snake_case tokenization and optional filter/score transforms (including structural centrality boost for graph search).
- **`SnapshotDiffStrategy`:** `DefaultDiffStrategy` (`graph.diff.default`) produces deterministic `GraphDiff` values (`added_nodes`, `removed_nodes`, `added_edges`, `removed_edges`, `added_cycles`, `resolved_cycles`).
- **`GraphPipeline` & `PipelinePreset`:** Built via `GraphPipelineBuilder` or `GraphPipeline::preset(...)` supporting `default`, `fast`, `federated`, and `scip`. Resolvers and passes execute under `ServiceBoundary::run`, forwarding upstream and pipeline `ServiceDiagnostic` records into `GraphSnapshot.diagnostics`.

#### 3. `lattice-report` — Zero-I/O Exporter Registry & Multi-Format Bundles
Files: [`crates/lattice-report/src/lib.rs`](../../crates/lattice-report/src/lib.rs), [`registry.rs`](../../crates/lattice-report/src/registry.rs), [`exporters/mod.rs`](../../crates/lattice-report/src/exporters/mod.rs)

- **Trait & Bundle Model:** `GraphExporter` (`descriptor`, `format_id`, `export`) returns `ExportBundle::Single { filename, bytes }` or `ExportBundle::Multi(BTreeMap<PathBuf, Vec<u8>>)`.
- **Built-In Exporters (`ExporterRegistry::default_builtin()`):**
  - `json` (`JsonExporter` → `graph.json`, Graphify/NetworkX compatible per `INV-05`)
  - `markdown` (`MarkdownExporter` → `GRAPH_REPORT.md`)
  - `html` (`HtmlExporter` → zero-CDN Shadow-DOM MFE `graph.html`)
  - `obsidian` (`ObsidianExporter` → `obsidian/INDEX.md` + `obsidian/communities/C<id>.md` multi-file vault)
  - `graphml` (`GraphMlExporter` → `graph.graphml` with XML-escaped labels and `INV-01` edge provenance attributes)
  - `cypher` (`CypherExporter` → `graph.cypher` Neo4j `MERGE` statements with `INV-01` edge provenance)
  - `mermaid` (`MermaidExporter` → `graph.mmd` `flowchart LR` community diagram capped at 80 edges)
- **Containment & Safe Disk Writes:** `ExporterRegistry::export` wraps each exporter in `ServiceBoundary::run`, and `ExporterRegistry::write_bundle` rejects absolute or `..` traversal paths before writing in deterministic `BTreeMap` order.

#### 4. `lattice-mcp` — Pure Transport & Composable Tool Router
Files: [`crates/lattice-mcp/src/lib.rs`](../../crates/lattice-mcp/src/lib.rs), [`crates/lattice-mcp/src/http.rs`](../../crates/lattice-mcp/src/http.rs)

- **Pure Transport Isolation:** Depends only on `lattice-core`, `anyhow`, and `serde_json`. Has zero knowledge of `lattice-extract`, `lattice-graph`, or `lattice-report`.
- **Traits & Router:** `McpToolModule` (`descriptor`, `tools`, `call`) declares `ToolSpec` definitions; `McpServer` validates contract versions, prevents module ID and tool-name collisions, exposes deterministic sorted `tools/list` (`INV-02`), wraps every `tools/call` invocation in `ServiceBoundary::run` (`INV-07`), and serves JSON-RPC 2.0 (`2025-06-18` / `2025-03-26` / `2024-11-05`) over both `serve_stdio` and `McpHttpServer` (pure `std::net` HTTP/1.1 `/mcp`, `/rpc`, `/health`, `/sse` with optional Bearer token and CORS).

---

### `L2`: `lattice-app` & `lattice-cli` — Composition Host & Thin CLI

Files: [`crates/lattice-app/src/lib.rs`](../../crates/lattice-app/src/lib.rs), [`mcp_modules.rs`](../../crates/lattice-app/src/mcp_modules.rs), [`verify_context.rs`](../../crates/lattice-app/src/verify_context.rs), [`watch_adaptive.rs`](../../crates/lattice-app/src/watch_adaptive.rs), [`scip_runner.rs`](../../crates/lattice-app/src/scip_runner.rs), [`pr_impact.rs`](../../crates/lattice-app/src/pr_impact.rs), [`crates/lattice-cli/src/main.rs`](../../crates/lattice-cli/src/main.rs)

- **`LatticeApp`:** Wires `ExtractorRegistry`, `GraphPipeline`, `DefaultDiffStrategy`, `ExporterRegistry`, `McpServer` (`stdio` + `http` descriptors), and 9 `McpToolModule` plugins into a unified [`ServiceRegistry`](../../crates/lattice-core/src/service.rs) validated against `GRAPH_SCHEMA_VERSION`.
- **`CachedGraphHost`:** Thread-safe in-memory `Arc<QueryEngine>` cache keyed by `(canonical_path, modified_time, byte_length)`. Automatically reloads `graph.json` when modified on disk and invalidates explicitly after `LatticeApp::build`.
- **9 Composed `McpToolModule`s (19 Total Tools):**
  1. `BuildToolsModule` (`mcp.tools.build`): `lattice_build`
  2. `QueryToolsModule` (`mcp.tools.query`): `lattice_status`, `lattice_query`, `lattice_explain`, `lattice_callers`, `lattice_callees`, `lattice_impact`, `lattice_path`, `lattice_communities`, `lattice_god_nodes`, `lattice_cycles`
  3. `ReportToolsModule` (`mcp.tools.report`): `lattice_export`
  4. `DiffToolsModule` (`mcp.tools.diff`): `lattice_diff`
  5. `VerifyToolsModule` (`mcp.tools.verify`): `lattice_verify_context`, `lattice_services`
  6. `FederationToolsModule` (`mcp.tools.federation`): `lattice_federate`
  7. `SemanticToolsModule` (`mcp.tools.semantic`): `lattice_search`
  8. `PrImpactToolsModule` (`mcp.tools.pr_impact`): `lattice_pr_impact`
  9. `ScipToolsModule` (`mcp.tools.scip`): `lattice_scip`
- **Watch Modes — [`watch.rs`](../../crates/lattice-app/src/watch.rs) & [`watch_adaptive.rs`](../../crates/lattice-app/src/watch_adaptive.rs):** Pure-std debounced polling (`WatchConfig`) plus `AdaptiveDirTreeBackend` + exponential backoff (`AdaptiveWatchConfig`, skipping unchanged directory walks via parent dir nanosecond mtime caching), exposed as `LatticeApp::watch` / `LatticeApp::watch_adaptive`.
- **SCIP Indexer Orchestrator — [`scip_runner.rs`](../../crates/lattice-app/src/scip_runner.rs):** Discovers `Cargo.toml`, `pubspec.yaml`, `go.mod`, `tsconfig.json`/`package.json`, and Python markers up to depth 2, checks `PATH` binaries (`rust-analyzer`, `scip-dart`, `scip-go`, `scip-typescript`, `scip-python`), optionally executes indexers, and merges `.scip` outputs into `<out_dir>/index.scip` (`LatticeApp::scip_run`, CLI `lattice scip`, MCP `lattice_scip`).
- **PR Blast-Radius Reporter — [`pr_impact.rs`](../../crates/lattice-app/src/pr_impact.rs):** Computes diff + reverse-BFS blast radius, cross-boundary delta, new import cycles, touched vs impacted repos, `Low`/`Medium`/`High` risk classification, and GitHub-flavored Markdown PR review tables (`LatticeApp::pr_impact`, CLI `lattice pr-impact`, MCP `lattice_pr_impact`).
- **Monorepo Federation — [`federation.rs`](../../crates/lattice-app/src/federation.rs):** `discover_monorepo_subrepos` (`.gitrepo` markers) or `parse_repo_spec` (`name=path`) feed `run_federated_build`, which prefixes node IDs, `package_root`, and `manifest_path` per repo, stamps `meta.repo`, shares `out_dir/cache.json`, and runs `ManifestRefResolver` + `FederatedRepoResolver`.
- **`lattice-cli`:** Thin `clap` command dispatcher (`build`, `watch`, `federate`, `search`, `scip`, `pr-impact`, `query`, `callers`, `callees`, `impact`, `path`, `explain`, `report`, `diff`, `services`, `mcp`, `verify-context`) delegating all domain work to `LatticeApp` / `McpHttpServer`.

---

### `L3`: Microfrontend (MFE) UI Layer

#### Tier 1 — Zero-CDN Static Shadow-DOM Shell (`graph.html`)
Implemented in [`crates/lattice-report/src/exporters/html.rs`](../../crates/lattice-report/src/exporters/html.rs):

- **Thin Host Shell:** Top header + tab bar (`Canvas`, `Communities`, `Impact`, `Diff & Diagnostics`) + stats badge + `<main class="shell-stage">` hosting four Web Components. Embedded snapshot JSON includes `community_graph` (all nodes aggregated by community), `repos`, `extensions`, and sanitized degree-bounded `nodes`/`links` (`</` → `<\/`).
- **Shared Event Bus (`LatticeBus extends EventTarget`):** Panels communicate exclusively via typed `CustomEvent` messages on `window.LatticeBus`:
  - `select-node`
  - `focus-community`
  - `show-impact`
  - `show-diff`
- **4 Isolated Shadow-DOM Panels (`attachShadow({ mode: 'open' })`):**
  - `<lattice-canvas>`: LOD community super-node overview + click-to-drill-down (auto-enabled on large/federated graphs), wheel zoom + drag pan, viewport frustum & label culling, search input, and repo selector dropdown.
  - `<lattice-communities>`: community cards, cohesion badges, language breakdown, and focus actions.
  - `<lattice-impact>`: symbol impact selector and depth/blast-radius view.
  - `<lattice-diff>`: structural diff (`added_nodes`, `removed_nodes`, `added_edges`, `removed_edges`, cycles) and `ServiceDiagnostic` table.
- **Per-Panel `.fault-boundary`:** Each panel's `connectedCallback()` wraps `init()` in `try/catch` and renders an isolated `.fault-boundary` diagnostic card on failure without crashing sibling panels or the host shell.

#### Tier 2 — External `flutter_mfe` Integration Path
For rich desktop/web dashboards outside the zero-dependency static HTML artifact, an external `flutter_mfe` feature microfrontend can treat `lattice` as a local headless data-plane service:
- Spawn `lattice mcp --root <repo>` over stdio JSON-RPC 2.0 or `lattice mcp --http 127.0.0.1:8787` over HTTP/SSE (or load `graph.json` / `lattice pr-impact` output) behind an external contract adapter.
- Route graph inspection, semantic search, community navigation, impact radius, and diff telemetry over the host application's contract bus without introducing Flutter, Dart UI, or network CDN dependencies into the `lattice` Rust binary (`INV-03`).

---

## 3. Related Context Documents

- [Context Index](../../.context/index.md)
- [Architectural Invariants (`INV-01..INV-08`)](../../.context/standards/invariants.md)
- [Platform Overview](../../.context/system/platform-overview.md)
- [Verification Commands](../../.context/system/verification.md)
- [Knowledge Graph Ontology](../../.context/graph/knowledge_graph.yaml)
- [Contract Registry](../../.context/contracts/registry.yaml)
