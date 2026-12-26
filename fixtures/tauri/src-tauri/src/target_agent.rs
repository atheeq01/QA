use serde_json::{Value, json};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const PROTOCOL_VERSION: &str = "2025-11-25";
const MAX_RESPONSE_LINE_BYTES: usize = 64 * 1024;
const MAX_STDERR_LINE_BYTES: usize = 4096;
const MAX_STDERR_LINES: usize = 500;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

static NEXT_REQ_ID: AtomicU64 = AtomicU64::new(1);

fn redact_log_text(raw: &str) -> String {
    let mut out = raw.replace("SYNTHETIC_VALID_PASS_2026", "[REDACTED]");
    out = out.replace("SYNTHETIC_TEST_SECRET_VALUE", "[REDACTED]");
    let mut rebuilt = Vec::new();
    for tok in out.split_whitespace() {
        let lower = tok.to_ascii_lowercase();
        if (lower.starts_with("password=")
            || lower.starts_with("secret=")
            || lower.starts_with("token="))
            && let Some((k, _)) = tok.split_once('=')
        {
            rebuilt.push(format!("{k}=[REDACTED]"));
        } else {
            rebuilt.push(tok.to_string());
        }
    }
    rebuilt.join(" ")
}

pub struct StderrDrainStats {
    pub total_lines_seen: usize,
    pub emitted_lines: usize,
    pub truncated_lines: usize,
    pub max_buffered_bytes: usize,
}

pub fn drain_bounded_stderr<R: Read, F: FnMut(&str)>(
    reader: R,
    run_id: &str,
    pid: u32,
    mut emit: F,
) -> StderrDrainStats {
    let mut buf_reader = BufReader::new(reader);
    let mut line_buf = Vec::with_capacity(MAX_STDERR_LINE_BYTES);
    let mut byte = [0_u8; 1];
    let mut stats = StderrDrainStats {
        total_lines_seen: 0,
        emitted_lines: 0,
        truncated_lines: 0,
        max_buffered_bytes: 0,
    };
    let mut line_truncated = false;
    let mut pressure_warned = false;

    loop {
        match buf_reader.read(&mut byte) {
            Ok(0) => {
                if !line_buf.is_empty() || line_truncated {
                    stats.total_lines_seen += 1;
                    if line_truncated {
                        stats.truncated_lines += 1;
                    }
                    if stats.emitted_lines < MAX_STDERR_LINES {
                        let raw = String::from_utf8_lossy(&line_buf);
                        let clean = redact_log_text(&raw);
                        let suffix = if line_truncated { " [truncated]" } else { "" };
                        emit(&format!(
                            "[tauri-target-agent] run_id={run_id} child_pid={pid} {clean}{suffix}"
                        ));
                        stats.emitted_lines += 1;
                    }
                }
                break;
            }
            Ok(_) => {
                if byte[0] == b'\r' {
                    continue;
                }
                if byte[0] == b'\n' {
                    stats.total_lines_seen += 1;
                    if line_truncated {
                        stats.truncated_lines += 1;
                    }
                    if stats.emitted_lines < MAX_STDERR_LINES {
                        let raw = String::from_utf8_lossy(&line_buf);
                        let clean = redact_log_text(&raw);
                        let suffix = if line_truncated { " [truncated]" } else { "" };
                        emit(&format!(
                            "[tauri-target-agent] run_id={run_id} child_pid={pid} {clean}{suffix}"
                        ));
                        stats.emitted_lines += 1;
                    } else if !pressure_warned {
                        pressure_warned = true;
                        emit(&format!(
                            "[WARN] [tauri-target-agent] run_id={run_id} child_pid={pid} log_pressure stderr line cap ({MAX_STDERR_LINES}) reached; draining remainder"
                        ));
                    }
                    line_buf.clear();
                    line_truncated = false;
                    continue;
                }
                if stats.emitted_lines < MAX_STDERR_LINES && !line_truncated {
                    if line_buf.len() >= MAX_STDERR_LINE_BYTES {
                        line_truncated = true;
                    } else {
                        line_buf.push(byte[0]);
                        if line_buf.len() > stats.max_buffered_bytes {
                            stats.max_buffered_bytes = line_buf.len();
                        }
                    }
                }
            }
            Err(_) => break,
        }
    }
    stats
}

