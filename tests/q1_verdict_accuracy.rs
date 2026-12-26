use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use ui_automation::{
    mcp_tools::{McpGroup, McpScope, call_tool},
    qa_workflow::{evidence_bundle::ExecutionVerdict, replay_universal_verdict},
    runtime, workspace,
};

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "q1-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        runtime::set_host_data_root(&root.join("data")).unwrap();
        root
    })
}

fn spawn_ok_server() -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
    spawn_readonly_server(|_| {
        b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
    })
}

fn spawn_readonly_server(
    response: fn(&str) -> &'static [u8],
) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let handle = thread::spawn(move || {
        while !flag.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut buf = [0u8; 1024];
                    let count = stream.read(&mut buf).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..count]);
                    let _ = stream.write_all(response(&request));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    (format!("http://{addr}"), stop, handle)
}

#[test]
fn typed_api_verdict_requires_complete_transport_and_evidence_for_each_objective() {
    let (url, stop, handle) = spawn_readonly_server(|request| {
        match request.split_whitespace().nth(1) {
            Some("/fixed") => b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\n{\"total\":42}",
            Some("/chunked") => b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nc\r\n{\"total\":42}\r\n0\r\n\r\n",
            Some("/short") => b"HTTP/1.1 200 OK\r\nContent-Length: 32\r\n\r\n{\"total\":42}",
            Some("/wrong") => b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\n{\"total\":41}",
            Some("/decoy") => b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\n{\"total\":420}",
            _ => b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
        }
    });
    use ExecutionVerdict::{Failed, Passed, UnableToVerify};
    for (path, goal, direct, replay, check_kind) in [
        (
            "fixed",
            "verify quote API GET /fixed",
            "passed",
            Passed,
            "api",
        ),
        (
            "fixed",
            "Please run and verify quote API GET /fixed",
            "passed",
            Passed,
            "api",
        ),
        (
            "chunked",
            "verify quote API GET /chunked",
            "passed",
            Passed,
            "api",
        ),
        (
            "short",
            "verify quote API GET /short",
            "error",
            UnableToVerify,
            "http_transport",
        ),
        (
            "wrong",
            "verify quote API GET /wrong",
            "failed",
            Failed,
            "api",
        ),
        (
            "decoy",
            "verify quote API GET /decoy",
            "failed",
            Failed,
            "api",
        ),
        (
            "fixed",
            "verify quote API GET /fixed and GET /missing",
            "inconclusive",
            UnableToVerify,
            "api",
        ),
        (
            "fixed",
            "verify quote API GET /fixed plus GET /missing",
            "inconclusive",
            UnableToVerify,
            "api",
        ),
        (
            "fixed",
            "verify quote API GET /missing",
            "inconclusive",
            UnableToVerify,
            "supporting",
        ),
    ] {
        let (_dir, id) = register_with_profile(
            "wire-verdict",
            json!({
                "schema_version": 1, "app_type": "api", "base_url": url,
                "ready_url": format!("{url}/health"),
                "api_checks": [{"name": "quote", "method": "GET", "path": format!("/{path}"),
                    "expected_status": 200, "expected_contains": "\"total\":42"}]
            }),
        );
        let result = run_universal(&id, goal).unwrap();
        assert_eq!(result["aggregate_status"], direct, "{goal}: {result}");
        let check = result["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step_id"] == "quote")
            .unwrap();
        assert_eq!(check["kind"], check_kind, "{goal}: {check}");
        if check_kind == "http_transport" {
            assert!(check.get("assertion").is_none());
        } else {
            assert_eq!(check["assertion"]["type"], "api");
            assert_eq!(check["assertion"]["id"], "quote");
        }
        let report =
            json!({"mcp_results": [{"tool": "project_run_universal_qa", "result": result}]});
        assert_eq!(replay_universal_verdict(&report).unwrap(), replay, "{goal}");
    }
    stop.store(true, Ordering::Release);
    handle.join().unwrap();
}

fn spawn_order_app(
    db_path: PathBuf,
    mode: &'static str,
) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let handle = thread::spawn(move || {
        while !flag.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut buf = [0u8; 2048];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.starts_with("POST /orders ") {
                        let conn = Connection::open(&db_path).unwrap();
                        match mode {
                            "valid" => {
                                let _ = conn.execute(
                                    "INSERT INTO orders(id, customer, total_cents) VALUES (101, 'Ada', 500)",
                                    [],
                                );
                            }
                            "fake_success" | "stale_only" => {}
                            "wrong_fields" => {
                                let _ = conn.execute(
                                    "INSERT INTO orders(id, customer, total_cents) VALUES (101, 'Ada', 999)",
                                    [],
                                );
                            }
                            "duplicate" => {
                                let _ = conn.execute(
                                    "INSERT INTO orders(id, customer, total_cents) VALUES (101, 'Ada', 500)",
                                    [],
                                );
                                let _ = conn.execute(
                                    "INSERT INTO orders(id, customer, total_cents) VALUES (102, 'Ada', 500)",
                                    [],
                                );
                            }
                            _ => {}
                        }
                    }
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    (format!("http://{addr}"), stop, handle)
}

fn register_with_profile(name: &str, mut profile: Value) -> (PathBuf, String) {
    let dir = root().join(name);
    fs::create_dir_all(&dir).unwrap();
    let id = serde_json::to_value(workspace::register(&dir).unwrap()).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    profile["workspace_id"] = json!(id);
    fs::write(
        dir.join(".qa-forge.json"),
        serde_json::to_string_pretty(&profile).unwrap(),
    )
    .unwrap();
    (dir, id)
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
fn v1_v2_v3_empty_api_and_log_probes_never_pass() {
    let (url, stop, handle) = spawn_ok_server();
    let (_dir, id) = register_with_profile(
        "v1-v3",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "base_url": url,
        }),
    );

    let v1 = run_universal(&id, "Verify duplicate refunds are rejected").unwrap();
    assert_ne!(v1["aggregate_status"], "passed", "V1: {v1}");

    let v2 = run_universal(&id, "Check backend logs").unwrap();
    assert_ne!(v2["aggregate_status"], "passed", "V2: {v2}");

    let v3 = run_universal(&id, "Check login").unwrap();
    assert_ne!(v3["aggregate_status"], "passed", "V3: {v3}");

    stop.store(true, Ordering::Release);
    let _ = handle.join();
}

#[test]
fn v4_nine_api_checks_never_silently_truncate_to_pass() {
    let (url, stop, handle) = spawn_ok_server();
    let mut checks = Vec::new();
    for i in 1..=8 {
        checks.push(json!({
            "name": format!("ep-{i}"),
            "method": "GET",
            "path": format!("/ok-{i}"),
            "expected_status": 200
        }));
    }
    checks.push(json!({
        "name": "ep-9",
        "method": "GET",
        "path": "/missing-9",
        "expected_status": 404
    }));
    let (_dir, id) = register_with_profile(
        "v4-nine-api",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "base_url": url,
            "api_checks": checks,
        }),
    );

    let res = run_universal(&id, "Verify all nine API endpoints").unwrap();
    stop.store(true, Ordering::Release);
    let _ = handle.join();

    assert_ne!(res["aggregate_status"], "passed", "V4: {res}");
}

#[test]
fn v5_v6_v7_sqlite_empty_null_and_nine_checks() {
    let (dir5, id5) = register_with_profile(
        "v5-empty-db",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "database": {
                "kind": "sqlite",
                "target": "empty.sqlite"
            }
        }),
    );
    Connection::open(dir5.join("empty.sqlite")).unwrap();
    let v5 = run_universal(&id5, "Verify an order was saved").unwrap();
    assert_ne!(v5["aggregate_status"], "passed", "V5: {v5}");

    let (dir6, id6_null) = register_with_profile(
        "v6-null",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "database": {
                "kind": "sqlite",
                "target": "app.sqlite",
                "read_only_checks": [
                    {"name": "customer_name", "query": "SELECT name FROM orders WHERE id=1", "expected_non_empty": true}
                ]
            }
        }),
    );
    let conn = Connection::open(dir6.join("app.sqlite")).unwrap();
    conn.execute_batch(
        "CREATE TABLE orders(id INTEGER PRIMARY KEY, name TEXT);
         INSERT INTO orders VALUES (1, NULL), (2, ''), (3, '   '), (4, 'Ada');",
    )
    .unwrap();
    drop(conn);
    let v6_null = run_universal(&id6_null, "Verify customer name is nonempty").unwrap();
    assert_ne!(v6_null["aggregate_status"], "passed", "V6 NULL: {v6_null}");

    for (label, query, expect_pass) in [
        ("norows", "SELECT name FROM orders WHERE id=999", false),
        ("empty", "SELECT name FROM orders WHERE id=2", false),
        ("spaces", "SELECT name FROM orders WHERE id=3", false),
        ("valid", "SELECT name FROM orders WHERE id=4", true),
    ] {
        let (d, wid) = register_with_profile(
            &format!("v6-{label}"),
            json!({
                "schema_version": 1,
                "app_type": "api",
                "database": {
                    "kind": "sqlite",
                    "target": "app.sqlite",
                    "read_only_checks": [
                        {"name": "customer_name", "query": query, "expected_non_empty": true}
                    ]
                }
            }),
        );
        fs::copy(dir6.join("app.sqlite"), d.join("app.sqlite")).unwrap();
        let res = run_universal(&wid, "Verify customer name is nonempty").unwrap();
        if expect_pass {
            assert_eq!(res["aggregate_status"], "passed", "V6 valid: {res}");
        } else {
            assert_ne!(res["aggregate_status"], "passed", "V6 {label}: {res}");
        }
    }

    let mut sql_checks = Vec::new();
    for i in 1..=8 {
        sql_checks.push(json!({
            "name": format!("sql-{i}"),
            "query": "SELECT 1",
            "expected_exact": "1"
        }));
    }
    sql_checks.push(json!({
        "name": "sql-9",
        "query": "SELECT 1",
        "expected_exact": "0"
    }));
    let (dir7, id7) = register_with_profile(
        "v7-nine-sql",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "database": {
                "kind": "sqlite",
                "target": "nine.sqlite",
                "read_only_checks": sql_checks
            }
        }),
    );
    Connection::open(dir7.join("nine.sqlite")).unwrap();
    let res7 = run_universal(&id7, "Verify nine database assertions").unwrap();
    assert_ne!(res7["aggregate_status"], "passed", "V7: {res7}");
}

