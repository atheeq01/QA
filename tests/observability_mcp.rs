use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

static PORT_4173_LOCK: Mutex<()> = Mutex::new(());

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_ui_automation")
}

fn run_cli_with_deadline(args: &[&str], deadline: Duration) -> Output {
    let mut cmd = Command::new(bin_path());
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn ui_automation");

    let mut stdout_pipe = child.stdout.take().expect("stdout");
    let mut stderr_pipe = child.stderr.take().expect("stderr");

    let (tx, rx) = mpsc::channel();
    let out_tx = tx.clone();
    let out_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        let _ = out_tx.send(());
        buf
    });
    let err_tx = tx;
    let err_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        let _ = err_tx.send(());
        buf
    });

    for _ in 0..2 {
        if rx.recv_timeout(deadline).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("cli {args:?} timed out after {deadline:?}");
        }
    }

    let status = child.wait().expect("wait");
    let stdout = out_thread.join().expect("join stdout");
    let stderr = err_thread.join().expect("join stderr");
    Output {
        status,
        stdout,
        stderr,
    }
}

fn parse_stdout_json(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&stdout).unwrap_or_else(|err| {
        panic!(
            "expected JSON on stdout, err={err}\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

struct McpObsClient {
    child: Child,
    stdin: Option<ChildStdin>,
    reader: BufReader<ChildStdout>,
}

impl McpObsClient {
    fn spawn_initialized() -> Self {
        let mut child = Command::new(bin_path())
            .args(["mcp", "observability"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn mcp observability");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let mut client = Self {
            child,
            stdin: Some(stdin),
            reader: BufReader::new(stdout),
        };

        let init_resp = client.request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-11-25" }
        }));
        assert_eq!(init_resp["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(
            init_resp["result"]["serverInfo"]["name"],
            "qa-forge-observability"
        );

        client.notify(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        }));
        client
    }

    fn notify(&mut self, payload: &Value) {
        let st = self.stdin.as_mut().expect("stdin open");
        let line = format!("{}\n", serde_json::to_string(payload).unwrap());
        st.write_all(line.as_bytes()).expect("write notify");
        st.flush().expect("flush notify");
    }

    fn request(&mut self, payload: &Value) -> Value {
        self.notify(payload);
        let mut line = String::new();
        let n = self.reader.read_line(&mut line).expect("read response");
        assert!(n > 0, "unexpected EOF from mcp observability");
        serde_json::from_str(&line).expect("valid JSON-RPC response")
    }

    fn close(mut self) {
        drop(self.stdin.take());
        let status = self.child.wait().expect("wait mcp exit");
        assert!(
            status.success(),
            "mcp observability exited non-zero: {status}"
        );
    }
}

impl Drop for McpObsClient {
    fn drop(&mut self) {
        if self.stdin.is_some() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

struct DevStopGuard {
    run_id: Option<String>,
}

impl Drop for DevStopGuard {
    fn drop(&mut self) {
        if let Some(ref id) = self.run_id {
            let _ =
                run_cli_with_deadline(&["dev", "stop", "--run-id", id], Duration::from_secs(15));
        }
    }
}

fn post_fixture_reset_error(step_id: &str) {
    let body = json!({
        "broken_mode": "emit_handled_error",
        "step_id": step_id
    })
    .to_string();
    let mut stream = TcpStream::connect("127.0.0.1:4173").expect("connect 4173");
    let req = format!(
        "POST /__qa/reset HTTP/1.1\r\nHost: 127.0.0.1:4173\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).expect("write reset");
    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    assert!(resp.contains("200 OK"), "unexpected reset resp: {resp}");
}

#[test]
fn s4c_observability_mcp_group_cursor_redaction_and_incident_classification() {
    let _lock = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let mut mcp = McpObsClient::spawn_initialized();

    // 1. Verify all 7 observability tools are advertised with strict schemas.
    let list_resp = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    }));
    let tools = list_resp["result"]["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 7);
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        vec![
            "monitor_start",
            "logs_read",
            "process_status",
            "health_read",
            "incidents_read",
            "trace_read",
            "monitor_stop"
        ]
    );

