use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_ui_automation")
}

fn run_probe(args: &[&str]) -> Output {
    Command::new(bin_path())
        .args(args)
        .output()
        .expect("failed to execute ui_automation binary")
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("qa_forge_probe_{prefix}_{pid}_{seq}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn probe_discovers_synthetic_web_fixture_without_executing_scripts() {
    let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/web");
    let output = run_probe(&["probe", "--project", fixture_dir.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "probe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON stdout");
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["execution_granted"], false);

    let components = json["candidate_components"]
        .as_array()
        .expect("candidate_components array");
    assert_eq!(components.len(), 1);
    let comp = &components[0];
    assert_eq!(comp["name"], "qa-forge-web-fixture");
    assert_eq!(comp["runtime"], "node");
    assert_eq!(comp["manifest_path"], "package.json");
    assert_eq!(comp["provenance"], "declared");

    let scripts = comp["scripts"].as_array().expect("scripts array");
    assert_eq!(scripts.len(), 2);
    assert_eq!(scripts[0]["name"], "build");
    assert_eq!(scripts[0]["reviewed_job_id"], "web-build");
    assert_eq!(scripts[0]["provenance"], "declared");
    assert_eq!(scripts[1]["name"], "dev");
    assert_eq!(scripts[1]["reviewed_job_id"], "web-dev-server");
    assert_eq!(scripts[1]["provenance"], "declared");

    let profile = &json["reviewed_profile"];
    assert_eq!(profile["schema_version"], 1);
    assert_eq!(profile["id"], "web-fixture");
    assert_eq!(profile["environment"], "isolated-test");
    assert_eq!(profile["execution_granted"], false);
    assert_eq!(profile["provenance"], "declared");
    assert_eq!(profile["profiles"][0]["id"], "web-dev");
    assert_eq!(profile["profiles"][0]["launch_job"], "web-dev-server");

    let jobs = profile["registered_jobs"]
        .as_array()
        .expect("registered_jobs array");
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0]["id"], "web-dev-server");
    assert_eq!(jobs[0]["provenance"], "declared");
    assert!(jobs[0].get("program").is_none());
    assert!(jobs[0].get("args").is_none());
    assert_eq!(jobs[1]["id"], "web-build");
    assert_eq!(jobs[1]["provenance"], "declared");
    assert!(jobs[1].get("program").is_none());
    assert!(jobs[1].get("args").is_none());
}

#[test]
fn probe_reads_only_root_cargo_manifest_without_recursing() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let output = run_probe(&["probe", "--project", repo_root.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "probe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON stdout");
    let components = json["candidate_components"]
        .as_array()
        .expect("candidate_components array");
    assert_eq!(components.len(), 1);
    assert_eq!(components[0]["name"], "ui_automation");
    assert_eq!(components[0]["runtime"], "rust");
    assert_eq!(components[0]["manifest_path"], "Cargo.toml");
    assert_eq!(components[0]["provenance"], "declared");
    assert!(json["reviewed_profile"].is_null());
}

#[test]
fn probe_does_not_execute_scripts_or_scan_subdirectories() {
    let temp = TempDir::new("no_exec_no_recurse");
    let marker = temp.path().join("executed.marker");
    let pkg = format!(
        r#"{{"name":"fixture-check","scripts":{{"dev":"touch {}"}}}}"#,
        marker.display().to_string().replace('\\', "/")
    );
    fs::write(temp.path().join("package.json"), pkg).unwrap();
    let nested = temp.path().join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(
        nested.join("package.json"),
        r#"{"name":"nested-should-not-appear"}"#,
    )
    .unwrap();

    let output = run_probe(&["probe", "--project", temp.path().to_str().unwrap()]);
    assert!(output.status.success());
    assert!(!marker.exists(), "probe must never execute scripts");

    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    let components = json["candidate_components"].as_array().unwrap();
    assert_eq!(components.len(), 1);
    assert_eq!(components[0]["name"], "fixture-check");
}

#[test]
fn probe_rejects_missing_project_path() {
    let missing = std::env::temp_dir().join("qa_forge_probe_definitely_missing_dir_12345");
    let output = run_probe(&["probe", "--project", missing.to_str().unwrap()]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("failed to access project path"));
}

#[test]
fn probe_rejects_file_as_project_path() {
    let temp = TempDir::new("file_not_dir");
    let file_path = temp.path().join("not_a_dir.txt");
    fs::write(&file_path, "hello").unwrap();

    let output = run_probe(&["probe", "--project", file_path.to_str().unwrap()]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("is not a directory"));
}