#[test]
fn p1_p2_p3_p4_positive_controls_and_duplicate_checks() {
    let (url, stop, handle) = spawn_ok_server();

    let (_d1, id1) = register_with_profile(
        "p1-avail",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "base_url": url,
        }),
    );
    let p1_ok = run_universal(&id1, "Check availability of local server").unwrap();
    assert_eq!(p1_ok["aggregate_status"], "passed", "P1 avail: {p1_ok}");

    let (_d1b, id1b) = register_with_profile(
        "p1-404",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "base_url": url,
            "api_checks": [{"name": "expect_404", "method": "GET", "path": "/ok", "expected_status": 404}]
        }),
    );
    let p1_fail = run_universal(&id1b, "Verify 404 endpoint").unwrap();
    assert_eq!(p1_fail["aggregate_status"], "failed", "P1 404: {p1_fail}");

    let (_d3, id3) = register_with_profile(
        "p3-dup",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "base_url": url,
            "api_checks": [
                {"name": "dup_id", "method": "GET", "path": "/a", "expected_status": 200},
                {"name": "dup_id", "method": "GET", "path": "/b", "expected_status": 200}
            ]
        }),
    );
    let p3_dup = run_universal(&id3, "Verify duplicate IDs");
    assert!(
        p3_dup.as_ref().is_err()
            || p3_dup
                .as_ref()
                .is_ok_and(|v| v["aggregate_status"] == "failed"),
        "P3 dup: {p3_dup:?}"
    );

    stop.store(true, Ordering::Release);
    let _ = handle.join();
}

