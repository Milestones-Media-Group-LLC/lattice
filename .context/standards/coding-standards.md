# Coding Standards

- Compile and test all workspace crates with `RUSTFLAGS="-D warnings" cargo test --workspace`.
- Keep `cargo fmt --all -- --check` clean.
- Keep `lattice-core` dependency-minimal (pure data structures, serde, SHA-256) with zero `tree-sitter` or `petgraph` coupling.
- All repository paths inside `Node.source_file`, `Edge.source_file`, and `node.id` must be normalized relative to the indexed repository root with forward slashes (`/`).
- Place temporary scripts, benchmarks, or test graphs inside `.scratch/` or `.lattice/` (both gitignored). Never commit scratch files to root or crate directories.
