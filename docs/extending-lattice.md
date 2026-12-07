# Extending Lattice

Lattice follows a strict **"One Shortcut" architectural guardrail** (see [Nano-Service Architecture](designs/nano-service-architecture.md)):

- **High-frequency AST, graph, report, and MCP modules** run **in-process** behind explicit Rust trait boundaries (`L0` contracts implemented by isolated `L1` crates).
- **External / non-Rust plugins** cross an out-of-process JSON-lines boundary at per-file granularity via [`SubprocessExtractor`](../crates/lattice-extract/src/extractors/subprocess.rs)—never per AST node.

---

## Path 1: Out-of-Process Plugins via `SubprocessExtractor`

Use `SubprocessExtractor` to plug in any language parser, linter, or metadata tool written in Python, Ruby, Node, Go, or shell without recompiling Lattice grammars.

### Exact JSON Stdin / Stdout Contract

Defined in [`crates/lattice-extract/src/extractors/subprocess.rs`](../crates/lattice-extract/src/extractors/subprocess.rs):

1. **Request written to child `stdin`** (one UTF-8 JSON line terminated by `\n`):

   ```json
   {
     "rel_path": "lib/billing.rb",
     "content_hash": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
     "source": "class Invoice\n  def charge; end\nend\n"
   }
   ```

   *(Files larger than 2 MiB or containing non-UTF-8 bytes are skipped before spawning.)*

2. **Response read from child `stdout`** (a single [`FileExtraction`](../crates/lattice-core/src/lib.rs) JSON object):

   ```json
   {
     "source_file": "lib/billing.rb",
     "language": "ruby",
     "content_hash": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
     "nodes": [
       {
         "id": "file:lib/billing.rb",
         "label": "billing.rb",
         "kind": "file",
         "language": "ruby",
         "source_file": "lib/billing.rb",
         "line": 1
       },
       {
         "id": "sym:lib/billing.rb::Invoice@1",
         "label": "Invoice",
         "kind": "class",
         "language": "ruby",
         "source_file": "lib/billing.rb",
         "line": 1
       }
     ],
     "edges": [
       {
         "source": "file:lib/billing.rb",
         "target": "sym:lib/billing.rb::Invoice@1",
         "relation": "contains",
         "confidence": "EXTRACTED",
         "confidence_score": 1.0,
         "source_file": "lib/billing.rb",
         "line": 1
       }
     ],
     "pending_refs": []
   }
   ```

   - `source_file` is normalized (forward slashes, no leading `./`), falling back to `rel_path` if empty.
   - `content_hash` falls back to the input `content_hash` if empty.
   - `extractor_id` and `extractor_version` are stamped automatically by `SubprocessExtractor`.

### `validate_provenance` Rules (`INV-01`)

Every item in `edges` is validated by [`validate_provenance`](../crates/lattice-core/src/service.rs) before entering the graph. An edge fails validation if:

- `source_file.trim()` is empty
- `line == 0` (must be `>= 1`, 1-indexed)
- `confidence_score` is non-finite (`NaN`/`inf`) or outside `0.0..=1.0`

Invalid outputs are caught by `ServiceBoundary` and recorded as `ServiceDiagnostic` entries without crashing the build.

### Complete ~25-Line Python Example

Save as `ruby_extractor.py` (chmod `+x`):

