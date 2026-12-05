# Getting Started with Lattice

Lattice builds a deterministic, local-first knowledge graph of your codebase—indexing AST symbols, imports, calls, documentation links, package manifests, git churn, and optional SCIP compiler indexes into a single queryable snapshot and interactive explorer.

---

## Prerequisites

- **Rust 1.80+ toolchain** (`rustc` and `cargo` via [rustup](https://rustup.rs/), supporting Edition 2021 crates and dependencies).
- **`git` (optional):** Enables commit-churn and co-change coupling enrichment via [`GitHistoryCorpusExtractor`](../crates/lattice-extract/src/extractors/git.rs). Non-git directories index cleanly without errors.
- **[Task](https://taskfile.dev/) (optional):** Convenience runner for tasks defined in [`Taskfile.yml`](../Taskfile.yml).

---

## Installation

Install prebuilt release binaries for Linux (`x86_64`, `aarch64`), macOS (`arm64`, `x86_64`), or Windows (`x86_64`), or build directly from source:

### Option A: Prebuilt release binaries (Linux, macOS, Windows)

Run [`scripts/install.sh`](../scripts/install.sh) (verifies `SHA256SUMS.txt` automatically before extracting):

```bash
# Latest stable release (pass --prerelease to install the newest RC microrelease)
curl -fsSL https://raw.githubusercontent.com/Milestones-Media-Group-LLC/lattice/main/scripts/install.sh | bash
```

You can also:
- **Pin a release or microrelease tag:** `bash scripts/install.sh --version v0.1.0-rc.1 --dir ~/.local/bin`
- **Install via Homebrew:** Every published GitHub Release attaches a checksum-populated [`lattice.rb`](../packaging/homebrew/lattice.rb) formula (`brew install ./lattice.rb`).
- **Download archives manually:** Grab `.tar.gz` (Linux/macOS) or `.zip` (Windows `x86_64-pc-windows-msvc`) archives and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/Milestones-Media-Group-LLC/lattice/releases).

### Option B: Install `lattice` onto your `PATH` from source

```bash
git clone https://github.com/Milestones-Media-Group-LLC/lattice.git
cd lattice
cargo install --locked --path crates/lattice-cli
```

After installation, `lattice` is available globally from `~/.cargo/bin/lattice`.

### Option C: Build a standalone release binary from source

```bash
git clone https://github.com/Milestones-Media-Group-LLC/lattice.git
cd lattice
cargo build --release --locked --bin lattice
```

Run it directly at `./target/release/lattice` (or run `task build` if `task` is installed, which builds the release binary and copies it to `./bin/lattice`).

> **Note:** Examples below invoke `lattice` directly. If you used Option C without adding the binary to `PATH`, substitute `./target/release/lattice` or `./bin/lattice`.

---

## Your First 5 Minutes on Any Codebase

### 1. Build the Knowledge Graph and Interactive UI

Run `lattice build` against any repository root with `--html`:

```bash
lattice build . --html
```

Lattice walks your repository (honoring `.gitignore` and skipping build/vendor folders such as `.git`, `target`, `node_modules`, `.dart_tool`, `build`, `.venv`, `__pycache__`, `.lattice`, `graphify-out`, `.scratch`, and `.task`), parses supported files in parallel, resolves cross-file edges, detects Louvain subsystem communities, and writes four files into `.lattice/`:

- `.lattice/graph.json` — Graphify/NetworkX-compatible node-link snapshot.
- `.lattice/GRAPH_REPORT.md` — Markdown architecture summary (languages, god nodes, communities, cross-community bridges, import cycles, diagnostics).
- `.lattice/cache.json` — Incremental SHA-256 extraction cache keyed by `(content_hash, extractor_id, extractor_version)`.
- `.lattice/graph.html` — Zero-CDN, self-contained interactive explorer.

Out of the box, Lattice extracts:
- **Code ASTs (`tree-sitter`):** Rust (`.rs`), Dart (`.dart`), Go (`.go`), Python (`.py`), TypeScript/TSX (`.ts`, `.tsx`), JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`), and Protobuf (`.proto`).
- **Docs & Config:** Markdown (`.md`), YAML (`.yaml`, `.yml`), and JSON (`.json`).
- **Corpus Signals:** Package manifests (`Cargo.toml`, `pubspec.yaml`, `go.mod`, `.proto`), recent git history, and `index.scip` / `.lattice/index.scip` if present.

### 2. Explore `.lattice/graph.html`

Open `.lattice/graph.html` directly in any browser—it embeds all snapshot data inline with zero network or CDN requests.

The UI is built as a thin host shell over `window.LatticeBus` with **four isolated Shadow-DOM panels** (each wrapped in a `.fault-boundary` so a panel error cannot crash the shell):

- **Canvas (`<lattice-canvas>`):** Interactive force-directed view with pan/drag, wheel/button zoom (`20%`–`400%`), viewport frustum culling, search box, and repo dropdown (when federated).
  - **LOD Community Overview:** When a graph exceeds the HTML detail cap (default top `400` nodes by total degree), `<lattice-canvas>` starts in **Overview** mode. Each circle is a community super-node scaled by member count, connected by weighted cross-community edges computed across the *entire* snapshot. Click any community (or pick one in the sidebar) to drill into **Detail** mode, and click **← All Communities** to zoom back out.
- **Communities (`<lattice-communities>`):** Cards per detected subsystem showing node counts, cohesion scores, languages, cross-community bridges, import cycles, and a **Focus Canvas** button.
- **Impact (`<lattice-impact>`):** Click any node or God Node to inspect inbound dependents, outbound dependencies, confidence badges, and exact `source_file:line` provenance.
- **Diff & Diagnostics (`<lattice-diff>`):** Shows structural node/edge deltas (when generated via `lattice diff --html` or `lattice_export` with `diff_with`) alongside any `ServiceDiagnostic` warnings or errors.

### 3. Find Anything Fast (`search` vs `query`)

Lattice offers two complementary search commands against `.lattice/graph.json`:

- **Semantic BM25 + centrality search (`lattice search`):** Best for natural-language or multi-word concept searches:

  ```bash
  lattice search "payment retry"
  ```

  `search` splits queries and indexed fields across camelCase, PascalCase, snake_case, kebab-case, acronyms, and file paths, scores tokens with deterministic BM25 (`k1=1.2`, `b=0.75`) weighted over labels, paths, signatures, SCIP symbols, package names, repo names, node kinds, and languages, and applies a structural-centrality boost (`1.0 + 0.1 * ln(1 + degree)`). You can filter results with `--repo`, `--lang`, `--kind`, and `--limit`.

- **Exact / substring symbol lookup (`lattice query`):** Best when you already know part of a symbol name, file path, or node ID:

  ```bash
  lattice query RetryPolicy --limit 10
  ```

  `query` ranks exact matches (`100`), label prefixes (`80`), label substrings (`60`), file path substrings (`40`), and node ID substrings (`20`).

### 4. Check Callers, Blast Radius, and Paths

Before editing a function, struct, class, or file, trace its neighborhood in the graph:

```bash
# Who calls, imports, or references this symbol or file?
lattice callers build_snapshot

# What does this symbol or file call, import, or reference?
lattice callees build_snapshot

# Reverse-BFS blast radius up to 3 hops (default --depth 3)
lattice impact build_snapshot --depth 3

# Shortest dependency/call path between two symbols (falls back to undirected search)
lattice path run build_snapshot

# Full breakdown of incoming/outgoing edges and community membership
lattice explain build_snapshot
```

All commands read `.lattice/graph.json` by default; pass `--graph <path>` to target another snapshot (such as `.lattice/federated/graph.json`) or `--json` for machine-readable output.

### 5. Keep the Graph Live While Editing

Run `lattice watch` during development to rebuild incrementally whenever source files change:

```bash
lattice watch . --adaptive --html
```

- Every rebuild uses `.lattice/cache.json`, re-parsing only modified files whose SHA-256 hash changed.
- `--adaptive` enables `AdaptiveDirTreeBackend`, which caches directory modification timestamps (in nanoseconds) to avoid full directory walks when directories are untouched, and backs off polling exponentially from `--interval-ms` (default `500`) up to `--max-interval-ms` (default `4000`) during idle periods.
- Add `--json` to stream one NDJSON rebuild event per line.

---

## Understanding Epistemic Provenance

Every edge in a Lattice graph carries explicit epistemic provenance (enforced at extraction and graph resolution boundaries by `validate_provenance`):

- **`confidence`:** `EXTRACTED`, `INFERRED`, or `AMBIGUOUS`
- **`confidence_score`:** finite float in `0.0..=1.0`
- **`source_file` and `line`:** normalized repository-relative path and 1-indexed line number (`line >= 1`)

| Level | Typical Score | What It Means |
| --- | --- | --- |
| **`EXTRACTED`** | `0.94` – `1.00` | Directly observed structural evidence: AST containment, exact SCIP compiler symbols (`1.00`), exact/language-aware imports (`0.90`–`0.96`), or manifest package dependencies (`0.94`–`0.98`). |
| **`INFERRED`** | `0.30` – `0.90` | High-signal deterministic inference: unique symbol name resolution (`0.90`), module stem matching (`0.80`), federated suffix resolution (`0.82`–`0.85`), or git Jaccard co-change coupling (`0.30`–`0.95`). |
| **`AMBIGUOUS`** | `0.45` | Fallback match when 2–3 cross-file definitions share the exact same symbol name without a stronger SCIP or import signal. |

When an `AMBIGUOUS` edge shows up in `callers`, `explain`, or the HTML Impact Inspector, you know immediately whether a link came from compiler-exact syntax or a heuristic name match.

---

## Optional Upgrade: Compiler-Grade Resolution with `lattice scip`

Lattice's built-in tree-sitter + language-aware resolvers need zero external compilers. When you want full type-resolved, cross-file call and implementation edges (`EXTRACTED` `1.0`), layer [SCIP](https://github.com/sourcegraph/scip) indexes on top:

1. **Inspect detected languages and indexer availability without running anything:**

   ```bash
   lattice scip . --dry-run
   ```

   Lattice scans up to depth 2 (skipping `.git`, `target`, `node_modules`, `.lattice`, `.dart_tool`, `build`, and `.scratch`) and reports readiness and exact install hints for every detected ecosystem:

   | Language | Project Markers | Binary | Install Hint |
   | --- | --- | --- | --- |
   | `rust` | `Cargo.toml` | `rust-analyzer` | `rustup component add rust-analyzer` |
   | `dart` | `pubspec.yaml` | `scip-dart` | `dart pub global activate scip_dart` |
   | `go` | `go.mod` | `scip-go` | `go install github.com/sourcegraph/scip-go/cmd/scip-go@latest` |
   | `typescript` | `tsconfig.json`, `package.json` | `scip-typescript` | `npm install -g @sourcegraph/scip-typescript` |
   | `python` | `pyproject.toml`, `setup.py`, `requirements.txt` | `scip-python` | `pip install scip-python` |

2. **Generate and merge `.scip` indexes into `.lattice/index.scip`:**

   ```bash
   lattice scip .
   ```

   You can filter languages with `--lang rust,typescript` and pass `--continue-on-error` if one indexer fails while others should continue. Lattice validates each generated `.scip` file and merges them into `.lattice/index.scip`.

3. **Build with the `scip` pipeline preset:**

   ```bash
   lattice build . --preset scip --html
   ```

   Lattice decodes `index.scip` or `.lattice/index.scip` via its pure-Rust protobuf decoder, enriches AST nodes with `meta.scip_symbol`, resolves calls/implementations/references at `EXTRACTED` (`1.0`), and runs multi-level Louvain community detection.

---

## Next Steps

- [CLI Reference](cli-reference.md) — Every subcommand, flag, preset, and exporter format.
- [MCP Server & AI Agents](mcp-and-agents.md) — Run Lattice's 19-tool stdio or HTTP/SSE MCP server.
- [Monorepos & CI Automation](monorepos-and-ci.md) — Federate multi-repo workspaces, link manifests, and post PR blast-radius reports.
- [Extending Lattice](extending-lattice.md) — Add out-of-process `SubprocessExtractor` plugins or in-process Rust nano-services.
- [Contributing Guide](../CONTRIBUTING.md) — Set up the repo locally, run `task check`, and follow PR branch policy.