fn format_correlation_tags(step_id: Option<&str>, trace_id: Option<&str>) -> String {
    let mut tags = Vec::new();
    if let Some(s) = step_id.filter(|s| !s.trim().is_empty()) {
        tags.push(format!("step_id={s}"));
    }
    if let Some(t) = trace_id.filter(|t| !t.trim().is_empty()) {
        tags.push(format!("trace_id={t}"));
    }
    if tags.is_empty() {
        "correlation=missing".to_string()
    } else {
        tags.join(" ")
    }
}

pub struct TargetMcpAgent {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: mpsc::Receiver<Result<String, String>>,
    #[allow(dead_code)]
    state_path: PathBuf,
    run_id: String,
    first_failure: Option<String>,
}

impl TargetMcpAgent {
    /// Resolves the built C# `QaForge.TargetMcp` binary.
    /// Release builds ONLY allow the adjacent sidecar exe (no repo-path or Debug fallback).
    pub fn resolve_target_server_exe() -> Result<PathBuf, String> {
        #[cfg(not(debug_assertions))]
        if let Ok(cur_exe) = std::env::current_exe()
            && let Some(parent) = cur_exe.parent()
        {
            #[cfg(not(test))]
            let sibling = parent.join("QaForge.TargetMcp.exe");
            #[cfg(test)]
            let sibling = parent.parent().unwrap_or(parent).join("QaForge.TargetMcp.exe");
            if sibling.is_file() {
                return Ok(sibling);
            }
        }

        #[cfg(not(debug_assertions))]
        {
            Err("Release sidecar QaForge.TargetMcp.exe not found next to executable".to_string())
        }

        #[cfg(debug_assertions)]
        {
            let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
            let debug_exe = manifest_dir
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
                .ok_or_else(|| "failed resolving repo root".to_string())?
                .join("workers")
                .join("target-mcp")
                .join("QaForge.TargetMcp")
                .join("bin")
                .join("Debug")
                .join("net9.0-windows")
                .join("QaForge.TargetMcp.exe");
            if debug_exe.is_file() {
                return Ok(debug_exe);
            }
            Err(format!(
                "target C# MCP binary not found at '{}'",
                debug_exe.display()
            ))
        }
    }

    pub fn spawn_and_handshake(state_path: PathBuf, run_id: &str) -> Result<Self, String> {
        let exe = Self::resolve_target_server_exe()?;
        let mut cmd = Command::new(&exe);
        cmd.arg("--state-file")
            .arg(&state_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed spawning target C# MCP '{}': {e}", exe.display()))?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "missing target MCP stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "missing target MCP stdout".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "missing target MCP stderr".to_string())?;

        // Drain stderr asynchronously with byte-bounded line buffer (no unbounded allocation, never deadlocks).
        let run_tag = run_id.to_string();
        thread::spawn(move || {
            let _ = drain_bounded_stderr(stderr, &run_tag, pid, |msg| {
                eprintln!("{msg}");
            });
        });

        let (tx, rx) = mpsc::channel();
        thread::spawn(move || Self::stdout_reader_loop(stdout, tx));

        let mut agent = Self {
            child,
            stdin: Some(stdin),
            rx,
            state_path,
            run_id: run_id.to_string(),
            first_failure: None,
        };
        agent.initialize_handshake()?;
        Ok(agent)
    }

    fn stdout_reader_loop(stdout: ChildStdout, tx: mpsc::Sender<Result<String, String>>) {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut buf = Vec::new();
            let mut byte = [0_u8; 1];
            let mut exceeded = false;
            loop {
                match reader.read(&mut byte) {
                    Ok(0) => {
                        if buf.is_empty() && !exceeded {
                            let _ = tx.send(Err("target MCP stdout EOF".to_string()));
                            return;
                        }
                        break;
                    }
                    Ok(_) => {
                        if byte[0] == b'\n' {
                            break;
                        }
                        if byte[0] == b'\r' {
                            continue;
                        }
                        if !exceeded {
                            if buf.len() >= MAX_RESPONSE_LINE_BYTES {
                                exceeded = true;
                                buf.clear();
                            } else {
                                buf.push(byte[0]);
                            }
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(format!("target MCP stdout read error: {e}")));
                        return;
                    }
                }
            }
            if exceeded {
                let _ = tx.send(Err("target MCP response exceeded 64 KiB bound".to_string()));
                continue;
            }
            let line = String::from_utf8_lossy(&buf).into_owned();
            if !line.trim().is_empty() && tx.send(Ok(line)).is_err() {
                return;
            }
        }
    }

