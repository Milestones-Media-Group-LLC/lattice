<p align="center">
  <img src="docs/assets/lattice-banner.svg" alt="Lattice — Deterministic polyglot knowledge graphs and MCP context engine" width="100%">
</p>

<h3 align="center">See the shape of your entire codebase in seconds.</h3>

<p align="center">
  Fast, deterministic knowledge graphs, semantic code search, blast-radius analysis, and a 19-tool MCP server — compiled into a single zero-Python Rust binary.
</p>

<p align="center">
  <a href="https://github.com/Milestones-Media-Group-LLC/lattice"><img src="https://img.shields.io/badge/Rust-Single_Binary-38bdf8?style=flat-square" alt="Single Rust Binary"></a>
  <a href="docs/getting-started.md"><img src="https://img.shields.io/badge/Runtime-Zero_Python-34d399?style=flat-square" alt="Zero Python"></a>
  <a href="docs/mcp-and-agents.md"><img src="https://img.shields.io/badge/MCP-19_Tools_(stdio_%2B_HTTP%2FSSE)-a78bfa?style=flat-square" alt="19 MCP Tools"></a>
  <a href="docs/monorepos-and-ci.md"><img src="https://img.shields.io/badge/Scale-13_Repos_%2F_31k%2B_Nodes-fbbf24?style=flat-square" alt="Monorepo Scale"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-94a3b8?style=flat-square" alt="Apache 2.0 License"></a>
</p>

<p align="center">
  <a href="docs/getting-started.md">Getting Started</a> &middot;
  <a href="docs/cli-reference.md">CLI Reference</a> &middot;
  <a href="docs/mcp-and-agents.md">MCP &amp; AI Agents</a> &middot;
  <a href="docs/monorepos-and-ci.md">Monorepos &amp; CI</a> &middot;
  <a href="docs/extending-lattice.md">Extending</a> &middot;
  <a href="docs/designs/nano-service-architecture.md">Architecture</a> &middot;
  <a href="docs/branding.md">Brand</a>
</p>

---

## Why Lattice?

Modern repositories mix multiple languages, package manifests, generated protobufs, docs, and microservice boundaries. Standard `grep` shows isolated text matches, while heavyweight cloud indexers require databases, background daemons, and custom language servers just to answer basic engineering questions:

- **What breaks if I change this function or proto contract?** (`lattice impact`, `lattice pr-impact`)
- **Which services or packages depend on each other across our monorepo?** (`lattice federate`)
- **Where are the architectural modules, import cycles, and high-churn hotspots?** (`lattice build --html`, `ChurnHotspotsPass`)
- **How can my coding agent explore the real dependency graph without burning tokens reading 50 files?** (`lattice mcp`)

**Lattice** answers all of those locally in one deterministic binary. Every edge carries explicit epistemic provenance — `EXTRACTED`, `INFERRED`, or `AMBIGUOUS` with `source_file:line` and a confidence score — so humans and agents always know what came from AST/compiler evidence versus heuristic resolution.

---

## How It Works

<p align="center">
  <img src="docs/assets/lattice-pipeline.svg" alt="Lattice 3-stage pipeline: polyglot inputs -> deterministic graph engine -> CLI, MCP, interactive HTML, and exports" width="100%">
</p>

1. **Extract in parallel:** Walks `.gitignore`-clean trees with `rayon`, parsing 7 `tree-sitter` grammars, Markdown/YAML/JSON docs, package manifests (`Cargo.toml`, `pubspec.yaml`, `go.mod`, `.proto`), git churn/co-change history, and binary SCIP (`index.scip`) under strict fault containment.
2. **Resolve & cluster:** Chains pluggable resolvers (`ScipRefResolver` → `LangAwareResolver` → `ManifestRefResolver` → `FederatedRepoResolver` → `HeuristicResolver`), detects Louvain modularity communities, finds god nodes/bridges/cycles/hotspots, and indexes symbols with deterministic BM25 + structural centrality.
3. **Explore & automate:** Outputs Graphify-compatible `graph.json`, interactive zero-CDN `graph.html`, Markdown reports, Obsidian/GraphML/Neo4j Cypher/Mermaid exports, PR blast-radius Markdown comments, and a 19-tool JSON-RPC 2.0 MCP server.

---

## 60-Second Quick Start

