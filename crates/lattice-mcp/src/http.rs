use crate::{McpServer, MAX_STDIO_LINE_BYTES};
use anyhow::{anyhow, bail, Context, Result};
use lattice_core::ServiceBoundary;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_HEADER_COUNT: usize = 128;
const MAX_BODY_BYTES: usize = MAX_STDIO_LINE_BYTES;

/// Default maximum number of concurrent HTTP connections handled by [`McpHttpServer`].
pub const DEFAULT_MAX_CONNECTIONS: usize = 32;

/// Configuration for [`McpHttpServer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpHttpConfig {
    pub bind_addr: String,
    pub auth_token: Option<String>,
    pub cors_origin: Option<String>,
    pub allow_unauthenticated_loopback: bool,
    pub max_connections: usize,
}

impl Default for McpHttpConfig {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:8787".to_string(),
            auth_token: None,
            cors_origin: None,
            allow_unauthenticated_loopback: false,
            max_connections: DEFAULT_MAX_CONNECTIONS,
        }
    }
}

impl McpHttpConfig {
    fn effective_auth_token(&self) -> Option<&str> {
        self.auth_token.as_deref().filter(|t| !t.trim().is_empty())
    }

    /// Validates that authentication and concurrency settings are safe before binding.
    pub fn validate(&self) -> Result<()> {
        if self.max_connections == 0 {
            bail!("max_connections must be at least 1");
        }
        if self.effective_auth_token().is_some() {
            return Ok(());
        }
        if !self.allow_unauthenticated_loopback {
            bail!(
                "MCP HTTP server requires a non-empty auth_token; pass --auth-token or explicitly opt in with --allow-unauthenticated-loopback on 127.0.0.1 or ::1"
            );
        }
        if !bind_addr_is_loopback(&self.bind_addr) {
            bail!(
                "allow_unauthenticated_loopback is only permitted for loopback bind addresses (127.0.0.1 or ::1)"
            );
        }
        Ok(())
    }
}

fn is_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4 == Ipv4Addr::LOCALHOST,
        IpAddr::V6(v6) => v6 == Ipv6Addr::LOCALHOST,
    }
}

fn bind_addr_is_loopback(bind_addr: &str) -> bool {
    if let Ok(addr) = bind_addr.parse::<SocketAddr>() {
        return is_loopback_ip(addr.ip());
    }
    let Ok(addrs) = bind_addr.to_socket_addrs() else {
        return false;
    };
    let mut saw_any = false;
    for addr in addrs {
        saw_any = true;
        if !is_loopback_ip(addr.ip()) {
            return false;
        }
    }
    saw_any
}

struct ConnectionSlotGuard {
    active: Arc<AtomicUsize>,
}

