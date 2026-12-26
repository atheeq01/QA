use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let pid = std::process::id();
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("qa_forge_smoke_{prefix}_{pid}_{seq}"));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_ui_automation")
}

fn extract_child_pid(text: &str) -> u32 {
    let marker = "child_pid=";
    let idx = text
        .find(marker)
        .unwrap_or_else(|| panic!("expected '{marker}' in output: {text}"));
    let rest = &text[idx + marker.len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits
        .parse::<u32>()
        .unwrap_or_else(|err| panic!("failed to parse child_pid from '{rest}': {err}"))
}

fn assert_pid_not_running(pid: u32) {
    if cfg!(windows) {
        let out = Command::new("cmd")
            .args([
                "/C",
                &format!(
                    "for /f \"tokens=2 delims=,\" %p in ('tasklist /FI \"PID eq {pid}\" /NH /FO CSV 2^>nul') do @echo %~p"
                ),
            ])
            .output()
            .expect("check pid");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let still_running = stdout.lines().any(|line| line.trim() == pid.to_string());
        assert!(
            !still_running,
            "expected child PID {pid} to be reaped, but still running: {stdout}"
        );
    }
}

#[test]
fn smoke_success_writes_valid_json_and_reaps_child() {
    let dir = TempDir::new("success");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    fs::write(
        &input,
        r#"{
            "schema_version": 1,
            "tests": [
                {"name": "smoke_req_1", "required": true, "status": "passed"},
                {"name": "smoke_opt_1", "required": false, "status": "not_run"}
            ]
        }"#,
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "mcp",
            "smoke",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .expect("run mcp smoke");

    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success(),
        "expected success; stdout={stdout}; stderr={stderr}"
    );
    assert!(stdout.contains("cleanup=confirmed"), "stdout={stdout}");
    let pid = extract_child_pid(&stdout);
    assert_pid_not_running(pid);

    let json: Value = serde_json::from_str(&fs::read_to_string(&output).unwrap()).unwrap();
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["aggregate_status"], "passed");
    assert_eq!(json["total_tests"], 2);
    assert_eq!(json["required_tests"], 1);
    assert_eq!(json["optional_tests"], 1);
    assert_eq!(json["counts"]["passed"], 1);
    assert_eq!(json["counts"]["not_run"], 1);
}

#[test]
fn smoke_default_input_succeeds_when_input_omitted() {
    let dir = TempDir::new("default");
    let output = dir.path.join("output.json");

    let res = Command::new(bin_path())
        .args(["mcp", "smoke", "--output", output.to_str().unwrap()])
        .output()
        .expect("run mcp smoke without --input");

    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success(),
        "expected success; stdout={stdout}; stderr={stderr}"
    );
    assert!(stdout.contains("cleanup=confirmed"), "stdout={stdout}");
    let pid = extract_child_pid(&stdout);
    assert_pid_not_running(pid);

    let json: Value = serde_json::from_str(&fs::read_to_string(&output).unwrap()).unwrap();
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["aggregate_status"], "passed");
    assert_eq!(json["total_tests"], 1);
}

#[test]
fn smoke_optional_only_input_yields_incomplete_verdict() {
    let dir = TempDir::new("optional_only");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    fs::write(
        &input,
        r#"{
            "schema_version": 1,
            "tests": [
                {"name": "opt_only", "required": false, "status": "passed"}
            ]
        }"#,
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "mcp",
            "smoke",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .expect("run mcp smoke");

    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let json: Value = serde_json::from_str(&fs::read_to_string(&output).unwrap()).unwrap();
    assert_eq!(json["aggregate_status"], "incomplete");
    assert_eq!(json["total_tests"], 1);
    assert_eq!(json["required_tests"], 0);
}

#[test]
fn smoke_zero_test_payload_fails_and_reaps_child() {
    let dir = TempDir::new("zero_tests");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    fs::write(&input, r#"{"schema_version": 1, "tests": []}"#).unwrap();

    let res = Command::new(bin_path())
        .args([
            "mcp",
            "smoke",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .expect("run mcp smoke");

    assert!(!res.status.success(), "zero-test payload must fail");
    assert!(!output.exists(), "output file must not be written on error");

    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(stderr.contains("cleanup=confirmed"), "stderr={stderr}");
    let pid = extract_child_pid(&stderr);
    assert_pid_not_running(pid);
}

#[test]
fn smoke_invalid_payload_fails_without_echoing_marker_and_reaps_child() {
    let dir = TempDir::new("invalid_payload");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");
    let secret_marker = "SECRET_MARKER_DO_NOT_ECHO";

    fs::write(
        &input,
        format!(
            r#"{{"schema_version": 1, "tests": [{{"name": "t1", "required": true, "status": "{secret_marker}"}}]}}"#
        ),
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "mcp",
            "smoke",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .expect("run mcp smoke");

    assert!(!res.status.success(), "invalid payload must fail");
    assert!(!output.exists(), "output file must not be written on error");

    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(!stdout.contains(secret_marker), "stdout leaked marker");
    assert!(!stderr.contains(secret_marker), "stderr leaked marker");
    assert!(stderr.contains("cleanup=confirmed"), "stderr={stderr}");
    let pid = extract_child_pid(&stderr);
    assert_pid_not_running(pid);
}

#[test]
fn smoke_malformed_json_fails_without_echoing_marker() {
    let dir = TempDir::new("malformed");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");
    let secret_marker = "SECRET_MARKER_DO_NOT_ECHO";

    fs::write(
        &input,
        format!("{{\"schema_version\": 1, \"broken\": {secret_marker}"),
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "mcp",
            "smoke",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .expect("run mcp smoke");

    assert!(!res.status.success());
    assert!(!output.exists());
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(!stdout.contains(secret_marker));
    assert!(!stderr.contains(secret_marker));
}

#[test]
fn smoke_rejects_same_input_output_and_invalid_timeout() {
    let dir = TempDir::new("cli_guards");
    let file = dir.path.join("same.json");
    fs::write(
        &file,
        r#"{"schema_version": 1, "tests": [{"name": "a", "required": true, "status": "passed"}]}"#,
    )
    .unwrap();

    let same_res = Command::new(bin_path())
        .args([
            "mcp",
            "smoke",
            "--input",
            file.to_str().unwrap(),
            "--output",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!same_res.status.success());

    let out = dir.path.join("out.json");
    let timeout_res = Command::new(bin_path())
        .args([
            "mcp",
            "smoke",
            "--output",
            out.to_str().unwrap(),
            "--timeout-ms",
            "5",
        ])
        .output()
        .unwrap();
    assert!(!timeout_res.status.success());
}

#[test]
fn smoke_rejects_oversized_input_before_spawning_worker() {
    let dir = TempDir::new("oversized_input");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");
    fs::write(&input, vec![b'x'; 65_537]).unwrap();

    let res = Command::new(bin_path())
        .args([
            "mcp",
            "smoke",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(!res.status.success());
    assert!(!output.exists());
    assert!(String::from_utf8_lossy(&res.stderr).contains("byte limit"));
    assert!(!String::from_utf8_lossy(&res.stderr).contains("child_pid="));
}