```bash
# 1. Install a prebuilt 5-platform binary (Linux/macOS; Windows zip on Releases)
curl -fsSL https://raw.githubusercontent.com/Milestones-Media-Group-LLC/lattice/main/scripts/install.sh | bash
# Or build from source: cargo install --git https://github.com/Milestones-Media-Group-LLC/lattice.git lattice-cli

# 2. Index any repository and open the interactive zero-CDN explorer
lattice build /path/to/your/repo --html

# 3. Search symbols semantically and compute blast radius before refactoring
lattice search "scip" --limit 5 --graph /path/to/your/repo/.lattice/graph.json
lattice impact decode_scip_index --depth 2 --graph /path/to/your/repo/.lattice/graph.json

# 4. Keep the graph updated live as you code
lattice watch /path/to/your/repo --adaptive
```

*(Prefer building locally from a checkout? Clone the repo, run `cargo build --release --locked --bin lattice`, and invoke `./target/release/lattice`; pass `--prerelease` to [`scripts/install.sh`](scripts/install.sh) to install the latest RC microrelease or grab archives directly from [GitHub Releases](https://github.com/Milestones-Media-Group-LLC/lattice/releases).)*

Sample output on Lattice itself:

```text
$ lattice search "scip" --limit 5 --graph .lattice/graph.json
Semantic matches (5):
  [5.63] File scip.rs (crates/lattice-extract/src/extractors/scip.rs:1) deg=67 matched=[scip]
  [5.23] File scip_runner.rs (crates/lattice-app/src/scip_runner.rs:1) deg=31 matched=[scip]
  [5.03] Function decode_scip_index (crates/lattice-extract/src/extractors/scip.rs:212) deg=18 matched=[scip]

$ lattice impact decode_scip_index --depth 2 --graph .lattice/graph.json
Impact for decode_scip_index (crates/lattice-extract/src/extractors/scip.rs:212, max depth 2):
  Direct dependents:     10
  Transitive dependents: 13
```

See the full walkthrough (including optional compiler-grade SCIP indexing) in [Getting Started](docs/getting-started.md).

---

## Interactive Zero-CDN Explorer (`graph.html`)

Every `--html` build emits a standalone, offline-ready `graph.html` with zero external CDN requests — organized as four isolated Shadow-DOM panels (`<lattice-canvas>`, `<lattice-communities>`, `<lattice-impact>`, `<lattice-diff>`) backed by per-panel `.fault-boundary` containment:

<p align="center">
  <img src="docs/assets/lattice-explorer-preview.svg" alt="Lattice Interactive Explorer showing Community LOD Overview, Zoom/Search/Repo Filter toolbar, and Node HUD" width="100%">
</p>

- **Community LOD Overview & Drill-Down:** Large and federated monorepo graphs open automatically in community overview mode, letting you click any community super-node to drill into its modules without overwhelming the browser.
- **Pan, Zoom & Frustum Culling:** Smooth wheel zoom, drag pan, instant label/file search, and a per-repository dropdown selector for federated graphs.
- **Architectural Tabs:** Switch seamlessly between Canvas, Communities, Blast-Radius Impact, and Structural Diff & Service Diagnostics.

---

## Capabilities at a Glance

| Capability | What Ships Out of the Box | Learn More |
| --- | --- | --- |
| **Polyglot AST & Docs** | Native `tree-sitter` for **Rust, Dart, Go, Python, TypeScript/TSX/JS, Protobuf** + Markdown, YAML, JSON (Cargo feature-gated) | [Architecture](docs/designs/nano-service-architecture.md) |
| **Manifest & Git Intelligence** | Zero-dep parsers for `Cargo.toml`, `pubspec.yaml`, `go.mod`, `.proto` + `git log` commit churn & Jaccard co-change coupling | [Monorepos & CI](docs/monorepos-and-ci.md) |
| **Compiler-Grade SCIP** | Pure-Rust protobuf `ScipCorpusExtractor` (`index.scip`) + `lattice scip` multi-language indexer runner & merger | [Getting Started](docs/getting-started.md) |
| **Epistemic Provenance** | Every edge stamped `EXTRACTED`, `INFERRED`, or `AMBIGUOUS` with `source_file:line` and `0.0..=1.0` confidence | [Invariants](.context/standards/invariants.md) |
| **Graph Search & Analysis** | Deterministic BM25 semantic search, reverse-BFS impact, shortest paths, Louvain clustering, Tarjan import cycles, churn hotspots | [CLI Reference](docs/cli-reference.md) |
| **PR Blast-Radius & Diffs** | `lattice diff` + `lattice pr-impact --markdown` scoring `LOW`/`MEDIUM`/`HIGH` risk, new cycles, and cross-repo blast radius | [Monorepos & CI](docs/monorepos-and-ci.md) |
| **Watch & Federation** | Adaptive directory-mtime caching watcher (`--adaptive`) + multi-repo `lattice federate` (`.gitrepo` auto-discovery) | [Monorepos & CI](docs/monorepos-and-ci.md) |
| **AI Agent MCP Server** | **19 typed tools** across 9 modules over `stdio` or pure-std `HTTP/SSE` (`--http`) with optional Bearer auth | [MCP & AI Agents](docs/mcp-and-agents.md) |
| **7 Export Formats** | `json` (Graphify/NetworkX), `markdown`, `html`, `obsidian`, `graphml`, Neo4j `cypher`, and `mermaid` | [CLI Reference](docs/cli-reference.md) |
| **Plugin Escape Hatch** | Out-of-process JSON-lines [`SubprocessExtractor`](crates/lattice-extract/src/extractors/subprocess.rs) or in-process Rust traits | [Extending Lattice](docs/extending-lattice.md) |

---

## Measured Performance

Verified on `--release` builds (`15328f1`):

| Workload | Scale | Cold Build Output / Latency |
| --- | --- | --- |
| **Lattice self-graph** (dogfood) | `lattice` workspace | `2,168` nodes &middot; `5,906` links (`2,184` calls, `1,062` imports) &middot; **238 ms** |
| **NFRD workspace** | polyglot Rust | `1,887` nodes &middot; `5,382` links (`2,375` calls, `1,100` imports) &middot; **218 ms** |
| **Rosetta L1** (15 languages) | `15` files | `124` nodes &middot; `163` links (`54` calls) &middot; **18.7 ms** p50 (`26.9 ms` max) |
| **Rosetta L2** (confusable/edge) | `4` languages | `19` nodes &middot; `18` links (`3` calls) &middot; **23.5 ms** p50 (`27.7 ms` max) |
| **Rosetta L3** (extensionless tie-breaks) | `3` languages | `5` nodes &middot; `3` links (`1` call) &middot; **10.4 ms** p50 (`27.4 ms` max) |
| **Milestones polyglot monorepo** | `13` subrepos &middot; `2,115` files | `31,638` nodes &middot; `53,847` edges (`3,093` cross-repo links) &middot; **~9 s** &middot; `0` diagnostics |

### Dart 3 / Flutter Call-Owner Attribution (`lattice-lang-dart`)

Self-contained Tier-1 `lattice-lang-dart` AST extraction across three real Dart 3 / Flutter repositories:

| Repository | Dart Files | Symbols | Calls | `function` | `method` | `class`/`enum` | `file` | Fn/Method % | Imports | Heritage | Wall Time |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `projected` | 190 | 1,070 | 924 | 524 | 384 | 10 | 6 | **98.3%** | 606 | 21 | 441 ms |
| `facetd` | 302 | 2,885 | 3,226 | 1,448 | 1,666 | 58 | 54 | **96.5%** | 822 | 296 | 887 ms |
| `levite` | 485 | 5,642 | 6,853 | 2,999 | 3,692 | 100 | 62 | **97.6%** | 1,530 | 421 | 1,146 ms |
| **Total** | **977** | **9,597** | **11,003** | **4,971** | **5,742** | **168** | **122** | **97.4%** | **2,958** | **738** | — |

Incremental rebuilds re-use the SHA-256 `(content_hash, extractor_id, extractor_version)` cache in `out/cache.json` and only re-parse modified files.

---

## Connect to Your AI Assistant

Point Claude Desktop, Cursor, or any MCP-compatible client at the single binary (`0` external runtime setup):

```json
{
  "mcpServers": {
    "lattice": {
      "command": "/path/to/lattice",
      "args": ["mcp", "--root", "/path/to/your/repo"]
    }
  }
}
```

Prefer HTTP/SSE for shared team environments or remote sandboxes?

```bash
lattice mcp --root /path/to/your/repo --http 127.0.0.1:8787 --auth-token "$LATTICE_TOKEN"
```

Read the complete 19-tool catalog and curl examples in [MCP & AI Agents](docs/mcp-and-agents.md).

---

## Documentation Map

| Guide | Audience | Covers |
| --- | --- | --- |
| [Getting Started](docs/getting-started.md) | New users | Install, first build, queries, adaptive watch, optional SCIP setup |
| [CLI Reference](docs/cli-reference.md) | Everyday developers | All 17 commands, flags, presets, exporters, `--json` scripting |
| [MCP & AI Agents](docs/mcp-and-agents.md) | Agent & IDE builders | Stdio & HTTP/SSE configs, all 19 MCP tools, recommended prompts |
| [Monorepos & CI](docs/monorepos-and-ci.md) | Teams & platform eng | Multi-repo federation, manifest linking, PR blast-radius CI workflows |
| [Extending Lattice](docs/extending-lattice.md) | Plugin & Rust authors | `SubprocessExtractor` script plugins & in-process nano-service traits |
| [Nano-Service Architecture](docs/designs/nano-service-architecture.md) | Contributors | `L0`–`L3` design, invariants `INV-01..INV-08`, MFE host/bus |
| [Brand & Visual Identity](docs/branding.md) | Design & docs | Color tokens, typography, logo clear space, SVG & PNG assets |

## Workspace Layout (Self-Contained Language Packages)

| Layer | Crate / Path | Role |
| --- | --- | --- |
| `L0` | [`crates/lattice-core`](crates/lattice-core/Cargo.toml) | Canonical Graph IR (`Node`, `Edge`, `GraphSnapshot`, `GraphDiff`), `LanguagePackage` / `SpineAdapter`, `ServiceDescriptor`/`ServiceRegistry`, `ServiceBoundary`, and `ExtractionCache` |
| `L0` | [`crates/lattice-ts-spine`](crates/lattice-ts-spine/Cargo.toml) | Shared `tree-sitter` bounded parser/walker, complexity collector, unknown-edge scanner, and `TreeSitterStrategy` |
| `L1` | `languages/lattice-lang-{css,dart,go,html,js-ts,proto,python,rust}` | 8 self-contained Tier-1 AST Language Packages (each with its own package-level integration test suite) |
| `L1` | `languages/packs/<lang>/fingerprint.textproto` | 11 Tier-3 `.textproto` fingerprint packs powering `Coarse → Medium → Fine` signal fusion (`c`, `cpp`, `csharp`, `java`, `kotlin`, `php`, `ruby`, `shell`, `swift`, `xml`, `zig`) |
| `L1` | [`crates/lattice-extract`](crates/lattice-extract/Cargo.toml) | Thin host shell composing feature-gated Language Packages, docs, `corpus-scip`, `corpus-manifests`, `corpus-git` extractors, `SubprocessExtractor`, and parallel walker |
| `L1` | [`crates/lattice-graph`](crates/lattice-graph/Cargo.toml) | `GraphPipeline` presets, `RefResolver`s (`ManifestRefResolver`, `ScipRefResolver`, etc.), `ClusteringStrategy`, `AnalysisPass`, `SemanticIndex`, `QueryEngine` |
| `L1` | [`crates/lattice-report`](crates/lattice-report/Cargo.toml) | `ExporterRegistry` (`json`, `markdown`, `html`, `obsidian`, `graphml`, `cypher`, `mermaid`) and zero-CDN LOD Shadow-DOM `graph.html` |
| `L1` | [`crates/lattice-mcp`](crates/lattice-mcp/Cargo.toml) | Pure JSON-RPC 2.0 `McpServer` router (`stdio` + pure-std `HTTP/SSE` transport) and `McpToolModule` trait |
| `L2` | [`crates/lattice-app`](crates/lattice-app/Cargo.toml) | Composition host (`LatticeApp`, `CachedGraphHost`, `federation`, `watch`, `scip_runner`, `pr_impact`, 9 `McpToolModule`s, `verify_context`) |
| `L2` | [`crates/lattice-cli`](crates/lattice-cli/Cargo.toml) | Thin 17-command `clap` CLI delegating all work cleanly to `LatticeApp` and `McpHttpServer` |

## Contributing & Governance

We welcome bug reports, documentation polish, new language extractors, and graph passes. See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup, branch naming, and test commands, [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) for community expectations, [SECURITY.md](SECURITY.md) for private vulnerability reporting, or inspect [AGENTS.md](AGENTS.md) and [`.context/index.md`](.context/index.md) for the machine-verified engineering context graph.

Licensed under the [Apache License, Version 2.0](LICENSE).
