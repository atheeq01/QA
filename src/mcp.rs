use crate::observability;
use crate::policy;
use crate::types::OutcomeSummaryInput;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

/// Pinned MCP protocol version supported by this S0/S4 server.
pub const MCP_PROTOCOL_VERSION: &str = "2025-11-25";

/// Maximum accepted single-line JSON-RPC message size in bytes (1 MiB).
const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Maximum accepted single-line JSON-RPC response from external MCP workers (16 MiB, allowing base64 PNGs).
pub(crate) const MAX_MCP_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// Default per-RPC deadline when reading a response line from an external MCP worker.
pub(crate) const DEFAULT_MCP_RESPONSE_TIMEOUT: Duration = Duration::from_secs(15);

const TOOL_EVALUATE_OUTCOMES: &str = "evaluate_outcomes";
const TOOL_MONITOR_START: &str = "monitor_start";
const TOOL_LOGS_READ: &str = "logs_read";
const TOOL_PROCESS_STATUS: &str = "process_status";
const TOOL_HEALTH_READ: &str = "health_read";
const TOOL_INCIDENTS_READ: &str = "incidents_read";
const TOOL_TRACE_READ: &str = "trace_read";
const TOOL_MONITOR_STOP: &str = "monitor_stop";

const ERR_PARSE_ERROR: i64 = -32700;
const ERR_INVALID_REQUEST: i64 = -32600;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_INVALID_PARAMS: i64 = -32602;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpServerGroup {
    Outcomes,
    Observability,
    Custom {
        group: crate::mcp_tools::McpGroup,
        scope: crate::mcp_tools::McpScope,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LifecycleState {
    Uninitialized,
    AwaitingInitializedNotification,
    Ready,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolCallParams {
    name: String,
    #[serde(default)]
    arguments: Option<Value>,
    #[serde(default, rename = "_meta")]
    _meta: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunIdArgs {
    #[serde(default)]
    run_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MonitorStopArgs {
    monitor_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LogsReadArgs {
    #[serde(default)]
    run_id: Option<String>,
    stream: String,
    #[serde(default)]
    cursor: u64,
    #[serde(default = "default_mcp_log_lines")]
    max_lines: usize,
    #[serde(default)]
    level: Option<String>,
}

fn default_mcp_log_lines() -> usize {
    50
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HealthReadArgs {
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TraceReadArgs {
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    step_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct JsonRpcSuccess<'a> {
    jsonrpc: &'static str,
    id: &'a Value,
    result: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcErrorBody<'a> {
    code: i64,
    message: &'a str,
}

#[derive(Debug, Serialize)]
struct JsonRpcError<'a> {
    jsonrpc: &'static str,
    id: &'a Value,
    error: JsonRpcErrorBody<'a>,
}

/// Runs the bounded MCP `2025-11-25` stdio server until clean EOF.
///
/// Stdout is strictly reserved for newline-delimited JSON-RPC 2.0 responses.
/// Safe diagnostics are written to stderr only.
#[derive(Clone, Debug)]
pub struct StdioToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Maximum total time allowed for `discover_stdio_tools` (handshake + all `tools/list` pages).
const DISCOVER_STDIO_TIMEOUT: Duration = Duration::from_secs(5);

/// Maximum number of `tools/list` pages followed via `nextCursor`.
const MAX_TOOLS_LIST_PAGES: usize = 32;

/// Maximum total number of tools collected by `discover_stdio_tools`.
const MAX_DISCOVERED_TOOLS: usize = 4096;

struct ChildReapGuard {
    child: Option<std::process::Child>,
}

impl ChildReapGuard {
    fn new(child: std::process::Child) -> Self {
        Self { child: Some(child) }
    }

    fn child_mut(&mut self) -> &mut std::process::Child {
        self.child
            .as_mut()
            .expect("child guard still holds child process")
    }

    fn reap(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ChildReapGuard {
    fn drop(&mut self) {
        self.reap();
    }
}

/// Spawns a stdio MCP server, performs `initialize` + `tools/list`, and reaps the child process.
pub fn discover_stdio_tools(
    command: &str,
    args: &[&str],
    cwd: &std::path::Path,
) -> Result<Vec<StdioToolInfo>, String> {
    discover_stdio_tools_with_timeout(command, args, cwd, DISCOVER_STDIO_TIMEOUT)
}

fn discover_stdio_tools_with_timeout(
    command: &str,
    args: &[&str],
    cwd: &std::path::Path,
    timeout: Duration,
) -> Result<Vec<StdioToolInfo>, String> {
    use std::process::{Command, Stdio};

    let mut cmd = Command::new(command);
    crate::runtime::apply_sanitized_env(&mut cmd);
    crate::runtime::hide_console(&mut cmd);
    let child = cmd
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn MCP server '{command}': {e}"))?;

    let mut child_guard = ChildReapGuard::new(child);
    let stdin = child_guard
        .child_mut()
        .stdin
        .take()
        .ok_or_else(|| "MCP server stdin unavailable".to_owned())?;
    let stdout = child_guard
        .child_mut()
        .stdout
        .take()
        .ok_or_else(|| "MCP server stdout unavailable".to_owned())?;

    let result = discover_tools_over_streams(stdin, stdout, timeout);
    child_guard.reap();
    result
}

fn discover_tools_over_streams<W: Write, R: Read + Send + 'static>(
    mut stdin: W,
    stdout: R,
    total_timeout: Duration,
) -> Result<Vec<StdioToolInfo>, String> {
    let deadline = std::time::Instant::now() + total_timeout;
    let reader = BoundedLineChannel::spawn(stdout, MAX_LINE_BYTES);

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "qa-forge", "version": env!("CARGO_PKG_VERSION") }
        }
    });
    write_json_line(&mut stdin, &init_req)
        .map_err(|e| format!("MCP initialize write failed: {e}"))?;

    let init_result = read_rpc_response(&reader, 1, "initialize", deadline, total_timeout)?;
    validate_initialize_result(&init_result)?;

    let initialized_notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    write_json_line(&mut stdin, &initialized_notif)
        .map_err(|e| format!("MCP initialized notification write failed: {e}"))?;

    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen_cursors = std::collections::HashSet::new();
    for next_id in (2_i64..).take(MAX_TOOLS_LIST_PAGES) {
        let params = match &cursor {
            Some(c) => json!({ "cursor": c }),
            None => json!({}),
        };
        let list_req = json!({
            "jsonrpc": "2.0",
            "id": next_id,
            "method": "tools/list",
            "params": params
        });
        write_json_line(&mut stdin, &list_req)
            .map_err(|e| format!("MCP tools/list write failed: {e}"))?;

        let result = read_rpc_response(&reader, next_id, "tools/list", deadline, total_timeout)?;

        let next_cursor = parse_tools_list_page(&result, &mut tools)?;
        match next_cursor {
            None => return Ok(tools),
            Some(c) => {
                if !seen_cursors.insert(c.clone()) {
                    return Err("MCP tools/list returned repeated nextCursor".into());
                }
                cursor = Some(c);
            }
        }
    }

    Err(format!(
        "MCP tools/list pagination exceeded maximum of {MAX_TOOLS_LIST_PAGES} pages"
    ))
}

fn read_rpc_response(
    reader: &BoundedLineChannel,
    expected_id: i64,
    method: &str,
    deadline: std::time::Instant,
    total_timeout: Duration,
) -> Result<Value, String> {
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(format!(
                "MCP {method} timed out after {} ms",
                total_timeout.as_millis()
            ));
        }

        let Some(line) = reader.read_line_timeout(remaining)? else {
            return Err(format!(
                "MCP server closed stdout before responding to {method}"
            ));
        };

        if line.trim().is_empty() {
            continue;
        }

        let msg: Value = serde_json::from_str(&line)
            .map_err(|e| format!("MCP server emitted invalid JSON during {method}: {e}"))?;
        let obj = msg.as_object().ok_or_else(|| {
            format!("MCP server emitted non-object JSON-RPC message during {method}")
        })?;

        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err(format!(
                "MCP server emitted invalid jsonrpc version during {method}"
            ));
        }

        match obj.get("id") {
            None => {
                if obj.get("method").and_then(Value::as_str).is_none() {
                    return Err(format!(
                        "MCP server emitted malformed notification without method during {method}"
                    ));
                }
                continue;
            }
            Some(id_val) => {
                if obj.get("method").is_some() {
                    return Err(format!(
                        "MCP server sent unsupported server-to-client request during {method}"
                    ));
                }
                if id_val.as_i64() != Some(expected_id) {
                    return Err(format!(
                        "MCP {method} received unexpected response id {id_val} (expected {expected_id})"
                    ));
                }
            }
        }

        if let Some(err_obj) = obj.get("error")
            && !err_obj.is_null()
        {
            return Err(format!("MCP {method} returned error"));
        }

        let result = obj
            .get("result")
            .cloned()
            .ok_or_else(|| format!("MCP {method} response missing 'result'"))?;
        return Ok(result);
    }
}

fn validate_initialize_result(result: &Value) -> Result<(), String> {
    let obj = result
        .as_object()
        .ok_or_else(|| "MCP initialize result must be a JSON object".to_owned())?;
    let protocol_version = obj
        .get("protocolVersion")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| {
            "MCP initialize result missing non-empty string 'protocolVersion'".to_owned()
        })?;
    if protocol_version != MCP_PROTOCOL_VERSION {
        return Err("MCP initialize returned an unsupported protocol version.".into());
    }
    if !obj.get("capabilities").is_some_and(Value::is_object) {
        return Err("MCP initialize result missing object 'capabilities'".to_owned());
    }
    Ok(())
}