```python
#!/usr/bin/env python3
import json, re, sys

req = json.loads(sys.stdin.readline())
rel = req["rel_path"].replace("\\", "/").lstrip("./")
file_id = f"file:{rel}"
nodes = [{"id": file_id, "label": rel.rsplit("/", 1)[-1], "kind": "file",
          "language": "ruby", "source_file": rel, "line": 1}]
edges, pending = [], []

for idx, line in enumerate(req["source"].splitlines(), start=1):
    if m := re.match(r"^\s*(?:class|module)\s+([A-Z]\w*)", line):
        sym_id = f"sym:{rel}::{m.group(1)}@{idx}"
        nodes.append({"id": sym_id, "label": m.group(1), "kind": "class",
                      "language": "ruby", "source_file": rel, "line": idx})
        edges.append({"source": file_id, "target": sym_id, "relation": "contains",
                      "confidence": "EXTRACTED", "confidence_score": 1.0,
                      "source_file": rel, "line": idx})
    elif m := re.match(r"^\s*require(?:_relative)?\s+['\"]([^'\"]+)['\"]", line):
        pending.append({"from_id": file_id, "target_name": m.group(1),
                        "relation": "imports", "source_file": rel, "line": idx})

json.dump({"source_file": rel, "language": "ruby", "content_hash": req["content_hash"],
           "nodes": nodes, "edges": edges, "pending_refs": pending}, sys.stdout)
```

Register it in an `ExtractorRegistry` from Rust:

```rust
use lattice_extract::{extractors::subprocess::SubprocessExtractor, ExtractorRegistry};
use std::sync::Arc;

let mut registry = ExtractorRegistry::default_builtin();
registry.register_file(Arc::new(
    SubprocessExtractor::new(
        "extractor.ext.ruby",
        "0.1.0",
        vec!["rb".to_string()],
        "python3",
        vec!["./ruby_extractor.py".to_string()],
    )
    .with_priority(20),
))?;
```

---

## Path 2: In-Process Rust Nano-Services

When building native performance-critical extractors, resolvers, clustering algorithms, analysis passes, exporters, or MCP tool modules, implement one of Lattice's 8 extension traits:

### Extension Traits

| Trait | Layer / Crate | Key Methods | Registry / Builder |
| --- | --- | --- | --- |
| `FileExtractor` | `L0` [`lattice-core`](../crates/lattice-core/src/service.rs) → `lattice-extract` | `descriptor()`, `matches(rel_path)`, `extract(input)` | `ExtractorRegistry::register_file` |
| `CorpusExtractor` | `L0` [`lattice-core`](../crates/lattice-core/src/service.rs) → `lattice-extract` | `descriptor()`, `extract_corpus(root, files)` | `ExtractorRegistry::register_corpus` |
| `RefResolver` | `L1` [`lattice-graph`](../crates/lattice-graph/src/resolvers.rs) | `descriptor()`, `resolve(pref, idx)` | `GraphPipelineBuilder::with_resolver` |
| `ClusteringStrategy` | `L1` [`lattice-graph`](../crates/lattice-graph/src/clustering.rs) | `descriptor()`, `cluster(graph)` | `GraphPipelineBuilder::with_clustering` |
| `AnalysisPass` | `L1` [`lattice-graph`](../crates/lattice-graph/src/passes.rs) | `descriptor()`, `run(graph)` | `GraphPipelineBuilder::with_pass` |
| `SnapshotDiffStrategy` | `L1` [`lattice-graph`](../crates/lattice-graph/src/diff.rs) | `descriptor()`, `diff(old, new)` | `DefaultDiffStrategy` / app host |
| `GraphExporter` | `L0` [`lattice-core`](../crates/lattice-core/src/service.rs) → `lattice-report` | `descriptor()`, `format_id()`, `export(snap, opts)` | `ExporterRegistry::register` |
| `McpToolModule` | `L1` [`lattice-mcp`](../crates/lattice-mcp/src/lib.rs) | `descriptor()`, `tools()`, `call(name, args)` | `McpServer::register` |

### Cargo Feature Flags (`lattice-extract`)

[`crates/lattice-extract/Cargo.toml`](../crates/lattice-extract/Cargo.toml) gates every built-in parser and corpus pass behind Cargo features (`default` enables all of them):

