use serde_json::Value;
use std::io::Read;
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::Duration;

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
    let mut child = cmd.spawn().expect("failed to spawn ui_automation");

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
            panic!("captured cli {args:?} did not close stdout/stderr within {deadline:?}");
        }
    }

    let status = child.wait().expect("wait on ui_automation");
    let stdout = out_thread.join().expect("join stdout reader");
    let stderr = err_thread.join().expect("join stderr reader");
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
            "expected valid JSON on stdout, got error: {err}\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

struct DevStopGuard {
    run_id: Option<String>,
}

impl Drop for DevStopGuard {
    fn drop(&mut self) {
        if let Some(ref run_id) = self.run_id {
            let _ = run_cli_with_deadline(
                &["dev", "stop", "--run-id", run_id],
                Duration::from_secs(15),
            );
        }
    }
}

#[test]
fn browser_inspect_cli_rejects_arbitrary_flags_and_action_subcommands() {
    let out1 = run_cli_with_deadline(
        &["browser", "inspect", "--url", "https://example.com"],
        Duration::from_secs(5),
    );
    assert!(!out1.status.success());

    let out2 = run_cli_with_deadline(
        &["browser", "inspect", "--js", "alert(1)"],
        Duration::from_secs(5),
    );
    assert!(!out2.status.success());

    let out3 = run_cli_with_deadline(
        &["browser", "inspect", "--timeout-ms", "100"],
        Duration::from_secs(5),
    );
    assert!(!out3.status.success());

    let out4 = run_cli_with_deadline(
        &["browser", "click", "--testid", "open-dashboard"],
        Duration::from_secs(5),
    );
    assert!(!out4.status.success());
}

#[test]
fn browser_inspect_fails_cleanly_when_fixture_server_is_not_running() {
    let _guard = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if TcpStream::connect("127.0.0.1:4173").is_ok() {
        panic!("port 4173 is unexpectedly occupied before negative browser inspect test");
    }

    let out = run_cli_with_deadline(
        &["browser", "inspect", "--timeout-ms", "6000"],
        Duration::from_secs(20),
    );
    assert!(
        !out.status.success(),
        "browser inspect must fail when fixture server is down"
    );
    let report = parse_stdout_json(&out);
    assert_eq!(report["url"], "http://127.0.0.1:4173/");
    assert_eq!(report["dom_ready_verified"], false);
    assert!(report["inventory"].is_null());
    assert_eq!(report["cleanup_confirmed"], true);
    assert_eq!(report["profile_removed"], true);
    assert_eq!(report["debug_port_closed"], true);

    let profile_dir = report["profile_dir"].as_str().expect("profile_dir");
    assert!(!Path::new(profile_dir).exists());
}

#[test]
fn browser_inspect_captures_real_fixture_login_inventory_redacts_secret_and_cleans_up() {
    let _lock = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());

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
    assert!(
        start_out.status.success(),
        "dev start failed: stdout={} stderr={}",
        String::from_utf8_lossy(&start_out.stdout),
        String::from_utf8_lossy(&start_out.stderr)
    );
    let dev_state = parse_stdout_json(&start_out);
    let run_id = dev_state["run_id"].as_str().expect("run_id").to_string();
    let mut dev_guard = DevStopGuard {
        run_id: Some(run_id.clone()),
    };

    let inspect_out = run_cli_with_deadline(
        &[
            "browser",
            "inspect",
            "--timeout-ms",
            "15000",
            "--find-testid",
            "open-dashboard",
        ],
        Duration::from_secs(25),
    );
    assert!(
        inspect_out.status.success(),
        "browser inspect failed: stdout={} stderr={}",
        String::from_utf8_lossy(&inspect_out.stdout),
        String::from_utf8_lossy(&inspect_out.stderr)
    );

    let raw_stdout = String::from_utf8_lossy(&inspect_out.stdout);
    assert!(
        !raw_stdout.contains("SYNTHETIC_TEST_SECRET_VALUE"),
        "synthetic secret value leaked into inspect output"
    );

    let report = parse_stdout_json(&inspect_out);
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["status"], "ready");
    assert_eq!(report["url"], "http://127.0.0.1:4173/");
    assert_eq!(report["dom_ready_verified"], true);
    assert_eq!(report["cleanup_confirmed"], true);
    assert_eq!(report["profile_removed"], true);
    assert_eq!(report["debug_port_closed"], true);

    let profile_dir = report["profile_dir"].as_str().expect("profile_dir");
    assert!(!Path::new(profile_dir).exists());

    let inventory = &report["inventory"];
    assert_eq!(inventory["login_marker_verified"], true);
    assert_eq!(inventory["dashboard_marker_verified"], false);
    assert_eq!(inventory["truncated"], false);
    assert!(
        inventory["frame_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert!(
        inventory["observation_revision"]
            .as_u64()
            .is_some_and(|r| r >= 1)
    );

    let controls = inventory["controls"].as_array().expect("controls array");
    let open_dash = controls
        .iter()
        .find(|c| c["test_id"] == "open-dashboard")
        .expect("open-dashboard button present");
    assert_eq!(open_dash["role"], "button");
    assert_eq!(open_dash["accessible_name"], "Open dashboard");
    assert_eq!(open_dash["redacted"], false);
    assert!(open_dash["dom_node_id"].as_i64().is_some_and(|id| id > 0));
    assert!(
        open_dash["backend_node_id"]
            .as_i64()
            .is_some_and(|id| id > 0)
    );
    assert!(
        open_dash["ax_node_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );

    let secret_ctrl = controls
        .iter()
        .find(|c| c["test_id"] == "synthetic-secret")
        .expect("synthetic-secret input present");
    assert_eq!(secret_ctrl["input_type"], "password");
    assert_eq!(secret_ctrl["redacted"], true);
    assert_eq!(secret_ctrl["accessible_name"], "[REDACTED]");

    let find_result = &report["find_result"];
    assert_eq!(find_result["status"], "found");
    assert_eq!(find_result["target"]["test_id"], "open-dashboard");
    assert_eq!(find_result["target"]["role"], "button");

    let stop_out = run_cli_with_deadline(
        &["dev", "stop", "--run-id", &run_id],
        Duration::from_secs(15),
    );
    assert!(stop_out.status.success(), "dev stop failed");
    dev_guard.run_id = None;
}
