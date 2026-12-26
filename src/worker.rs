use crate::types::OutcomeSummaryOutput;
use crate::write_atomic;
use serde_json::{Value, json};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;
pub const MIN_TIMEOUT_MS: u64 = 50;
pub const MAX_TIMEOUT_MS: u64 = 30_000;
const GRACEFUL_SHUTDOWN_MS: u64 = 1_000;
const KILL_WAIT_MS: u64 = 2_000;
const READER_JOIN_MS: u64 = 1_000;
const MAX_PROTOCOL_LINE_BYTES: usize = 1024 * 1024;
const MAX_SMOKE_INPUT_BYTES: usize = 64 * 1024;
const MAX_STDERR_BYTES: usize = 64 * 1024;
const MCP_PROTOCOL_VERSION: &str = "2025-11-25";
const TOOL_EVALUATE_OUTCOMES: &str = "evaluate_outcomes";

#[derive(Debug, Clone)]
pub struct SmokeOptions {
    pub input_path: Option<PathBuf>,
    pub output_path: PathBuf,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupReport {
    pub pid: u32,
    pub confirmed: bool,
    pub forced_kill: bool,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone)]
pub struct SmokeReport {
    pub cleanup: CleanupReport,
    pub output: OutcomeSummaryOutput,
}

#[derive(Debug)]
enum StdoutEvent {
    Line(String),
    TooLong,
    Eof,
    IoError(String),
}

struct OwnedChild {
    child: Child,
    stdin: Option<ChildStdin>,
    pid: u32,
    reap_attempted: bool,
}

impl OwnedChild {
    fn new(mut child: Child) -> Self {
        let pid = child.id();
        let stdin = child.stdin.take();
        Self {
            child,
            stdin,
            pid,
            reap_attempted: false,
        }
    }

    fn close_stdin(&mut self) {
        drop(self.stdin.take());
    }

    fn send_json_line(&mut self, value: &Value) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "child stdin is already closed".to_string())?;
        serde_json::to_writer(&mut *stdin, value)
            .map_err(|err| format!("failed to serialize MCP request: {err}"))?;
        stdin
            .write_all(b"\n")
            .map_err(|err| format!("failed to write MCP request newline: {err}"))?;
        stdin
            .flush()
            .map_err(|err| format!("failed to flush MCP request to child stdin: {err}"))?;
        Ok(())
    }

    fn wait_for_exit_bounded(&mut self, timeout: Duration) -> Option<Option<i32>> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Some(status.code()),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return None,
            }
        }
    }

    fn reap(mut self, graceful_timeout: Duration) -> CleanupReport {
        self.reap_attempted = true;
        self.close_stdin();

        if let Some(exit_code) = self.wait_for_exit_bounded(graceful_timeout) {
            return CleanupReport {
                pid: self.pid,
                confirmed: true,
                forced_kill: false,
                exit_code,
            };
        }

        let _ = self.child.kill();
        match self.wait_for_exit_bounded(Duration::from_millis(KILL_WAIT_MS)) {
            Some(exit_code) => CleanupReport {
                pid: self.pid,
                confirmed: true,
                forced_kill: true,
                exit_code,
            },
            None => CleanupReport {
                pid: self.pid,
                confirmed: false,
                forced_kill: true,
                exit_code: None,
            },
        }
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if self.reap_attempted {
            return;
        }
        self.close_stdin();
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.wait_for_exit_bounded(Duration::from_millis(KILL_WAIT_MS));
        }
    }
}

