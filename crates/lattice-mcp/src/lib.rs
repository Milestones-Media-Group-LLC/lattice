pub mod http;

pub use http::{McpHttpConfig, McpHttpServer, DEFAULT_MAX_CONNECTIONS};

use anyhow::{anyhow, Result};
use lattice_core::{
    contract_version_satisfies, ServiceBoundary, ServiceDescriptor, ServiceKind,
    GRAPH_SCHEMA_VERSION,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, ErrorKind, Read, Write};
use std::sync::Arc;

const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";

/// Maximum byte length allowed for a single stdio JSON-RPC line or HTTP request body (16 MiB).
pub(crate) const MAX_STDIO_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Maximum reusable buffer capacity retained across stdio JSON-RPC requests (64 KiB).
const STDIO_BUFFER_RETAIN_BYTES: usize = 64 * 1024;

/// Metadata and JSON schema describing a single MCP tool exposed by a module.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Composable L1 tool module mounted into [`McpServer`].
pub trait McpToolModule: Send + Sync {
    fn descriptor(&self) -> ServiceDescriptor;
    fn tools(&self) -> Vec<ToolSpec>;
    fn call(&self, name: &str, args: &Value) -> Result<Value>;
}

/// Pure L1 composable stdio JSON-RPC 2.0 MCP router.
#[derive(Default)]
pub struct McpServer {
    modules: Vec<Arc<dyn McpToolModule>>,
    routes: BTreeMap<String, usize>,
    specs: BTreeMap<String, ToolSpec>,
    module_descriptors: Vec<ServiceDescriptor>,
}