fn parse_tools_list_page(
    result: &Value,
    tools: &mut Vec<StdioToolInfo>,
) -> Result<Option<String>, String> {
    let obj = result
        .as_object()
        .ok_or_else(|| "MCP tools/list result must be a JSON object".to_owned())?;
    let arr = obj
        .get("tools")
        .and_then(Value::as_array)
        .ok_or_else(|| "MCP tools/list result missing 'tools' array".to_owned())?;

    for item in arr {
        if tools.len() >= MAX_DISCOVERED_TOOLS {
            return Err(format!(
                "MCP tools/list exceeded maximum tool limit of {MAX_DISCOVERED_TOOLS}"
            ));
        }
        let item_obj = item
            .as_object()
            .ok_or_else(|| "MCP tools/list entry must be a JSON object".to_owned())?;
        let name = item_obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "MCP tools/list entry missing non-empty string 'name'".to_owned())?;

        if name.len() > 128
            || name.chars().any(char::is_control)
            || tools.iter().any(|tool| tool.name == name)
        {
            return Err("MCP tools/list contains an invalid or duplicate tool name.".into());
        }
        let description = match item_obj.get("description") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(_) => {
                return Err(format!(
                    "MCP tools/list entry '{name}' has non-string 'description'"
                ));
            }
        };

        let input_schema = match item_obj.get("inputSchema") {
            Some(v) if v["type"] == "object" => v.clone(),
            _ => {
                return Err(format!(
                    "MCP tools/list entry '{name}' has non-object 'inputSchema'"
                ));
            }
        };

        tools.push(StdioToolInfo {
            name: name.to_owned(),
            description,
            input_schema,
        });
    }

    match obj.get("nextCursor") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(c)) if !c.trim().is_empty() && c.len() <= 1024 => Ok(Some(c.clone())),
        Some(Value::String(_)) => Err("MCP tools/list returned empty 'nextCursor'".to_owned()),
        Some(_) => Err("MCP tools/list 'nextCursor' must be a string".to_owned()),
    }
}

pub fn serve_stdio() -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = BufWriter::new(stdout.lock());
    serve_reader_writer(reader, writer, McpServerGroup::Outcomes)
}

/// Runs the bounded S4c MCP `2025-11-25` observability stdio server until clean EOF.
pub fn serve_observability_stdio() -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = BufWriter::new(stdout.lock());
    serve_reader_writer(reader, writer, McpServerGroup::Observability)
}