    // Verify arbitrary URL on health_read is rejected (-32602).
    let bad_health = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "health_read",
            "arguments": { "url": "https://example.com/health" }
        }
    }));
    assert_eq!(bad_health["error"]["code"], -32602);

    // 2. Start live `web-dev` run and attach `monitor_start`.
    let start_out = run_cli_with_deadline(
        &[
            "dev",
            "start",
            "--profile",
            "web-dev",
            "--timeout-ms",
            "25000",
        ],
        Duration::from_secs(30),
    );
    assert!(start_out.status.success());
    let dev_state = parse_stdout_json(&start_out);
    let run_id = dev_state["run_id"].as_str().unwrap().to_string();
    let stderr_log_path = dev_state["stderr_log"].as_str().unwrap().to_string();
    let mut dev_guard = DevStopGuard {
        run_id: Some(run_id.clone()),
    };

    let mon_start = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "monitor_start",
            "arguments": { "run_id": run_id }
        }
    }));
    assert_eq!(mon_start["result"]["isError"], false);
    let monitor_id = mon_start["result"]["structuredContent"]["monitor_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        mon_start["result"]["structuredContent"]["status"],
        "monitoring"
    );

    // `process_status` + `health_read` while live.
    let proc_live = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": { "name": "process_status", "arguments": { "run_id": run_id } }
    }));
    assert_eq!(proc_live["result"]["structuredContent"]["alive"], true);
    assert_eq!(
        proc_live["result"]["structuredContent"]["lifecycle_status"],
        "ready"
    );
    assert_eq!(
        proc_live["result"]["structuredContent"]["expected_shutdown"],
        false
    );

    let health_live = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": { "name": "health_read", "arguments": { "run_id": run_id, "timeout_ms": 2000 } }
    }));
    assert_eq!(health_live["result"]["structuredContent"]["healthy"], true);
    assert_eq!(
        health_live["result"]["structuredContent"]["http_status"],
        200
    );

    // Seed a handled backend error + a secret-bearing stderr line.
    post_fixture_reset_error("s7_click_sign_in");
    {
        let mut f = OpenOptions::new()
            .append(true)
            .open(&stderr_log_path)
            .expect("append stderr");
        writeln!(
            f,
            "[WARN] auth debug token=SECRET_MARKER_DO_NOT_ECHO password=SYNTHETIC_VALID_PASS_2026"
        )
        .unwrap();
        f.flush().unwrap();
    }
    let log_deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let log = fs::read_to_string(&stderr_log_path).expect("read fixture stderr");
        if log.contains("synthetic handled backend exception") {
            break;
        }
        assert!(
            Instant::now() < log_deadline,
            "fixture error log did not arrive"
        );
        thread::sleep(Duration::from_millis(25));
    }

    // Cursor-based `logs_read` + secret redaction + cursor idempotence.
    let logs1 = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": "logs_read",
            "arguments": { "run_id": run_id, "stream": "stderr", "cursor": 0, "max_lines": 50 }
        }
    }));
    let logs1_raw = serde_json::to_string(&logs1).unwrap();
    assert!(!logs1_raw.contains("SECRET_MARKER_DO_NOT_ECHO"));
    assert!(!logs1_raw.contains("SYNTHETIC_VALID_PASS_2026"));
    let next_cursor = logs1["result"]["structuredContent"]["next_cursor"]
        .as_u64()
        .unwrap();
    assert!(next_cursor > 0);
    let entries1 = logs1["result"]["structuredContent"]["entries"]
        .as_array()
        .unwrap();
    assert!(entries1.iter().any(|e| e["redacted"] == true));

    let logs2 = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 8,
        "method": "tools/call",
        "params": {
            "name": "logs_read",
            "arguments": { "run_id": run_id, "stream": "stderr", "cursor": next_cursor, "max_lines": 50 }
        }
    }));
    assert!(
        logs2["result"]["structuredContent"]["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // `incidents_read` while alive: classifies `handled_error` WITHOUT misclassifying as `process_crash`.
    let inc_live = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": { "name": "incidents_read", "arguments": { "run_id": run_id } }
    }));
    let live_list = inc_live["result"]["structuredContent"]["incidents"]
        .as_array()
        .unwrap();
    assert!(
        live_list
            .iter()
            .any(|i| i["kind"] == "handled_error" && i["is_product_defect"] == true)
    );
    assert!(!live_list.iter().any(|i| i["kind"] == "process_crash"));

    // `trace_read`: propagated step_id vs timestamp_approx correlation.
    let trace_step = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "tools/call",
        "params": {
            "name": "trace_read",
            "arguments": { "run_id": run_id, "step_id": "s7_click_sign_in" }
        }
    }));
    let step_events = trace_step["result"]["structuredContent"]["events"]
        .as_array()
        .unwrap();
    assert_eq!(step_events.len(), 1);
    assert_eq!(step_events[0]["correlation"], "propagated");

    let trace_all = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 100,
        "method": "tools/call",
        "params": {
            "name": "trace_read",
            "arguments": { "run_id": run_id }
        }
    }));
    let all_events = trace_all["result"]["structuredContent"]["events"]
        .as_array()
        .unwrap();
    assert!(
        all_events
            .iter()
            .any(|e| e["correlation"] == "timestamp_approx")
    );
    assert!(all_events.iter().any(|e| e["correlation"] == "propagated"));

    // 3. Normal `dev stop` -> `expected_shutdown` (`is_product_defect: false`), NOT `process_crash`.
    let stop_out = run_cli_with_deadline(
        &["dev", "stop", "--run-id", &run_id],
        Duration::from_secs(15),
    );
    dev_guard.run_id = None;
    assert!(stop_out.status.success());

    let inc_stopped = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": { "name": "incidents_read", "arguments": { "run_id": run_id } }
    }));
    let stopped_list = inc_stopped["result"]["structuredContent"]["incidents"]
        .as_array()
        .unwrap();
    assert!(
        stopped_list
            .iter()
            .any(|i| { i["kind"] == "expected_shutdown" && i["is_product_defect"] == false })
    );
    assert!(!stopped_list.iter().any(|i| i["kind"] == "process_crash"));

    let mon_stop = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "tools/call",
        "params": { "name": "monitor_stop", "arguments": { "monitor_id": monitor_id } }
    }));
    assert_eq!(mon_stop["result"]["structuredContent"]["status"], "stopped");

    // 4. Seeded unexpected process crash (`taskkill /PID <pid> /T /F`) + missing log file -> `process_crash` + `missing_evidence`.
    let crash_start = run_cli_with_deadline(
        &[
            "dev",
            "start",
            "--profile",
            "web-dev",
            "--timeout-ms",
            "25000",
        ],
        Duration::from_secs(30),
    );
    assert!(crash_start.status.success());
    let crash_state = parse_stdout_json(&crash_start);
    let crash_run_id = crash_state["run_id"].as_str().unwrap().to_string();
    let crash_pid = crash_state["pid"].as_u64().unwrap();
    let crash_stdout_log = crash_state["stdout_log"].as_str().unwrap().to_string();

    let kill = Command::new("taskkill")
        .args(["/PID", &crash_pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("taskkill owned fixture");
    assert!(kill.success(), "taskkill owned fixture failed: {kill}");

    // Delete stdout.log so missing log evidence is also exercised.
    if Path::new(&crash_stdout_log).exists() {
        let _ = fs::remove_file(&crash_stdout_log);
    }

    let missing_log_resp = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 13,
        "method": "tools/call",
        "params": {
            "name": "logs_read",
            "arguments": { "run_id": crash_run_id, "stream": "stdout", "cursor": 0 }
        }
    }));
    assert_eq!(missing_log_resp["result"]["isError"], true);

    let crash_deadline = Instant::now() + Duration::from_secs(5);
    let crash_inc = loop {
        let cli_inc_out = run_cli_with_deadline(
            &["incidents", "--run-id", &crash_run_id],
            Duration::from_secs(10),
        );
        assert!(cli_inc_out.status.success());
        let report = parse_stdout_json(&cli_inc_out);
        if report["lifecycle_status"] == "unexpected_exit" {
            break report;
        }
        assert!(
            Instant::now() < crash_deadline,
            "owned fixture exit was not observed"
        );
        thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(crash_inc["lifecycle_status"], "unexpected_exit");
    let crash_list = crash_inc["incidents"].as_array().unwrap();
    assert!(crash_list.iter().any(|i| {
        i["kind"] == "process_crash"
            && i["is_product_defect"] == true
            && i["verdict_impact"] == "failed"
    }));
    assert!(
        crash_list
            .iter()
            .any(|i| { i["kind"] == "missing_evidence" && i["is_product_defect"] == false })
    );

    mcp.close();
}