impl McpServer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Service descriptor identifying this MCP stdio transport instance.
    pub fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "transport.mcp.stdio".to_string(),
            kind: ServiceKind::Transport,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 0,
            capabilities: self.specs.keys().cloned().collect(),
        }
    }

    /// Service descriptor identifying this MCP HTTP/SSE transport instance.
    pub fn http_descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "transport.mcp.http".to_string(),
            kind: ServiceKind::Transport,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 5,
            capabilities: vec!["http".into(), "sse".into(), "jsonrpc".into()],
        }
    }

    /// Register a tool module after validating its contract version, ID uniqueness,
    /// and non-overlapping tool names.
    pub fn register(&mut self, module: Arc<dyn McpToolModule>) -> Result<()> {
        let desc = module.descriptor();
        if desc.id.trim().is_empty() {
            return Err(anyhow!("MCP module descriptor id must not be empty"));
        }
        if !contract_version_satisfies(GRAPH_SCHEMA_VERSION, &desc.contract_req) {
            return Err(anyhow!(
                "MCP module '{}' requires schema contract '{}', incompatible with '{}'",
                desc.id,
                desc.contract_req,
                GRAPH_SCHEMA_VERSION
            ));
        }
        if self.module_descriptors.iter().any(|d| d.id == desc.id) {
            return Err(anyhow!("duplicate MCP module descriptor id '{}'", desc.id));
        }

        let tools = module.tools();
        let mut seen_in_module = BTreeSet::new();
        for spec in &tools {
            if spec.name.trim().is_empty() {
                return Err(anyhow!(
                    "MCP module '{}' registered a tool with an empty name",
                    desc.id
                ));
            }
            if !seen_in_module.insert(spec.name.clone()) {
                return Err(anyhow!(
                    "MCP module '{}' declared duplicate tool name '{}'",
                    desc.id,
                    spec.name
                ));
            }
            if self.routes.contains_key(&spec.name) {
                return Err(anyhow!(
                    "duplicate MCP tool name '{}' from module '{}'",
                    spec.name,
                    desc.id
                ));
            }
        }

        let idx = self.modules.len();
        self.modules.push(module);
        self.module_descriptors.push(desc);
        for spec in tools {
            self.routes.insert(spec.name.clone(), idx);
            self.specs.insert(spec.name.clone(), spec);
        }
        Ok(())
    }

    /// Builder convenience for registering a module fluently.
    pub fn with_module(mut self, module: Arc<dyn McpToolModule>) -> Result<Self> {
        self.register(module)?;
        Ok(self)
    }

    /// Return registered module descriptors in registration order.
    pub fn descriptors(&self) -> &[ServiceDescriptor] {
        &self.module_descriptors
    }

    /// Return deterministic JSON tool definitions sorted by tool name (`INV-02`).
    pub fn tool_list(&self) -> Vec<Value> {
        self.specs
            .values()
            .map(|spec| {
                json!({
                    "name": spec.name,
                    "description": spec.description,
                    "inputSchema": spec.input_schema,
                })
            })
            .collect()
    }

    /// Route a tool call through the owning module wrapped in [`ServiceBoundary::run`].
    pub fn call_tool(&self, name: &str, args: &Value) -> Result<Value> {
        let Some(&idx) = self.routes.get(name) else {
            return Err(anyhow!("unknown tool '{name}'"));
        };
        let module = &self.modules[idx];
        let mod_desc = &self.module_descriptors[idx];
        match ServiceBoundary::run(&mod_desc.id, None, || module.call(name, args)) {
            Ok(payload) => Ok(payload),
            Err(diag) => Err(anyhow!("{}", diag.message)),
        }
    }

    /// Dispatch a single parsed JSON-RPC 2.0 request object (`Ok(None)` for notifications).
    pub fn handle_jsonrpc(&self, req: &Value) -> Result<Option<Value>> {
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        if id.is_none() || id.as_ref() == Some(&Value::Null) {
            return Ok(None);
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
                "result": { "tools": self.tool_list() }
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
                match self.call_tool(name, &args) {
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

        Ok(Some(response))
    }

    /// Native stdio JSON-RPC 2.0 MCP server loop.
    pub fn serve_stdio<R: BufRead, W: Write>(&self, reader: R, writer: W) -> Result<()> {
        self.serve_stdio_with_max_line_bytes(reader, writer, MAX_STDIO_LINE_BYTES)
    }

    fn serve_stdio_with_max_line_bytes<R: BufRead, W: Write>(
        &self,
        mut reader: R,
        mut writer: W,
        max_line_bytes: usize,
    ) -> Result<()> {
        let mut buf = Vec::new();
        loop {
            reset_line_buffer(&mut buf);
            let limit = max_line_bytes.saturating_add(1) as u64;
            let n = (&mut reader).take(limit).read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            if buf.len() > max_line_bytes && !buf.ends_with(b"\n") {
                reset_line_buffer(&mut buf);
                drain_until_newline(&mut reader)?;
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32600,
                        "message": format!(
                            "invalid request: line exceeds maximum size of {max_line_bytes} bytes"
                        )
                    }
                });
                write_json_line(&mut writer, &err)?;
                continue;
            }

            let line = match std::str::from_utf8(&buf) {
                Ok(s) => s,
                Err(e) => {
                    let err = json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": format!("parse error: invalid UTF-8: {e}") }
                    });
                    write_json_line(&mut writer, &err)?;
                    continue;
                }
            };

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

            reset_line_buffer(&mut buf);

            if let Some(response) = self.handle_jsonrpc(&req)? {
                write_json_line(&mut writer, &response)?;
            }
        }

        Ok(())
    }
}

fn reset_line_buffer(buf: &mut Vec<u8>) {
    buf.clear();
    if buf.capacity() > STDIO_BUFFER_RETAIN_BYTES {
        buf.shrink_to(STDIO_BUFFER_RETAIN_BYTES);
    }
}

fn drain_until_newline<R: BufRead>(reader: &mut R) -> std::io::Result<()> {
    loop {
        let available = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            return Ok(());
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            reader.consume(pos + 1);
            return Ok(());
        }
        let len = available.len();
        reader.consume(len);
    }
}

fn write_json_line<W: Write>(writer: &mut W, value: &Value) -> Result<()> {
    serde_json::to_writer(&mut *writer, value)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

/// Extract a non-empty required string argument from an MCP tool `arguments` object.
pub fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("missing required string argument '{key}'"))
}

/// Extract an optional non-empty string argument from an MCP tool `arguments` object.
pub fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
}

/// Extract an optional unsigned integer argument, falling back to `default`.
pub fn opt_usize(args: &Value, key: &str, default: usize) -> usize {
    args.get(key)
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .unwrap_or(default)
}

