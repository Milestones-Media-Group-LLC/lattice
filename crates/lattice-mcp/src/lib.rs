use anyhow::{anyhow, Result};
use lattice_core::{ExtractionCache, GraphSnapshot};
use lattice_extract::extract_corpus;
use lattice_graph::{build_snapshot, QueryEngine};
use lattice_report::{write_interactive_html, write_markdown_report};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";

/// Native stdio JSON-RPC 2.0 MCP server for Lattice codebase knowledge graphs.
pub fn serve_stdio<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    root: PathBuf,
    default_graph_path: PathBuf,
) -> Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("parse error: {e}") }
                });
                write_json_line(&mut writer, &err)?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        if id.is_none() || id.as_ref() == Some(&Value::Null) {
            continue;
        }
        let req_id = id.unwrap();

        let response = match method {
            "initialize" => {
                let client_ver = params
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or(DEFAULT_PROTOCOL_VERSION);
                let negotiated = match client_ver {
                    "2024-11-05" | "2025-03-26" | "2025-06-18" => client_ver,
                    _ => DEFAULT_PROTOCOL_VERSION,
                };
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": negotiated,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": {
                            "name": "lattice",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }
                })
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": req_id, "result": {} }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": { "tools": tool_definitions() }
            }),
            "tools/call" => {
                let name = params
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match dispatch_tool(&root, &default_graph_path, name, &args) {
                    Ok(payload) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": serde_json::to_string_pretty(&payload)?
                            }],
                            "structuredContent": payload,
                            "isError": false
                        }
                    }),
                    Err(e) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "content": [{ "type": "text", "text": e.to_string() }],
                            "isError": true
                        }
                    }),
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32601, "message": format!("method not found: {method}") }
            }),
        };

        write_json_line(&mut writer, &response)?;
    }

    Ok(())
}

fn write_json_line<W: Write>(writer: &mut W, value: &Value) -> Result<()> {
    serde_json::to_writer(&mut *writer, value)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("missing required string argument '{key}'"))
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
}

fn opt_usize(args: &Value, key: &str, default: usize) -> usize {
    args.get(key)
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .unwrap_or(default)
}

fn opt_bool(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn load_engine(default_graph: &Path, args: &Value) -> Result<QueryEngine> {
    let path = opt_str(args, "graph")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_graph.to_path_buf());
    let snap = GraphSnapshot::load_json(&path)?;
    Ok(QueryEngine::from_snapshot(snap))
}