impl ConnectionSlotGuard {
    fn try_acquire(active: &Arc<AtomicUsize>, max_connections: usize) -> Option<Self> {
        let mut current = active.load(Ordering::Acquire);
        loop {
            if current >= max_connections {
                return None;
            }
            match active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(Self {
                        active: Arc::clone(active),
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }
}

impl Drop for ConnectionSlotGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Pure `std::net` HTTP/1.1 + SSE transport wrapping [`McpServer`].
///
/// `GET /sse` emits `event: endpoint` (`/mcp`) and `event: ready` events and closes
/// cleanly with `Connection: close` so clients and tests receive immediate EOF.
pub struct McpHttpServer {
    server: Arc<McpServer>,
    config: McpHttpConfig,
}

impl McpHttpServer {
    pub fn new(server: Arc<McpServer>, config: McpHttpConfig) -> Self {
        Self { server, config }
    }

    pub fn bind(&self) -> Result<(TcpListener, SocketAddr)> {
        self.config.validate()?;
        let listener = TcpListener::bind(&self.config.bind_addr).with_context(|| {
            format!(
                "failed to bind MCP HTTP server on '{}'",
                self.config.bind_addr
            )
        })?;
        let addr = listener.local_addr()?;
        if self.config.effective_auth_token().is_none() && !is_loopback_ip(addr.ip()) {
            bail!(
                "allow_unauthenticated_loopback is only permitted for loopback bind addresses (127.0.0.1 or ::1)"
            );
        }
        Ok((listener, addr))
    }

    pub fn serve_until(&self, listener: TcpListener, shutdown: Arc<AtomicBool>) -> Result<()> {
        self.config.validate()?;
        listener.set_nonblocking(true)?;
        let active_connections = Arc::new(AtomicUsize::new(0));
        while !shutdown.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _peer)) => {
                    if stream.set_nonblocking(false).is_err() {
                        continue;
                    }
                    let Some(slot_guard) = ConnectionSlotGuard::try_acquire(
                        &active_connections,
                        self.config.max_connections,
                    ) else {
                        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                        let body = br#"{"error":"service_unavailable","message":"too many concurrent connections"}"#;
                        let _ = write_http_response(
                            &mut stream,
                            503,
                            "Service Unavailable",
                            Some("application/json"),
                            body,
                            self.config.cors_origin.as_deref(),
                        );
                        let _ = stream.shutdown(std::net::Shutdown::Write);
                        let _ = stream.set_nonblocking(true);
                        let mut drain = [0u8; 1024];
                        while matches!(stream.read(&mut drain), Ok(n) if n > 0) {}
                        continue;
                    };
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    let server = Arc::clone(&self.server);
                    let config = self.config.clone();
                    let _ = thread::Builder::new()
                        .name("lattice-mcp-http".to_string())
                        .spawn(move || {
                            let _slot_guard = slot_guard;
                            let _ = ServiceBoundary::run("transport.mcp.http", None, || {
                                handle_connection(stream, &server, &config)
                            });
                        });
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(15));
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            }
        }
        Ok(())
    }

    pub fn serve(&self) -> Result<()> {
        let (listener, _addr) = self.bind()?;
        let shutdown = Arc::new(AtomicBool::new(false));
        self.serve_until(listener, shutdown)
    }
}

struct HttpRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

enum ParseRequestOutcome {
    Eof,
    Request(HttpRequest),
    ErrorResponse {
        status: u16,
        reason: &'static str,
        message: String,
    },
}

fn handle_connection(stream: TcpStream, server: &McpServer, config: &McpHttpConfig) -> Result<()> {
    let mut reader = BufReader::new(stream);
    let req = match read_http_request(&mut reader) {
        Ok(ParseRequestOutcome::Eof) => return Ok(()),
        Ok(ParseRequestOutcome::ErrorResponse {
            status,
            reason,
            message,
        }) => {
            let mut stream = reader.into_inner();
            let body = serde_json::to_vec(&json!({
                "error": reason.to_ascii_lowercase().replace(' ', "_"),
                "message": message,
            }))?;
            return write_http_response(
                &mut stream,
                status,
                reason,
                Some("application/json"),
                &body,
                config.cors_origin.as_deref(),
            );
        }
        Ok(ParseRequestOutcome::Request(req)) => req,
        Err(err) => {
            let mut stream = reader.into_inner();
            let body = serde_json::to_vec(&json!({
                "error": "bad_request",
                "message": err.to_string(),
            }))?;
            return write_http_response(
                &mut stream,
                400,
                "Bad Request",
                Some("application/json"),
                &body,
                config.cors_origin.as_deref(),
            );
        }
    };

    let mut stream = reader.into_inner();
    let cors = config.cors_origin.as_deref();

    match (req.method.as_str(), req.path.as_str()) {
        ("OPTIONS", _) => write_http_response(&mut stream, 204, "No Content", None, &[], cors),
        ("GET", "/health") => {
            let body = serde_json::to_vec(&json!({
                "status": "ok",
                "service": "lattice-mcp",
                "transport": "http",
                "tools": server.tool_list().len(),
            }))?;
            write_http_response(
                &mut stream,
                200,
                "OK",
                Some("application/json"),
                &body,
                cors,
            )
        }
        ("POST", "/mcp") | ("POST", "/rpc") => {
            if !is_authorized(
                &req.headers,
                config.effective_auth_token(),
                config.allow_unauthenticated_loopback,
            ) {
                let body = serde_json::to_vec(&json!({
                    "error": "unauthorized",
                    "message": "missing or invalid bearer token",
                }))?;
                return write_http_response(
                    &mut stream,
                    401,
                    "Unauthorized",
                    Some("application/json"),
                    &body,
                    cors,
                );
            }

            let rpc_req: Value = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(e) => {
                    let err_body = serde_json::to_vec(&json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": format!("parse error: {e}") }
                    }))?;
                    return write_http_response(
                        &mut stream,
                        200,
                        "OK",
                        Some("application/json"),
                        &err_body,
                        cors,
                    );
                }
            };

            match server.handle_jsonrpc(&rpc_req)? {
                Some(resp) => {
                    let body = serde_json::to_vec(&resp)?;
                    write_http_response(
                        &mut stream,
                        200,
                        "OK",
                        Some("application/json"),
                        &body,
                        cors,
                    )
                }
                None => {
                    let body = serde_json::to_vec(&json!({ "status": "accepted" }))?;
                    write_http_response(
                        &mut stream,
                        202,
                        "Accepted",
                        Some("application/json"),
                        &body,
                        cors,
                    )
                }
            }
        }
        ("GET", "/sse") => {
            if !is_authorized(
                &req.headers,
                config.effective_auth_token(),
                config.allow_unauthenticated_loopback,
            ) {
                let body = serde_json::to_vec(&json!({
                    "error": "unauthorized",
                    "message": "missing or invalid bearer token",
                }))?;
                return write_http_response(
                    &mut stream,
                    401,
                    "Unauthorized",
                    Some("application/json"),
                    &body,
                    cors,
                );
            }

            write_sse_stream(&mut stream, server.tool_list().len(), cors)
        }
        _ => {
            let body = serde_json::to_vec(&json!({
                "error": "not_found",
                "message": format!("unknown route {} {}", req.method, req.path),
            }))?;
            write_http_response(
                &mut stream,
                404,
                "Not Found",
                Some("application/json"),
                &body,
                cors,
            )
        }
    }
}