/// Extract an optional boolean argument, falling back to `default`.
pub fn opt_bool(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct StubModule {
        desc: ServiceDescriptor,
        tools: Vec<ToolSpec>,
        panic_on_tool: Option<String>,
    }

    impl StubModule {
        fn new(id: &str, contract_req: &str, tool_names: &[&str]) -> Self {
            Self {
                desc: ServiceDescriptor {
                    id: id.to_string(),
                    kind: ServiceKind::Transport,
                    version: "0.1.0".to_string(),
                    contract_req: contract_req.to_string(),
                    priority: 10,
                    capabilities: tool_names.iter().map(|s| (*s).to_string()).collect(),
                },
                tools: tool_names
                    .iter()
                    .map(|name| ToolSpec {
                        name: (*name).to_string(),
                        description: format!("Stub tool {name}"),
                        input_schema: json!({
                            "type": "object",
                            "properties": { "symbol": { "type": "string" } }
                        }),
                    })
                    .collect(),
                panic_on_tool: None,
            }
        }

        fn panicking(mut self, tool: &str) -> Self {
            self.panic_on_tool = Some(tool.to_string());
            self
        }
    }

    impl McpToolModule for StubModule {
        fn descriptor(&self) -> ServiceDescriptor {
            self.desc.clone()
        }

        fn tools(&self) -> Vec<ToolSpec> {
            self.tools.clone()
        }

        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if self.panic_on_tool.as_deref() == Some(name) {
                panic!("simulated module panic in {name}");
            }
            if name == "alpha_fail" {
                return Err(anyhow!("explicit module error"));
            }
            let sym = req_str(args, "symbol")?;
            Ok(json!({ "tool": name, "symbol": sym }))
        }
    }

    fn run_stdio(server: &McpServer, requests: &[Value]) -> Vec<Value> {
        let input: String = requests
            .iter()
            .map(|r| format!("{}\n", serde_json::to_string(r).unwrap()))
            .collect();
        let mut output = Vec::new();
        server
            .serve_stdio(Cursor::new(input.as_bytes()), &mut output)
            .unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn initialize_negotiation_and_deterministic_tool_list() {
        let mod_z = Arc::new(StubModule::new("mod.zeta", "^1.0", &["z_last", "m_middle"]));
        let mod_a = Arc::new(StubModule::new(
            "mod.alpha",
            "^1.0",
            &["a_first", "b_second"],
        ));

        let server = McpServer::new()
            .with_module(mod_z)
            .unwrap()
            .with_module(mod_a)
            .unwrap();

        assert_eq!(server.descriptors().len(), 2);
        assert_eq!(server.descriptor().kind, ServiceKind::Transport);

        let lines = run_stdio(
            &server,
            &[
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}),
                json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
                json!({"jsonrpc":"2.0","id":3,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}),
                json!({"jsonrpc":"2.0","id":4,"method":"ping"}),
                json!({"jsonrpc":"2.0","id":5,"method":"tools/list"}),
            ],
        );

        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(lines[1]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(lines[2]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(lines[3]["result"], json!({}));

        let names: Vec<&str> = lines[4]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["a_first", "b_second", "m_middle", "z_last"]);
    }

    #[test]
    fn rejects_duplicate_tool_names_duplicate_ids_and_bad_contracts() {
        let mut server = McpServer::new();
        server
            .register(Arc::new(StubModule::new(
                "mod.one",
                "^1.0",
                &["shared_tool"],
            )))
            .unwrap();

        // Duplicate tool name across modules must fail atomically.
        let dup_tool = Arc::new(StubModule::new(
            "mod.two",
            "^1.0",
            &["unique_tool", "shared_tool"],
        ));
        let err = server.register(dup_tool).unwrap_err();
        assert!(err.to_string().contains("duplicate MCP tool name"));
        assert_eq!(server.descriptors().len(), 1);
        assert_eq!(server.tool_list().len(), 1);

        // Duplicate module ID must fail.
        let dup_id = Arc::new(StubModule::new("mod.one", "^1.0", &["other_tool"]));
        let err = server.register(dup_id).unwrap_err();
        assert!(err
            .to_string()
            .contains("duplicate MCP module descriptor id"));

        // Incompatible contract requirement must fail.
        let bad_contract = Arc::new(StubModule::new("mod.future", "^2.0", &["future_tool"]));
        let err = server.register(bad_contract).unwrap_err();
        assert!(err.to_string().contains("incompatible"));

        // Duplicate tool within the same module must fail.
        let intra_dup = Arc::new(StubModule::new(
            "mod.intra",
            "^1.0",
            &["dup_local", "dup_local"],
        ));
        let err = server.register(intra_dup).unwrap_err();
        assert!(err.to_string().contains("duplicate tool name"));
        assert_eq!(server.descriptors().len(), 1);
    }

    #[test]
    fn fault_isolation_contains_panics_and_keeps_stdio_loop_alive() {
        let panicking_mod = Arc::new(
            StubModule::new("mod.panicker", "^1.0", &["boom_tool"]).panicking("boom_tool"),
        );
        let healthy_mod = Arc::new(StubModule::new(
            "mod.healthy",
            "^1.0",
            &["ok_tool", "alpha_fail"],
        ));

        let server = McpServer::new()
            .with_module(panicking_mod)
            .unwrap()
            .with_module(healthy_mod)
            .unwrap();

        let raw_input = [
            // Notification (no id) must be ignored silently.
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_string(),
            // Parse error must yield -32700 and continue loop.
            "{not valid json".to_string(),
            // Panicking tool must be contained by ServiceBoundary -> isError: true.
            serde_json::to_string(&json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": { "name": "boom_tool", "arguments": { "symbol": "x" } }
            }))
            .unwrap(),
            // Explicit module error -> isError: true.
            serde_json::to_string(&json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": { "name": "alpha_fail", "arguments": {} }
            }))
            .unwrap(),
            // Subsequent healthy tool call must still succeed!
            serde_json::to_string(&json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": { "name": "ok_tool", "arguments": { "symbol": "worker" } }
            }))
            .unwrap(),
            // Unknown method -> -32601.
            serde_json::to_string(&json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "unknown/method"
            }))
            .unwrap(),
        ]
        .join("\n");

        let mut output = Vec::new();
        server
            .serve_stdio(Cursor::new(raw_input.as_bytes()), &mut output)
            .unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();

        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0]["error"]["code"], -32700);

        assert_eq!(lines[1]["id"], 10);
        assert_eq!(lines[1]["result"]["isError"], true);
        assert!(lines[1]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("simulated module panic"));

        assert_eq!(lines[2]["id"], 11);
        assert_eq!(lines[2]["result"]["isError"], true);
        assert!(lines[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("explicit module error"));

        assert_eq!(lines[3]["id"], 12);
        assert_eq!(lines[3]["result"]["isError"], false);
        assert_eq!(lines[3]["result"]["structuredContent"]["tool"], "ok_tool");
        assert_eq!(lines[3]["result"]["structuredContent"]["symbol"], "worker");

        assert_eq!(lines[4]["id"], 13);
        assert_eq!(lines[4]["error"]["code"], -32601);
    }

    #[test]
    fn json_argument_helpers_handle_present_missing_and_empty_values() {
        let args = json!({
            "symbol": "Engine",
            "empty": "",
            "limit": 42,
            "flag": true
        });

        assert_eq!(req_str(&args, "symbol").unwrap(), "Engine");
        assert!(req_str(&args, "empty").is_err());
        assert!(req_str(&args, "missing").is_err());

        assert_eq!(opt_str(&args, "symbol"), Some("Engine"));
        assert_eq!(opt_str(&args, "empty"), None);
        assert_eq!(opt_str(&args, "missing"), None);

        assert_eq!(opt_usize(&args, "limit", 10), 42);
        assert_eq!(opt_usize(&args, "missing", 10), 10);

        assert!(opt_bool(&args, "flag", false));
        assert!(!opt_bool(&args, "missing", false));
    }

    #[test]
    fn handle_jsonrpc_and_http_descriptor_match_contract() {
        let mod_a = Arc::new(StubModule::new("mod.a", "^1.0", &["alpha_tool"]));
        let server = McpServer::new().with_module(mod_a).unwrap();

        let desc = server.http_descriptor();
        assert_eq!(desc.id, "transport.mcp.http");
        assert_eq!(desc.kind, ServiceKind::Transport);
        assert_eq!(desc.priority, 5);
        assert_eq!(
            desc.capabilities,
            vec!["http".to_string(), "sse".to_string(), "jsonrpc".to_string()]
        );

        assert!(server
            .handle_jsonrpc(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .unwrap()
            .is_none());
        assert!(server
            .handle_jsonrpc(&json!({"jsonrpc": "2.0", "id": null, "method": "ping"}))
            .unwrap()
            .is_none());

        let ping = server
            .handle_jsonrpc(&json!({"jsonrpc": "2.0", "id": 7, "method": "ping"}))
            .unwrap()
            .unwrap();
        assert_eq!(ping["id"], 7);
        assert_eq!(ping["result"], json!({}));

        let call = server
            .handle_jsonrpc(&json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": { "name": "alpha_tool", "arguments": { "symbol": "foo" } }
            }))
            .unwrap()
            .unwrap();
        assert_eq!(call["result"]["isError"], false);
        assert_eq!(call["result"]["structuredContent"]["symbol"], "foo");
    }

    #[test]
    fn stdio_accepts_line_at_exact_limit_with_and_without_newline() {
        let server = McpServer::new();
        let req = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let pad_len = MAX_STDIO_LINE_BYTES - req.len();

        // Exact limit at EOF without trailing newline.
        let mut exact_eof = vec![b' '; pad_len];
        exact_eof.extend_from_slice(req.as_bytes());
        assert_eq!(exact_eof.len(), MAX_STDIO_LINE_BYTES);

        let mut out_eof = Vec::new();
        server
            .serve_stdio(Cursor::new(&exact_eof), &mut out_eof)
            .unwrap();
        let lines_eof: Vec<Value> = String::from_utf8(out_eof)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines_eof.len(), 1);
        assert_eq!(lines_eof[0]["id"], 1);
        assert_eq!(lines_eof[0]["result"], json!({}));

        // Exact limit with trailing newline.
        exact_eof.push(b'\n');
        let mut out_nl = Vec::new();
        server
            .serve_stdio(Cursor::new(&exact_eof), &mut out_nl)
            .unwrap();
        let lines_nl: Vec<Value> = String::from_utf8(out_nl)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines_nl.len(), 1);
        assert_eq!(lines_nl[0]["id"], 1);
        assert_eq!(lines_nl[0]["result"], json!({}));
    }

    #[test]
    fn stdio_rejects_oversized_line_without_newline() {
        let server = McpServer::new();
        let req = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let mut oversized = vec![b' '; MAX_STDIO_LINE_BYTES + 1 - req.len()];
        oversized.extend_from_slice(req.as_bytes());
        assert_eq!(oversized.len(), MAX_STDIO_LINE_BYTES + 1);

        let mut output = Vec::new();
        server
            .serve_stdio(Cursor::new(&oversized), &mut output)
            .unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["id"], Value::Null);
        assert_eq!(lines[0]["error"]["code"], -32600);
        assert!(lines[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("exceeds maximum size"));
        assert!(lines[0].get("result").is_none());
    }

    #[test]
    fn stdio_rejects_oversized_line_with_newline_and_serves_next_request() {
        let server = McpServer::new();
        let req_oversized = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let req_next = r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;

        let mut input = vec![b' '; MAX_STDIO_LINE_BYTES + 1024];
        input.extend_from_slice(req_oversized.as_bytes());
        input.push(b'\n');
        input.extend_from_slice(req_next.as_bytes());
        input.push(b'\n');

        let mut output = Vec::new();
        server
            .serve_stdio(Cursor::new(&input), &mut output)
            .unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["id"], Value::Null);
        assert_eq!(lines[0]["error"]["code"], -32600);
        assert!(lines[0].get("result").is_none());

        assert_eq!(lines[1]["id"], 2);
        assert_eq!(lines[1]["result"], json!({}));
    }

    #[test]
    fn stdio_rejects_multibyte_utf8_split_at_cap_as_oversized() {
        let server = McpServer::new();
        let limit = 64usize;
        // Place a 4-byte UTF-8 emoji starting at byte 62 so byte 64 splits it mid-codepoint.
        let mut input = vec![b' '; limit - 2];
        input.extend_from_slice("🦀".as_bytes());
        input.push(b'\n');

        let mut output = Vec::new();
        server
            .serve_stdio_with_max_line_bytes(Cursor::new(&input), &mut output, limit)
            .unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["error"]["code"], -32600);
        assert!(lines[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("exceeds maximum size"));
    }

    #[test]
    fn reset_line_buffer_shrinks_oversized_capacity() {
        let mut buf = Vec::with_capacity(STDIO_BUFFER_RETAIN_BYTES * 4);
        buf.extend_from_slice(&vec![b'x'; STDIO_BUFFER_RETAIN_BYTES * 2]);
        assert!(buf.capacity() > STDIO_BUFFER_RETAIN_BYTES);

        reset_line_buffer(&mut buf);
        assert!(buf.is_empty());
        assert!(buf.capacity() <= STDIO_BUFFER_RETAIN_BYTES);
    }
}