fn dispatch_tool(root: &Path, default_graph: &Path, name: &str, args: &Value) -> Result<Value> {
    match name {
        "lattice_build" => {
            let target = opt_str(args, "path")
                .map(PathBuf::from)
                .unwrap_or_else(|| root.to_path_buf());
            let out_dir = opt_str(args, "out").map(PathBuf::from).unwrap_or_else(|| {
                default_graph
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| target.join(".lattice"))
            });
            let use_cache = !opt_bool(args, "no_cache", false);
            let cache_path = out_dir.join("cache.json");
            let loaded_cache = use_cache.then(|| ExtractionCache::load(&cache_path));
            let corpus = extract_corpus(&target, loaded_cache.as_ref())?;
            let snap = build_snapshot(&target.display().to_string(), &corpus.extractions);

            let graph_path = out_dir.join("graph.json");
            let report_path = out_dir.join("GRAPH_REPORT.md");
            snap.save_json(&graph_path)?;
            write_markdown_report(&snap, &report_path)?;
            if opt_bool(args, "html", false) {
                write_interactive_html(&snap, &out_dir.join("graph.html"))?;
            }
            corpus.updated_cache.save(&cache_path)?;

            Ok(json!({
                "graph_path": graph_path.display().to_string(),
                "report_path": report_path.display().to_string(),
                "cache_hits": corpus.cache_hits,
                "parsed_files": corpus.parsed_files,
                "stats": snap.stats
            }))
        }
        "lattice_status" => {
            let engine = load_engine(default_graph, args)?;
            Ok(json!({
                "root": engine.snapshot().root,
                "schema_version": engine.snapshot().schema_version,
                "stats": engine.snapshot().stats
            }))
        }
        "lattice_query" => {
            let engine = load_engine(default_graph, args)?;
            let term = req_str(args, "query")?;
            let limit = opt_usize(args, "limit", 20);
            let hits = engine.query(term, limit);
            Ok(json!({ "hits": hits }))
        }
        "lattice_explain" => {
            let engine = load_engine(default_graph, args)?;
            let sym = req_str(args, "symbol")?;
            let report = engine
                .explain(sym)
                .ok_or_else(|| anyhow!("symbol '{sym}' not found in graph"))?;
            Ok(serde_json::to_value(report)?)
        }
        "lattice_callers" => {
            let engine = load_engine(default_graph, args)?;
            let sym = req_str(args, "symbol")?;
            let callers: Vec<Value> = engine
                .callers(sym)
                .into_iter()
                .map(|(node, edge)| json!({ "node": node, "edge": edge }))
                .collect();
            Ok(json!({ "symbol": sym, "callers": callers }))
        }
        "lattice_callees" => {
            let engine = load_engine(default_graph, args)?;
            let sym = req_str(args, "symbol")?;
            let callees: Vec<Value> = engine
                .callees(sym)
                .into_iter()
                .map(|(node, edge)| json!({ "node": node, "edge": edge }))
                .collect();
            Ok(json!({ "symbol": sym, "callees": callees }))
        }
        "lattice_impact" => {
            let engine = load_engine(default_graph, args)?;
            let sym = req_str(args, "symbol")?;
            let depth = opt_usize(args, "depth", 3);
            let report = engine
                .impact(sym, depth)
                .ok_or_else(|| anyhow!("symbol '{sym}' not found in graph"))?;
            Ok(serde_json::to_value(report)?)
        }
        "lattice_path" => {
            let engine = load_engine(default_graph, args)?;
            let from = req_str(args, "from")?;
            let to = req_str(args, "to")?;
            let path = engine.shortest_path(from, to);
            Ok(json!({ "from": from, "to": to, "path": path }))
        }
        "lattice_communities" => {
            let engine = load_engine(default_graph, args)?;
            Ok(json!({ "communities": engine.snapshot().communities }))
        }
        "lattice_god_nodes" => {
            let engine = load_engine(default_graph, args)?;
            Ok(json!({ "god_nodes": engine.snapshot().god_nodes }))
        }
        "lattice_cycles" => {
            let engine = load_engine(default_graph, args)?;
            Ok(json!({ "import_cycles": engine.snapshot().import_cycles }))
        }
        _ => Err(anyhow!("unknown tool '{name}'")),
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "lattice_build",
            "description": "Build or incrementally update the deterministic AST knowledge graph (graph.json + GRAPH_REPORT.md).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "out": { "type": "string" },
                    "no_cache": { "type": "boolean" },
                    "html": { "type": "boolean" }
                }
            }
        },
        {
            "name": "lattice_status",
            "description": "Return graph summary statistics, language breakdown, and edge provenance counts.",
            "inputSchema": {
                "type": "object",
                "properties": { "graph": { "type": "string" } }
            }
        },
        {
            "name": "lattice_query",
            "description": "Search nodes by symbol name, ID, or file path.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer" },
                    "graph": { "type": "string" }
                }
            }
        },
        {
            "name": "lattice_explain",
            "description": "Explain a node with all incoming/outgoing edges and its community membership.",
            "inputSchema": {
                "type": "object",
                "required": ["symbol"],
                "properties": {
                    "symbol": { "type": "string" },
                    "graph": { "type": "string" }
                }
            }
        },
        {
            "name": "lattice_callers",
            "description": "Find all callers, importers, or implementers referencing a symbol or file.",
            "inputSchema": {
                "type": "object",
                "required": ["symbol"],
                "properties": {
                    "symbol": { "type": "string" },
                    "graph": { "type": "string" }
                }
            }
        },
        {
            "name": "lattice_callees",
            "description": "Find all symbols or modules called/imported by a node.",
            "inputSchema": {
                "type": "object",
                "required": ["symbol"],
                "properties": {
                    "symbol": { "type": "string" },
                    "graph": { "type": "string" }
                }
            }
        },
        {
            "name": "lattice_impact",
            "description": "Compute transitive reverse-BFS blast radius for modifying a symbol or file.",
            "inputSchema": {
                "type": "object",
                "required": ["symbol"],
                "properties": {
                    "symbol": { "type": "string" },
                    "depth": { "type": "integer" },
                    "graph": { "type": "string" }
                }
            }
        },
        {
            "name": "lattice_path",
            "description": "Find the shortest dependency/call path between two symbols or files.",
            "inputSchema": {
                "type": "object",
                "required": ["from", "to"],
                "properties": {
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "graph": { "type": "string" }
                }
            }
        },
        {
            "name": "lattice_communities",
            "description": "List detected subsystem communities and their cohesion scores.",
            "inputSchema": {
                "type": "object",
                "properties": { "graph": { "type": "string" } }
            }
        },
        {
            "name": "lattice_god_nodes",
            "description": "List highest-connectivity god nodes across the codebase.",
            "inputSchema": {
                "type": "object",
                "properties": { "graph": { "type": "string" } }
            }
        },
        {
            "name": "lattice_cycles",
            "description": "List circular import strongly-connected components.",
            "inputSchema": {
                "type": "object",
                "properties": { "graph": { "type": "string" } }
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Cursor;
    use tempfile::tempdir;

    #[test]
    fn mcp_stdio_builds_and_queries_real_codebase() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("app.rs"),
            "pub fn entry() { worker(); }\npub fn worker() {}\n",
        )
        .unwrap();

        let graph_path = root.join(".lattice/graph.json");
        let reqs = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"lattice_build","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"lattice_callers","arguments":{"symbol":"worker"}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"lattice_impact","arguments":{"symbol":"worker"}}}),
        ];
        let input: String = reqs
            .iter()
            .map(|r| format!("{}\n", serde_json::to_string(r).unwrap()))
            .collect();

        let mut output = Vec::new();
        serve_stdio(
            Cursor::new(input.as_bytes()),
            &mut output,
            root.to_path_buf(),
            graph_path,
        )
        .unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();

        assert_eq!(lines.len(), 5);
        assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 11);
        assert_eq!(lines[2]["result"]["isError"], false);
        assert_eq!(
            lines[3]["result"]["structuredContent"]["callers"][0]["node"]["label"],
            "entry"
        );
        assert_eq!(lines[4]["result"]["isError"], false);
    }
}