fn read_http_request(reader: &mut BufReader<TcpStream>) -> Result<ParseRequestOutcome> {
    let mut header_bytes = 0usize;
    let request_line_bytes = loop {
        let Some(raw_line) = read_bounded_line(reader, MAX_HEADER_BYTES - header_bytes)? else {
            return Ok(ParseRequestOutcome::Eof);
        };
        header_bytes += raw_line.len();
        if !trim_crlf(&raw_line).is_empty() {
            break raw_line;
        }
        if header_bytes >= MAX_HEADER_BYTES {
            return Ok(ParseRequestOutcome::ErrorResponse {
                status: 400,
                reason: "Bad Request",
                message: "empty HTTP request".to_string(),
            });
        }
    };

    let Ok(request_line) = std::str::from_utf8(trim_crlf(&request_line_bytes)) else {
        return Ok(ParseRequestOutcome::ErrorResponse {
            status: 400,
            reason: "Bad Request",
            message: "invalid UTF-8 in request line".to_string(),
        });
    };

    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(raw_target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Ok(ParseRequestOutcome::ErrorResponse {
            status: 400,
            reason: "Bad Request",
            message: "malformed HTTP request line".to_string(),
        });
    };

    if !version.starts_with("HTTP/") {
        return Ok(ParseRequestOutcome::ErrorResponse {
            status: 400,
            reason: "Bad Request",
            message: format!("unsupported HTTP version '{version}'"),
        });
    }

    let path = raw_target
        .split_once('?')
        .map(|(p, _)| p)
        .unwrap_or(raw_target)
        .to_string();
    let method = method.to_ascii_uppercase();

    let mut headers = BTreeMap::new();
    loop {
        let remaining = MAX_HEADER_BYTES.saturating_sub(header_bytes);
        if remaining == 0 {
            return Ok(ParseRequestOutcome::ErrorResponse {
                status: 431,
                reason: "Request Header Fields Too Large",
                message: "HTTP headers exceed 64 KiB limit".to_string(),
            });
        }
        let Some(raw_line) = read_bounded_line(reader, remaining)? else {
            return Ok(ParseRequestOutcome::ErrorResponse {
                status: 400,
                reason: "Bad Request",
                message: "unexpected EOF while reading headers".to_string(),
            });
        };
        header_bytes += raw_line.len();

        let Ok(line) = std::str::from_utf8(trim_crlf(&raw_line)) else {
            return Ok(ParseRequestOutcome::ErrorResponse {
                status: 400,
                reason: "Bad Request",
                message: "invalid UTF-8 in HTTP header".to_string(),
            });
        };
        if line.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADER_COUNT {
            return Ok(ParseRequestOutcome::ErrorResponse {
                status: 431,
                reason: "Request Header Fields Too Large",
                message: "too many HTTP headers".to_string(),
            });
        }
        let Some((name, val)) = line.split_once(':') else {
            return Ok(ParseRequestOutcome::ErrorResponse {
                status: 400,
                reason: "Bad Request",
                message: "malformed HTTP header".to_string(),
            });
        };
        let key = name.trim().to_ascii_lowercase();
        let val = val.trim().to_string();
        if key == "content-length" {
            if let Some(prev) = headers.get(&key) {
                if prev != &val {
                    return Ok(ParseRequestOutcome::ErrorResponse {
                        status: 400,
                        reason: "Bad Request",
                        message: "conflicting Content-Length headers".to_string(),
                    });
                }
            }
        }
        headers.insert(key, val);
    }

    let is_chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));

    let body = if is_chunked {
        match read_chunked_body(reader)? {
            Ok(bytes) => bytes,
            Err(err_outcome) => return Ok(err_outcome),
        }
    } else if let Some(cl_str) = headers.get("content-length") {
        let Ok(content_len) = cl_str.parse::<usize>() else {
            return Ok(ParseRequestOutcome::ErrorResponse {
                status: 400,
                reason: "Bad Request",
                message: format!("invalid Content-Length '{cl_str}'"),
            });
        };
        if content_len > MAX_BODY_BYTES {
            return Ok(ParseRequestOutcome::ErrorResponse {
                status: 413,
                reason: "Payload Too Large",
                message: format!("payload exceeds {MAX_BODY_BYTES} bytes"),
            });
        }
        let mut buf = vec![0u8; content_len];
        if content_len > 0 {
            if let Err(e) = reader.read_exact(&mut buf) {
                return Ok(ParseRequestOutcome::ErrorResponse {
                    status: 400,
                    reason: "Bad Request",
                    message: format!("incomplete request body: {e}"),
                });
            }
        }
        buf
    } else {
        Vec::new()
    };

    Ok(ParseRequestOutcome::Request(HttpRequest {
        method,
        path,
        headers,
        body,
    }))
}

