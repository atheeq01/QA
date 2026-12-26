use serde_json::Value;
use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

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

#[test]
fn s6_tauri_rejects_unknown_subcommand_and_invalid_timeout() {
    let bad_sub = run_cli_with_deadline(&["tauri", "unknown"], Duration::from_secs(5));
    assert!(!bad_sub.status.success());

    let bad_timeout = run_cli_with_deadline(
        &["tauri", "run", "--timeout-ms", "0"],
        Duration::from_secs(5),
    );
    assert!(!bad_timeout.status.success());
}

#[test]
fn s6_tauri_real_webview2_login_search_order_oracle_and_uia_native_dialog() {
    let out = run_cli_with_deadline(
        &["tauri", "run", "--timeout-ms", "30000"],
        Duration::from_secs(35),
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "tauri run failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let report: Value = serde_json::from_str(&stdout).expect("valid JSON report");
    assert_eq!(report["profile_id"], "composite-tauri-dev");
    assert_eq!(report["login_status"], "authenticated:qa_user");
    assert!(
        report["search_text"]
            .as_str()
            .is_some_and(|s| s.contains("Customer Alpha"))
    );
    assert_eq!(report["form_result"], "saved:ord-001:total=9000:count=1");
    assert_eq!(report["oracle_authenticated"], true);
    assert_eq!(report["oracle_order_count"], 1);
    assert_eq!(report["oracle_saved_total_minor"], 9000);
    assert_eq!(report["native_dialog_observed"], true);
    assert_eq!(report["native_dialog_dismissed"], true);
    assert_eq!(report["fixture_cleanup_confirmed"], true);
    assert_eq!(report["worker_cleanup_confirmed"], true);
}

#[test]
fn s6_tauri_seeded_wrong_total_malformed_mcp_crash_and_packaged_release() {
    // 1. Seeded wrong persisted total via actual UI -> UI displays 9000, oracle detects 10000.
    let wrong_out = run_cli_with_deadline(
        &[
            "tauri",
            "fault-check",
            "--mode",
            "wrong_total",
            "--timeout-ms",
            "30000",
        ],
        Duration::from_secs(35),
    );
    let wrong_stdout = String::from_utf8_lossy(&wrong_out.stdout);
    let wrong_stderr = String::from_utf8_lossy(&wrong_out.stderr);
    assert!(
        wrong_out.status.success(),
        "wrong_total check failed:\nstdout:\n{wrong_stdout}\nstderr:\n{wrong_stderr}"
    );
    let wrong_json: Value = serde_json::from_str(&wrong_stdout).expect("wrong_total JSON");
    assert_eq!(wrong_json["oracle_order_count"], 1);
    assert_eq!(wrong_json["oracle_saved_total_minor"], 10000);
    assert_eq!(wrong_json["oracle_mismatch_detected"], true);
    assert_eq!(wrong_json["verdict_passed"], true);
    assert_eq!(wrong_json["cleanup_confirmed"], true);
    let wrong_ev = wrong_json["evidence_dir"].as_str().unwrap();
    assert!(std::path::Path::new(wrong_json["stderr_log_path"].as_str().unwrap()).is_file());
    let _ = std::fs::remove_dir_all(wrong_ev);

    // 2. Seeded malformed target MCP response -> protocol_error incident with propagated correlation.
    let mal_out = run_cli_with_deadline(
        &[
            "tauri",
            "fault-check",
            "--mode",
            "malformed",
            "--timeout-ms",
            "30000",
        ],
        Duration::from_secs(35),
    );
    let mal_stdout = String::from_utf8_lossy(&mal_out.stdout);
    let mal_stderr = String::from_utf8_lossy(&mal_out.stderr);
    assert!(
        mal_out.status.success(),
        "malformed check failed:\nstdout:\n{mal_stdout}\nstderr:\n{mal_stderr}"
    );
    let mal_json: Value = serde_json::from_str(&mal_stdout).expect("malformed JSON");
    assert_eq!(mal_json["verdict_passed"], true);
    assert_eq!(mal_json["cleanup_confirmed"], true);
    let mal_log_path = mal_json["stderr_log_path"].as_str().unwrap();
    let mal_log = std::fs::read_to_string(mal_log_path).expect("preserved malformed stderr.log");
    assert!(mal_log.contains("step_id=tauri_seed_malformed"));
    assert!(mal_log.contains("trace_id=trace-tauri-malformed"));
    let _ = std::fs::remove_dir_all(mal_json["evidence_dir"].as_str().unwrap());
    let mal_incidents = mal_json["incidents"].as_array().expect("mal incidents");
    assert!(mal_incidents.iter().any(|i| {
        i["kind"] == "protocol_error"
            && i["is_product_defect"] == true
            && i["correlation"] == "propagated"
    }));

    // 3. Seeded target MCP crash -> process_crash incident with propagated correlation, no restart.
    let crash_out = run_cli_with_deadline(
        &[
            "tauri",
            "fault-check",
            "--mode",
            "crash",
            "--timeout-ms",
            "30000",
        ],
        Duration::from_secs(35),
    );
    let crash_stdout = String::from_utf8_lossy(&crash_out.stdout);
    let crash_stderr = String::from_utf8_lossy(&crash_out.stderr);
    assert!(
        crash_out.status.success(),
        "crash check failed:\nstdout:\n{crash_stdout}\nstderr:\n{crash_stderr}"
    );
    let crash_json: Value = serde_json::from_str(&crash_stdout).expect("crash JSON");
    assert_eq!(crash_json["oracle_order_count"], 0);
    assert_eq!(crash_json["verdict_passed"], true);
    assert_eq!(crash_json["cleanup_confirmed"], true);
    let crash_log_path = crash_json["stderr_log_path"].as_str().unwrap();
    let crash_log = std::fs::read_to_string(crash_log_path).expect("preserved crash stderr.log");
    assert!(crash_log.contains("step_id=tauri_crash_target_mcp"));
    assert!(crash_log.contains("trace_id=trace-tauri-crash"));
    let _ = std::fs::remove_dir_all(crash_json["evidence_dir"].as_str().unwrap());
    let crash_incidents = crash_json["incidents"].as_array().expect("crash incidents");
    assert!(crash_incidents.iter().any(|i| {
        i["kind"] == "process_crash"
            && i["is_product_defect"] == true
            && i["correlation"] == "propagated"
    }));
    assert!(
        !crash_incidents
            .iter()
            .any(|i| i["kind"] == "expected_shutdown")
    );

    // 4. Isolated portable Release package launch without source tree -> sidecar handshake, no fault hook, no debug CDP.
    let pkg_out = run_cli_with_deadline(
        &["tauri", "package-smoke", "--timeout-ms", "15000"],
        Duration::from_secs(20),
    );
    let pkg_stdout = String::from_utf8_lossy(&pkg_out.stdout);
    let pkg_stderr = String::from_utf8_lossy(&pkg_out.stderr);
    assert!(
        pkg_out.status.success(),
        "package-smoke failed:\nstdout:\n{pkg_stdout}\nstderr:\n{pkg_stderr}"
    );
    let pkg_json: Value = serde_json::from_str(&pkg_stdout).expect("package JSON");
    assert_eq!(pkg_json["release_alive"], true);
    assert_eq!(pkg_json["sidecar_handshake_verified"], true);
    assert_eq!(pkg_json["fault_hook_absent"], true);
    assert_eq!(pkg_json["debug_cdp_closed"], true);
    assert_eq!(pkg_json["cleanup_confirmed"], true);
}