pub fn run_smoke(options: &SmokeOptions) -> Result<SmokeReport, String> {
    if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&options.timeout_ms) {
        return Err(format!(
            "timeout_ms must be between {MIN_TIMEOUT_MS} and {MAX_TIMEOUT_MS}"
        ));
    }

    let payload = match &options.input_path {
        Some(path) => {
            let file = fs::File::open(path)
                .map_err(|err| format!("failed to read input '{}': {err}", path.display()))?;
            let mut bytes = Vec::new();
            file.take((MAX_SMOKE_INPUT_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|err| format!("failed to read input '{}': {err}", path.display()))?;
            if bytes.len() > MAX_SMOKE_INPUT_BYTES {
                return Err(format!(
                    "smoke input exceeds {MAX_SMOKE_INPUT_BYTES} byte limit"
                ));
            }
            let raw = String::from_utf8(bytes)
                .map_err(|_| "smoke input must be UTF-8 JSON".to_string())?;
            serde_json::from_str::<Value>(&raw).map_err(|_| {
                "malformed or invalid outcome JSON: syntax validation failed".to_string()
            })?
        }
        None => default_smoke_payload(),
    };

    let exe = std::env::current_exe()
        .map_err(|err| format!("failed to resolve current executable path: {err}"))?;
    let timeout = Duration::from_millis(options.timeout_ms);

    run_smoke_with_target(&exe, &["mcp"], payload, timeout, &options.output_path)
}

fn default_smoke_payload() -> Value {
    json!({
        "schema_version": 1,
        "tests": [
            {
                "name": "mcp_smoke_self_test",
                "required": true,
                "status": "passed"
            }
        ]
    })
}

fn run_smoke_with_target(
    exe: &Path,
    args: &[&str],
    payload: Value,
    timeout: Duration,
    output_path: &Path,
) -> Result<SmokeReport, String> {
    let child = Command::new(exe)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            format!(
                "failed to spawn owned MCP worker '{}': {err}",
                exe.display()
            )
        })?;

    let mut owned = OwnedChild::new(child);
    let pid = owned.pid;

    let stdout = owned
        .child
        .stdout
        .take()
        .ok_or_else(|| format!("owned worker pid={pid} missing stdout pipe"))?;
    let stderr = owned
        .child
        .stderr
        .take()
        .ok_or_else(|| format!("owned worker pid={pid} missing stderr pipe"))?;

    let (stdout_tx, stdout_rx) = mpsc::sync_channel::<StdoutEvent>(16);
    let (stdout_done_tx, stdout_done_rx) = mpsc::sync_channel::<()>(1);
    let (stderr_done_tx, stderr_done_rx) = mpsc::sync_channel::<()>(1);
    let stdout_handle = thread::spawn(move || {
        read_stdout_loop(stdout, stdout_tx);
        let _ = stdout_done_tx.try_send(());
    });
    let stderr_handle = thread::spawn(move || {
        let bytes = drain_stderr_bounded(stderr, MAX_STDERR_BYTES);
        let _ = stderr_done_tx.try_send(());
        bytes
    });

    let deadline = Instant::now() + timeout;
    let protocol_result = execute_mcp_smoke(&mut owned, &stdout_rx, payload, deadline);

    // Drop the receiver before reaping/joining so read_stdout_loop cannot block on SyncSender::send.
    drop(stdout_rx);

    let graceful_budget = Duration::from_millis(GRACEFUL_SHUTDOWN_MS).min(timeout);
    let cleanup = owned.reap(graceful_budget);

    let readers_stopped = if cleanup.confirmed {
        let join_budget = Duration::from_millis(READER_JOIN_MS);
        let stdout_stopped = join_bounded(stdout_handle, &stdout_done_rx, join_budget);
        let stderr_stopped = join_bounded(stderr_handle, &stderr_done_rx, join_budget);
        stdout_stopped && stderr_stopped
    } else {
        false
    };

    if !cleanup.confirmed {
        return Err(format!(
            "incomplete: failed to confirm cleanup of owned worker child_pid={}",
            cleanup.pid
        ));
    }
    if !readers_stopped {
        return Err(format!(
            "incomplete: failed to confirm owned worker pipe-reader cleanup child_pid={}",
            cleanup.pid
        ));
    }

    let summary = match protocol_result {
        Ok(summary) => summary,
        Err(err) => {
            return Err(format!(
                "{err} (child_pid={} cleanup=confirmed)",
                cleanup.pid
            ));
        }
    };

    if cleanup.forced_kill || cleanup.exit_code != Some(0) {
        return Err(format!(
            "owned worker did not exit cleanly after EOF (child_pid={} exit_code={:?} forced_kill={} cleanup=confirmed)",
            cleanup.pid, cleanup.exit_code, cleanup.forced_kill
        ));
    }

    let serialized = serde_json::to_vec_pretty(&summary)
        .map_err(|err| format!("failed to serialize smoke result output: {err}"))?;
    write_atomic(output_path, &serialized)?;

    Ok(SmokeReport {
        cleanup,
        output: summary,
    })
}