fn read_chunked_body(
    reader: &mut BufReader<TcpStream>,
) -> Result<std::result::Result<Vec<u8>, ParseRequestOutcome>> {
    let mut body = Vec::new();
    loop {
        let Some(raw_size_line) = read_bounded_line(reader, MAX_HEADER_BYTES)? else {
            return Ok(Err(ParseRequestOutcome::ErrorResponse {
                status: 400,
                reason: "Bad Request",
                message: "unexpected EOF in chunked body".to_string(),
            }));
        };
        let Ok(size_str) = std::str::from_utf8(trim_crlf(&raw_size_line)) else {
            return Ok(Err(ParseRequestOutcome::ErrorResponse {
                status: 400,
                reason: "Bad Request",
                message: "invalid UTF-8 in chunk size".to_string(),
            }));
        };
        let hex_part = size_str.split(';').next().unwrap_or("").trim();
        let Ok(chunk_size) = usize::from_str_radix(hex_part, 16) else {
            return Ok(Err(ParseRequestOutcome::ErrorResponse {
                status: 400,
                reason: "Bad Request",
                message: format!("invalid chunk size '{hex_part}'"),
            }));
        };
        if chunk_size == 0 {
            loop {
                let Some(trailer) = read_bounded_line(reader, MAX_HEADER_BYTES)? else {
                    break;
                };
                if trim_crlf(&trailer).is_empty() {
                    break;
                }
            }
            break;
        }
        if body.len().saturating_add(chunk_size) > MAX_BODY_BYTES {
            return Ok(Err(ParseRequestOutcome::ErrorResponse {
                status: 413,
                reason: "Payload Too Large",
                message: format!("payload exceeds {MAX_BODY_BYTES} bytes"),
            }));
        }
        let old_len = body.len();
        body.resize(old_len + chunk_size, 0);
        if let Err(e) = reader.read_exact(&mut body[old_len..]) {
            return Ok(Err(ParseRequestOutcome::ErrorResponse {
                status: 400,
                reason: "Bad Request",
                message: format!("incomplete chunked payload: {e}"),
            }));
        }
        let Some(crlf) = read_bounded_line(reader, 16)? else {
            return Ok(Err(ParseRequestOutcome::ErrorResponse {
                status: 400,
                reason: "Bad Request",
                message: "missing CRLF after chunk".to_string(),
            }));
        };
        if !trim_crlf(&crlf).is_empty() {
            return Ok(Err(ParseRequestOutcome::ErrorResponse {
                status: 400,
                reason: "Bad Request",
                message: "expected CRLF after chunk".to_string(),
            }));
        }
    }
    Ok(Ok(body))
}

