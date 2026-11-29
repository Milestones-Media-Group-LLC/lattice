# Verification & Commands

All commands run from the repository root via [Task](https://taskfile.dev) (`task`):

```bash
task check             # Full gate: fmt + test (-D warnings) + verify:context + dogfood
task test              # RUSTFLAGS="-D warnings" cargo test --workspace
task fmt               # cargo fmt --all -- --check
task build             # Compile release binary into bin/lattice
task verify:context    # Validate .context/ YAML files, paths, and Markdown links
task dogfood           # Build self-graph into .lattice/{graph.json,GRAPH_REPORT.md,graph.html}
task mcp               # Start native stdio JSON-RPC 2.0 MCP server
```