/// Runs the multi-group, audience-scoped custom QA Forge MCP `2025-11-25` stdio server.
pub fn serve_custom_stdio(
    group: crate::mcp_tools::McpGroup,
    scope: crate::mcp_tools::McpScope,
) -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = BufWriter::new(stdout.lock());
    serve_reader_writer(reader, writer, McpServerGroup::Custom { group, scope })
}

fn serve_reader_writer<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    group: McpServerGroup,
) -> Result<(), String> {
    let mut state = LifecycleState::Uninitialized;
    let mut line_buf = Vec::with_capacity(4096);

    loop {
        line_buf.clear();
        let read_outcome = read_bounded_line(&mut reader, &mut line_buf, MAX_LINE_BYTES)
            .map_err(|err| format!("failed reading stdin: {err}"))?;

        match read_outcome {
            LineRead::Eof => {
                writer
                    .flush()
                    .map_err(|err| format!("failed flushing stdout on EOF: {err}"))?;
                return Ok(());
            }
            LineRead::TooLong => {
                eprintln!("mcp: rejected oversized input line exceeding {MAX_LINE_BYTES} bytes");
                write_error(
                    &mut writer,
                    &Value::Null,
                    ERR_INVALID_REQUEST,
                    "request line exceeds maximum allowed size",
                )?;
            }
            LineRead::Line => {
                let raw = match std::str::from_utf8(&line_buf) {
                    Ok(s) => s.trim_end_matches(['\r', '\n']),
                    Err(_) => {
                        eprintln!("mcp: rejected non-UTF-8 input line");
                        write_error(
                            &mut writer,
                            &Value::Null,
                            ERR_PARSE_ERROR,
                            "invalid UTF-8 in JSON-RPC message",
                        )?;
                        continue;
                    }
                };

                if raw.trim().is_empty() {
                    continue;
                }

                if let Some(response) = handle_raw_line(raw, &mut state, group) {
                    write_json_line(&mut writer, &response)?;
                }
            }
        }
    }
}

enum LineRead {
    Eof,
    Line,
    TooLong,
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> io::Result<LineRead> {
    let mut total = 0usize;
    let mut overflow = false;

    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if total == 0 {
                return Ok(LineRead::Eof);
            }
            return Ok(if overflow {
                LineRead::TooLong
            } else {
                LineRead::Line
            });
        }

        if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
            let chunk = &available[..=newline_pos];
            let chunk_len = chunk.len();
            if !overflow {
                if total + chunk_len <= max_bytes {
                    buf.extend_from_slice(chunk);
                } else {
                    overflow = true;
                }
            }
            reader.consume(chunk_len);
            return Ok(if overflow {
                LineRead::TooLong
            } else {
                LineRead::Line
            });
        }

        let chunk_len = available.len();
        if !overflow {
            if total + chunk_len <= max_bytes {
                buf.extend_from_slice(available);
            } else {
                overflow = true;
            }
        }
        total += chunk_len;
        reader.consume(chunk_len);
    }
}

fn write_json_line<W: Write, T: Serialize>(writer: &mut W, payload: &T) -> Result<(), String> {
    serde_json::to_writer(&mut *writer, payload)
        .map_err(|err| format!("failed serializing JSON-RPC response: {err}"))?;
    writer
        .write_all(b"\n")
        .map_err(|err| format!("failed writing response newline: {err}"))?;
    writer
        .flush()
        .map_err(|err| format!("failed flushing stdout: {err}"))?;
    Ok(())
}

fn write_error<W: Write>(
    writer: &mut W,
    id: &Value,
    code: i64,
    message: &str,
) -> Result<(), String> {
    let payload = JsonRpcError {
        jsonrpc: "2.0",
        id,
        error: JsonRpcErrorBody { code, message },
    };
    write_json_line(writer, &payload)
}

fn error_value(id: &Value, code: i64, message: &str) -> Value {
    serde_json::to_value(JsonRpcError {
        jsonrpc: "2.0",
        id,
        error: JsonRpcErrorBody { code, message },
    })
    .expect("serializing JsonRpcError cannot fail")
}

fn success_value(id: &Value, result: Value) -> Value {
    serde_json::to_value(JsonRpcSuccess {
        jsonrpc: "2.0",
        id,
        result,
    })
    .expect("serializing JsonRpcSuccess cannot fail")
}

fn is_valid_request_id(id: &Value) -> bool {
    matches!(id, Value::String(_) | Value::Number(_) | Value::Null)
}

fn handle_raw_line(raw: &str, state: &mut LifecycleState, group: McpServerGroup) -> Option<Value> {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(val) => val,
        Err(_) => {
            return Some(error_value(
                &Value::Null,
                ERR_PARSE_ERROR,
                "malformed JSON payload",
            ));
        }
    };

    let Some(obj) = parsed.as_object() else {
        return Some(error_value(
            &Value::Null,
            ERR_INVALID_REQUEST,
            "JSON-RPC message must be an object",
        ));
    };

    let maybe_id = obj.get("id");
    let response_id = match maybe_id {
        Some(id) if is_valid_request_id(id) => Some(id),
        Some(_) => {
            return Some(error_value(
                &Value::Null,
                ERR_INVALID_REQUEST,
                "JSON-RPC id must be a string, number, or null",
            ));
        }
        None => None,
    };

    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        let id = response_id.unwrap_or(&Value::Null);
        return Some(error_value(
            id,
            ERR_INVALID_REQUEST,
            "jsonrpc version must be \"2.0\"",
        ));
    }

    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        let id = response_id.unwrap_or(&Value::Null);
        return Some(error_value(
            id,
            ERR_INVALID_REQUEST,
            "JSON-RPC method must be a string",
        ));
    };

    let params = obj.get("params");

    match response_id {
        None => {
            handle_notification(method, params, state);
            None
        }
        Some(id) => Some(handle_request(id, method, params, state, group)),
    }
}

