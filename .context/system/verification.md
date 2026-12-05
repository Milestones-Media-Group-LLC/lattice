# Verification & Commands

All standard workspace gates run from the repository root via [Task](https://taskfile.dev) (`task`):

```bash
task check             # Full gate: fmt + test (-D warnings) + verify:context + dogfood
task test              # RUSTFLAGS="-D warnings" cargo test --workspace
task fmt               # cargo fmt --all -- --check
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

## Continuous Integration

[`ci.yml`](../../.github/workflows/ci.yml) (`Lattice CI`) runs on every pull request and on pushes to `integration`/`main`: `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, the `lattice-extract` feature matrix (`lang-rust`, `docs-md`, `corpus-scip`, `corpus-manifests`, `corpus-git`), `INV-04` L1 sibling isolation via `cargo tree`, and dogfood (`verify-context` + uploaded `lattice-self-graph` artifact). [`pr-policy.yml`](../../.github/workflows/pr-policy.yml) (`PR Branch Policy`) enforces Modified Git Flow: `integration` accepts only `{user}/{feature|fix|chore|docs|refactor|test|perf|ci|build}/{slug}`; `main` accepts only same-repository `integration`, `{user}/hotfix/{slug}`, or `{user}/promote/{slug}`.
