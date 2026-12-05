# Verification & Commands

All standard workspace gates run from the repository root via [Task](https://taskfile.dev) (`task`):

```bash
task check             # Full gate: fmt + test (-D warnings) + verify:context + dogfood
task test              # RUSTFLAGS="-D warnings" cargo test --workspace
task fmt               # cargo fmt --all -- --check
task build             # Compile release binary into bin/lattice
task verify:context    # Validate .context/ YAML files, paths, and Markdown links
task dogfood           # Build self-graph into .lattice/{graph.json,GRAPH_REPORT.md,graph.html}
task mcp               # Start native stdio JSON-RPC 2.0 MCP server (15 tools)
```

## Feature-Isolated Extractor Verification

Verify `lattice-extract` Cargo feature isolation (`INV-04`, zero hidden cross-feature coupling):

```bash
RUSTFLAGS="-D warnings" cargo test -p lattice-extract --no-default-features --features lang-rust
RUSTFLAGS="-D warnings" cargo test -p lattice-extract --no-default-features --features docs-md
```

## CLI Multi-Format, Preset, Diff & Service Checks

```bash
# Build with pipeline preset and multi-format exporters
./bin/lattice build . --preset default --format json,markdown,html,obsidian,graphml,cypher,mermaid

# Export from an existing graph.json snapshot
./bin/lattice report --graph .lattice/graph.json --format mermaid --out .lattice

# Structural diff between two snapshots (with optional diff-aware MFE graph.html)
./bin/lattice diff old_graph.json new_graph.json --html .lattice/diff-view

# Inspect registered nano-service descriptors and contract versions
./bin/lattice services
```