fn execute_mcp_smoke(
    owned: &mut OwnedChild,
    stdout_rx: &mpsc::Receiver<StdoutEvent>,
    payload: Value,
    deadline: Instant,
) -> Result<OutcomeSummaryOutput, String> {
    let init_id = json!(1);
    owned.send_json_line(&json!({
        "jsonrpc": "2.0",
        "id": init_id,
        "method": "initialize",
        "params": {
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "qa-forge-smoke",
                "version": env!("CARGO_PKG_VERSION")
            }
        }
    }))?;

    let init_resp = recv_json_response(stdout_rx, deadline, "initialize")?;
    validate_response_envelope(&init_resp, &init_id, "initialize")?;
    if init_resp["result"]["protocolVersion"].as_str() != Some(MCP_PROTOCOL_VERSION) {
        return Err("MCP initialize returned unexpected protocolVersion".to_string());
    }
    if !init_resp["result"]["capabilities"]["tools"].is_object() {
        return Err("MCP initialize missing capabilities.tools object".to_string());
    }

    owned.send_json_line(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }))?;

    let list_id = json!(2);
    owned.send_json_line(&json!({
        "jsonrpc": "2.0",
        "id": list_id,
        "method": "tools/list",
        "params": {}
    }))?;

    let list_resp = recv_json_response(stdout_rx, deadline, "tools/list")?;
    validate_response_envelope(&list_resp, &list_id, "tools/list")?;
    let has_tool = list_resp["result"]["tools"]
        .as_array()
        .is_some_and(|tools| {
            tools
                .iter()
                .any(|tool| tool["name"].as_str() == Some(TOOL_EVALUATE_OUTCOMES))
        });
    if !has_tool {
        return Err("MCP tools/list did not advertise evaluate_outcomes".to_string());
    }

    let call_id = json!(3);
    owned.send_json_line(&json!({
        "jsonrpc": "2.0",
        "id": call_id,
        "method": "tools/call",
        "params": {
            "name": TOOL_EVALUATE_OUTCOMES,
            "arguments": payload
        }
    }))?;

    let call_resp = recv_json_response(stdout_rx, deadline, "tools/call")?;
    validate_response_envelope(&call_resp, &call_id, "tools/call")?;

    let result = &call_resp["result"];
    if result["isError"].as_bool() == Some(true) {
        let msg = result["content"]
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(|item| item["text"].as_str())
            .unwrap_or("evaluate_outcomes tool returned an error");
        return Err(format!("MCP tools/call failed: {msg}"));
    }

    let structured = result
        .get("structuredContent")
        .ok_or_else(|| "MCP tools/call response missing structuredContent".to_string())?;
    let summary: OutcomeSummaryOutput = serde_json::from_value(structured.clone())
        .map_err(|_| "MCP tools/call structuredContent failed schema validation".to_string())?;
    if summary.total_tests == 0 {
        return Err("incomplete: MCP tools/call returned zero tests".to_string());
    }

    Ok(summary)
}

fn recv_json_response(
    stdout_rx: &mpsc::Receiver<StdoutEvent>,
    deadline: Instant,
    stage: &str,
) -> Result<Value, String> {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!("MCP {stage} timed out waiting for worker response"));
        }
        let remaining = deadline.saturating_duration_since(now);
        match stdout_rx.recv_timeout(remaining) {
            Ok(StdoutEvent::Line(line)) => {
                if line.trim().is_empty() {
                    continue;
                }
                return serde_json::from_str::<Value>(&line).map_err(|_| {
                    format!("MCP {stage} received malformed JSON-RPC line from worker")
                });
            }
            Ok(StdoutEvent::TooLong) => {
                return Err(format!(
                    "MCP {stage} response exceeded {MAX_PROTOCOL_LINE_BYTES} byte limit"
                ));
            }
            Ok(StdoutEvent::Eof) => {
                return Err(format!(
                    "MCP {stage} worker closed stdout unexpectedly before responding"
                ));
            }
            Ok(StdoutEvent::IoError(err)) => {
                return Err(format!("MCP {stage} failed reading worker stdout: {err}"));
            }
            Err(RecvTimeoutError::Timeout) => {
                return Err(format!("MCP {stage} timed out waiting for worker response"));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(format!("MCP {stage} worker stdout channel disconnected"));
            }
        }
    }
}

