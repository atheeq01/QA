use rusqlite::Connection;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use ui_automation::mcp_tools::{McpGroup, McpScope, call_tool};
use ui_automation::qa_workflow::evidence_bundle::{
    BundleCheckRecord, BundleStepRecord, ReviewedTestCase, approve_draft_case,
    export_redacted_bundle, link_run_to_case, load_offline_bundle, retest_against_defect,
};
use ui_automation::qa_workflow::readiness::assess_readiness;
use ui_automation::runtime;
use ui_automation::workspace;
use ui_automation::workspace::profile::{
    ApiProbeSpec, AppKind, DatabaseProfile, LogsProfile, MAX_ASSERTION_CHECKS,
    ProjectRuntimeProfile, RUNTIME_PROFILE_SCHEMA_VERSION, SqlCheck, load_or_discover, save,
};

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "q4-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        runtime::set_host_data_root(&root.join("data")).unwrap();
        root
    })
}

fn spawn_api_server(
    health_body: &'static str,
) -> (u16, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut buf = [0u8; 2048];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let (status, body) = if first_line.starts_with("GET /health ") {
                        ("200 OK", health_body)
                    } else {
                        ("404 Not Found", "{\"error\":\"missing\"}")
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    (port, stop, handle)
}

fn run_universal(id: &str, goal: &str) -> Result<Value, (bool, String)> {
    call_tool(
        McpGroup::Full,
        McpScope::Qa,
        "project_run_universal_qa",
        &json!({
            "workspace_id": id,
            "goal": goal,
            "confirmed": true,
        }),
    )
}

#[test]
fn u1_api_checks_persist_and_mismatch_surfaces_expected_vs_actual() {
    let proj_dir = root().join("u1-proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    std::fs::write(proj_dir.join("README.md"), "# U1 Fixture\n").unwrap();

    let (port, stop, handle) = spawn_api_server("{\"status\":\"degraded\"}");
    let ws = workspace::register(&proj_dir).unwrap();
    let id = serde_json::to_value(&ws).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let base = format!("http://127.0.0.1:{port}/");

    let profile = ProjectRuntimeProfile {
        schema_version: RUNTIME_PROFILE_SCHEMA_VERSION,
        workspace_id: id.clone(),
        app_type: AppKind::Api,
        profile_id: None,
        mcp_server: None,
        mcp_servers: Vec::new(),
        ui_selectors: Vec::new(),
        routes: Vec::new(),
        regression_scenarios: Vec::new(),
        base_url: Some(base),
        ready_url: Some(format!("http://127.0.0.1:{port}/health")),
        ready_text: None,
        build: None,
        start: None,
        auth: None,
        database: None,
        logs: LogsProfile::default(),
        api_checks: vec![ApiProbeSpec {
            name: "health_ready".into(),
            method: "GET".into(),
            path: "/health".into(),
            body: None,
            expected_status: 200,
            expected_contains: Some("healthy".into()),
        }],
        discovered_from: vec!["manual".into()],
    };

    save(&id, profile).unwrap();
    let reloaded = load_or_discover(&id).unwrap();
    assert_eq!(reloaded.api_checks.len(), 1);
    assert_eq!(
        reloaded.api_checks[0].expected_contains.as_deref(),
        Some("healthy")
    );

    let result = run_universal(&id, "Verify health API endpoint").unwrap();
    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();

    assert_ne!(result["aggregate_status"], "passed", "{result}");
    let steps = result["steps"].as_array().unwrap();
    let failed_step = steps
        .iter()
        .find(|s| {
            s["assertion"]["id"] == "health_ready"
                || s["step_id"] == "API probe: health_ready"
                || s["detail"].as_str().unwrap_or("").contains("degraded")
        })
        .unwrap_or_else(|| panic!("api health_ready step missing in: {result}"));
    assert_eq!(failed_step["status"], "failed", "{failed_step}");
    assert!(
        failed_step.to_string().contains("healthy") && failed_step.to_string().contains("degraded"),
        "{failed_step}"
    );
}

#[test]
fn u2_sqlite_assertions_block_invalid_plans_and_load_older_profiles() {
    let proj_dir = root().join("u2-proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let db_path = proj_dir.join("app.sqlite");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, status TEXT)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO orders (id, status) VALUES (1, 'saved')", [])
            .unwrap();
    }

    // Older profile JSON without expected_absent / api_checks / auth must still deserialize and validate.
    let legacy_json = json!({
        "schema_version": 1,
        "workspace_id": "legacy",
        "app_type": "api",
        "base_url": null,
        "ready_url": null,
        "ready_text": null,
        "build": null,
        "start": null,
        "database": { "kind": "sqlite", "target": "app.sqlite", "read_only_checks": [] },
        "logs": { "capture_stdio": true, "framework": null, "files": [] }
    });
    let legacy_profile: ProjectRuntimeProfile = serde_json::from_value(legacy_json).unwrap();
    assert!(legacy_profile.validate(&proj_dir).is_ok());

    let ws = workspace::register(&proj_dir).unwrap();
    let id = serde_json::to_value(&ws).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Unsupported SQL (DELETE) and >32 checks must be blocked before execution.
    let mut bad_sql = legacy_profile.clone();
    bad_sql.workspace_id = id.clone();
    bad_sql.database = Some(DatabaseProfile {
        kind: "sqlite".into(),
        target: "app.sqlite".into(),
        read_only_checks: vec![SqlCheck {
            name: "bad_delete".into(),
            query: "DELETE FROM orders".into(),
            expected_non_empty: false,
            expected_exact: None,
            expected_absent: true,
        }],
    });
    assert!(save(&id, bad_sql).is_err());

    let mut too_many = legacy_profile.clone();
    too_many.workspace_id = id.clone();
    too_many.database = Some(DatabaseProfile {
        kind: "sqlite".into(),
        target: "app.sqlite".into(),
        read_only_checks: (0..=MAX_ASSERTION_CHECKS)
            .map(|i| SqlCheck {
                name: format!("sql_{i}"),
                query: "SELECT status FROM orders WHERE id = 1".into(),
                expected_non_empty: true,
                expected_exact: None,
                expected_absent: false,
            })
            .collect(),
    });
    let preview = too_many.preview_plan(&proj_dir);
    assert!(!preview.valid);
    assert!(
        preview
            .errors
            .iter()
            .any(|e| e.contains("maximum supported is 32")),
        "{preview:?}"
    );
    assert!(save(&id, too_many).is_err());

    // Valid read-only SQLite assertion passes against real DB.
    let mut valid_sql = legacy_profile;
    valid_sql.workspace_id = id.clone();
    valid_sql.database = Some(DatabaseProfile {
        kind: "sqlite".into(),
        target: "app.sqlite".into(),
        read_only_checks: vec![SqlCheck {
            name: "order_saved".into(),
            query: "SELECT status FROM orders WHERE id = 1".into(),
            expected_non_empty: false,
            expected_exact: Some("saved".into()),
            expected_absent: false,
        }],
    });
    save(&id, valid_sql).unwrap();

    let result = run_universal(&id, "Verify persisted order row in sqlite database").unwrap();
    assert_eq!(result["aggregate_status"], "passed", "{result}");
}

#[test]
fn u3_draft_review_approval_and_execution_traceability() {
    let mut case = ReviewedTestCase {
        id: "TC-101".into(),
        title: "Verify duplicate refund rejection".into(),
        requirement_id: "REQ-REFUND-01".into(),
        requirement_version: "R2".into(),
        expected: "Duplicate refund returns 409 Conflict".into(),
        steps: vec!["POST /refunds twice with same order_id".into()],
        approved: false,
        reviewed_by: None,
        last_run_id: None,
        assertion_ids: Vec::new(),
        status: "passed".into(), // even if pre-populated, approval resets unverified!
    };

    approve_draft_case(&mut case, "qa-reviewer").unwrap();
    assert!(case.approved);
    assert_eq!(case.reviewed_by.as_deref(), Some("qa-reviewer"));
    assert_eq!(
        case.status, "unverified",
        "approval alone must never pass a case"
    );

    link_run_to_case(
        &mut case,
        "run-2026-01",
        &[
            ("api_duplicate_refund", "passed"),
            ("sql_refund_count", "passed"),
        ],
    );
    assert_eq!(case.last_run_id.as_deref(), Some("run-2026-01"));
    assert_eq!(case.requirement_version, "R2");
    assert_eq!(
        case.assertion_ids,
        vec!["api_duplicate_refund", "sql_refund_count"]
    );
    assert_eq!(case.status, "passed");
}

#[test]
fn u4_offline_redacted_export_and_defect_retest_linkage() {
    let out_dir = root().join("u4-bundle");
    let cases = vec![ReviewedTestCase {
        id: "TC-201".into(),
        title: "Verify API key sk-live-secret99999 is not leaked".into(),
        requirement_id: "REQ-SEC-01".into(),
        requirement_version: "R1".into(),
        expected: "Returns 200 without Bearer token-secret-abc".into(),
        steps: vec!["Send GET /health".into()],
        approved: true,
        reviewed_by: Some("qa-lead".into()),
        last_run_id: Some("run-fail-1".into()),
        assertion_ids: vec!["api_health".into()],
        status: "failed".into(),
    }];
    let failing_steps = vec![BundleStepRecord {
        title: "Verify API health".into(),
        tool: Some("project_run_universal_qa".into()),
        status: "failed".into(),
        summary: "Response failed with sk-live-secret99999 and Bearer my-secret-token".into(),
        artifacts: Vec::new(),
        checks: vec![BundleCheckRecord {
            id: "api_health".into(),
            title: "api_health".into(),
            status: "failed".into(),
            expected: "HTTP 200".into(),
            actual: "Expected 200, got 500 with api_key=SUPER_SECRET_123".into(),
            kind: Some("api".into()),
        }],
    }];

    let bundle_path = export_redacted_bundle(
        &out_dir,
        "ws-alpha",
        "run-fail-1",
        Some("abc123"),
        "Check health with Bearer topsecret",
        Some("R1"),
        &cases,
        &failing_steps,
    )
    .unwrap();

    let mut reopened = load_offline_bundle(&bundle_path).unwrap();
    assert!(reopened.redacted);
    assert!(!reopened.build_version.is_empty());
    assert_eq!(reopened.run_id, "run-fail-1");
    assert_eq!(reopened.defects.len(), 1);
    let serialized = serde_json::to_string(&reopened).unwrap();
    assert!(!serialized.contains("sk-live-secret99999"), "{serialized}");
    assert!(!serialized.contains("my-secret-token"), "{serialized}");
    assert!(!serialized.contains("SUPER_SECRET_123"), "{serialized}");
    assert!(!serialized.contains("topsecret"), "{serialized}");

    let defect_id = reopened.defects[0].defect_id.clone();
    let mut retest_steps = vec![BundleStepRecord {
        title: "Verify API health".into(),
        tool: Some("project_run_universal_qa".into()),
        status: "passed".into(),
        summary: "API returned 200 OK".into(),
        artifacts: Vec::new(),
        checks: vec![BundleCheckRecord {
            id: "ping".into(),
            title: "api_health".into(),
            status: "passed".into(),
            expected: "HTTP 200".into(),
            actual: "HTTP 200".into(),
            kind: Some("api".into()),
        }],
    }];
    let unrelated =
        retest_against_defect(&mut reopened, &defect_id, "ping", &retest_steps).unwrap();
    assert_eq!(unrelated.retest_status, "unverified");
    retest_steps[0].checks[0].id = "api_health".into();
    retest_steps[0].checks[0].expected = "any status".into();
    let changed =
        retest_against_defect(&mut reopened, &defect_id, "changed", &retest_steps).unwrap();
    assert_eq!(changed.retest_status, "unverified");
    retest_steps[0].checks[0].expected = "HTTP 200".into();
    let link =
        retest_against_defect(&mut reopened, &defect_id, "run-pass-2", &retest_steps).unwrap();
    assert_eq!(link.original_run_id, "run-fail-1");
    assert_eq!(link.original_status, "failed");
    assert_eq!(link.retest_run_id, "run-pass-2");
    assert_eq!(link.retest_status, "passed");
    assert_eq!(reopened.defects[0].status, "failed");
}

#[test]
fn u5_environment_readiness_diagnostics_for_missing_model_browser_profile() {
    let missing_model = assess_readiness(false, "API key missing", None, None);
    assert!(!missing_model.model.ready);
    assert!(!missing_model.model.correction.is_empty());
    assert!(missing_model.workflows.source_and_report_review);
    assert!(missing_model.workflows.offline_draft_template);
    assert!(!missing_model.workflows.ai_synthesized_chat);

    let missing_browser = assess_readiness(true, "Ollama ready", None, None);
    assert!(missing_browser.model.ready);
    assert!(!missing_browser.browser.ready);
    assert!(!missing_browser.browser.correction.is_empty());
    assert!(!missing_browser.workflows.browser_ui_replay);

    let incomplete_profile = ProjectRuntimeProfile {
        schema_version: RUNTIME_PROFILE_SCHEMA_VERSION,
        workspace_id: "ws-1".into(),
        app_type: AppKind::Web,
        profile_id: None,
        mcp_server: None,
        mcp_servers: Vec::new(),
        ui_selectors: Vec::new(),
        routes: Vec::new(),
        regression_scenarios: Vec::new(),
        base_url: None,
        ready_url: None,
        ready_text: None,
        build: None,
        start: None,
        auth: None,
        database: None,
        logs: LogsProfile::default(),
        api_checks: Vec::new(),
        discovered_from: Vec::new(),
    };
    let missing_profile = assess_readiness(true, "Ollama ready", None, Some(&incomplete_profile));
    assert!(!missing_profile.profile.ready);
    assert!(!missing_profile.profile.correction.is_empty());
    assert!(!missing_profile.workflows.api_and_db_checks);
}