fn read_bounded_line(
    reader: &mut BufReader<TcpStream>,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let available = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        if available.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            return Ok(Some(line));
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if line.len() + take > max_bytes {
                return Err(anyhow!("HTTP line exceeds {max_bytes} bytes"));
            }
            line.extend_from_slice(&available[..take]);
            reader.consume(take);
            return Ok(Some(line));
        }
        let len = available.len();
        if line.len() + len > max_bytes {
            return Err(anyhow!("HTTP line exceeds {max_bytes} bytes"));
        }
        line.extend_from_slice(available);
        reader.consume(len);
    }
}

fn trim_crlf(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && (bytes[end - 1] == b'\n' || bytes[end - 1] == b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for i in 0..max_len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

fn is_authorized(
    headers: &BTreeMap<String, String>,
    expected_token: Option<&str>,
    allow_unauthenticated_loopback: bool,
) -> bool {
    match expected_token.filter(|t| !t.trim().is_empty()) {
        None => allow_unauthenticated_loopback,
        Some(expected) => {
            let Some(auth) = headers.get("authorization") else {
                return false;
            };
            let Some(provided) = auth.strip_prefix("Bearer ") else {
                return false;
            };
            constant_time_eq(provided.as_bytes(), expected.as_bytes())
        }
    }
}

fn append_cors_headers(head: &mut String, cors_origin: Option<&str>) {
    if let Some(origin) = cors_origin {
        head.push_str(&format!("Access-Control-Allow-Origin: {origin}\r\n"));
        head.push_str("Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n");
        head.push_str("Access-Control-Allow-Headers: Content-Type, Authorization\r\n");
    }
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: Option<&str>,
    body: &[u8],
    cors_origin: Option<&str>,
) -> Result<()> {
    let mut head = format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\n");
    if status != 204 {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    if let Some(ct) = content_type {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    append_cors_headers(&mut head, cors_origin);
    head.push_str("\r\n");

    stream.write_all(head.as_bytes())?;
    if !body.is_empty() {
        stream.write_all(body)?;
    }
    stream.flush()?;
    Ok(())
}

fn write_sse_stream(
    stream: &mut TcpStream,
    tool_count: usize,
    cors_origin: Option<&str>,
) -> Result<()> {
    let mut head = String::from(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n",
    );
    append_cors_headers(&mut head, cors_origin);
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;

    let ready = json!({
        "service": "lattice-mcp",
        "tools": tool_count,
    });
    let events = format!(
        "event: endpoint\ndata: /mcp\n\nevent: ready\ndata: {}\n\n",
        ready
    );
    stream.write_all(events.as_bytes())?;
    stream.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{req_str, McpToolModule, ToolSpec};
    use lattice_core::{ServiceDescriptor, ServiceKind, GRAPH_SCHEMA_VERSION};

    struct HttpStubModule;

    impl McpToolModule for HttpStubModule {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor {
                id: "mod.http_stub".to_string(),
                kind: ServiceKind::Transport,
                version: "0.1.0".to_string(),
                contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
                priority: 10,
                capabilities: vec!["echo_symbol".to_string(), "boom_tool".to_string()],
            }
        }

        fn tools(&self) -> Vec<ToolSpec> {
            vec![
                ToolSpec {
                    name: "echo_symbol".to_string(),
                    description: "Echo a symbol name".to_string(),
                    input_schema: json!({
                        "type": "object",
                        "required": ["symbol"],
                        "properties": { "symbol": { "type": "string" } }
                    }),
                },
                ToolSpec {
                    name: "boom_tool".to_string(),
                    description: "Triggers a panic to verify ServiceBoundary containment"
                        .to_string(),
                    input_schema: json!({ "type": "object", "properties": {} }),
                },
            ]
        }

        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if name == "boom_tool" {
                panic!("simulated panic inside HTTP tool");
            }
            let symbol = req_str(args, "symbol")?;
            Ok(json!({ "symbol": symbol, "ok": true }))
        }
    }

    fn test_server() -> Arc<McpServer> {
        Arc::new(
            McpServer::new()
                .with_module(Arc::new(HttpStubModule))
                .unwrap(),
        )
    }

    fn send_http(addr: SocketAddr, raw_request: &str) -> (u16, BTreeMap<String, String>, String) {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(raw_request.as_bytes()).unwrap();
        stream.flush().unwrap();

        let mut raw_resp = String::new();
        stream.read_to_string(&mut raw_resp).unwrap();

        let (head, body) = raw_resp
            .split_once("\r\n\r\n")
            .expect("HTTP response should contain CRLF header separator");
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap();
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();

        let mut headers = BTreeMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        (status, headers, body.to_string())
    }

    fn post_json(
        addr: SocketAddr,
        path: &str,
        body: &str,
        extra_headers: &str,
    ) -> (u16, BTreeMap<String, String>, String) {
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_headers}\r\n{body}",
            body.len()
        );
        send_http(addr, &req)
    }

    #[test]
    fn http_server_handles_health_mcp_rpc_sse_cors_and_faults() {
        let mcp = test_server();
        let http = McpHttpServer::new(
            mcp,
            McpHttpConfig {
                bind_addr: "127.0.0.1:0".to_string(),
                auth_token: None,
                cors_origin: Some("https://lattice.local".to_string()),
                allow_unauthenticated_loopback: true,
                max_connections: DEFAULT_MAX_CONNECTIONS,
            },
        );
        let (listener, addr) = http.bind().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let handle = thread::spawn(move || http.serve_until(listener, shutdown_bg).unwrap());

        // 1. GET /health
        let (status, headers, body) = send_http(
            addr,
            &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
        );
        assert_eq!(status, 200);
        assert_eq!(
            headers
                .get("access-control-allow-origin")
                .map(String::as_str),
            Some("https://lattice.local")
        );
        let health: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(health["status"], "ok");
        assert_eq!(health["service"], "lattice-mcp");
        assert_eq!(health["transport"], "http");
        assert_eq!(health["tools"], 2);

        // 2. OPTIONS * preflight
        let (status, headers, body) =
            send_http(addr, &format!("OPTIONS * HTTP/1.1\r\nHost: {addr}\r\n\r\n"));
        assert_eq!(status, 204);
        assert!(body.is_empty());
        assert_eq!(
            headers
                .get("access-control-allow-origin")
                .map(String::as_str),
            Some("https://lattice.local")
        );
        assert_eq!(
            headers
                .get("access-control-allow-methods")
                .map(String::as_str),
            Some("GET, POST, OPTIONS")
        );
        assert_eq!(
            headers
                .get("access-control-allow-headers")
                .map(String::as_str),
            Some("Content-Type, Authorization")
        );

        // 3. POST /mcp (initialize) with query string stripped
        let init_req = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-06-18" }
        }))
        .unwrap();
        let (status, _, body) = post_json(addr, "/mcp?session=abc", &init_req, "");
        assert_eq!(status, 200);
        let init_resp: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(init_resp["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "lattice");

        // 4. POST /mcp (tools/list)
        let list_req = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }))
        .unwrap();
        let (status, _, body) = post_json(addr, "/mcp", &list_req, "");
        assert_eq!(status, 200);
        let list_resp: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(list_resp["result"]["tools"].as_array().unwrap().len(), 2);

        // 5. POST /mcp (tools/call) + /rpc alias
        let call_req = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "echo_symbol", "arguments": { "symbol": "QueryEngine" } }
        }))
        .unwrap();
        let (status, _, body) = post_json(addr, "/rpc", &call_req, "");
        assert_eq!(status, 200);
        let call_resp: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(call_resp["result"]["isError"], false);
        assert_eq!(
            call_resp["result"]["structuredContent"]["symbol"],
            "QueryEngine"
        );

        // 6. Panic inside tool contained by ServiceBoundary, server continues serving
        let boom_req = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "boom_tool", "arguments": {} }
        }))
        .unwrap();
        let (status, _, body) = post_json(addr, "/mcp", &boom_req, "");
        assert_eq!(status, 200);
        let boom_resp: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(boom_resp["result"]["isError"], true);

        // 7. JSON-RPC notification -> 202 Accepted & parse error -> -32700
        let notif = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .unwrap();
        let (status, _, _) = post_json(addr, "/mcp", &notif, "");
        assert_eq!(status, 202);

        let (status, _, body) = post_json(addr, "/mcp", "{bad json", "");
        assert_eq!(status, 200);
        let parse_err: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parse_err["error"]["code"], -32700);

        // 8. GET /sse
        let (status, headers, body) =
            send_http(addr, &format!("GET /sse HTTP/1.1\r\nHost: {addr}\r\n\r\n"));
        assert_eq!(status, 200);
        assert_eq!(
            headers.get("content-type").map(String::as_str),
            Some("text/event-stream")
        );
        assert!(body.contains("event: endpoint\ndata: /mcp\n\n"));
        assert!(body.contains("event: ready\ndata: "));
        assert!(body.contains("\"service\":\"lattice-mcp\""));

        // 9. Unknown route -> 404 & Oversized Content-Length -> 413
        let (status, _, _) = send_http(
            addr,
            &format!("GET /does-not-exist HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
        );
        assert_eq!(status, 404);

        let (status, _, _) = send_http(
            addr,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\n\r\n",
                MAX_BODY_BYTES + 1
            ),
        );
        assert_eq!(status, 413);

        shutdown.store(true, Ordering::Release);
        handle.join().unwrap();
    }

    #[test]
    fn http_server_enforces_bearer_auth_token_when_configured() {
        let mcp = test_server();
        let http = McpHttpServer::new(
            mcp,
            McpHttpConfig {
                bind_addr: "127.0.0.1:0".to_string(),
                auth_token: Some("secret".to_string()),
                cors_origin: None,
                allow_unauthenticated_loopback: false,
                max_connections: DEFAULT_MAX_CONNECTIONS,
            },
        );
        let (listener, addr) = http.bind().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let handle = thread::spawn(move || http.serve_until(listener, shutdown_bg).unwrap());

        // Health remains accessible without auth token.
        let (status, _, _) = send_http(
            addr,
            &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
        );
        assert_eq!(status, 200);

        let ping_req = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "ping"
        }))
        .unwrap();

        // Missing auth -> 401
        let (status, _, body) = post_json(addr, "/mcp", &ping_req, "");
        assert_eq!(status, 401);
        let err_json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(err_json["error"], "unauthorized");

        // Wrong auth on /rpc and /sse -> 401
        let (status, _, _) = post_json(addr, "/rpc", &ping_req, "Authorization: Bearer wrong\r\n");
        assert_eq!(status, 401);

        let (status, _, _) = send_http(
            addr,
            &format!("GET /sse HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer wrong\r\n\r\n"),
        );
        assert_eq!(status, 401);

        // Exact Bearer secret -> 200 OK (case-insensitive header name)
        let (status, _, body) =
            post_json(addr, "/mcp", &ping_req, "authorization: Bearer secret\r\n");
        assert_eq!(status, 200);
        let ping_resp: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(ping_resp["id"], 1);
        assert_eq!(ping_resp["result"], json!({}));

        let (status, _, body) = send_http(
            addr,
            &format!("GET /sse HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer secret\r\n\r\n"),
        );
        assert_eq!(status, 200);
        assert!(body.contains("event: endpoint\ndata: /mcp\n\n"));

        shutdown.store(true, Ordering::Release);
        handle.join().unwrap();
    }

    #[test]
    fn http_server_fails_closed_without_auth_token_or_on_non_loopback() {
        let mcp = test_server();

        // Default config (no token, loopback override disabled) fails fast on bind.
        let default_http = McpHttpServer::new(Arc::clone(&mcp), McpHttpConfig::default());
        assert!(default_http.bind().is_err());

        // Whitespace-only token also fails fast.
        let empty_tok_http = McpHttpServer::new(
            Arc::clone(&mcp),
            McpHttpConfig {
                bind_addr: "127.0.0.1:0".to_string(),
                auth_token: Some("   ".to_string()),
                ..McpHttpConfig::default()
            },
        );
        assert!(empty_tok_http.bind().is_err());

        // Non-loopback bind is rejected even with allow_unauthenticated_loopback = true.
        let non_loopback_http = McpHttpServer::new(
            Arc::clone(&mcp),
            McpHttpConfig {
                bind_addr: "0.0.0.0:0".to_string(),
                auth_token: None,
                allow_unauthenticated_loopback: true,
                ..McpHttpConfig::default()
            },
        );
        assert!(non_loopback_http.bind().is_err());

        // Non-loopback bind with a valid token is accepted.
        let non_loopback_with_token = McpHttpConfig {
            bind_addr: "0.0.0.0:8787".to_string(),
            auth_token: Some("strong-token".to_string()),
            allow_unauthenticated_loopback: false,
            ..McpHttpConfig::default()
        };
        assert!(non_loopback_with_token.validate().is_ok());

        // is_authorized fails closed when expected_token is None and override is false.
        let headers = BTreeMap::new();
        assert!(!is_authorized(&headers, None, false));
        assert!(is_authorized(&headers, None, true));

        // Constant-time equality checks.
        assert!(constant_time_eq(b"secret-token", b"secret-token"));
        assert!(!constant_time_eq(b"secret-token", b"secret-tokeN"));
        assert!(!constant_time_eq(b"secret-token", b"secret"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn http_server_caps_concurrent_connections_and_releases_slots() {
        let mcp = test_server();
        let http = McpHttpServer::new(
            mcp,
            McpHttpConfig {
                bind_addr: "127.0.0.1:0".to_string(),
                auth_token: Some("cap-secret".to_string()),
                cors_origin: None,
                allow_unauthenticated_loopback: false,
                max_connections: 2,
            },
        );
        let (listener, addr) = http.bind().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let handle = thread::spawn(move || http.serve_until(listener, shutdown_bg).unwrap());

        // Hold 2 connections open (partial HTTP request without final CRLF).
        let mut held1 = TcpStream::connect(addr).unwrap();
        held1.write_all(b"GET /health HTTP/1.1\r\n").unwrap();
        let mut held2 = TcpStream::connect(addr).unwrap();
        held2.write_all(b"GET /health HTTP/1.1\r\n").unwrap();

        // Wait briefly so the accept loop acquires both slots.
        thread::sleep(Duration::from_millis(60));

        // 3rd concurrent connection must receive 503 Service Unavailable with Connection: close.
        let (status, headers, body) = send_http(
            addr,
            &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
        );
        assert_eq!(status, 503);
        assert_eq!(headers.get("connection").map(String::as_str), Some("close"));
        assert!(body.contains("service_unavailable"));

        // Release held connections and verify slots are reclaimed.
        drop(held1);
        drop(held2);
        thread::sleep(Duration::from_millis(60));

        let (status, _, _) = send_http(
            addr,
            &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
        );
        assert_eq!(status, 200);

        // Verify a panic inside a tool handler also releases its slot via RAII guard.
        let boom_req = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": { "name": "boom_tool", "arguments": {} }
        }))
        .unwrap();
        let (status, _, _) = post_json(
            addr,
            "/mcp",
            &boom_req,
            "Authorization: Bearer cap-secret\r\n",
        );
        assert_eq!(status, 200);

        let (status, _, _) = send_http(
            addr,
            &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
        );
        assert_eq!(status, 200);

        shutdown.store(true, Ordering::Release);
        handle.join().unwrap();
    }
}