- **Core AST support:** `ast-core` (`tree-sitter`)
- **Language grammars:** `lang-rust`, `lang-dart`, `lang-go`, `lang-python`, `lang-js-ts`, `lang-proto`, `lang-html`, `lang-css`
- **Documents & configs:** `docs-md`, `docs-yaml`, `docs-json`
- **Corpus enrichers:** `corpus-scip`, `corpus-manifests`, `corpus-git`
- **Out-of-process plugins:** `plugin-subprocess` (`SubprocessExtractor`, Path 1 above)

Build a minimal binary with only the extractors you need using `--no-default-features --features <list>`.

Only `corpus-git` and `plugin-subprocess` compile code that spawns processes (`std::process::Command`). Both are on by default for the CLI. [`tests/process_isolation.rs`](../crates/lattice-extract/tests/process_isolation.rs) checks that no other module references `std::process`.

### Embedding Lattice as a Library

Other Rust tools (for example AgentKit) can use Lattice's graph and AST layers without the CLI:

- **`lattice_graph::kernel`:** a bounded, deterministic typed graph `Graph<K, R>` with no dependencies. It provides `Limits` (defaults: 4096 nodes, 32768 edges), a typed `GraphError`, and the strategies `DependencyOrder`, `ShortestPath`, `ImpactSet`, `Neighbors` and `InducedView`. `InducedView` never adds nodes beyond the set the caller supplies.
- **`lattice_graph::semantic::Bm25Index`:** a generic deterministic pure-Rust BM25 inverted index (`Bm25Index<K>`, `Bm25Doc`, `Bm25Field`, `Bm25Hit`, `Bm25Params`, and `split_identifier_tokens`) shared by `SemanticIndex` and external Rust consumers.
- **`lattice_extract::ast`** (feature `ast-core`): `Lang` (variants follow the enabled `lang-*` features), a size-checked `parse` (`MAX_PARSE_BYTES`), and an iterative `walk` capped by depth and node count (`MAX_AST_DEPTH = 256`, `MAX_AST_VISITED = 32768`). Exceeding a cap returns a typed `AstError`, never a partial result. The module re-exports `tree_sitter` so consumers link a single Tree-sitter version.

For library use, depend with `default-features = false` and turn on only what you need, for example `features = ["lang-rust", "lang-python", "lang-js-ts", "lang-html", "lang-css", "docs-md"]`. That build compiles no process-spawning code.

### Core Architectural Rules

Every extension must preserve the workspace invariants in [`.context/standards/invariants.md`](../.context/standards/invariants.md):

1. **Layering & Strict L1 Sibling Isolation (`INV-04`):**
   - `L0` (`lattice-core`) → `L1` (`lattice-extract`, `lattice-graph`, `lattice-report`, `lattice-mcp`) → `L2` (`lattice-app`, `lattice-cli`).
   - L1 crates may depend **only** on `lattice-core` within the workspace—never on sibling L1 crates. CI verifies this via `cargo tree` on every PR.
2. **Determinism (`INV-02`):**
   - Use `BTreeMap` / `BTreeSet` (or explicit tie-breaking `.sort_by(...)` on IDs, paths, and line numbers) so outputs are byte-identical regardless of `rayon` thread scheduling or input file order.
   - `ClusteringStrategy` outputs are canonicalized by `(-member_count, min_node_id)` via `canonicalize_partition`.
3. **Fault Containment & Versioned Contracts (`INV-07`, `INV-08`):**
   - All plugin invocations execute inside `ServiceBoundary::run` (`catch_unwind` + `Result` → `ServiceDiagnostic`), so a failing grammar, resolver, pass, exporter, or MCP module never crashes a build or stdio/HTTP server.
   - Every service declares a `ServiceDescriptor` validated against `GRAPH_SCHEMA_VERSION` (`"1.0"`). Bump `extractor_version` whenever an extractor changes emitted nodes/edges so `ExtractionCache` invalidates stale entries automatically.

---

## See Also

- [Nano-Service Architecture Design](designs/nano-service-architecture.md)
- [Architectural Invariants](../.context/standards/invariants.md)
- [Contributing Guide](../CONTRIBUTING.md)
