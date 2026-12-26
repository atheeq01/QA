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
        let path = std::env::temp_dir().join(format!("qa_forge_{prefix}_{pid}_{seq}"));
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

#[test]
fn cli_writes_passed_summary_with_required_and_optional_counts() {
    let dir = TempDir::new("passed");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    fs::write(
        &input,
        r#"{
            "schema_version": 1,
            "tests": [
                {"name": "login_valid", "required": true, "status": "passed"},
                {"name": "search_item", "required": true, "status": "passed"},
                {"name": "optional_perf", "required": false, "status": "not_run"},
                {"name": "optional_hint", "required": false, "status": "blocked"}
            ]
        }"#,
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );

    let out_raw = fs::read_to_string(&output).unwrap();
    let json: Value = serde_json::from_str(&out_raw).unwrap();
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["aggregate_status"], "passed");
    assert_eq!(json["total_tests"], 4);
    assert_eq!(json["required_tests"], 2);
    assert_eq!(json["optional_tests"], 2);
    assert_eq!(json["counts"]["passed"], 2);
    assert_eq!(json["counts"]["blocked"], 1);
    assert_eq!(json["counts"]["not_run"], 1);
    assert_eq!(json["counts"]["failed"], 0);
    assert_eq!(json["counts"]["error"], 0);
    assert_eq!(json["tests"].as_array().unwrap().len(), 4);
}

#[test]
fn cli_optional_failed_prevents_passed_aggregate() {
    let dir = TempDir::new("optional_failed");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    fs::write(
        &input,
        r#"{
            "schema_version": 1,
            "tests": [
                {"name": "login_valid", "required": true, "status": "passed"},
                {"name": "optional_hint", "required": false, "status": "failed"}
            ]
        }"#,
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );

    let json: Value = serde_json::from_str(&fs::read_to_string(&output).unwrap()).unwrap();
    assert_eq!(json["aggregate_status"], "failed");
    assert_eq!(json["counts"]["passed"], 1);
    assert_eq!(json["counts"]["failed"], 1);
}

#[test]
fn cli_optional_error_prevents_passed_aggregate() {
    let dir = TempDir::new("optional_error");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    fs::write(
        &input,
        r#"{
            "schema_version": 1,
            "tests": [
                {"name": "login_valid", "required": true, "status": "passed"},
                {"name": "optional_probe", "required": false, "status": "error"}
            ]
        }"#,
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );

    let json: Value = serde_json::from_str(&fs::read_to_string(&output).unwrap()).unwrap();
    assert_eq!(json["aggregate_status"], "error");
    assert_eq!(json["counts"]["passed"], 1);
    assert_eq!(json["counts"]["error"], 1);
}

#[test]
fn cli_optional_only_produces_incomplete() {
    let dir = TempDir::new("optional_only");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    fs::write(
        &input,
        r#"{
            "schema_version": 1,
            "tests": [
                {"name": "opt_pass", "required": false, "status": "passed"}
            ]
        }"#,
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(res.status.success());
    let json: Value = serde_json::from_str(&fs::read_to_string(&output).unwrap()).unwrap();
    assert_eq!(json["aggregate_status"], "incomplete");
    assert_eq!(json["required_tests"], 0);
    assert_eq!(json["optional_tests"], 1);
}

#[test]
fn cli_aggregate_precedence_error_over_failed() {
    let dir = TempDir::new("precedence");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    fs::write(
        &input,
        r#"{
            "schema_version": 1,
            "tests": [
                {"name": "a", "required": true, "status": "failed"},
                {"name": "b", "required": true, "status": "error"},
                {"name": "c", "required": true, "status": "blocked"}
            ]
        }"#,
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(res.status.success());
    let json: Value = serde_json::from_str(&fs::read_to_string(&output).unwrap()).unwrap();
    assert_eq!(json["aggregate_status"], "error");
}