#[test]
fn f01_f02_f03_f04_codex_review_false_passes() {
    let (url, stop, handle) = spawn_ok_server();

    let (_d1, id1) = register_with_profile(
        "f01-health",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "base_url": url,
            "api_checks": [{"name": "health", "method": "GET", "path": "/health", "expected_status": 200}]
        }),
    );
    let f01 = run_universal(&id1, "Verify duplicate refunds are rejected").unwrap();
    assert_ne!(f01["aggregate_status"], "passed", "F01: {f01}");

    let (_d2a, id2a) = register_with_profile(
        "f02-inventory",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "base_url": url,
        }),
    );
    let f02a = run_universal(&id2a, "Verify a product is available in inventory").unwrap();
    assert_ne!(f02a["aggregate_status"], "passed", "F02a: {f02a}");

    let f02b = run_universal(&id2a, "Verify the order status is updated").unwrap();
    assert_ne!(f02b["aggregate_status"], "passed", "F02b: {f02b}");

    let (d3, id3) = register_with_profile(
        "f03-missing-base",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "api_checks": [{"name": "must_fail", "path": "/wrong", "expected_status": 404}],
            "database": {
                "kind": "sqlite",
                "target": "empty.db",
                "read_only_checks": [{"name": "one", "query": "SELECT 1", "expected_exact": "1"}]
            }
        }),
    );
    fs::write(d3.join("empty.db"), b"").unwrap();
    let f03 = run_universal(&id3, "Verify API and SQLite assertions");
    assert!(
        f03.as_ref().is_err()
            || f03
                .as_ref()
                .is_ok_and(|v| v["aggregate_status"] != "passed"),
        "F03: {f03:?}"
    );

    let (d4, id4) = register_with_profile(
        "f04-no-expect",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "database": {
                "kind": "sqlite",
                "target": "empty.db",
                "read_only_checks": [{"name": "missing", "query": "SELECT 1 WHERE 0", "expected_non_empty": false}]
            }
        }),
    );
    fs::write(d4.join("empty.db"), b"").unwrap();
    let f04 = run_universal(&id4, "Verify order persistence");
    assert!(
        f04.as_ref().is_err()
            || f04
                .as_ref()
                .is_ok_and(|v| v["aggregate_status"] != "passed"),
        "F04: {f04:?}"
    );

    let (d4b, id4b) = register_with_profile(
        "f04-absent-ok",
        json!({
            "schema_version": 1,
            "app_type": "api",
            "database": {
                "kind": "sqlite",
                "target": "app.sqlite",
                "read_only_checks": [{"name": "no_dup", "query": "SELECT id FROM orders WHERE id=999", "expected_absent": true}]
            }
        }),
    );
    let c4b = Connection::open(d4b.join("app.sqlite")).unwrap();
    c4b.execute_batch("CREATE TABLE orders(id INTEGER PRIMARY KEY);")
        .unwrap();
    drop(c4b);
    let f04b = run_universal(&id4b, "Verify absent order").unwrap();
    assert_eq!(f04b["aggregate_status"], "passed");

    stop.store(true, Ordering::Release);
    let _ = handle.join();
}