fn handle_notification(method: &str, params: Option<&Value>, state: &mut LifecycleState) {
    match method {
        "notifications/initialized" => {
            if let Some(p) = params
                && !p.is_object()
            {
                eprintln!("mcp: ignoring notifications/initialized with non-object params");
                return;
            }
            if *state == LifecycleState::AwaitingInitializedNotification {
                *state = LifecycleState::Ready;
            } else {
                eprintln!(
                    "mcp: received notifications/initialized in unexpected state {:?}",
                    *state
                );
            }
        }
        _ => {
            eprintln!("mcp: ignoring unknown notification");
        }
    }
}

fn handle_request(
    id: &Value,
    method: &str,
    params: Option<&Value>,
    state: &mut LifecycleState,
    group: McpServerGroup,
) -> Value {
    match method {
        "initialize" => handle_initialize(id, params, state, group),
        "tools/list" => {
            if *state != LifecycleState::Ready {
                return error_value(
                    id,
                    ERR_INVALID_REQUEST,
                    "server is not initialized; complete initialize and notifications/initialized first",
                );
            }
            handle_tools_list(id, params, group)
        }
        "tools/call" => {
            if *state != LifecycleState::Ready {
                return error_value(
                    id,
                    ERR_INVALID_REQUEST,
                    "server is not initialized; complete initialize and notifications/initialized first",
                );
            }
            handle_tools_call(id, params, group)
        }
        _ => error_value(id, ERR_METHOD_NOT_FOUND, "method not found"),
    }
}

fn handle_initialize(
    id: &Value,
    params: Option<&Value>,
    state: &mut LifecycleState,
    group: McpServerGroup,
) -> Value {
    if *state != LifecycleState::Uninitialized {
        return error_value(id, ERR_INVALID_REQUEST, "server already initialized");
    }

    let Some(params_obj) = params.and_then(Value::as_object) else {
        return error_value(
            id,
            ERR_INVALID_PARAMS,
            "initialize params must be an object",
        );
    };

    let Some(client_version) = params_obj.get("protocolVersion").and_then(Value::as_str) else {
        return error_value(
            id,
            ERR_INVALID_PARAMS,
            "initialize params.protocolVersion must be a string",
        );
    };

    if client_version.trim().is_empty() {
        return error_value(
            id,
            ERR_INVALID_PARAMS,
            "initialize params.protocolVersion must not be empty",
        );
    }

    *state = LifecycleState::AwaitingInitializedNotification;
    let server_name = match group {
        McpServerGroup::Outcomes => "qa-forge",
        McpServerGroup::Observability => "qa-forge-observability",
        McpServerGroup::Custom { group, .. } => group.server_name(),
    };

    success_value(
        id,
        json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {
                "tools": {
                    "listChanged": false
                }
            },
            "serverInfo": {
                "name": server_name,
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
    )
}

fn handle_tools_list(id: &Value, params: Option<&Value>, group: McpServerGroup) -> Value {
    if let Some(p) = params
        && !p.is_object()
        && !p.is_null()
    {
        return error_value(
            id,
            ERR_INVALID_PARAMS,
            "tools/list params must be an object when provided",
        );
    }

    if group == McpServerGroup::Observability {
        return success_value(id, json!({ "tools": observability_tool_definitions() }));
    }
    if let McpServerGroup::Custom {
        group: cg,
        scope: sc,
    } = group
    {
        return success_value(id, json!({ "tools": crate::mcp_tools::tools_for(cg, sc) }));
    }

    success_value(
        id,
        json!({
            "tools": [
                {
                    "name": TOOL_EVALUATE_OUTCOMES,
                    "description": "Validate and evaluate a versioned QA Forge outcome payload (schema_version 1) and return the aggregate verdict and per-status counts.",
                    "inputSchema": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["schema_version", "tests"],
                        "properties": {
                            "schema_version": {
                                "type": "integer",
                                "const": 1
                            },
                            "tests": {
                                "type": "array",
                                "minItems": 1,
                                "items": {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "required": ["name", "required", "status"],
                                    "properties": {
                                        "name": {
                                            "type": "string",
                                            "minLength": 1
                                        },
                                        "required": {
                                            "type": "boolean"
                                        },
                                        "status": {
                                            "type": "string",
                                            "enum": [
                                                "passed",
                                                "failed",
                                                "error",
                                                "blocked",
                                                "unsupported",
                                                "inconclusive",
                                                "not_run"
                                            ]
                                        }
                                    }
                                }
                            }
                        }
                    },
                    "outputSchema": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": [
                            "schema_version",
                            "aggregate_status",
                            "total_tests",
                            "required_tests",
                            "optional_tests",
                            "counts",
                            "tests"
                        ],
                        "properties": {
                            "schema_version": { "type": "integer", "const": 1 },
                            "aggregate_status": {
                                "type": "string",
                                "enum": ["passed", "failed", "error", "incomplete"]
                            },
                            "total_tests": { "type": "integer", "minimum": 1 },
                            "required_tests": { "type": "integer", "minimum": 0 },
                            "optional_tests": { "type": "integer", "minimum": 0 },
                            "counts": {
                                "type": "object",
                                "additionalProperties": false,
                                "required": [
                                    "passed",
                                    "failed",
                                    "error",
                                    "blocked",
                                    "unsupported",
                                    "inconclusive",
                                    "not_run"
                                ],
                                "properties": {
                                    "passed": { "type": "integer", "minimum": 0 },
                                    "failed": { "type": "integer", "minimum": 0 },
                                    "error": { "type": "integer", "minimum": 0 },
                                    "blocked": { "type": "integer", "minimum": 0 },
                                    "unsupported": { "type": "integer", "minimum": 0 },
                                    "inconclusive": { "type": "integer", "minimum": 0 },
                                    "not_run": { "type": "integer", "minimum": 0 }
                                }
                            },
                            "tests": {
                                "type": "array",
                                "minItems": 1
                            }
                        }
                    }
                }
            ]
        }),
    )
}

