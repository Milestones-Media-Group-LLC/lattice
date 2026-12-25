# Coding Standards

- Compile and test all workspace crates with `RUSTFLAGS="-D warnings" cargo test --workspace`.
- Keep `cargo fmt --all -- --check` clean.
- Keep `lattice-core` dependency-minimal (pure data structures, serde, SHA-256) with zero `tree-sitter` or `petgraph` coupling.
- All repository paths inside `Node.source_file`, `Edge.source_file`, and `node.id` must be normalized relative to the indexed repository root with forward slashes (`/`).
- Place temporary scripts, benchmarks, or test graphs inside `.scratch/` or `.lattice/` (both gitignored). Never commit scratch files to root or crate directories.
- **Protobuf-Native Fingerprints:** Store built-in and plugin language fingerprints as one canonical `.textproto` file per language (`# proto-file:` / `# proto-message:` headers) and support native binary `.pb` wire bundles—never store Protobuf fingerprint registries as JSON.
- **Layered Signal Cascade:** Route language identification through Coarse (O(1) boundary + magic-header guard) → Medium (multi-ridge signal fusion) → Fine (declarative `TieBreakerRule` tie-breakers) with honest abstention over guessing.
- **Self-Contained Language Package Isolation:** Keep Tier-1 AST languages self-contained against `lattice-core` (no cross-language crate imports) and Tier-3 `.textproto` packs isolated so they can graduate in-place without host edits.
- **Public Boundary:** `lattice` is public—never reference private internal repositories or tools in code, fixtures, or docs.