#[test]
fn probe_rejects_directory_without_supported_manifests() {
    let temp = TempDir::new("empty_dir");
    let output = run_probe(&["probe", "--project", temp.path().to_str().unwrap()]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no supported root manifest"));
}

#[test]
fn probe_rejects_malformed_package_json() {
    let temp = TempDir::new("bad_pkg_json");
    fs::write(temp.path().join("package.json"), "{ not valid json").unwrap();

    let output = run_probe(&["probe", "--project", temp.path().to_str().unwrap()]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("malformed package.json"));
}

#[test]
fn probe_rejects_oversized_manifest() {
    let temp = TempDir::new("oversized_pkg");
    let padding = "a".repeat(70 * 1024);
    let oversized = format!(r#"{{"name":"big","description":"{padding}"}}"#);
    fs::write(temp.path().join("package.json"), oversized).unwrap();

    let output = run_probe(&["probe", "--project", temp.path().to_str().unwrap()]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("exceeds maximum size"));
}

#[test]
fn probe_rejects_malformed_cargo_toml() {
    let temp = TempDir::new("bad_cargo");
    fs::write(temp.path().join("Cargo.toml"), "[package\nname = \"x\"").unwrap();

    let output = run_probe(&["probe", "--project", temp.path().to_str().unwrap()]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("malformed Cargo.toml"));
}

#[test]
fn probe_rejects_unsupported_profile_schema_version() {
    let temp = TempDir::new("bad_profile_ver");
    fs::write(temp.path().join("package.json"), r#"{"name":"ok"}"#).unwrap();
    fs::write(
        temp.path().join("qa-profile.json"),
        r#"{
  "schema_version": 99,
  "id": "x",
  "environment": "isolated-test",
  "profiles": [],
  "registered_jobs": [],
  "allowed_http_origins": [],
  "ai": {"mode": "disabled", "allow_cloud": false}
}"#,
    )
    .unwrap();

    let output = run_probe(&["probe", "--project", temp.path().to_str().unwrap()]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unsupported qa-profile.json schema_version"));
}

#[test]
fn probe_rejects_profile_with_unknown_launch_job() {
    let temp = TempDir::new("bad_profile_job");
    fs::write(temp.path().join("package.json"), r#"{"name":"ok"}"#).unwrap();
    fs::write(
        temp.path().join("qa-profile.json"),
        r#"{
  "schema_version": 1,
  "id": "x",
  "environment": "isolated-test",
  "profiles": [
    {
      "id": "web-dev",
      "platform": "chromium",
      "working_dir": ".",
      "build_job": null,
      "launch_job": "missing-job",
      "readiness": {"url": "http://127.0.0.1:4173/", "test_id": "app-ready", "timeout_ms": 1000},
      "owned_process": true
    }
  ],
  "registered_jobs": [
    {"id": "web-dev-server", "program": "npm", "args": ["run", "dev"]}
  ],
  "allowed_http_origins": ["http://127.0.0.1:4173"],
  "ai": {"mode": "disabled", "allow_cloud": false}
}"#,
    )
    .unwrap();

    let output = run_probe(&["probe", "--project", temp.path().to_str().unwrap()]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unknown launch_job"));
}

#[test]
fn probe_omits_raw_manifest_commands_and_profile_job_arguments() {
    let temp = TempDir::new("redacts_secrets");
    let cmd_secret = "SYNTHETIC_SECRET_CMD_MARKER_9F2A";
    let arg_secret = "SYNTHETIC_SECRET_ARG_MARKER_7C4E";

    fs::write(
        temp.path().join("package.json"),
        format!(
            r#"{{"name":"secret-probe-fixture","scripts":{{"dev":"node server.js --token={cmd_secret}"}}}}"#
        ),
    )
    .unwrap();
    fs::write(
        temp.path().join("qa-profile.json"),
        format!(
            r#"{{
  "schema_version": 1,
  "id": "secret-check",
  "environment": "isolated-test",
  "profiles": [
    {{
      "id": "web-dev",
      "platform": "chromium",
      "working_dir": ".",
      "build_job": null,
      "launch_job": "web-dev-server",
      "readiness": {{"url": "http://127.0.0.1:4173/", "test_id": "app-ready", "timeout_ms": 1000}},
      "owned_process": true
    }}
  ],
  "registered_jobs": [
    {{"id": "web-dev-server", "program": "npm", "args": ["run", "dev", "--", "--api-key={arg_secret}"]}}
  ],
  "allowed_http_origins": ["http://127.0.0.1:4173"],
  "ai": {{"mode": "disabled", "allow_cloud": false}}
}}"#
        ),
    )
    .unwrap();

    let output = run_probe(&["probe", "--project", temp.path().to_str().unwrap()]);
    assert!(
        output.status.success(),
        "probe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stdout.contains(cmd_secret),
        "stdout must not expose raw package.json script command"
    );
    assert!(
        !stderr.contains(cmd_secret),
        "stderr must not expose raw package.json script command"
    );
    assert!(
        !stdout.contains(arg_secret),
        "stdout must not expose raw qa-profile registered_job args"
    );
    assert!(
        !stderr.contains(arg_secret),
        "stderr must not expose raw qa-profile registered_job args"
    );

    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON stdout");
    assert_eq!(json["execution_granted"], false);
    assert_eq!(json["reviewed_profile"]["execution_granted"], false);

    let script = &json["candidate_components"][0]["scripts"][0];
    assert_eq!(script["name"], "dev");
    assert_eq!(script["reviewed_job_id"], "web-dev-server");
    assert_eq!(script["provenance"], "declared");
    assert!(script.get("command_preview").is_none());

    let job = &json["reviewed_profile"]["registered_jobs"][0];
    assert_eq!(job["id"], "web-dev-server");
    assert_eq!(job["provenance"], "declared");
    assert!(job.get("program").is_none());
    assert!(job.get("args").is_none());
}
