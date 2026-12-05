# Verification & Commands

All standard workspace gates run from the repository root via [Task](https://taskfile.dev) (`task`):

```bash
task check             # Full gate: fmt + version:check + test (-D warnings) + verify:context + dogfood
task test              # RUSTFLAGS="-D warnings" cargo test --workspace
task fmt               # cargo fmt --all -- --check
task version:check     # Verify VERSION, Cargo.toml, and Cargo.lock match
task version:sync      # Sync VERSION, Cargo.toml, and Cargo.lock to a new X.Y.Z SemVer
task release:next-rc   # Preview next microrelease candidate tag for HEAD
task build             # Compile release binary into bin/lattice
task verify:context    # Validate .context/ YAML files, paths, and Markdown links
task dogfood           # Build self-graph into .lattice/{graph.json,GRAPH_REPORT.md,graph.html}
task mcp               # Start native stdio JSON-RPC 2.0 MCP server (19 tools)
```

## Feature-Isolated Extractor Verification

Verify `lattice-extract` Cargo feature isolation (`INV-04`, zero hidden cross-feature coupling):

```bash
RUSTFLAGS="-D warnings" cargo test -p lattice-extract --no-default-features --features lang-rust
RUSTFLAGS="-D warnings" cargo test -p lattice-extract --no-default-features --features docs-md
RUSTFLAGS="-D warnings" cargo test -p lattice-extract --no-default-features --features corpus-scip
RUSTFLAGS="-D warnings" cargo test -p lattice-extract --no-default-features --features corpus-manifests
RUSTFLAGS="-D warnings" cargo test -p lattice-extract --no-default-features --features corpus-git
```

## CLI Multi-Format, Preset, Search, Diff & Service Checks

```bash
# Build with pipeline preset and multi-format exporters
./bin/lattice build . --preset default --format json,markdown,html,obsidian,graphml,cypher,mermaid

# BM25 + centrality semantic search (optionally scoped by --repo, --lang, --kind)
./bin/lattice search "scip protobuf decoder" --graph .lattice/graph.json

# Export from an existing graph.json snapshot
./bin/lattice report --graph .lattice/graph.json --format mermaid --out .lattice

# Structural diff & PR blast-radius risk analysis
./bin/lattice diff old_graph.json new_graph.json --html .lattice/diff-view
./bin/lattice pr-impact old_graph.json new_graph.json --markdown

# Serve MCP over HTTP/SSE instead of stdio
./bin/lattice mcp --root . --http 127.0.0.1:8787

# Inspect registered nano-service descriptors and contract versions
./bin/lattice services
```

## Watch, SCIP & Federation Checks

```bash
# Adaptive dir-mtime cached incremental rebuilds (or omit --adaptive for polling); --json emits NDJSON events
./bin/lattice watch . --adaptive --interval-ms 200 --max-interval-ms 4000 --debounce-ms 300 --max-rebuilds 1

# Discover / invoke external SCIP indexers (rust-analyzer, scip-dart, scip-go, scip-typescript, scip-python)
./bin/lattice scip . --dry-run
./bin/lattice build . --preset scip

# Federated monorepo graph with automatic Cargo/Dart/Go/Proto manifest linking (.gitrepo discovery or --repo name=path)
./bin/lattice federate ../monorepo --preset federated --html
./bin/lattice federate . --repo lattice=. --no-cache
```

## Continuous Integration & True CI/CD Releases

- [`pr-policy.yml`](../../.github/workflows/pr-policy.yml) (`PR Branch Policy`): Enforces Modified Git Flow (`integration` accepts `{user}/{type}/{slug}` or same-repo bot branches; `main` accepts only same-repo `integration`, `{user}/hotfix/{slug}`, or `{user}/promote/{slug}`).
- [`ci.yml`](../../.github/workflows/ci.yml) (`Lattice CI`): Tier 1 gate on `integration` PRs/pushes running `cargo fmt`, workspace tests (`-D warnings`), `lattice-extract` 5-feature matrix, `INV-04` crate isolation, release script & SemVer checks (`release_version.py`, `update_homebrew_formula.py`), dogfood build + `verify-context`, and aggregate gate `All Quality Gates Passed`.
- [`hardening.yml`](../../.github/workflows/hardening.yml) (`Lattice Production Hardening`): Tier 2 gate running on `integration` and `main` pushes (plus `main` promotion PRs) verifying origin, contracts/version invariants, release-mode Linux tests + smoke, macOS test + binary smoke, and Windows test + binary smoke; when `integration` passes ahead of `main`, `gate` (`Production Hardening Certified`) auto-promotes via ephemeral `ci-bot/promote/integration-<short_sha>` into `main`, tags `vX.Y.Z-rc.N`, and dispatches `release.yml`.
- [`rc-autotag.yml`](../../.github/workflows/rc-autotag.yml) & [`release.yml`](../../.github/workflows/release.yml): Backup RC auto-tagging for direct `main` pushes and verified 5-platform binary compilation & publishing (accepting hardening runs on `main`, `integration`, or tree-equivalent merge commits), generating `SHA256SUMS.txt`, `lattice.rb`, and `install.sh` (supporting `LATTICE_AUTO_PROMOTE=true` or manual `promote=true`).
- Apply GitHub branch rulesets cleanly once workflows exist on both trunks with `bash scripts/configure_github.sh --apply` (see [workflow.md](../orchestration/workflow.md)).
