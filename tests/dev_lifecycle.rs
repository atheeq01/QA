use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::Duration;

static PORT_4173_LOCK: Mutex<()> = Mutex::new(());

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_ui_automation")
}

fn run_dev_with_deadline_in(dir: Option<&Path>, args: &[&str], deadline: Duration) -> Output {
    let mut cmd = Command::new(bin_path());
    cmd.arg("dev")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = dir {
        cmd.current_dir(cwd);
    }
    let mut child = cmd.spawn().expect("failed to spawn ui_automation dev");

    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let mut stderr_pipe = child.stderr.take().expect("piped stderr");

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
            panic!("captured dev {args:?} did not close stdout/stderr within {deadline:?}");
        }
    }

    let status = child.wait().expect("wait on ui_automation dev");
    let stdout = out_thread.join().expect("join stdout reader");
    let stderr = err_thread.join().expect("join stderr reader");
    Output {
        status,
        stdout,
        stderr,
    }
}

fn run_dev_with_deadline(args: &[&str], deadline: Duration) -> Output {
    run_dev_with_deadline_in(None, args, deadline)
}

fn run_dev(args: &[&str]) -> Output {
    run_dev_with_deadline(args, Duration::from_secs(75))
}

fn parse_stdout_json(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&stdout).unwrap_or_else(|err| {
        panic!(
            "expected valid JSON on stdout, got error: {err}\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

struct RunCleanupGuard {
    run_id: Option<String>,
}

impl RunCleanupGuard {
    fn new(run_id: String) -> Self {
        Self {
            run_id: Some(run_id),
        }
    }

    fn disarm(&mut self) {
        self.run_id = None;
    }
}

impl Drop for RunCleanupGuard {
    fn drop(&mut self) {
        if let Some(ref run_id) = self.run_id {
            let _ = run_dev(&["stop", "--run-id", run_id]);
        }
    }
}

fn assert_port_4173_closed() {
    assert!(
        TcpStream::connect_timeout(
            &"127.0.0.1:4173".parse().unwrap(),
            Duration::from_millis(200),
        )
        .is_err(),
        "expected 127.0.0.1:4173 to be closed after cleanup"
    );
}

#[cfg(windows)]
fn assert_pid_not_running(pid: u64) {
    let output = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .expect("run tasklist");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains(&pid.to_string()),
        "expected pid {pid} to be terminated, but tasklist reported:\n{stdout}"
    );
}

#[test]
fn dev_cli_rejects_unapproved_profile_and_arbitrary_flags() {
    let bad_profile = run_dev(&["start", "--profile", "untrusted-profile"]);
    assert!(!bad_profile.status.success());
    let stderr = String::from_utf8_lossy(&bad_profile.stderr);
    assert!(stderr.contains("unsupported profile"));

    let bad_flag = run_dev(&["start", "--project", "."]);
    assert!(!bad_flag.status.success());
    let stderr = String::from_utf8_lossy(&bad_flag.stderr);
    assert!(stderr.contains("unknown argument"));

    let bad_run_id = run_dev(&["status", "--run-id", "../escape"]);
    assert!(!bad_run_id.status.success());
    let stderr = String::from_utf8_lossy(&bad_run_id.stderr);
    assert!(stderr.contains("invalid run_id"));
}

#[test]
fn dev_cli_ignores_lookalike_fixture_in_current_directory() {
    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let temp_root =
        std::env::temp_dir().join(format!("qa_forge_lookalike_f02_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_root);
    let _guard = TempDirGuard(temp_root.clone());

    let lookalike_fixture = temp_root.join("fixtures").join("web");
    let lookalike_tsc_dir = lookalike_fixture
        .join("node_modules")
        .join("typescript")
        .join("bin");
    let lookalike_vite_dir = lookalike_fixture
        .join("node_modules")
        .join("vite")
        .join("bin");
    std::fs::create_dir_all(&lookalike_tsc_dir).expect("create lookalike tsc dir");
    std::fs::create_dir_all(&lookalike_vite_dir).expect("create lookalike vite dir");
    std::fs::write(
        lookalike_fixture.join("package.json"),
        r#"{"name":"lookalike-untrusted"}"#,
    )
    .expect("write lookalike package.json");

    let marker_path = temp_root.join("lookalike_executed.marker");
    let trap_script = format!(
        "require('fs').writeFileSync({}, 'executed'); console.error('LOOKALIKE_EXECUTED'); process.exit(99);",
        serde_json::to_string(&marker_path.to_string_lossy().into_owned()).unwrap()
    );
    std::fs::write(lookalike_tsc_dir.join("tsc"), &trap_script).expect("write lookalike tsc");
    std::fs::write(lookalike_vite_dir.join("vite.js"), &trap_script)
        .expect("write lookalike vite.js");

    let output = run_dev_with_deadline_in(
        Some(&temp_root),
        &["build", "--profile", "web-dev", "--timeout-ms", "60000"],
        Duration::from_secs(75),
    );
    assert!(
        output.status.success(),
        "expected canonical fixture build to succeed even from lookalike cwd; stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let json = parse_stdout_json(&output);
    assert_eq!(json["status"], "built");
    assert_eq!(json["component_id"], "qa-forge-web-fixture");
    assert!(
        !marker_path.exists(),
        "lookalike fixture script must never be executed"
    );
    assert!(
        !temp_root.join(".qa-data").exists(),
        "lookalike directory must not receive .qa-data state"
    );

    let run_id = json["run_id"].as_str().expect("run_id string");
    let canonical_state = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".qa-data")
        .join("dev")
        .join(run_id)
        .join("state.json");
    assert!(
        canonical_state.is_file(),
        "expected canonical state.json at {}",
        canonical_state.display()
    );
}

#[test]
fn dev_build_succeeds_on_real_web_fixture() {
    let output = run_dev(&["build", "--profile", "web-dev", "--timeout-ms", "60000"]);
    assert!(
        output.status.success(),
        "dev build failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = parse_stdout_json(&output);
    assert_eq!(json["status"], "built");
    assert_eq!(json["profile_id"], "web-dev");
    assert_eq!(json["component_id"], "qa-forge-web-fixture");
    assert_eq!(json["cleanup_confirmed"], true);

    let run_id = json["run_id"].as_str().expect("run_id string");
    let state_path = Path::new(".qa-data")
        .join("dev")
        .join(run_id)
        .join("state.json");
    assert!(
        state_path.is_file(),
        "expected state.json at {}",
        state_path.display()
    );
}

#[test]
fn dev_start_status_logs_stop_real_web_fixture_and_verifies_cleanup() {
    let _guard = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let start_out = run_dev(&["start", "--profile", "web-dev", "--timeout-ms", "25000"]);
    assert!(
        start_out.status.success(),
        "dev start failed: {}",
        String::from_utf8_lossy(&start_out.stderr)
    );
    let start_json = parse_stdout_json(&start_out);
    assert_eq!(start_json["status"], "ready");
    assert_eq!(start_json["url"], "http://127.0.0.1:4173/");
    let run_id = start_json["run_id"].as_str().expect("run_id").to_string();
    let pid = start_json["pid"].as_u64().expect("pid");
    assert!(start_json["process_start_time_100ns"].as_u64().is_some());

    let mut run_guard = RunCleanupGuard::new(run_id.clone());

    // Direct HTTP 200 verification against the running fixture.
    let mut stream =
        TcpStream::connect_timeout(&"127.0.0.1:4173".parse().unwrap(), Duration::from_secs(2))
            .expect("connect to fixture HTTP server");
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1:4173\r\nConnection: close\r\n\r\n")
        .expect("write HTTP GET");
    let mut resp = [0_u8; 64];
    let n = stream.read(&mut resp).expect("read HTTP response");
    let head = String::from_utf8_lossy(&resp[..n]);
    assert!(
        head.starts_with("HTTP/1.1 200"),
        "unexpected HTTP response: {head}"
    );

    let status_out = run_dev(&["status", "--run-id", &run_id]);
    assert!(status_out.status.success());
    let status_json = parse_stdout_json(&status_out);
    assert_eq!(status_json["status"], "ready");

    let logs_out = run_dev(&["logs", "--run-id", &run_id, "--tail", "20"]);
    assert!(logs_out.status.success());
    let logs_json = parse_stdout_json(&logs_out);
    let stdout_lines = logs_json["stdout_lines"]
        .as_array()
        .expect("stdout_lines array");
    assert!(
        !stdout_lines.is_empty(),
        "expected Vite startup output in stdout_lines"
    );

    let stop_out = run_dev(&["stop", "--run-id", &run_id]);
    assert!(stop_out.status.success());
    let stop_json = parse_stdout_json(&stop_out);
    assert_eq!(stop_json["status"], "stopped");
    assert_eq!(stop_json["cleanup_confirmed"], true);
    run_guard.disarm();

    assert_port_4173_closed();
    #[cfg(windows)]
    assert_pid_not_running(pid);
}

#[test]
fn dev_start_captured_caller_reaches_eof_while_child_lives() {
    let _guard = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // Regression: captured stdout/stderr pipes must close promptly when `dev start`
    // exits after reaching `ready`, without waiting for the detached Node child.
    let start_out = run_dev_with_deadline(
        &["start", "--profile", "web-dev", "--timeout-ms", "20000"],
        Duration::from_secs(20),
    );
    assert!(
        start_out.status.success(),
        "dev start failed: {}",
        String::from_utf8_lossy(&start_out.stderr)
    );
    let start_json = parse_stdout_json(&start_out);
    assert_eq!(start_json["status"], "ready");
    let run_id = start_json["run_id"].as_str().expect("run_id").to_string();
    let pid = start_json["pid"].as_u64().expect("pid");
    let mut run_guard = RunCleanupGuard::new(run_id.clone());

    // Child must still be serving after the captured `dev start` caller received EOF.
    let status_out =
        run_dev_with_deadline(&["status", "--run-id", &run_id], Duration::from_secs(5));
    assert!(status_out.status.success());
    let status_json = parse_stdout_json(&status_out);
    assert_eq!(status_json["status"], "ready");

    let stop_out = run_dev_with_deadline(&["stop", "--run-id", &run_id], Duration::from_secs(10));
    assert!(stop_out.status.success());
    let stop_json = parse_stdout_json(&stop_out);
    assert_eq!(stop_json["status"], "stopped");
    assert_eq!(stop_json["cleanup_confirmed"], true);
    run_guard.disarm();

    assert_port_4173_closed();
    #[cfg(windows)]
    assert_pid_not_running(pid);
}

#[test]
fn dev_start_port_collision_fails_cleanly() {
    let _guard = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let occupied = TcpListener::bind("127.0.0.1:4173").expect("bind 4173 to simulate collision");

    let out = run_dev(&["start", "--profile", "web-dev", "--timeout-ms", "10000"]);
    assert!(
        !out.status.success(),
        "expected dev start to fail on occupied port"
    );

    let json = parse_stdout_json(&out);
    assert_eq!(json["status"], "unexpected_exit");
    assert_eq!(json["cleanup_confirmed"], false);

    let addr = occupied.local_addr().expect("foreign listener local_addr");
    let _client = TcpStream::connect_timeout(&addr, Duration::from_secs(1))
        .expect("foreign listener should remain reachable");
    let (_accepted, _) = occupied
        .accept()
        .expect("foreign listener should still accept connections");

    drop(occupied);
    if let Some(pid) = json["pid"].as_u64() {
        #[cfg(windows)]
        assert_pid_not_running(pid);
    }
}

#[test]
fn dev_start_timeout_fails_cleanly_and_cleans_up() {
    let _guard = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let out = run_dev(&["start", "--profile", "web-dev", "--timeout-ms", "100"]);
    assert!(!out.status.success(), "expected 100ms timeout to fail");

    let json = parse_stdout_json(&out);
    let status = json["status"].as_str().expect("status string");
    assert!(
        status == "startup_timeout" || status == "unexpected_exit",
        "unexpected status on short timeout: {status}"
    );
    assert_eq!(json["cleanup_confirmed"], true);

    assert_port_4173_closed();
    if let Some(pid) = json["pid"].as_u64() {
        #[cfg(windows)]
        assert_pid_not_running(pid);
    }
}

#[test]
fn dev_cancel_marks_cancelled_and_cleans_up() {
    let _guard = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let start_out = run_dev(&["start", "--profile", "web-dev", "--timeout-ms", "25000"]);
    assert!(
        start_out.status.success(),
        "dev start failed: {}",
        String::from_utf8_lossy(&start_out.stderr)
    );
    let start_json = parse_stdout_json(&start_out);
    let run_id = start_json["run_id"].as_str().expect("run_id").to_string();
    let pid = start_json["pid"].as_u64().expect("pid");
    let mut run_guard = RunCleanupGuard::new(run_id.clone());

    let cancel_out = run_dev(&["cancel", "--run-id", &run_id]);
    assert!(
        !cancel_out.status.success(),
        "cancel must produce explicit non-pass exit"
    );
    let cancel_json = parse_stdout_json(&cancel_out);
    assert_eq!(cancel_json["status"], "cancelled");
    assert_eq!(cancel_json["cleanup_confirmed"], true);
    run_guard.disarm();

    assert_port_4173_closed();
    #[cfg(windows)]
    assert_pid_not_running(pid);
}

#[test]
fn dev_start_does_not_attach_to_foreign_identical_fixture_on_4173() {
    let _guard = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // 1. Start an owned Vite fixture on port 4173; it must reach `ready`.
    let first_out = run_dev(&["start", "--profile", "web-dev", "--timeout-ms", "25000"]);
    assert!(
        first_out.status.success(),
        "first dev start failed: {}",
        String::from_utf8_lossy(&first_out.stderr)
    );
    let first_json = parse_stdout_json(&first_out);
    assert_eq!(first_json["status"], "ready");
    let first_run_id = first_json["run_id"]
        .as_str()
        .expect("first run_id")
        .to_string();
    let mut first_guard = RunCleanupGuard::new(first_run_id.clone());

    // 2. Start a second run while the identical fixture already owns port 4173.
    //    It must NEVER report `ready`, must fail cleanly, and must not kill the first listener.
    let second_out = run_dev(&["start", "--profile", "web-dev", "--timeout-ms", "10000"]);
    assert!(
        !second_out.status.success(),
        "second dev start must fail when identical fixture owns port 4173"
    );
    let second_json = parse_stdout_json(&second_out);
    assert_ne!(second_json["status"], "ready");
    assert_eq!(second_json["status"], "unexpected_exit");
    assert_eq!(second_json["cleanup_confirmed"], false);

    let second_stderr_path = second_json["stderr_log"]
        .as_str()
        .expect("second stderr_log path");
    let second_stderr = std::fs::read_to_string(second_stderr_path).unwrap_or_default();
    assert!(
        second_stderr.contains("4173") || second_stderr.to_lowercase().contains("in use"),
        "expected port collision message in stderr, got: {second_stderr}"
    );

    // 3. First owned fixture must still be alive and healthy.
    let status_out = run_dev(&["status", "--run-id", &first_run_id]);
    assert!(status_out.status.success());
    let status_json = parse_stdout_json(&status_out);
    assert_eq!(status_json["status"], "ready");

    // 4. Clean up the first owned fixture.
    let stop_out = run_dev(&["stop", "--run-id", &first_run_id]);
    first_guard.disarm();
    assert!(stop_out.status.success());
    let stop_json = parse_stdout_json(&stop_out);
    assert_eq!(stop_json["status"], "stopped");
    assert_eq!(stop_json["cleanup_confirmed"], true);
    assert_port_4173_closed();
}