#[test]
fn f05_f07_real_persistence_and_structured_metadata() {
    for (mode, expect_pass) in [
        ("valid", true),
        ("fake_success", false),
        ("stale_only", false),
        ("wrong_fields", false),
        ("duplicate", false),
    ] {
        let dir = root().join(format!("f05-{mode}"));
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("orders.sqlite");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE orders(id INTEGER PRIMARY KEY, customer TEXT, total_cents INTEGER);
             INSERT INTO orders(id, customer, total_cents) VALUES (100, 'Stale', 100);",
        )
        .unwrap();
        drop(conn);

        let (url, stop, handle) = spawn_order_app(db_path, mode);
        let (_d, id) = register_with_profile(
            &format!("f05-{mode}"),
            json!({
                "schema_version": 1,
                "app_type": "api",
                "base_url": url,
                "api_checks": [
                    {"name": "submit_order", "method": "POST", "path": "/orders", "body": {"customer":"Ada"}, "expected_status": 200, "expected_contains": "ok"}
                ],
                "database": {
                    "kind": "sqlite",
                    "target": "orders.sqlite",
                    "read_only_checks": [
                        {"name": "new_order_exists", "query": "SELECT total_cents FROM orders WHERE id=101 AND customer='Ada'", "expected_exact": "500"},
                        {"name": "single_new_order", "query": "SELECT COUNT(*) FROM orders WHERE id>=101", "expected_exact": "1"}
                    ]
                }
            }),
        );
        let res = run_universal(&id, "Verify order persistence").unwrap();
        stop.store(true, Ordering::Release);
        let _ = handle.join();

        if expect_pass {
            assert_eq!(res["aggregate_status"], "passed", "F05 {mode}: {res}");
            let steps = res["steps"].as_array().unwrap();
            assert!(steps.iter().any(
                |s| s["step_id"] == "submit_order" && s["assertion"]["observed_status"] == 200
            ));
            assert!(steps.iter().any(|s| {
                s["step_id"] == "DB check: new_order_exists" && s["assertion"]["observed"] == "500"
            }));
        } else {
            assert_eq!(res["aggregate_status"], "failed", "F05 {mode}: {res}");
        }
    }
}