fn observability_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": TOOL_MONITOR_START,
            "description": "Attach an observability monitor session to an owned QA Forge runtime run.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": { "run_id": { "type": "string", "minLength": 1 } }
            }
        }),
        json!({
            "name": TOOL_LOGS_READ,
            "description": "Read bounded, cursor-indexed, secret-redacted stdout or stderr log lines for an owned run.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["stream"],
                "properties": {
                    "run_id": { "type": "string", "minLength": 1 },
                    "stream": { "type": "string", "enum": ["stdout", "stderr"] },
                    "cursor": { "type": "integer", "minimum": 0 },
                    "max_lines": { "type": "integer", "minimum": 1, "maximum": 200 },
                    "level": { "type": "string", "enum": ["info", "warn", "error"] }
                }
            }
        }),
        json!({
            "name": TOOL_PROCESS_STATUS,
            "description": "Read owned process liveness (PID + start-time identity) and distinguish expected shutdown from crash.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": { "run_id": { "type": "string", "minLength": 1 } }
            }
        }),
        json!({
            "name": TOOL_HEALTH_READ,
            "description": "Probe the reviewed loopback health endpoint for an owned run without arbitrary URL egress.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "run_id": { "type": "string", "minLength": 1 },
                    "timeout_ms": { "type": "integer", "minimum": 1, "maximum": 10000 }
                }
            }
        }),
        json!({
            "name": TOOL_INCIDENTS_READ,
            "description": "Classify process crashes, handled backend errors, normal shutdowns, and missing evidence separately.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": { "run_id": { "type": "string", "minLength": 1 } }
            }
        }),
        json!({
            "name": TOOL_TRACE_READ,
            "description": "Read bounded timeline trace events labeled with explicit correlation provenance.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "run_id": { "type": "string", "minLength": 1 },
                    "step_id": { "type": "string", "minLength": 1 }
                }
            }
        }),
        json!({
            "name": TOOL_MONITOR_STOP,
            "description": "Stop an active observability monitor session and record final byte offsets.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["monitor_id"],
                "properties": { "monitor_id": { "type": "string", "minLength": 1 } }
            }
        }),
    ]
}

fn handle_tools_call(id: &Value, params: Option<&Value>, group: McpServerGroup) -> Value {
    let Some(params_val) = params else {
        return error_value(id, ERR_INVALID_PARAMS, "tools/call requires params");
    };

    let call_params: ToolCallParams = match serde_json::from_value(params_val.clone()) {
        Ok(p) => p,
        Err(_) => {
            return error_value(
                id,
                ERR_INVALID_PARAMS,
                "tools/call params must include a string 'name' and optional 'arguments'",
            );
        }
    };

    if group == McpServerGroup::Observability {
        return handle_observability_tool_call(id, call_params);
    }
    if let McpServerGroup::Custom {
        group: cg,
        scope: sc,
    } = group
    {
        let args_val = call_params.arguments.unwrap_or_else(|| json!({}));
        return match crate::mcp_tools::call_tool(cg, sc, &call_params.name, &args_val) {
            Ok(val) => structured_tool_ok(id, &val),
            Err((true, msg)) => error_value(id, ERR_INVALID_PARAMS, &msg),
            Err((false, msg)) => tool_error_result(id, &msg),
        };
    }

    if call_params.name != TOOL_EVALUATE_OUTCOMES {
        return error_value(id, ERR_INVALID_PARAMS, "unknown tool");
    }

    let Some(arguments) = call_params.arguments else {
        return error_value(
            id,
            ERR_INVALID_PARAMS,
            "evaluate_outcomes requires an arguments object",
        );
    };

    if !arguments.is_object() {
        return error_value(
            id,
            ERR_INVALID_PARAMS,
            "evaluate_outcomes arguments must be a JSON object",
        );
    }

    let input: OutcomeSummaryInput = match serde_json::from_value(arguments) {
        Ok(parsed) => parsed,
        Err(_) => {
            return tool_error_result(id, "invalid outcome payload: schema validation failed");
        }
    };

    match policy::summarize(&input) {
        Ok(summary) => structured_tool_ok(id, &summary),
        Err(err) => tool_error_result(id, &err.to_string()),
    }
}

fn handle_observability_tool_call(id: &Value, call_params: ToolCallParams) -> Value {
    let args_val = call_params.arguments.unwrap_or_else(|| json!({}));
    if !args_val.is_object() {
        return error_value(
            id,
            ERR_INVALID_PARAMS,
            "tool arguments must be a JSON object",
        );
    }

    match call_params.name.as_str() {
        TOOL_MONITOR_START => match serde_json::from_value::<RunIdArgs>(args_val) {
            Ok(a) => match observability::monitor_start(a.run_id.as_deref()) {
                Ok(res) => structured_tool_ok(id, &res),
                Err(err) => tool_error_result(id, &err),
            },
            Err(_) => error_value(
                id,
                ERR_INVALID_PARAMS,
                "invalid arguments for monitor_start",
            ),
        },
        TOOL_LOGS_READ => match serde_json::from_value::<LogsReadArgs>(args_val) {
            Ok(a) => match observability::logs_read(
                a.run_id.as_deref(),
                &a.stream,
                a.cursor,
                a.max_lines,
                a.level.as_deref(),
            ) {
                Ok(res) => structured_tool_ok(id, &res),
                Err(err) => tool_error_result(id, &err),
            },
            Err(_) => error_value(id, ERR_INVALID_PARAMS, "invalid arguments for logs_read"),
        },
        TOOL_PROCESS_STATUS => match serde_json::from_value::<RunIdArgs>(args_val) {
            Ok(a) => match observability::process_status(a.run_id.as_deref()) {
                Ok(res) => structured_tool_ok(id, &res),
                Err(err) => tool_error_result(id, &err),
            },
            Err(_) => error_value(
                id,
                ERR_INVALID_PARAMS,
                "invalid arguments for process_status",
            ),
        },
        TOOL_HEALTH_READ => match serde_json::from_value::<HealthReadArgs>(args_val) {
            Ok(a) => match observability::health_read(a.run_id.as_deref(), a.timeout_ms) {
                Ok(res) => structured_tool_ok(id, &res),
                Err(err) => tool_error_result(id, &err),
            },
            Err(_) => error_value(id, ERR_INVALID_PARAMS, "invalid arguments for health_read"),
        },
        TOOL_INCIDENTS_READ => match serde_json::from_value::<RunIdArgs>(args_val) {
            Ok(a) => match observability::incidents_read(a.run_id.as_deref()) {
                Ok(res) => structured_tool_ok(id, &res),
                Err(err) => tool_error_result(id, &err),
            },
            Err(_) => error_value(
                id,
                ERR_INVALID_PARAMS,
                "invalid arguments for incidents_read",
            ),
        },
        TOOL_TRACE_READ => match serde_json::from_value::<TraceReadArgs>(args_val) {
            Ok(a) => match observability::trace_read(a.run_id.as_deref(), a.step_id.as_deref()) {
                Ok(res) => structured_tool_ok(id, &res),
                Err(err) => tool_error_result(id, &err),
            },
            Err(_) => error_value(id, ERR_INVALID_PARAMS, "invalid arguments for trace_read"),
        },
        TOOL_MONITOR_STOP => match serde_json::from_value::<MonitorStopArgs>(args_val) {
            Ok(a) => match observability::monitor_stop(&a.monitor_id) {
                Ok(res) => structured_tool_ok(id, &res),
                Err(err) => tool_error_result(id, &err),
            },
            Err(_) => error_value(id, ERR_INVALID_PARAMS, "invalid arguments for monitor_stop"),
        },
        _ => error_value(id, ERR_INVALID_PARAMS, "unknown tool"),
    }
}