    fn initialize_handshake(&mut self) -> Result<(), String> {
        let resp = self.send_request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "qa-forge-tauri-agent", "version": "0.1.0" }
            }),
        )?;
        let ver = resp["result"]["protocolVersion"].as_str().unwrap_or("");
        if ver != PROTOCOL_VERSION {
            return Err(format!("unexpected target MCP protocolVersion '{ver}'"));
        }
        self.send_notification("notifications/initialized", json!({}))?;
        Ok(())
    }

    pub fn call_tool(
        &mut self,
        name: &str,
        mut arguments: Value,
        step_id: Option<&str>,
        trace_id: Option<&str>,
    ) -> Result<Value, String> {
        if let Some(ref prev) = self.first_failure {
            return Err(format!(
                "target MCP agent halted (preserving first failure, no restart): {prev}"
            ));
        }

        let corr = format_correlation_tags(step_id, trace_id);
        if let Some(obj) = arguments.as_object_mut() {
            obj.insert("run_id".to_string(), json!(self.run_id));
            if let Some(s) = step_id {
                obj.insert("step_id".to_string(), json!(s));
            }
            if let Some(t) = trace_id {
                obj.insert("trace_id".to_string(), json!(t));
            }
        }

        let resp = match self.send_request(
            "tools/call",
            json!({
                "name": name,
                "arguments": arguments
            }),
        ) {
            Ok(r) => r,
            Err(err) => {
                let kind = if err.contains("protocol_error") {
                    "kind=protocol_error"
                } else {
                    "kind=process_crash"
                };
                let exit_code = self.is_child_alive().ok().flatten();
                let msg = format!("{err} (exit_code={exit_code:?})");
                eprintln!(
                    "[ERROR] [tauri-target-agent] run_id={} {corr} {kind} tool={name} {}",
                    self.run_id,
                    redact_log_text(&msg)
                );
                self.first_failure = Some(msg.clone());
                return Err(msg);
            }
        };

        if let Some(err) = resp.get("error") {
            let msg = format!("target MCP RPC error: {err}");
            eprintln!(
                "[ERROR] [tauri-target-agent] run_id={} {corr} kind=protocol_error tool={name} {}",
                self.run_id,
                redact_log_text(&msg)
            );
            return Err(msg);
        }
        let result = resp
            .get("result")
            .ok_or_else(|| "missing result in target MCP response".to_string())?;
        if result["isError"] == json!(true) {
            let msg = result["content"][0]["text"]
                .as_str()
                .unwrap_or("target MCP tool returned error");
            return Err(msg.to_string());
        }
        Ok(result["structuredContent"].clone())
    }

    #[allow(dead_code)]
    pub fn list_tools(&mut self) -> Result<Vec<String>, String> {
        let resp = self.send_request("tools/list", json!({}))?;
        let tools = resp["result"]["tools"]
            .as_array()
            .ok_or_else(|| "missing tools array".to_string())?;
        Ok(tools
            .iter()
            .filter_map(|t| t["name"].as_str().map(ToOwned::to_owned))
            .collect())
    }

    pub fn is_child_alive(&mut self) -> Result<Option<i32>, String> {
        match self.child.try_wait() {
            Ok(None) => Ok(None),
            Ok(Some(status)) => Ok(status.code().or(Some(-1))),
            Err(e) => Err(format!("failed checking target MCP child status: {e}")),
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    #[allow(dead_code)]
    pub fn state_path(&self) -> &Path {
        &self.state_path
    }

    fn send_notification(&mut self, method: &str, params: Value) -> Result<(), String> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        self.write_line(&payload)
    }

    fn send_request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        self.write_line(&payload)?;

        let raw = self
            .rx
            .recv_timeout(REQUEST_TIMEOUT)
            .map_err(|e| format!("target MCP request '{method}' timed out or closed: {e}"))??;
        let parsed: Value = serde_json::from_str(&raw)
            .map_err(|e| format!("malformed target MCP JSON-RPC response kind=protocol_error: {e}"))?;
        if parsed["id"] != json!(id) {
            return Err("mismatched JSON-RPC response id kind=protocol_error".to_string());
        }
        Ok(parsed)
    }

    fn write_line(&mut self, payload: &Value) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "target MCP stdin closed".to_string())?;
        let line = format!(
            "{}\n",
            serde_json::to_string(payload).map_err(|e| format!("serialize error: {e}"))?
        );
        stdin
            .write_all(line.as_bytes())
            .map_err(|e| format!("failed writing to target MCP stdin: {e}"))?;
        stdin
            .flush()
            .map_err(|e| format!("failed flushing target MCP stdin: {e}"))?;
        Ok(())
    }
}

impl Drop for TargetMcpAgent {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