#[test]
fn cli_rejects_zero_tests_with_nonzero_exit() {
    let dir = TempDir::new("zero_tests");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    fs::write(&input, r#"{"schema_version": 1, "tests": []}"#).unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(!res.status.success());
    assert!(!output.exists());
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(stderr.contains("empty"));
}

#[test]
fn cli_rejects_malformed_json_without_echoing_input() {
    let dir = TempDir::new("malformed");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    let sentinel = "SENSITIVE_OR_RAW_CONTENT_MARKER";
    fs::write(&input, format!("{{\"schema_version\": 1, {sentinel}")).unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(!res.status.success());
    assert!(!output.exists());
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(!stderr.contains(sentinel));
}

#[test]
fn cli_rejects_duplicate_names() {
    let dir = TempDir::new("duplicate");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    fs::write(
        &input,
        r#"{
            "schema_version": 1,
            "tests": [
                {"name": "dup", "required": true, "status": "passed"},
                {"name": "dup", "required": true, "status": "passed"}
            ]
        }"#,
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(!res.status.success());
    assert!(!output.exists());
    assert!(String::from_utf8_lossy(&res.stderr).contains("duplicate"));
}

#[test]
fn cli_rejects_same_input_and_output_path() {
    let dir = TempDir::new("same_path");
    let input = dir.path.join("outcomes.json");
    let original =
        r#"{"schema_version": 1, "tests": [{"name": "a", "required": true, "status": "passed"}]}"#;
    fs::write(&input, original).unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            input.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(!res.status.success());
    assert!(String::from_utf8_lossy(&res.stderr).contains("distinct"));
    assert_eq!(fs::read_to_string(&input).unwrap(), original);
}

#[test]
fn cli_atomic_overwrite_replaces_existing_output_without_temp_files() {
    let dir = TempDir::new("atomic_overwrite");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    fs::write(
        &input,
        r#"{"schema_version": 1, "tests": [{"name": "a", "required": true, "status": "passed"}]}"#,
    )
    .unwrap();
    fs::write(&output, "stale content").unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(res.status.success());
    let json: Value = serde_json::from_str(&fs::read_to_string(&output).unwrap()).unwrap();
    assert_eq!(json["aggregate_status"], "passed");

    let entries: Vec<_> = fs::read_dir(&dir.path)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries.len(), 2);
    assert!(entries.contains(&"input.json".to_string()));
    assert!(entries.contains(&"output.json".to_string()));
}

#[test]
fn cli_help_and_invalid_args() {
    let help = Command::new(bin_path()).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage:"));

    let bad = Command::new(bin_path()).arg("summarize").output().unwrap();
    assert!(!bad.status.success());
    assert!(!bad.stderr.is_empty());
}

#[test]
fn cli_rejects_invalid_status_and_unknown_field_without_echoing_markers() {
    let dir = TempDir::new("sanitized_schema_errors");
    let input = dir.path.join("input.json");
    let output = dir.path.join("output.json");

    let status_marker = "SECRET_MARKER_DO_NOT_ECHO";
    fs::write(
        &input,
        format!(
            r#"{{
                "schema_version": 1,
                "tests": [
                    {{"name": "login_valid", "required": true, "status": "{status_marker}"}}
                ]
            }}"#
        ),
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(!res.status.success());
    assert!(!output.exists());
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(!stdout.contains(status_marker));
    assert!(!stderr.contains(status_marker));
    assert!(stderr.contains("malformed or invalid outcome JSON"));

    let field_marker = "SECRET_FIELD_DO_NOT_ECHO";
    fs::write(
        &input,
        format!(
            r#"{{
                "schema_version": 1,
                "{field_marker}": true,
                "tests": [
                    {{"name": "login_valid", "required": true, "status": "passed"}}
                ]
            }}"#
        ),
    )
    .unwrap();

    let res = Command::new(bin_path())
        .args([
            "summarize",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(!res.status.success());
    assert!(!output.exists());
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(!stdout.contains(field_marker));
    assert!(!stderr.contains(field_marker));
    assert!(stderr.contains("malformed or invalid outcome JSON"));
}
