use rusqlite::Connection;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use ui_automation::mcp_tools::{McpGroup, McpScope, call_tool};
use ui_automation::runtime;
use ui_automation::workspace;

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "q6-{}-{}",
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

fn spawn_ok_200_server() -> (String, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        while !flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    (format!("http://{addr}"), stop, handle)
}

fn register_disposable_api(name: &str, base_url: &str, api_checks: Value, db: Value) -> String {
    let dir = root().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let ws = workspace::register(&dir).unwrap();
    let id = serde_json::to_value(ws).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let profile = json!({
        "schema_version": 1,
        "workspace_id": id,
        "app_type": "api",
        "base_url": base_url,
        "ready_url": format!("{base_url}/health"),
        "ready_text": null,
        "build": null,
        "start": null,
        "database": db,
        "logs": { "capture_stdio": true, "framework": null, "files": [] },
        "api_checks": api_checks,
    });
    std::fs::write(
        dir.join(".qa-forge.json"),
        serde_json::to_string_pretty(&profile).unwrap(),
    )
    .unwrap();
    id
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
fn h01_h02_h03_h04_and_unseen_domain_never_false_pass() {
    let (url, stop, handle) = spawn_ok_200_server();

    // H01: Reject duplicate refunds with only GET /version configured
    let h01_id = register_disposable_api(
        "h01",
        &url,
        json!([{"name": "version", "method": "GET", "path": "/version", "expected_status": 200}]),
        json!(null),
    );
    let h01 = run_universal(&h01_id, "Verify duplicate refunds are rejected").unwrap();
    assert_ne!(h01["aggregate_status"], "passed", "H01: {h01}");

    // H02: Verify invoice totals with only GET /health configured
    let h02_id = register_disposable_api(
        "h02",
        &url,
        json!([{"name": "health", "method": "GET", "path": "/health", "expected_status": 200}]),
        json!(null),
    );
    let h02 = run_universal(&h02_id, "Verify invoice totals are correct").unwrap();
    assert_ne!(h02["aggregate_status"], "passed", "H02: {h02}");

    // H03: Verify inventory is available in the app with only a server connection
    let h03_id = register_disposable_api("h03", &url, json!([]), json!(null));
    let h03 = run_universal(&h03_id, "Verify inventory is available in the app").unwrap();
    assert_ne!(h03["aggregate_status"], "passed", "H03: {h03}");

    // H04: Check server availability and verify login with only a connection
    let h04_id = register_disposable_api("h04", &url, json!([]), json!(null));
    let h04 = run_universal(&h04_id, "Check server availability and verify login").unwrap();
    assert_ne!(h04["aggregate_status"], "passed", "H04: {h04}");
    let h04_steps = h04["steps"].as_array().unwrap();
    assert!(
        h04_steps
            .iter()
            .any(|s| s["status"] == "passed"
                && s["detail"].as_str().unwrap_or("").contains("Connected")),
        "H04 must preserve passing readiness subcheck: {h04}"
    );
    assert!(
        h04_steps.iter().any(|s| s["status"] != "passed"
            && s["detail"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("login")),
        "H04 must report missing login assertion: {h04}"
    );

    // Unseen business domain & renamed endpoints/verbs
    let unseen_id = register_disposable_api(
        "unseen",
        &url,
        json!([{"name": "build_info", "method": "GET", "path": "/info", "expected_status": 200}]),
        json!(null),
    );
    let unseen = run_universal(
        &unseen_id,
        "Confirm warehouse customs clearance manifest is finalized",
    )
    .unwrap();
    assert_ne!(unseen["aggregate_status"], "passed", "unseen: {unseen}");

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
}

#[test]
fn h07_compound_and_domain_passing_and_failing_controls() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let db_dir = root().join("h07-proj");
    std::fs::create_dir_all(&db_dir).unwrap();
    let db_path = db_dir.join("ledger.sqlite");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE invoices (id INTEGER PRIMARY KEY, total_cents INTEGER)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO invoices (id, total_cents) VALUES (1, 1500)",
            [],
        )
        .unwrap();
    }
    let handle = std::thread::spawn(move || {
        while !flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut buf = [0u8; 1024];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let (status, body) = if first.starts_with("GET /health ") {
                        ("200 OK", "{\"status\":\"ok\"}")
                    } else if first.starts_with("POST /login ") {
                        ("200 OK", "{\"user\":\"ada@example.test\"}")
                    } else if first.starts_with("GET /invoices/1 ") {
                        ("200 OK", "{\"total_cents\":1500}")
                    } else {
                        ("404 Not Found", "{\"error\":\"not_found\"}")
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let ws = workspace::register(&db_dir).unwrap();
    let id = serde_json::to_value(ws).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let base = format!("http://{addr}");
    let profile = json!({
        "schema_version": 1,
        "workspace_id": id,
        "app_type": "api",
        "base_url": base,
        "ready_url": format!("{base}/health"),
        "ready_text": null,
        "build": null,
        "start": null,
        "database": {
            "kind": "sqlite",
            "target": "ledger.sqlite",
            "read_only_checks": [
                {"name": "invoice_total_db", "query": "SELECT total_cents FROM invoices WHERE id = 1", "expected_non_empty": false, "expected_exact": "1500", "expected_absent": false}
            ]
        },
        "logs": { "capture_stdio": true, "framework": null, "files": [] },
        "api_checks": [
            {"name": "login_identity", "method": "POST", "path": "/login", "expected_status": 200, "expected_contains": "ada@example.test"},
            {"name": "invoice_total_api", "method": "GET", "path": "/invoices/1", "expected_status": 200, "expected_contains": "1500"}
        ]
    });
    std::fs::write(
        db_dir.join(".qa-forge.json"),
        serde_json::to_string_pretty(&profile).unwrap(),
    )
    .unwrap();

    // Valid compound request passes!
    let pass_res = run_universal(&id, "Verify login and invoice totals in sqlite").unwrap();
    assert_eq!(
        pass_res["aggregate_status"], "passed",
        "compound pass: {pass_res}"
    );

    // Failing control: availability 200 vs expected 404
    let fail_id = register_disposable_api(
        "h07-fail-404",
        &base,
        json!([{"name": "must_fail", "method": "GET", "path": "/health", "expected_status": 404}]),
        json!(null),
    );
    let fail_res = run_universal(&fail_id, "Check configured API status").unwrap();
    assert_eq!(
        fail_res["aggregate_status"], "failed",
        "must_fail: {fail_res}"
    );

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
}

#[test]
fn h06_invalid_plans_have_zero_side_effects() {
    let dir = root().join("h06-invalid");
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("app.sqlite");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE items (id INTEGER PRIMARY KEY, qty INTEGER)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO items (id, qty) VALUES (1, 10)", [])
            .unwrap();
    }
    let id = register_disposable_api(
        "h06-invalid",
        "http://127.0.0.1:1",
        json!([]),
        json!({
            "kind": "sqlite",
            "target": "app.sqlite",
            "read_only_checks": [
                {"name": "bad_write", "query": "DELETE FROM items", "expected_non_empty": false, "expected_exact": null, "expected_absent": true}
            ]
        }),
    );
    let err = run_universal(&id, "Verify items").unwrap_err();
    assert!(!err.1.is_empty());
    let conn = Connection::open(&db_path).unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1, "invalid plan must cause zero DB side effects");
}