struct SyntheticRuntimeDirGuard {
    dir: std::path::PathBuf,
}

impl Drop for SyntheticRuntimeDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn s4c_observability_mcp_f01_f03_classifications_and_bounded_large_log_scan() {
    let run_id = format!("run-synth-f01-f03-{}", std::process::id());
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let run_dir = manifest_dir.join(".qa-data").join("dev").join(&run_id);
    let _ = fs::remove_dir_all(&run_dir);
    fs::create_dir_all(&run_dir).expect("create synthetic runtime dir");
    let _guard = SyntheticRuntimeDirGuard {
        dir: run_dir.clone(),
    };

    let stdout_path = run_dir.join("stdout.log");
    let stderr_path = run_dir.join("stderr.log");
    let rotated_path = run_dir.join("stderr.log.1");
    fs::write(&stdout_path, "[INFO] synthetic service started\n").unwrap();
    fs::write(&rotated_path, "[INFO] previous rotated log segment\n").unwrap();

    {
        let mut f = fs::File::create(&stderr_path).unwrap();
        writeln!(
            f,
            "[ERROR] invalid login rejected expected=true step_id=s4_bad_login"
        )
        .unwrap();
        writeln!(
            f,
            "[ERROR] uncategorized error secret=SYNTHETIC_TEST_SECRET_VALUE"
        )
        .unwrap();
        writeln!(
            f,
            "[WARN] target response exceeded deadline kind=suspected_hang step_id=s4_search"
        )
        .unwrap();
        writeln!(
            f,
            "[ERROR] malformed target MCP protocol response kind=protocol_error trace_id=tr-900"
        )
        .unwrap();
        writeln!(
            f,
            "[WARN] collector disconnected kind=lost_collector dropped_events=4 correlation=missing"
        )
        .unwrap();
        let bulk = "[INFO] synthetic bulk filler line to exceed 64 KiB incident scan cap\n";
        for _ in 0..1500 {
            f.write_all(bulk.as_bytes()).unwrap();
        }
        f.flush().unwrap();
    }

