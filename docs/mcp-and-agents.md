# MCP Server & AI Agents

Lattice ships a zero-Python, native Rust [Model Context Protocol (MCP)](https://modelcontextprotocol.io/) server built into the single `lattice` binary. It supports both **stdio JSON-RPC 2.0** for desktop/IDE agent hosts and a **pure-std HTTP/1.1 + SSE** transport for remote or headless integrations.

---

## Stdio JSON-RPC 2.0 Server

Launch Lattice over standard input/output:

```bash
lattice mcp --root /path/to/repo
```

Optional `--graph <path>` sets the default `graph.json` path used by read tools (defaults to `<root>/.lattice/graph.json`).

### Protocol & Runtime Guarantees

Implemented in [`crates/lattice-mcp/src/lib.rs`](../crates/lattice-mcp/src/lib.rs) and [`crates/lattice-app/src/lib.rs`](../crates/lattice-app/src/lib.rs):

- **Protocol negotiation:** Negotiates MCP versions `2025-06-18`, `2025-03-26`, and `2024-11-05` (falling back to `2025-06-18` for other client strings) and advertises `capabilities: { tools: { listChanged: false } }`.
- **Zero-Python runtime:** Pure compiled Rust; no virtualenv, `node`, or `pip` dependencies.
- **In-memory query cache (`CachedGraphHost`):** Caches the parsed `QueryEngine` in memory keyed by `(canonical_path, modified_time, byte_length)`. Repeated queries skip disk reads, and `lattice_build` / `lattice_federate` automatically invalidate the cache.
- **Fault containment (`ServiceBoundary`):** Every `tools/call` runs inside `ServiceBoundary::run`. Panics or tool errors return `isError: true` with a diagnostic message instead of crashing the MCP session.

---

## Client Configuration Snippets

Substitute the full path to `lattice` (e.g. `/usr/local/bin/lattice` or `/path/to/lattice/bin/lattice`) if `~/.cargo/bin` is not in your host app's GUI `PATH`.

### Claude Desktop (`claude_desktop_config.json`)

```json
{
  "mcpServers": {
    "lattice": {
      "command": "lattice",
      "args": ["mcp", "--root", "/path/to/repo"]
    }
  }
}
```

### Cursor (`.cursor/mcp.json`)

```json
{
  "mcpServers": {
    "lattice": {
      "command": "lattice",
      "args": ["mcp", "--root", "/path/to/repo"]
    }
  }
}
```

### Windsurf (`~/.codeium/windsurf/mcp_config.json`)

```json
{
  "mcpServers": {
    "lattice": {
      "command": "lattice",
      "args": ["mcp", "--root", "/path/to/repo"]
    }
  }
}
```

### Generic MCP Host (with explicit federated graph)

```json
{
  "mcpServers": {
    "lattice-monorepo": {
      "command": "lattice",
      "args": [
        "mcp",
        "--root", "/path/to/monorepo",
        "--graph", "/path/to/monorepo/.lattice/federated/graph.json"
      ]
    }
  }
}
```

---

## Pure-Std HTTP + SSE Server Mode

Pass `--http <bind_addr>` to serve JSON-RPC 2.0 and SSE over HTTP/1.1 using Rust's standard library (`std::net::TcpListener`, implemented in [`crates/lattice-mcp/src/http.rs`](../crates/lattice-mcp/src/http.rs)):

```bash
lattice mcp --root . --http 127.0.0.1:8787 --auth-token my-secret-token
```

### HTTP Endpoints

| Method & Path | Auth Required (`--auth-token`) | Behavior |
| --- | --- | --- |
| `GET /health` | No | Returns `200 OK` JSON (`{"status":"ok","service":"lattice-mcp","transport":"http","tools":19}`). |
| `POST /mcp` (alias `POST /rpc`) | Yes (`Bearer <token>`) | Accepts a JSON-RPC 2.0 request (up to 16 MiB; supports `Content-Length` and chunked transfer encoding). Notifications without `id` return `202 Accepted`; requests return `200 OK` JSON. |
| `GET /sse` | Yes (`Bearer <token>`) | Emits `event: endpoint` (`/mcp`) and `event: ready` (`{"service":"lattice-mcp","tools":19}`), then closes cleanly (`Connection: close`). |
| `OPTIONS *` | No | Handles CORS preflight with `204 No Content`. |

### `curl` Examples

```bash
# 1. Health check (no auth required)
curl -s http://127.0.0.1:8787/health | jq .

# 2. List all 19 tools via POST /mcp
curl -s -X POST http://127.0.0.1:8787/mcp \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer my-secret-token" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | jq '.result.tools[].name'

# 3. Call lattice_search via POST /mcp
curl -s -X POST http://127.0.0.1:8787/mcp \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer my-secret-token" \
  -d '{
    "jsonrpc": "2.0",
    "id": 2,
    "method": "tools/call",
    "params": {
      "name": "lattice_search",
      "arguments": { "query": "build_snapshot", "limit": 5 }
    }
  }' | jq '.result.structuredContent'

# 4. Inspect SSE discovery handshake via GET /sse
curl -N -H "Authorization: Bearer my-secret-token" http://127.0.0.1:8787/sse
```

> Every successful `tools/call` response includes both human-readable `result.content[0].text` and typed JSON in `result.structuredContent`, with `result.isError: false`.

---

## Complete 19-Tool Reference (9 `McpToolModule`s)

All 19 tools are composed in [`crates/lattice-app/src/mcp_modules.rs`](../crates/lattice-app/src/mcp_modules.rs). Unless noted otherwise, read tools accept an optional `graph` path defaulting to `--graph` (or `<root>/.lattice/graph.json`).

### 1. `BuildToolsModule` (`mcp.tools.build`)

| Tool | Required Args | Optional Args | Returns |
| --- | --- | --- | --- |
| `lattice_build` | — | `path` (default `--root`), `out` (default `<graph dir>` or `<path>/.lattice`), `no_cache` (bool, default `false`), `html` (bool, default `false`), `preset` (`default` \| `fast` \| `federated` \| `scip`), `formats` (`string[]`) | `{ graph_path, report_path, written_files, cache_hits, parsed_files, diagnostics, stats }` |

### 2. `QueryToolsModule` (`mcp.tools.query`)

| Tool | Required Args | Optional Args | Returns |
| --- | --- | --- | --- |
| `lattice_status` | — | `graph` | `{ root, schema_version, stats }` |
| `lattice_query` | `query` | `limit` (int, default `20`), `graph` | `{ hits }` — ranked exact/substring `QueryHit[]` |
| `lattice_explain` | `symbol` | `graph` | `ExplainReport` (`node`, `incoming`, `outgoing`, `community`) |
| `lattice_callers` | `symbol` | `graph` | `{ symbol, callers: [{ node, edge }] }` (non-`Contains` incoming) |
| `lattice_callees` | `symbol` | `graph` | `{ symbol, callees: [{ node, edge }] }` (non-`Contains` outgoing) |
| `lattice_impact` | `symbol` | `depth` (int, default `3`), `graph` | `ImpactReport` (`target`, `max_depth`, `directly_affected`, `transitively_affected`, `affected_files`) |
| `lattice_path` | `from`, `to` | `graph` | `{ from, to, path }` (`Node[]` or `null`) |
| `lattice_communities` | — | `graph` | `{ communities }` (`Community[]` with cohesion and languages) |
| `lattice_god_nodes` | — | `graph` | `{ god_nodes }` (`GodNode[]` sorted by degree) |
| `lattice_cycles` | — | `graph` | `{ import_cycles }` (`string[][]` Tarjan SCC cycles) |

### 3. `ReportToolsModule` (`mcp.tools.report`)

| Tool | Required Args | Optional Args | Returns |
| --- | --- | --- | --- |
| `lattice_export` | `format` (`cypher` \| `graphml` \| `html` \| `json` \| `markdown` \| `mermaid` \| `obsidian`) | `graph`, `out` (default `<graph dir>` or `.lattice`), `diff_with` (path to baseline `graph.json` for diff-aware HTML) | `{ format, written_files }` |

### 4. `DiffToolsModule` (`mcp.tools.diff`)

| Tool | Required Args | Optional Args | Returns |
| --- | --- | --- | --- |
| `lattice_diff` | `old`, `new` | `html_out` (directory to emit diff-aware `graph.html`) | `GraphDiff` (`added_nodes`, `removed_nodes`, `added_edges`, `removed_edges`, `added_cycles`, `resolved_cycles`, plus `written_files` if `html_out` is set) |

### 5. `VerifyToolsModule` (`mcp.tools.verify`)

| Tool | Required Args | Optional Args | Returns |
| --- | --- | --- | --- |
| `lattice_verify_context` | — | `root` (default `--root`) | `VerifyContextReport` (`ok`, `yaml_files_checked`, `markdown_files_checked`, `errors`) |
| `lattice_services` | — | — | `{ services }` (`ServiceDescriptor[]` for all wired nano-services) |

### 6. `FederationToolsModule` (`mcp.tools.federation`)

| Tool | Required Args | Optional Args | Returns |
| --- | --- | --- | --- |
| `lattice_federate` | — | `root` (default `--root`), `out` (default `<root>/.lattice/federated`), `repos` (`string[]` of `name=path`), `no_cache` (bool, default `false`), `html` (bool, default `false`), `preset` (default `"federated"`), `formats` (`string[]`) | `FederationOutcome` (`repos`, `total_nodes`, `total_edges`, `cache_hits`, `parsed_files`, `diagnostics_count`, `written_files`) |

### 7. `SemanticToolsModule` (`mcp.tools.semantic`)

| Tool | Required Args | Optional Args | Returns |
| --- | --- | --- | --- |
| `lattice_search` | `query` | `limit` (int >= 1, default `20`), `repo`, `language`, `kind` (`NodeKind`), `graph` | `{ hits }` — BM25 + structural-centrality `SemanticSearchHit[]` |

### 8. `PrImpactToolsModule` (`mcp.tools.pr_impact`)

| Tool | Required Args | Optional Args | Returns |
| --- | --- | --- | --- |
| `lattice_pr_impact` | `old`, `new` | `depth` (int >= 1, default `3`), `max_items` (int >= 1, default `25`), `markdown` (bool, default `false`) | `PrImpactReport` (`risk`, `risk_reasons`, `cross_boundary_delta`, `touched_repos`, `impacted_repos`, `blast_radius_count`, `top_impacted`, plus `markdown` string if `markdown: true`) |

### 9. `ScipToolsModule` (`mcp.tools.scip`)

| Tool | Required Args | Optional Args | Returns |
| --- | --- | --- | --- |
| `lattice_scip` | — | `root` (default `--root`), `out` (default `<graph dir>` or `<root>/.lattice`), `languages` (`string[]`), `dry_run` (bool, **default `true`**), `continue_on_error` (bool, **default `true`**) | `ScipRunReport` (`plans`, `generated_indexes`, `merged_index`, `skipped_missing`, `errors`) |

> **Safety default:** Unlike the CLI `lattice scip` command (where `--dry-run` defaults to `false`), the MCP `lattice_scip` tool defaults `dry_run` to `true` so an agent can inspect available SCIP binaries before explicitly requesting execution with `{"dry_run": false}`.

---

## Recommended Agent Workflow

Before editing code or opening a pull request, agents should follow this four-step loop:

1. **Locate the right entrypoints with `lattice_search`:**
   Call `lattice_search` (optionally scoped by `repo`, `language`, or `kind`) to find relevant symbols ranked by BM25 + structural centrality instead of grepping raw text.
2. **Understand context and provenance with `lattice_explain`:**
   Call `lattice_explain` on the target symbol to inspect its community, incoming callers, outgoing dependencies, and edge confidence (`EXTRACTED` vs `INFERRED`).
3. **Check downstream callers before editing with `lattice_impact`:**
   Call `lattice_impact` (`depth: 3`) to identify every file and downstream symbol that depends on the target—including cross-repo consumers in federated graphs.
4. **Verify PR blast radius before opening a PR with `lattice_pr_impact`:**
   Save a baseline `old_graph.json` before your changes, run `lattice_build` (or `lattice_federate`) to produce the updated `graph.json`, and call `lattice_pr_impact` with `{"old": "...", "new": "...", "markdown": true}` to catch new import cycles, cross-boundary coupling spikes, or `HIGH`-risk regressions before pushing.

---

## See Also

- [Getting Started](getting-started.md)
- [CLI Reference](cli-reference.md)
- [Monorepos & CI Automation](monorepos-and-ci.md)
- [Extending Lattice](extending-lattice.md)
