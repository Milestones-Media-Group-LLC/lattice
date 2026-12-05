# Contributing to Lattice

Thank you for contributing to Lattice! This guide covers local workspace setup, branch naming, pre-PR verification gates, and where to find architecture specs.

---

## Local Setup

1. **Install Rust & `rustfmt`:**
   Install a stable Rust toolchain (1.80+) via [rustup](https://rustup.rs/) with `rustfmt`:

   ```bash
   rustup component add rustfmt
   ```

2. **Install optional tools:**
   - **[Task](https://taskfile.dev/)** (`task`): Runs all standard workspace tasks in [`Taskfile.yml`](Taskfile.yml).
   - **`git`**: Used by `corpus-git` tests and `verify-context`'s whitespace check (`git diff --check`).

3. **Build and test:**

   ```bash
   git clone https://github.com/Milestones-Media-Group-LLC/lattice.git
   cd lattice
   task check
   ```

---

## Workspace Crate Layout

All 7 workspace crates live under `crates/` in a strict upward-only DAG (see [`Cargo.toml`](Cargo.toml)):

| Layer | Crate | Path | Responsibility |
| --- | --- | --- | --- |
| `L0` | `lattice-core` | [`crates/lattice-core`](crates/lattice-core/Cargo.toml) | Pure Graph IR (`Node`, `Edge`, `GraphSnapshot`, `GraphDiff`), `ServiceDescriptor`/`ServiceRegistry`, `ServiceBoundary`, `validate_provenance`, and `ExtractionCache` |
| `L1` | `lattice-extract` | [`crates/lattice-extract`](crates/lattice-extract/Cargo.toml) | `ExtractorRegistry`, feature-gated `tree-sitter`/docs/`corpus-*` extractors, `SubprocessExtractor`, and parallel `rayon` extraction |
| `L1` | `lattice-graph` | [`crates/lattice-graph`](crates/lattice-graph/Cargo.toml) | `GraphPipeline`, `RefResolver`s, `ClusteringStrategy`, `AnalysisPass`es, `SemanticIndex`, `SnapshotDiffStrategy`, and `QueryEngine` |
| `L1` | `lattice-report` | [`crates/lattice-report`](crates/lattice-report/Cargo.toml) | `ExporterRegistry` (`json`, `markdown`, `html`, `obsidian`, `graphml`, `cypher`, `mermaid`) and zero-CDN Shadow-DOM `graph.html` |
| `L1` | `lattice-mcp` | [`crates/lattice-mcp`](crates/lattice-mcp/Cargo.toml) | Pure JSON-RPC 2.0 `McpServer` (`stdio` + HTTP/SSE) and `McpToolModule` trait |
| `L2` | `lattice-app` | [`crates/lattice-app`](crates/lattice-app/Cargo.toml) | Composition host (`LatticeApp`, `CachedGraphHost`, `federation`, `watch`/`watch_adaptive`, `scip_runner`, `pr_impact`, 9 `McpToolModule`s, `verify_context`) |
| `L2` | `lattice-cli` | [`crates/lattice-cli`](crates/lattice-cli/Cargo.toml) | Thin `clap` CLI binary (`lattice`) |

> **Hygiene note:** Keep temporary scripts, benchmarks, and experimental graphs inside `.scratch/` or `.lattice/` (both gitignored)—never commit scratch files in the repo root or crate directories.

---

## Modified Git Flow, Promotions & Releases

Pull requests and release automation are governed by [`.context/orchestration/workflow.md`](.context/orchestration/workflow.md) and [`.github/workflows/pr-policy.yml`](.github/workflows/pr-policy.yml):

- **Target `integration` for all regular work:**
  Branch names must match `{user}/{type}/{slug}`, where `{type}` is one of `feature`, `fix`, `chore`, `docs`, `refactor`, `test`, `perf`, `ci`, `build`, `hotfix`, or `spike` (for example `alex/feature/ruby-extractor`), or recognized same-repository bot branches.
- **Target `main` only for automated or manual promotions/hotfixes from the same repository:**
  `main` accepts only `integration`, `{user}/hotfix/{slug}`, or `{user}/promote/{slug}` (including ephemeral `ci-bot/promote/integration-<sha>` branches created automatically once `hardening.yml` passes on `integration`), triggering automatic `vX.Y.Z-rc.N` microrelease tagging and 5-platform binary publishing (`release.yml`).
- **No backmerges:** Never open `main -> integration` PRs; always rebase feature branches on `integration`.
- **Single-source SemVer (`VERSION`):** Root [`VERSION`](VERSION) stays synchronized with root [`Cargo.toml`](Cargo.toml) and [`Cargo.lock`](Cargo.lock). Run `task version:check` to verify alignment or `task version:sync -- X.Y.Z` before opening a minor/major release bump PR (patch microreleases advance automatically after each stable release).

---

## Pre-PR Verification Checks

Matches [`Taskfile.yml`](Taskfile.yml) and [`.github/workflows/ci.yml`](.github/workflows/ci.yml):

```bash
# 1. Formatting and version sync
cargo fmt --all -- --check
python3 scripts/release_version.py verify
python3 scripts/release_version.py self-test
python3 scripts/update_homebrew_formula.py --self-test

# 2. Full workspace test suite with warnings denied
RUSTFLAGS="-D warnings" cargo test --workspace --locked

# 3. Feature-isolated extractor tests (verifies zero hidden cross-feature coupling)
for feat in lang-rust docs-md corpus-scip corpus-manifests corpus-git; do
  RUSTFLAGS="-D warnings" cargo test -p lattice-extract --locked --no-default-features --features "$feat"
done

# 4. Build release binary, verify .context/, and run dogfood self-graph
mkdir -p bin
RUSTFLAGS="-D warnings" cargo build --release --locked --bin lattice
cp target/release/lattice bin/lattice
./bin/lattice verify-context --root .
./bin/lattice build . --out .lattice --html --format json,markdown,html,obsidian,graphml,cypher,mermaid
```

If you have `task` installed, `task check` runs formatting, `version:check`, workspace tests, `verify-context`, and the `.lattice` dogfood build in one command (remember to also run the feature-isolated `lattice-extract` loop before opening a PR).

Also ensure L1 crates (`lattice-extract`, `lattice-graph`, `lattice-report`, `lattice-mcp`) never add dependencies on sibling L1 crates (`INV-04`), which CI verifies using `cargo tree`.

---

## Architecture & Agent Guidance

- **Contributor & developer docs:** [Getting Started](docs/getting-started.md), [CLI Reference](docs/cli-reference.md), [Extending Lattice](docs/extending-lattice.md), [Monorepos & CI](docs/monorepos-and-ci.md), and [Nano-Service Architecture](docs/designs/nano-service-architecture.md).
- **Repository context & invariants:** If your change modifies crates, traits, or contracts, review [`AGENTS.md`](AGENTS.md), [`.context/index.md`](.context/index.md), and [`.context/orchestration/workflow.md`](.context/orchestration/workflow.md) so `./bin/lattice verify-context --root .` stays green.
