use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "qa_forge_pilot_report_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self { path: dir }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_valid_s7_perf(root: &Path, workload_id: &str, all_passed: bool, cleanup: bool) {
    let payload = serde_json::json!({
        "schema_version": 1,
        "workload_id": workload_id,
        "workload_mode": "dev",
        "packaged_metrics_available": false,
        "packaged_mode_note": "SECRET_PATH_SHOULD_NOT_ECHO C:\\secret\\path",
        "tracing_available": false,
        "sample_count_per_variant": 3,
        "baseline": {
            "all_scenarios_passed": all_passed,
            "search_action_ms": { "median": 63.0 }
        },
        "slow_fixture": {
            "all_scenarios_passed": all_passed,
            "search_action_ms": { "median": 388.0 }
        },
        "comparison": {
            "slow_search_regression_observed": true,
            "summary_note": "FREE_TEXT_SHOULD_NOT_ECHO"
        },
        "cleanup_confirmed": cleanup
    });
    fs::write(
        root.join("s7-performance.json"),
        serde_json::to_vec_pretty(&payload).unwrap(),
    )
    .unwrap();
}

fn write_valid_source_index(root: &Path, component_id: &str) {
    let dir = root.join("source-index");
    fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("tauri.sqlite3");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(
        r#"
            CREATE TABLE index_metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE files (
                rel_path TEXT PRIMARY KEY,
                component_id TEXT NOT NULL,
                language TEXT NOT NULL,
                content_sha256 TEXT NOT NULL,
                byte_len INTEGER NOT NULL,
                status TEXT NOT NULL,
                parser_context TEXT NOT NULL,
                build_context TEXT NOT NULL,
                last_revision TEXT NOT NULL
            );
            CREATE TABLE symbols (id INTEGER PRIMARY KEY);
            CREATE TABLE controls (id INTEGER PRIMARY KEY);
            CREATE TABLE edges (id INTEGER PRIMARY KEY);
            "#,
    )
    .unwrap();
    conn.execute(
            "INSERT INTO files (rel_path, component_id, language, content_sha256, byte_len, status, parser_context, build_context, last_revision) VALUES (?1, ?2, 'rust', 'abc', 10, 'indexed', 'tree-sitter', 'none', 'rev1')",
            rusqlite::params!["src/secret_path_not_echoed.rs", component_id],
        )
        .unwrap();
}

#[test]
fn missing_qa_data_root_never_passes() {
    let guard = TempDirGuard::new("missing_root");
    let missing = guard.path.join("nonexistent-qa-data");
    let report = render_from_root(&missing).expect("missing root returns incomplete report");
    assert_eq!(report.release_verdict, ReleaseVerdict::Incomplete);
    assert_eq!(report.performance.status, EvidenceStatus::Missing);
    assert_eq!(report.inventory.status, EvidenceStatus::Missing);
    assert_eq!(
        report.independent_assertions.status,
        EvidenceStatus::Missing
    );
    assert!(
        report
            .unknown_and_incomplete
            .contains(&"qa_data_root_missing".to_string())
    );
}

#[test]
fn valid_historical_evidence_redacts_free_text_and_stays_incomplete() {
    let guard = TempDirGuard::new("valid_historical");
    let root = &guard.path;
    write_valid_s7_perf(root, "qa-forge-web-fixture:WEB-FORM-001", true, true);
    write_valid_source_index(root, "tauri-react-ui");

    let obs_dir = root.join("observability");
    fs::create_dir_all(&obs_dir).unwrap();
    fs::write(
        obs_dir.join("mon-1.json"),
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "run_id": "run-1",
            "component_id": "qa-forge-web-fixture",
            "status": "stopped",
            "final_stdout_bytes": 100,
            "final_stderr_bytes": 0,
            "secret_output": "TOP_SECRET_TARGET_OUTPUT"
        }))
        .unwrap(),
    )
    .unwrap();

    let dev_run = root.join("dev").join("web-dev-1");
    fs::create_dir_all(&dev_run).unwrap();
    fs::write(
        dev_run.join("state.json"),
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "run_id": "web-dev-1",
            "component_id": "qa-forge-web-fixture",
            "status": "stopped",
            "exit_code": 0,
            "cleanup_confirmed": true,
            "stdout_log": "C:\\private\\stdout.log",
            "stderr_log": "C:\\private\\stderr.log"
        }))
        .unwrap(),
    )
    .unwrap();

    let report = render_from_root(root).expect("valid historical evidence renders");
    assert_eq!(
        report.performance.status,
        EvidenceStatus::VerifiedHistorical
    );
    assert!(!report.performance.is_current_run);
    assert_eq!(report.inventory.status, EvidenceStatus::VerifiedHistorical);
    assert_eq!(report.inventory.total_files, 1);
    assert_eq!(report.diagnostics.observability_records_valid, 1);
    assert_eq!(report.diagnostics.dev_state_cleanup_confirmed, 1);
    assert_eq!(report.release_verdict, ReleaseVerdict::Incomplete);
    assert!(report.provenance.read_only);
    assert!(!report.provenance.network_egress);
    assert!(report.provenance.historical_evidence_only);
    assert!(!report.platform_capabilities.is_empty());
    assert!(!report.s7_limits.is_empty());

    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("SECRET_PATH_SHOULD_NOT_ECHO"));
    assert!(!json.contains("FREE_TEXT_SHOULD_NOT_ECHO"));
    assert!(!json.contains("TOP_SECRET_TARGET_OUTPUT"));
    assert!(!json.contains("secret_path_not_echoed"));
    assert!(!json.contains("stdout.log"));
    assert!(!json.contains("stderr.log"));
}

#[test]
fn failing_evidence_produces_failed_verdict() {
    let guard = TempDirGuard::new("failing");
    let root = &guard.path;
    write_valid_s7_perf(root, "qa-forge-web-fixture:WEB-FORM-001", false, false);

    let report = render_from_root(root).expect("failing evidence renders");
    assert_eq!(report.performance.status, EvidenceStatus::Failed);
    assert_eq!(report.release_verdict, ReleaseVerdict::Failed);
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.code == "performance_workload_or_cleanup_failed")
    );
}

#[test]
fn malformed_evidence_blocks_verdict() {
    let guard = TempDirGuard::new("malformed");
    let root = &guard.path;
    fs::write(root.join("s7-performance.json"), b"{not valid json").unwrap();

    let report = render_from_root(root).expect("malformed evidence renders as blocked");
    assert_eq!(report.performance.status, EvidenceStatus::Malformed);
    assert_eq!(report.release_verdict, ReleaseVerdict::Blocked);
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.code == "invalid_performance_json")
    );
}

#[test]
fn wrong_scope_evidence_blocks_verdict() {
    let guard = TempDirGuard::new("wrong_scope");
    let root = &guard.path;
    write_valid_s7_perf(root, "unapproved-external-app:PROD-001", true, true);
    write_valid_source_index(root, "unapproved-external-app");

    let report = render_from_root(root).expect("wrong scope evidence renders as blocked");
    assert_eq!(report.performance.status, EvidenceStatus::WrongScope);
    assert_eq!(report.inventory.status, EvidenceStatus::WrongScope);
    assert_eq!(report.release_verdict, ReleaseVerdict::Blocked);
}

#[test]
fn path_traversal_root_is_rejected() {
    let bad = Path::new(".").join("..").join(".qa-data");
    let err = render_from_root(&bad).expect_err("parent traversal must be rejected");
    assert!(err.contains("traversal"));
}