    let state = json!({
        "schema_version": 1,
        "run_id": run_id,
        "profile_id": "web-dev",
        "component_id": "synthetic-backend",
        "status": "ready",
        "url": "http://127.0.0.1:4173/",
        "pid": null,
        "process_start_time_100ns": null,
        "started_at_epoch_ms": 1700000000000u64,
        "startup_duration_ms": 100,
        "exit_code": null,
        "cleanup_confirmed": true,
        "error": null,
        "stdout_log": stdout_path.to_string_lossy(),
        "stderr_log": stderr_path.to_string_lossy()
    });
    fs::write(
        run_dir.join("state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();

    let mut mcp = McpObsClient::spawn_initialized();

    let inc_resp = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 20,
        "method": "tools/call",
        "params": { "name": "incidents_read", "arguments": { "run_id": run_id } }
    }));
    assert_eq!(inc_resp["result"]["isError"], false);
    let sc = &inc_resp["result"]["structuredContent"];
    assert_eq!(sc["truncated"], true);
    assert_eq!(sc["log_pressure"], true);
    assert_eq!(sc["rotation_detected"], true);
    assert!(sc["missing_correlation_count"].as_u64().unwrap() >= 2);

    let sc_raw = serde_json::to_string(sc).unwrap();
    assert!(!sc_raw.contains("SYNTHETIC_TEST_SECRET_VALUE"));

    let incidents = sc["incidents"].as_array().unwrap();
    assert!(incidents.iter().any(|i| {
        i["kind"] == "expected_validation_rejection"
            && i["is_product_defect"] == false
            && i["verdict_impact"] == "needs_assertion_check"
            && i["correlation"] == "propagated"
    }));
    assert!(incidents.iter().any(|i| {
        i["kind"] == "uncertain_classification"
            && i["is_product_defect"] == false
            && i["verdict_impact"] == "inconclusive"
            && i["correlation"] == "missing"
    }));
    assert!(incidents.iter().any(|i| {
        i["kind"] == "suspected_hang"
            && i["is_product_defect"] == true
            && i["verdict_impact"] == "failed"
    }));
    assert!(incidents.iter().any(|i| {
        i["kind"] == "protocol_error"
            && i["is_product_defect"] == true
            && i["verdict_impact"] == "failed"
            && i["correlation"] == "propagated"
    }));
    assert!(incidents.iter().any(|i| {
        i["kind"] == "lost_collector"
            && i["is_product_defect"] == false
            && i["verdict_impact"] == "inconclusive"
            && i["correlation"] == "missing"
    }));
    assert!(
        incidents
            .iter()
            .any(|i| { i["kind"] == "missing_evidence" && i["is_product_defect"] == false })
    );

    let trace_resp = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 21,
        "method": "tools/call",
        "params": { "name": "trace_read", "arguments": { "run_id": run_id } }
    }));
    assert_eq!(trace_resp["result"]["isError"], false);
    let trace_sc = &trace_resp["result"]["structuredContent"];
    assert_eq!(trace_sc["truncated"], true);
    assert!(trace_sc["missing_correlation_count"].as_u64().unwrap() >= 1);
    let events = trace_sc["events"].as_array().unwrap();
    assert!(events.iter().any(|e| e["correlation"] == "missing"));
    assert!(events.iter().any(|e| e["correlation"] == "propagated"));

    mcp.close();
}