fn validate_response_envelope(
    resp: &Value,
    expected_id: &Value,
    stage: &str,
) -> Result<(), String> {
    if resp.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(format!("MCP {stage} response missing jsonrpc \"2.0\""));
    }
    if resp.get("id") != Some(expected_id) {
        return Err(format!("MCP {stage} response id mismatch"));
    }
    if let Some(err_obj) = resp.get("error") {
        let code = err_obj.get("code").and_then(Value::as_i64).unwrap_or(-1);
        return Err(format!("MCP {stage} returned JSON-RPC error code {code}"));
    }
    if !resp.get("result").is_some_and(Value::is_object) {
        return Err(format!("MCP {stage} response missing result object"));
    }
    Ok(())
}

fn read_stdout_loop<R: io::Read>(stdout: R, tx: mpsc::SyncSender<StdoutEvent>) {
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::with_capacity(4096);

    loop {
        buf.clear();
        match read_bounded_line(&mut reader, &mut buf, MAX_PROTOCOL_LINE_BYTES) {
            Ok(LineRead::Eof) => {
                let _ = tx.send(StdoutEvent::Eof);
                break;
            }
            Ok(LineRead::TooLong) => {
                let _ = tx.send(StdoutEvent::TooLong);
                break;
            }
            Ok(LineRead::Line) => match std::str::from_utf8(&buf) {
                Ok(s) => {
                    let trimmed = s.trim_end_matches(['\r', '\n']).to_string();
                    if tx.send(StdoutEvent::Line(trimmed)).is_err() {
                        break;
                    }
                }
                Err(_) => {
                    let _ = tx.send(StdoutEvent::IoError(
                        "non-UTF-8 bytes in worker stdout".to_string(),
                    ));
                    break;
                }
            },
            Err(err) => {
                let _ = tx.send(StdoutEvent::IoError(err.to_string()));
                break;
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

fn drain_stderr_bounded<R: io::Read>(mut stderr: R, max_bytes: usize) -> Vec<u8> {
    let mut collected = Vec::new();
    let mut scratch = [0u8; 1024];
    loop {
        match stderr.read(&mut scratch) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(collected.len());
                if remaining > 0 {
                    let take = n.min(remaining);
                    collected.extend_from_slice(&scratch[..take]);
                }
            }
        }
    }
    collected
}

fn join_bounded<T>(
    handle: thread::JoinHandle<T>,
    done_rx: &mpsc::Receiver<()>,
    timeout: Duration,
) -> bool {
    match done_rx.recv_timeout(timeout) {
        Ok(()) | Err(RecvTimeoutError::Disconnected) => handle.join().is_ok(),
        Err(RecvTimeoutError::Timeout) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HANG_HELPER_READY_MARKER: &str = "QA_FORGE_HANG_HELPER_READY";

    #[test]
    fn hang_helper_for_cleanup_test() {
        if std::env::var_os("QA_FORGE_HANG_HELPER").is_some() {
            if std::env::var_os("QA_FORGE_HANG_HELPER_SIGNAL_READY").is_some() {
                println!("\n{HANG_HELPER_READY_MARKER}");
                let _ = io::stdout().flush();
            }
            thread::sleep(Duration::from_secs(30));
        }
    }

    fn spawn_hang_helper(piped_stdio: bool, signal_ready: bool) -> Child {
        let exe = std::env::current_exe().expect("current_exe");
        let mut cmd = Command::new(&exe);
        cmd.env("QA_FORGE_HANG_HELPER", "1");
        if signal_ready {
            cmd.env("QA_FORGE_HANG_HELPER_SIGNAL_READY", "1");
        }
        cmd.args([
            "-q",
            "--exact",
            "--nocapture",
            "worker::tests::hang_helper_for_cleanup_test",
        ])
        .stdin(Stdio::piped())
        .stdout(if piped_stdio {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(if piped_stdio {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        cmd.spawn().expect("spawn hang helper")
    }

    #[test]
    fn rejects_out_of_bounds_timeout() {
        let low = SmokeOptions {
            input_path: None,
            output_path: PathBuf::from("out.json"),
            timeout_ms: 10,
        };
        assert!(run_smoke(&low).is_err());

        let high = SmokeOptions {
            input_path: None,
            output_path: PathBuf::from("out.json"),
            timeout_ms: 120_000,
        };
        assert!(run_smoke(&high).is_err());
    }

    #[test]
    fn protocol_failure_reaps_real_non_mcp_child() {
        let exe = std::env::current_exe().expect("current_exe");
        let out_path = std::env::temp_dir().join(format!(
            "qa_forge_worker_proto_fail_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&out_path);

        // In unit tests `current_exe()` is the test binary; pass `--list` so it emits
        // multiple non-JSON-RPC lines (exceeding the bounded stdout channel) and exits
        // without recursively re-running the test suite.
        let err = run_smoke_with_target(
            &exe,
            &["--list"],
            default_smoke_payload(),
            Duration::from_millis(2_000),
            &out_path,
        )
        .unwrap_err();

        assert!(err.contains("child_pid="), "err={err}");
        assert!(err.contains("cleanup=confirmed"), "err={err}");
        assert!(!out_path.exists());
    }

    #[test]
    fn timeout_force_kills_and_reaps_exact_hanging_child() {
        let mut child = spawn_hang_helper(true, true);

        let pid = child.id();
        assert!(matches!(child.try_wait(), Ok(None)));

        let mut owned = OwnedChild::new(child);
        let stdout = owned.child.stdout.take().expect("stdout");
        let stderr = owned.child.stderr.take().expect("stderr");
        let (tx, rx) = mpsc::sync_channel(4);
        let (stdout_done_tx, stdout_done_rx) = mpsc::sync_channel::<()>(1);
        let (stderr_done_tx, stderr_done_rx) = mpsc::sync_channel::<()>(1);
        let stdout_handle = thread::spawn(move || {
            read_stdout_loop(stdout, tx);
            let _ = stdout_done_tx.try_send(());
        });
        let stderr_handle = thread::spawn(move || {
            let bytes = drain_stderr_bounded(stderr, MAX_STDERR_BYTES);
            let _ = stderr_done_tx.try_send(());
            bytes
        });

        // Drain the Rust test harness banner until the helper reports it is entering sleep.
        let ready_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = ready_deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "hang helper did not emit ready marker before deadline"
            );
            match rx.recv_timeout(remaining) {
                Ok(StdoutEvent::Line(line)) if line.trim() == HANG_HELPER_READY_MARKER => break,
                Ok(StdoutEvent::Line(_)) => continue,
                other => {
                    panic!("unexpected stdout event while waiting for hang helper ready: {other:?}")
                }
            }
        }
        assert!(matches!(owned.child.try_wait(), Ok(None)));

        let deadline = Instant::now() + Duration::from_millis(120);
        let proto_err = execute_mcp_smoke(&mut owned, &rx, default_smoke_payload(), deadline)
            .expect_err("hanging child must time out");
        assert!(proto_err.contains("timed out"), "proto_err={proto_err}");

        drop(rx);
        let report = owned.reap(Duration::from_millis(50));
        let join_budget = Duration::from_millis(READER_JOIN_MS);
        assert!(join_bounded(stdout_handle, &stdout_done_rx, join_budget));
        assert!(join_bounded(stderr_handle, &stderr_done_rx, join_budget));

        assert_eq!(report.pid, pid);
        assert!(report.confirmed);
        assert!(report.forced_kill);
    }

    #[test]
    fn drop_guard_reaps_hanging_child() {
        let mut child = spawn_hang_helper(false, false);
        assert!(matches!(child.try_wait(), Ok(None)));

        let owned = OwnedChild::new(child);
        drop(owned);
    }
}