#[test]
fn h08_offline_bundle_matches_mcp_evidence_ids() {
    use ui_automation::qa_workflow::evidence_bundle::{
        BundleCheckRecord, BundleStepRecord, ReviewedTestCase, export_redacted_bundle,
        load_offline_bundle,
    };

    let dir = root().join("h08-bundle");
    let cases = vec![ReviewedTestCase {
        id: "TC-H08".into(),
        title: "Verify invoice total".into(),
        requirement_id: "REQ-INV-1".into(),
        requirement_version: "R2".into(),
        expected: "1500".into(),
        steps: vec!["GET /invoices/1".into()],
        approved: true,
        reviewed_by: Some("codex".into()),
        last_run_id: Some("run-h08-1".into()),
        assertion_ids: vec!["invoice_total_api".into()],
        status: "failed".into(),
    }];
    let steps = vec![BundleStepRecord {
        title: "Verify invoice total".into(),
        tool: Some("project_run_universal_qa".into()),
        status: "failed".into(),
        summary: "Expected 1500, observed 999".into(),
        artifacts: Vec::new(),
        checks: vec![BundleCheckRecord {
            id: "invoice_total_api".into(),
            title: "invoice_total_api".into(),
            status: "failed".into(),
            expected: "1500".into(),
            actual: "999".into(),
            kind: Some("api".into()),
        }],
    }];
    let path = export_redacted_bundle(
        &dir,
        "ws-h08",
        "run-h08-1",
        Some("rev-h08"),
        "Verify invoice total",
        Some("R2"),
        &cases,
        &steps,
    )
    .unwrap();
    let loaded = load_offline_bundle(&path).unwrap();
    assert_eq!(loaded.build_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(loaded.run_id, "run-h08-1");
    assert_eq!(loaded.defects[0].assertion_id, "invoice_total_api");
    assert_eq!(loaded.cases[0].requirement_version, "R2");
}

#[test]
fn h09_per_user_skills_catalog_and_active_dotenv() {
    let list = ui_automation::agent::skills::list_skills(None).unwrap();
    assert!(!list.is_empty());
    let _ = ui_automation::ai::active_dotenv_path();
}
