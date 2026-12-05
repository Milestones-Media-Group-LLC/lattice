# CLI Reference

Complete reference for the `lattice` binary defined in [`crates/lattice-cli/src/main.rs`](../crates/lattice-cli/src/main.rs).

---

## Global Options & Exit Codes

```text
lattice [--json] <COMMAND> [OPTIONS]
```

| Flag | Scope | Behavior |
| --- | --- | --- |
| `--json` | Global | Emit pretty-printed JSON on stdout (or compact NDJSON lines per rebuild in `watch`). Note: when `report` prints directly to stdout without `--out`, it always emits the raw exported format text. |
| `-h`, `--help` | Global / Per-command | Print CLI help. |
| `-V`, `--version` | Global | Print `lattice` version. |

### Exit Codes

| Code | Meaning |
| --- | --- |
| `0` | Command succeeded (`verify-context` also requires `ok: true`). |
| `1` | Error returned (`error: ...` printed to `stderr`) or `verify-context` reported broken links, missing paths, or invalid YAML. |

---

## Commands Overview

| Command | Purpose |
| --- | --- |
| [`build`](#build) | Build or incrementally update a repository knowledge graph |
| [`watch`](#watch) | Watch a repository and incrementally rebuild on file changes |
| [`federate`](#federate) | Build one federated graph across monorepo subrepos |
| [`search`](#search) | Deterministic BM25 + centrality semantic search |
| [`query`](#query) | Exact and substring ranked symbol/path lookup |
| [`callers`](#callers) | List incoming callers, importers, implementers, and references |
| [`callees`](#callees) | List outgoing calls, imports, and references |
| [`impact`](#impact) | Compute transitive reverse-BFS blast radius |
| [`path`](#path) | Find shortest path between two symbols or files |
| [`explain`](#explain) | Inspect a node's edges and community membership |
| [`report`](#report) | Render or export an existing `graph.json` snapshot |
| [`diff`](#diff) | Compare two `graph.json` snapshots for structural changes |
| [`pr-impact`](#pr-impact) | Compute PR blast radius, risk rating, and GFM review report |
| [`scip`](#scip) | Discover, invoke, and merge external SCIP indexers |
| [`services`](#services) | List registered nano-services and schema contracts |
| [`mcp`](#mcp) | Run the native stdio or HTTP/SSE JSON-RPC 2.0 MCP server |
| [`verify-context`](#verify-context) | Validate `.context/` YAML, paths, Markdown links, and git whitespace |

---

## Graph Building, Watching & Federation

### `build`

Build or incrementally update the knowledge graph for a repository.

```bash
lattice build [PATH] [OPTIONS]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `[PATH]` | `.` | Repository root directory to index. |
| `-o, --out <OUT>` | `<PATH>/.lattice` | Output directory for `graph.json`, `GRAPH_REPORT.md`, `cache.json`, and requested formats. |
| `--no-cache` | `false` | Ignore `cache.json` and re-parse every matched file. |
| `--html` | `false` | Also emit a self-contained interactive `graph.html` explorer (shortcut for adding `html` to `--format`). |
| `--preset <PRESET>` | `default` | Graph pipeline preset: `default`, `fast`, `federated`, or `scip`. |
| `--format <FORMAT>` | `json,markdown` always included | Comma-separated exporter formats to generate in addition to `json` and `markdown` (`json,markdown,html,obsidian,graphml,cypher,mermaid`). |

### `watch`

Watch a repository and incrementally rebuild the graph whenever matched files change.

```bash
lattice watch [PATH] [OPTIONS]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `[PATH]` | `.` | Repository root directory to watch. |
| `-o, --out <OUT>` | `<PATH>/.lattice` | Output directory for artifacts and `cache.json`. |
| `--preset <PRESET>` | `default` | Graph pipeline preset (`default`, `fast`, `federated`, `scip`). |
| `--format <FORMAT>` | `json,markdown` always included | Comma-separated extra exporter formats. |
| `--html` | `false` | Also emit `graph.html` on every build. |
| `--interval-ms <INTERVAL_MS>` | `500` | Polling interval in milliseconds (also serves as the minimum backoff interval when `--adaptive` is set). |
| `--debounce-ms <DEBOUNCE_MS>` | `300` | Quiet period required after detecting changes before triggering a rebuild. |
| `--max-rebuilds <MAX_REBUILDS>` | unlimited | Stop after `N` rebuilds (`0` runs the initial build only). |
| `--adaptive` | `false` | Enable `AdaptiveDirTreeBackend` (caches parent directory mtimes to skip directory walks when dirs are unchanged) and exponential polling backoff. |
| `--max-interval-ms <MAX_INTERVAL_MS>` | `4000` | Maximum adaptive polling interval in milliseconds when `--adaptive` is enabled. |

> **Note:** After the initial build, every triggered rebuild uses incremental caching (`cache.json`). With `--json`, `watch` prints one compact JSON line per build event (`{"rebuild_index":...,"changed_files":...,"outcome":...}`).

### `federate`

Build a single federated knowledge graph across multiple monorepo subrepositories with repo-prefixed IDs, shared incremental cache, and cross-repo resolution.

```bash
lattice federate [ROOT] [OPTIONS]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `[ROOT]` | `.` | Monorepo root directory. |
| `-o, --out <OUT>` | `<ROOT>/.lattice/federated` | Output directory for federated `graph.json`, `GRAPH_REPORT.md`, `cache.json`, and extra formats. |
| `--repo <REPOS>` | auto-discover `.gitrepo` | Explicit `name=path` repo target (repeatable; bare `path` uses the normalized path as the name). Disables `.gitrepo` discovery. |
| `--no-cache` | `false` | Disable shared `<out>/cache.json` slicing/reuse. |
| `--preset <PRESET>` | `federated` | Graph pipeline preset (`default`, `fast`, `federated`, `scip`). |
| `--format <FORMAT>` | `json,markdown` always included | Comma-separated extra exporter formats. |
| `--html` | `false` | Also emit federated `graph.html`. |

---

## Search, Query & Graph Inspection

### `search`

Run deterministic BM25 + structural-centrality semantic search over a built graph snapshot.

```bash
lattice search <QUERY> [OPTIONS]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `<QUERY>` | required | Search terms (split on separators and camelCase/PascalCase/snake_case boundaries). |
| `-l, --limit <LIMIT>` | `20` | Maximum hits to return (`0` falls back to `20`). |
| `--repo <REPO>` | none | Restrict hits to nodes whose `meta.repo` matches `<REPO>` exactly. |
| `--lang <LANG>` | none | Case-insensitive language filter (for example `rust`, `dart`, `go`, `typescript`, `python`). |
| `--kind <KIND>` | none | Filter by `NodeKind` (`file`, `module`, `class`, `struct`, `enum`, `trait`, `interface`, `function`, `method`, `message`, `service`, `rpc`, `document`, `heading`, `config_key`). |
| `-g, --graph <GRAPH>` | `.lattice/graph.json` | Path to built `graph.json`. |

### `query`

Exact and substring ranked search over node labels, IDs, and file paths.

```bash
lattice query <TERM> [OPTIONS]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `<TERM>` | required | Case-insensitive symbol name, file path, or node ID substring. |
| `-l, --limit <LIMIT>` | `20` | Maximum hits to return. |
| `-g, --graph <GRAPH>` | `.lattice/graph.json` | Path to built `graph.json`. |

### `callers`

List nodes with incoming `Calls`, `Imports`, `Inherits`, `Implements`, `References`, or `Documents` edges targeting a symbol or file (`Contains` edges are omitted).

```bash
lattice callers <SYMBOL> [-g <GRAPH>]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `<SYMBOL>` | required | Symbol name, node ID, or relative file path. |
| `-g, --graph <GRAPH>` | `.lattice/graph.json` | Path to built `graph.json`. |

### `callees`

List nodes referenced by outgoing non-`Contains` edges from a symbol or file.

```bash
lattice callees <SYMBOL> [-g <GRAPH>]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `<SYMBOL>` | required | Symbol name, node ID, or relative file path. |
| `-g, --graph <GRAPH>` | `.lattice/graph.json` | Path to built `graph.json`. |

### `impact`

Compute transitive reverse-BFS blast radius for changing a symbol or file.

```bash
lattice impact <SYMBOL> [OPTIONS]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `<SYMBOL>` | required | Target symbol name, node ID, or relative file path. |
| `-d, --depth <DEPTH>` | `3` | Maximum reverse-BFS traversal hops. |
| `-g, --graph <GRAPH>` | `.lattice/graph.json` | Path to built `graph.json`. |

### `path`

Find the shortest dependency or call path between two symbols or files (runs directed A* with unit edge weights and falls back to undirected BFS if no directed path exists).

```bash
lattice path <FROM> <TO> [-g <GRAPH>]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `<FROM>` | required | Source symbol name, node ID, or relative file path. |
| `<TO>` | required | Destination symbol name, node ID, or relative file path. |
| `-g, --graph <GRAPH>` | `.lattice/graph.json` | Path to built `graph.json`. |

### `explain`

Explain a single node, listing all incoming/outgoing edges and its community ID, label, size, and cohesion.

```bash
lattice explain <SYMBOL> [-g <GRAPH>]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `<SYMBOL>` | required | Symbol name, node ID, or relative file path. |
| `-g, --graph <GRAPH>` | `.lattice/graph.json` | Path to built `graph.json`. |

---

## Exporting, Diffing & PR Impact

### `report`

Export a built `graph.json` snapshot using any registered exporter.

```bash
lattice report [OPTIONS]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `-g, --graph <GRAPH>` | `.lattice/graph.json` | Path to built `graph.json`. |
| `--format <FORMAT>` | `markdown` | Exporter format (`json`, `markdown`, `html`, `obsidian`, `graphml`, `cypher`, `mermaid`). |
| `-o, --out <OUT>` | stdout | Output directory to write exported artifacts. Required for multi-file exporters such as `obsidian`. |

### `diff`

Compare two `graph.json` snapshots and report added/removed nodes, edges, and import cycles.

```bash
lattice diff <OLD_GRAPH> <NEW_GRAPH> [--html <OUT_DIR>]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `<OLD_GRAPH>` | required | Path to baseline `graph.json`. |
| `<NEW_GRAPH>` | required | Path to updated `graph.json`. |
| `--html <HTML>` | none | Optional output directory to generate a diff-aware `graph.html` explorer. |

### `pr-impact`

Compute PR structural blast radius, cross-boundary edge delta, new/resolved cycles, impacted repos, and `LOW`/`MEDIUM`/`HIGH` risk rating between two `graph.json` snapshots.

```bash
lattice pr-impact <OLD_GRAPH> <NEW_GRAPH> [OPTIONS]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `<OLD_GRAPH>` | required | Path to baseline `graph.json`. |
| `<NEW_GRAPH>` | required | Path to updated `graph.json`. |
| `-d, --depth <DEPTH>` | `3` | Maximum reverse-BFS blast-radius depth (`>= 1`). |
| `--max-items <MAX_ITEMS>` | `25` | Maximum downstream symbols listed in `top_impacted` (`>= 1`). |
| `--markdown` | `false` | Emit a GitHub-Flavored Markdown PR summary report (global `--json` takes precedence if both are set). |

---

## SCIP, Services, MCP & Context Verification

### `scip`

Discover project manifests up to depth 2, check availability of external SCIP indexers on `PATH`, optionally execute them, and merge generated `.scip` indexes into `<out>/index.scip`.

```bash
lattice scip [PATH] [OPTIONS]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `[PATH]` | `.` | Project root to scan for manifests (`Cargo.toml`, `pubspec.yaml`, `go.mod`, `tsconfig.json`/`package.json`, `pyproject.toml`/`setup.py`/`requirements.txt`). |
| `-o, --out <OUT>` | `<PATH>/.lattice` | Output directory for per-language `.scip` files and merged `index.scip`. |
| `--lang <LANG>` | all detected | Comma-separated or repeatable language filter (`rust`/`rs`, `dart`, `go`/`golang`, `typescript`/`type_script`/`ts`/`javascript`/`js`, `python`/`py`). |
| `--dry-run` | `false` | Report discovered plans, binary availability, and install hints without invoking indexers. |
| `--continue-on-error` | `false` | Continue running remaining language indexers if one fails (when false, the first invocation error aborts). |

### `services`

List all registered Lattice nano-services (`id`, `kind`, `version`, `contract_req`, and `capabilities`).

```bash
lattice services [--json]
```

### `mcp`

Run Lattice's native 19-tool JSON-RPC 2.0 MCP server over stdio or HTTP/SSE.

```bash
lattice mcp [OPTIONS]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `--root <ROOT>` | `.` | Default repository root used by `lattice_build`, `lattice_federate`, `lattice_scip`, and `lattice_verify_context`. |
| `-g, --graph <GRAPH>` | `<ROOT>/.lattice/graph.json` | Default `graph.json` path used by read/query tools when `graph` is omitted in tool calls. |
| `--http <HTTP>` | none (uses `stdio`) | Bind address to serve HTTP/1.1 + SSE instead of stdio (e.g. `127.0.0.1:8787`). |
| `--auth-token <AUTH_TOKEN>` | none | Optional Bearer token required in `Authorization: Bearer <token>` on `POST /mcp`, `POST /rpc`, and `GET /sse` (`GET /health` remains unauthenticated). |

### `verify-context`

Validate `.context/` YAML syntax, path references in `registry.yaml`, `knowledge_graph.yaml`, and `board.yaml`, relative Markdown links in `AGENTS.md`/`GEMINI.md`/`CLAUDE.md`/`README.md` and `.context/**/*.md`, plus `git diff --check` if `.git` exists.

```bash
lattice verify-context [--root <ROOT>]
```

| Argument / Flag | Default | Description |
| --- | --- | --- |
| `--root <ROOT>` | `.` | Repository root containing `.context/`. |

---

## Pipeline Presets

Defined in [`crates/lattice-graph/src/pipeline.rs`](../crates/lattice-graph/src/pipeline.rs):

| Preset | Resolvers (ordered by priority) | Clustering Strategy | Analysis Passes | Best For |
| --- | --- | --- | --- | --- |
| `default` | `ScipRefResolver`, `LangAwareResolver`, `ManifestRefResolver`, `HeuristicResolver` | `LouvainPhase1Strategy` | `GodNodes`, `SurprisingBridges`, `ImportCycles`, `BoundaryAudit`, `ChurnHotspots` | Standard single-repo builds |
| `fast` | `HeuristicResolver` | `BoundaryClusteringStrategy` | `GodNodes`, `ImportCycles` | Ultra-fast checks on large trees |
| `federated` | `ScipRefResolver`, `LangAwareResolver`, `ManifestRefResolver`, `FederatedRepoResolver`, `HeuristicResolver` | `BoundaryClusteringStrategy` | `GodNodes`, `SurprisingBridges`, `ImportCycles`, `BoundaryAudit`, `ChurnHotspots` | Multi-repo monorepos (`lattice federate`) |
| `scip` | `ScipRefResolver`, `LangAwareResolver`, `ManifestRefResolver`, `FederatedRepoResolver`, `HeuristicResolver` | `MultiLevelLouvainStrategy` | `GodNodes`, `SurprisingBridges`, `ImportCycles`, `BoundaryAudit`, `ChurnHotspots` | High-precision builds with `index.scip` |

---

## Exporter Formats

Defined in [`crates/lattice-report/src/exporters/`](../crates/lattice-report/src/exporters/mod.rs):

| Format ID | Output File(s) | Bundle Type | Notes |
| --- | --- | --- | --- |
| `json` | `graph.json` | Single | Pretty JSON preserving Graphify/NetworkX `directed`, `multigraph`, `nodes`, `links`, plus `communities`, `god_nodes`, `surprising_bridges`, `import_cycles`, `diagnostics`, and `extensions`. |
| `markdown` | `GRAPH_REPORT.md` | Single | Summary stats, language counts, god nodes, top 25 communities, cross-community bridges, import cycles, and service diagnostics. |
| `html` | `graph.html` | Single | Zero-CDN Shadow-DOM MFE explorer (`<lattice-canvas>`, `<lattice-communities>`, `<lattice-impact>`, `<lattice-diff>`). Caps detail subgraph to top 400 nodes by degree while preserving full `community_graph` LOD overview. |
| `obsidian` | `obsidian/INDEX.md`, `obsidian/communities/C<id>.md` | Multi | Obsidian Markdown vault with `[[C<id>]]` wikilinks. Requires `--out` when invoked via `lattice report`. |
| `graphml` | `graph.graphml` | Single | XML GraphML document with XML-escaped labels and `INV-01` edge provenance attributes (`relation`, `confidence`, `confidence_score`, `source_file`, `line`). |
| `cypher` | `graph.cypher` | Single | Neo4j `MERGE` statements for nodes and typed relationships carrying `INV-01` edge provenance properties. |
| `mermaid` | `graph.mmd` | Single | `flowchart LR` diagram. Automatically switches to an aggregated community-level diagram when `links.len() > 80` and communities exist (capped at 80 edges). |

---

## See Also

- [Getting Started](getting-started.md)
- [MCP Server & AI Agents](mcp-and-agents.md)
- [Monorepos & CI Automation](monorepos-and-ci.md)
- [Extending Lattice](extending-lattice.md)
