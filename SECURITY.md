# Lattice Security Policy

Lattice is designed for local-first, deterministic codebase analysis without remote telemetry or implicit code execution.

## Reporting a Vulnerability

Please report suspected vulnerabilities privately through [GitHub Private Vulnerability Reporting](https://github.com/Milestones-Media-Group-LLC/lattice/security/advisories/new). Do not open public GitHub issues for security flaws, and do not include live secrets, proprietary source code, or active exploit payloads in public discussions.

- **Acknowledgment target:** Within 5 business days.
- **Coordination:** Maintainers will confirm reproduction details, prepare a fix and regression test, and coordinate advisory publication once a patched release is available.

## Security Boundaries & Guarantees

- **Memory-safe extraction & graph core:** `lattice-core`, `lattice-graph`, and `lattice-extract` enforce `#![forbid(unsafe_code)]`. Default AST, manifest, and documentation extraction runs in-process over local files with zero LLM calls, zero network fetches, and zero CDN dependencies in generated `graph.html` reports.
- **Bounded parsing & traversal:** `lattice-extract::ast` enforces input size caps (`MAX_PARSE_BYTES`) and iterative depth/visit limits (`MAX_AST_DEPTH = 256`, `MAX_AST_VISITED = 32768`) to defend against adversarial or pathological syntax trees.
- **Process-isolated library profile:** Building `lattice-extract` with `--no-default-features` (omitting `corpus-git` and `plugin-subprocess`) links zero `std::process` invocations, verified in CI by [`process_isolation.rs`](crates/lattice-extract/tests/process_isolation.rs).
- **Subprocess features & external plugins:** Optional CLI features (`corpus-git`, `plugin-subprocess`, and `lattice scip`) invoke user-configured local binaries (`git`, SCIP indexers, or `SubprocessExtractor` script plugins) inside `ServiceBoundary` fault containment (`catch_unwind`). Only run `lattice build`, `lattice scip`, or custom plugins against trusted repositories and trusted plugin executables.
- **MCP transports (`stdio` and `--http`):** `lattice mcp` reads the specified `--root` workspace. When running the optional HTTP/SSE server (`lattice mcp --http`), bind to loopback (`127.0.0.1`) and pass `--auth-token` whenever reachable beyond local loopback (`Authorization: Bearer <token>` on `POST /mcp`, `POST /rpc`, and `GET /sse`).