fn structured_tool_ok<T: Serialize>(id: &Value, payload: &T) -> Value {
    let structured = serde_json::to_value(payload).expect("serializing tool output cannot fail");
    let text = serde_json::to_string(payload).expect("serializing tool output cannot fail");
    success_value(
        id,
        json!({
            "content": [
                {
                    "type": "text",
                    "text": text
                }
            ],
            "structuredContent": structured,
            "isError": false
        }),
    )
}

fn tool_error_result(id: &Value, message: &str) -> Value {
    success_value(
        id,
        json!({
            "content": [
                {
                    "type": "text",
                    "text": message
                }
            ],
            "isError": true
        }),
    )
}

/// Reads newline-delimited JSON-RPC responses from a worker stdout stream with both
/// a per-line byte bound and a per-read deadline.
pub(crate) struct BoundedLineChannel {
    rx: Receiver<Result<Option<String>, String>>,
    max_bytes: usize,
}

impl BoundedLineChannel {
    pub(crate) fn spawn<R: Read + Send + 'static>(stream: R, max_bytes: usize) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Result<Option<String>, String>>(1);
        thread::spawn(move || {
            let mut reader = BufReader::new(stream);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                let item = match read_bounded_line(&mut reader, &mut buf, max_bytes) {
                    Ok(LineRead::Eof) => Ok(None),
                    Ok(LineRead::TooLong) => Err(format!(
                        "MCP response exceeded maximum size of {max_bytes} bytes"
                    )),
                    Ok(LineRead::Line) => match String::from_utf8(std::mem::take(&mut buf)) {
                        Ok(line) => Ok(Some(line)),
                        Err(_) => Err("MCP response contained invalid UTF-8".to_string()),
                    },
                    Err(err) => Err(format!("failed reading MCP response: {err}")),
                };
                let stop = matches!(&item, Ok(None) | Err(_));
                if tx.send(item).is_err() || stop {
                    break;
                }
            }
        });
        Self { rx, max_bytes }
    }

    pub(crate) fn read_line_timeout(&self, timeout: Duration) -> Result<Option<String>, String> {
        match self.receive(timeout) {
            Ok(item) => item,
            Err(RecvTimeoutError::Timeout) => Err(format!(
                "MCP response timed out after {} ms (max {} bytes)",
                timeout.as_millis(),
                self.max_bytes
            )),
            Err(RecvTimeoutError::Disconnected) => Ok(None),
        }
    }

    pub(crate) fn receive(
        &self,
        timeout: Duration,
    ) -> Result<Result<Option<String>, String>, RecvTimeoutError> {
        self.rx.recv_timeout(timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn bounded_line_channel_rejects_oversized_response() {
        let payload = "x".repeat(256) + "\n";
        let ch = BoundedLineChannel::spawn(Cursor::new(payload.into_bytes()), 64);
        let err = ch
            .read_line_timeout(Duration::from_secs(1))
            .expect_err("oversized line must fail");
        assert!(err.contains("exceeded maximum size"), "got: {err}");
    }

    #[test]
    fn bounded_line_channel_times_out_on_hung_writer() {
        struct HangingReader;
        impl Read for HangingReader {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                thread::sleep(Duration::from_millis(250));
                Ok(0)
            }
        }
        let ch = BoundedLineChannel::spawn(HangingReader, 1024);
        let err = ch
            .read_line_timeout(Duration::from_millis(30))
            .expect_err("hung reader must time out");
        assert!(err.contains("timed out"), "got: {err}");
    }

    #[test]
    fn custom_mcp_protocol_handshake_and_scoped_tool_list_succeeds() {
        let reqs = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-25\"}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"list_skills\",\"arguments\":{}}}\n"
        );
        let mut out = Vec::new();
        serve_reader_writer(
            Cursor::new(reqs.as_bytes()),
            &mut out,
            McpServerGroup::Custom {
                group: crate::mcp_tools::McpGroup::Full,
                scope: crate::mcp_tools::McpScope::Dev,
            },
        )
        .expect("custom MCP session succeeds");

        let lines: Vec<Value> = String::from_utf8(out)
            .expect("utf8")
            .lines()
            .map(|l| serde_json::from_str(l).expect("valid JSON-RPC line"))
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "qa-forge-full");
        assert!(
            lines[1]["result"]["tools"]
                .as_array()
                .is_some_and(|t| t.len() >= 30)
        );
        assert_eq!(lines[2]["result"]["isError"], false);
    }

    struct ChannelWriter {
        tx: mpsc::Sender<Vec<u8>>,
    }

    impl Write for ChannelWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.tx
                .send(buf.to_vec())
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"))?;
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct ChannelReader {
        rx: Receiver<Vec<u8>>,
        buf: Vec<u8>,
        pos: usize,
    }

    impl ChannelReader {
        fn new(rx: Receiver<Vec<u8>>) -> Self {
            Self {
                rx,
                buf: Vec::new(),
                pos: 0,
            }
        }
    }

    impl Read for ChannelReader {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            while self.pos >= self.buf.len() {
                match self.rx.recv() {
                    Ok(chunk) => {
                        self.buf = chunk;
                        self.pos = 0;
                    }
                    Err(_) => return Ok(0),
                }
            }
            let n = (self.buf.len() - self.pos).min(out.len());
            out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    fn pipe_pair() -> (ChannelWriter, ChannelReader, ChannelWriter, ChannelReader) {
        let (c2s_tx, c2s_rx) = mpsc::channel();
        let (s2c_tx, s2c_rx) = mpsc::channel();
        (
            ChannelWriter { tx: c2s_tx },
            ChannelReader::new(s2c_rx),
            ChannelWriter { tx: s2c_tx },
            ChannelReader::new(c2s_rx),
        )
    }

    #[test]
    fn discover_tools_completes_handshake_and_paginates_next_cursor() {
        let (client_in, client_out, mut server_out, server_in) = pipe_pair();
        let server_handle = thread::spawn(move || {
            let mut reader = BufReader::new(server_in);
            let mut line = String::new();

            // 1. Must receive initialize first, before notifications/initialized or tools/list.
            reader.read_line(&mut line).expect("read initialize");
            let init: Value = serde_json::from_str(&line).expect("valid initialize json");
            assert_eq!(init["method"], "initialize");
            assert_eq!(init["id"], 1);
            // Ensure client has not pipelined notifications/initialized before initialize response.
            assert!(reader.buffer().is_empty());

            write_json_line(
                &mut server_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "synthetic", "version": "1.0.0" }
                    }
                }),
            )
            .expect("write init resp");

            // 2. Receive notifications/initialized.
            line.clear();
            reader.read_line(&mut line).expect("read initialized");
            let notif: Value = serde_json::from_str(&line).expect("valid initialized json");
            assert_eq!(notif["method"], "notifications/initialized");
            assert!(notif.get("id").is_none());

            // 3. Receive tools/list page 1.
            line.clear();
            reader.read_line(&mut line).expect("read tools/list 1");
            let list1: Value = serde_json::from_str(&line).expect("valid tools/list 1");
            assert_eq!(list1["method"], "tools/list");
            assert_eq!(list1["id"], 2);
            write_json_line(
                &mut server_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "result": {
                        "tools": [
                            { "name": "tool_a", "description": "First", "inputSchema": { "type": "object" } }
                        ],
                        "nextCursor": "page-2"
                    }
                }),
            )
            .expect("write page 1");

            // 4. Receive tools/list page 2 with cursor.
            line.clear();
            reader.read_line(&mut line).expect("read tools/list 2");
            let list2: Value = serde_json::from_str(&line).expect("valid tools/list 2");
            assert_eq!(list2["method"], "tools/list");
            assert_eq!(list2["id"], 3);
            assert_eq!(list2["params"]["cursor"], "page-2");
            write_json_line(
                &mut server_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "result": {
                        "tools": [
                            { "name": "tool_b", "inputSchema": { "type": "object" } }
                        ],
                        "nextCursor": null
                    }
                }),
            )
            .expect("write page 2");
        });

        let tools = discover_tools_over_streams(client_in, client_out, Duration::from_secs(2))
            .expect("paginated discovery succeeds");
        server_handle.join().expect("server thread");

        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "tool_a");
        assert_eq!(tools[0].description, "First");
        assert_eq!(tools[1].name, "tool_b");
        assert_eq!(tools[1].description, "");
    }

    #[test]
    fn discover_tools_works_against_serve_reader_writer() {
        let (client_in, client_out, server_out, server_in) = pipe_pair();
        let server_handle = thread::spawn(move || {
            serve_reader_writer(
                BufReader::new(server_in),
                server_out,
                McpServerGroup::Custom {
                    group: crate::mcp_tools::McpGroup::Full,
                    scope: crate::mcp_tools::McpScope::Qa,
                },
            )
            .expect("serve_reader_writer succeeds");
        });

        let tools = discover_tools_over_streams(client_in, client_out, Duration::from_secs(2))
            .expect("discover against real server");
        server_handle.join().expect("server thread");

        assert!(tools.iter().any(|t| t.name == "project_run_universal_qa"));
    }

    #[test]
    fn discover_tools_rejects_initialize_error_without_swallowing() {
        let (client_in, client_out, mut server_out, server_in) = pipe_pair();
        let server_handle = thread::spawn(move || {
            let mut reader = BufReader::new(server_in);
            let mut line = String::new();
            reader.read_line(&mut line).expect("read initialize");
            write_json_line(
                &mut server_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "error": { "code": -32602, "message": "unsupported version" }
                }),
            )
            .expect("write init error");
            // Client must stop and close stdin without sending tools/list.
            line.clear();
            let extra = reader.read_line(&mut line).expect("eof check");
            assert_eq!(extra, 0);
        });

        let err = discover_tools_over_streams(client_in, client_out, Duration::from_secs(2))
            .expect_err("initialize error must fail");
        server_handle.join().expect("server thread");
        assert!(err.contains("initialize returned error"), "got: {err}");
    }

    #[test]
    fn discover_tools_rejects_protocol_errors_and_premature_eof() {
        // Malformed JSON
        {
            let (client_in, client_out, mut server_out, server_in) = pipe_pair();
            let h = thread::spawn(move || {
                let mut reader = BufReader::new(server_in);
                let mut line = String::new();
                reader.read_line(&mut line).expect("read");
                let _ = server_out.write_all(b"not-json\n");
            });
            let err = discover_tools_over_streams(client_in, client_out, Duration::from_secs(1))
                .expect_err("malformed json must fail");
            h.join().expect("server");
            assert!(err.contains("invalid JSON"), "got: {err}");
        }

        // Unexpected response id
        {
            let (client_in, client_out, mut server_out, server_in) = pipe_pair();
            let h = thread::spawn(move || {
                let mut reader = BufReader::new(server_in);
                let mut line = String::new();
                reader.read_line(&mut line).expect("read");
                write_json_line(
                    &mut server_out,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": 99,
                        "result": { "protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {} }
                    }),
                )
                .expect("write");
            });
            let err = discover_tools_over_streams(client_in, client_out, Duration::from_secs(1))
                .expect_err("unexpected id must fail");
            h.join().expect("server");
            assert!(err.contains("unexpected response id"), "got: {err}");
        }

        // Premature EOF
        {
            let (client_in, client_out, server_out, server_in) = pipe_pair();
            let h = thread::spawn(move || {
                let mut reader = BufReader::new(server_in);
                let mut line = String::new();
                reader.read_line(&mut line).expect("read");
                drop(server_out);
            });
            let err = discover_tools_over_streams(client_in, client_out, Duration::from_secs(1))
                .expect_err("premature EOF must fail");
            h.join().expect("server");
            assert!(err.contains("closed stdout"), "got: {err}");
        }

        // Missing tools array
        {
            let (client_in, client_out, mut server_out, server_in) = pipe_pair();
            let h = thread::spawn(move || {
                let mut reader = BufReader::new(server_in);
                let mut line = String::new();
                reader.read_line(&mut line).expect("read init");
                write_json_line(
                    &mut server_out,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": { "protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {} }
                    }),
                )
                .expect("write init");
                line.clear();
                reader.read_line(&mut line).expect("read notif");
                line.clear();
                reader.read_line(&mut line).expect("read list");
                write_json_line(
                    &mut server_out,
                    &json!({ "jsonrpc": "2.0", "id": 2, "result": {} }),
                )
                .expect("write invalid list");
            });
            let err = discover_tools_over_streams(client_in, client_out, Duration::from_secs(1))
                .expect_err("missing tools array must fail");
            h.join().expect("server");
            assert!(err.contains("missing 'tools' array"), "got: {err}");
        }
    }

    #[test]
    fn discover_tools_rejects_repeated_cursor_and_page_limit() {
        // Repeated cursor
        {
            let (client_in, client_out, mut server_out, server_in) = pipe_pair();
            let h = thread::spawn(move || {
                let mut reader = BufReader::new(server_in);
                let mut line = String::new();
                reader.read_line(&mut line).expect("init");
                write_json_line(
                    &mut server_out,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": { "protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {} }
                    }),
                )
                .expect("write init");
                line.clear();
                reader.read_line(&mut line).expect("notif");
                for id in 2..=3 {
                    line.clear();
                    reader.read_line(&mut line).expect("list");
                    write_json_line(
                        &mut server_out,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "tools": [], "nextCursor": "repeat-me" }
                        }),
                    )
                    .expect("write page");
                }
            });
            let err = discover_tools_over_streams(client_in, client_out, Duration::from_secs(1))
                .expect_err("repeated cursor must fail");
            h.join().expect("server");
            assert!(err.contains("repeated nextCursor"), "got: {err}");
        }

        // Exceeds MAX_TOOLS_LIST_PAGES
        {
            let (client_in, client_out, mut server_out, server_in) = pipe_pair();
            let h = thread::spawn(move || {
                let mut reader = BufReader::new(server_in);
                let mut line = String::new();
                reader.read_line(&mut line).expect("init");
                write_json_line(
                    &mut server_out,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": { "protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {} }
                    }),
                )
                .expect("write init");
                line.clear();
                reader.read_line(&mut line).expect("notif");
                for page in 0..MAX_TOOLS_LIST_PAGES {
                    line.clear();
                    reader.read_line(&mut line).expect("list");
                    write_json_line(
                        &mut server_out,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": (page as i64) + 2,
                            "result": { "tools": [], "nextCursor": format!("c-{page}") }
                        }),
                    )
                    .expect("write page");
                }
            });
            let err = discover_tools_over_streams(client_in, client_out, Duration::from_secs(2))
                .expect_err("exceeding page limit must fail");
            h.join().expect("server");
            assert!(err.contains("exceeded maximum"), "got: {err}");
        }
    }

    #[test]
    fn discover_tools_enforces_one_total_timeout() {
        let (client_in, client_out, mut server_out, server_in) = pipe_pair();
        let h = thread::spawn(move || {
            let mut reader = BufReader::new(server_in);
            let mut line = String::new();
            reader.read_line(&mut line).expect("init");
            thread::sleep(Duration::from_millis(70));
            let _ = write_json_line(
                &mut server_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": { "protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {} }
                }),
            );
            line.clear();
            let _ = reader.read_line(&mut line);
            line.clear();
            let _ = reader.read_line(&mut line);
            thread::sleep(Duration::from_millis(70));
            let _ = write_json_line(
                &mut server_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "result": { "tools": [] }
                }),
            );
        });

        let err = discover_tools_over_streams(client_in, client_out, Duration::from_millis(110))
            .expect_err("combined delay must exceed total timeout");
        h.join().expect("server");
        assert!(err.contains("timed out"), "got: {err}");
    }

    #[test]
    fn child_reap_guard_kills_and_reaps_on_drop() {
        use std::process::{Command, Stdio};

        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/c", "set /p v="]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "sleep 30"]);
            c
        };
        let mut guard = ChildReapGuard::new(
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn synthetic child"),
        );
        let pid = guard.child_mut().id();
        assert!(pid > 0);
        guard.reap();
        assert!(guard.child.is_none());

        // Also verify discover_stdio_tools_with_timeout surfaces protocol errors and reaps child.
        let cwd = std::env::current_dir().expect("cwd");
        let err = if cfg!(windows) {
            discover_stdio_tools_with_timeout(
                "cmd",
                &["/c", "echo not-json"],
                &cwd,
                Duration::from_secs(2),
            )
        } else {
            discover_stdio_tools_with_timeout(
                "sh",
                &["-c", "printf 'not-json\\n'"],
                &cwd,
                Duration::from_secs(2),
            )
        }
        .expect_err("invalid json from child must fail");
        assert!(err.contains("invalid JSON"), "got: {err}");
    }
}
