use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use ui_automation::code_review::trace_symbol_impact;
use ui_automation::mcp_tools::{McpGroup, McpScope, call_tool};
use ui_automation::qe;
use ui_automation::runtime;
use ui_automation::workspace;

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!(
            "q8-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        runtime::set_host_data_root(&dir.join("data")).unwrap();
        dir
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

fn register_api_ws(name: &str, base_url: &str, api_checks: Value) -> String {
    let dir = root().join(name);
    fs::create_dir_all(&dir).unwrap();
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
        "database": null,
        "logs": { "capture_stdio": true, "framework": null, "files": [] },
        "api_checks": api_checks,
    });
    fs::write(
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
fn phase1_recheck_1_2_3_domain_named_health_probes_never_prove_business_behavior() {
    let (url, stop, handle) = spawn_ok_200_server();

    // 1. Invoice: status-only GET /invoice/health
    let inv_id = register_api_ws(
        "recheck-inv",
        &url,
        json!([{"name": "invoice_health", "method": "GET", "path": "/invoice/health", "expected_status": 200}]),
    );
    let inv = run_universal(&inv_id, "Verify invoice totals are correct").unwrap();
    assert_ne!(inv["aggregate_status"], "passed", "invoice: {inv}");

    // 2. Refund: status-only GET /refund/health
    let ref_id = register_api_ws(
        "recheck-refund",
        &url,
        json!([{"name": "refund_health", "method": "GET", "path": "/refund/health", "expected_status": 200}]),
    );
    let refund = run_universal(&ref_id, "Verify duplicate refunds are rejected").unwrap();
    assert_ne!(refund["aggregate_status"], "passed", "refund: {refund}");

    // 3. Login: status-only GET /login/health
    let login_id = register_api_ws(
        "recheck-login",
        &url,
        json!([{"name": "login_health", "method": "GET", "path": "/login/health", "expected_status": 200}]),
    );
    let login = run_universal(&login_id, "Verify login rejects invalid passwords").unwrap();
    assert_ne!(login["aggregate_status"], "passed", "login: {login}");

    // Unseen variation: GET /payroll/ping 200 with no independent oracle for "Verify payroll tax deduction"
    let pay_id = register_api_ws(
        "recheck-payroll",
        &url,
        json!([{"name": "payroll_ping", "method": "GET", "path": "/payroll/ping", "expected_status": 200}]),
    );
    let pay = run_universal(&pay_id, "Verify payroll tax deductions are calculated").unwrap();
    assert_ne!(pay["aggregate_status"], "passed", "payroll: {pay}");

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
}

#[test]
fn phase1_recheck_4_5_ast_branch_return_analysis_on_multiline_arms() {
    let dir = root().join("recheck-s06");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();

    // 4. S06 safe: Err returns "rejected", Ok returns "passed" on separate lines
    fs::write(
        src.join("safe_verifier.rs"),
        r#"pub fn verify_safe(ok: Result<(), &str>) -> &'static str {
    match ok {
        Ok(()) => {
            "passed"
        }
        Err(_) => {
            "rejected"
        }
    }
}
"#,
    )
    .unwrap();

    // 5. S06 bug: Err logs a message across multiple lines then returns "passed"
    fs::write(
        src.join("buggy_verifier.rs"),
        r#"pub fn verify_buggy(ok: Result<(), &str>) -> &'static str {
    match ok {
        Ok(()) => "passed",
        Err(err) => {
            let reason = err;
            eprintln!("ignored error: {reason}");
            let fallback = true;
            if fallback {
                return "passed";
            }
            "passed"
        }
    }
}
"#,
    )
    .unwrap();

    let review = qe::boundaries::scan_repo_code_quality(&dir)
        .unwrap()
        .review
        .unwrap();
    assert!(
        !review
            .findings
            .iter()
            .any(|f| f.path.ends_with("safe_verifier.rs") && f.rule == "false_pass_verdict"),
        "safe_verifier.rs returning 'rejected' must not trigger false_pass_verdict: {review:?}"
    );
    assert!(
        review
            .findings
            .iter()
            .any(|f| f.path.ends_with("buggy_verifier.rs") && f.rule == "false_pass_verdict"),
        "buggy_verifier.rs logging then returning 'passed' must trigger false_pass_verdict: {review:?}"
    );
}

#[test]
fn phase1_recheck_6_comment_and_local_decoy_never_become_resolved_calls() {
    let dir = root().join("recheck-s07");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();

    fs::write(
        src.join("billing.rs"),
        "pub fn settle_invoice(id: u64) -> u64 { id }\n",
    )
    .unwrap();

    // Comment mentions billing, string literal mentions billing, local settle_invoice defined & called!
    fs::write(
        src.join("other.rs"),
        r#"// See billing for legacy details.
fn settle_invoice() {
    let _msg = "billing";
}
fn unrelated() {
    settle_invoice();
}
"#,
    )
    .unwrap();

    let review = qe::boundaries::scan_repo_code_quality(&dir)
        .unwrap()
        .review
        .unwrap();
    let trace =
        trace_symbol_impact(&dir, "src/billing.rs::settle_invoice", &review.snapshot, 2).unwrap();
    assert!(
        trace.callers.is_empty() && trace.edges.is_empty(),
        "comment + local decoy must produce 0 resolved_call edges: {trace:?}"
    );
}

#[test]
fn phase4_alias_import_resolves_real_call_while_ignoring_string_literal() {
    let dir = root().join("q8-alias");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();

    fs::write(
        src.join("billing.rs"),
        "pub fn settle_invoice(id: u64) -> u64 { id }\n",
    )
    .unwrap();
    fs::write(
        src.join("checkout.rs"),
        r#"use crate::billing as b;
pub fn finish_order() -> u64 {
    let _note = "b::settle_invoice(99)";
    b::settle_invoice(42)
}
"#,
    )
    .unwrap();

    let review = qe::boundaries::scan_repo_code_quality(&dir)
        .unwrap()
        .review
        .unwrap();
    let trace =
        trace_symbol_impact(&dir, "src/billing.rs::settle_invoice", &review.snapshot, 2).unwrap();
    assert_eq!(trace.callers, vec!["src/checkout.rs::finish_order"]);
    assert_eq!(trace.edges.len(), 1);
}

#[test]
fn phase7_real_mcp_stdio_qe_code_quality_roundtrip() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_ui_automation"))
        .args(["mcp", "full", "--scope", "qa"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut send = |msg: Value, expect_reply: bool| -> Option<Value> {
        writeln!(stdin, "{}", msg).unwrap();
        stdin.flush().unwrap();
        if !expect_reply {
            return None;
        }
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        Some(serde_json::from_str(&line).unwrap())
    };

    let init = send(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "q8", "version": "1.0" } }
    }), true).unwrap();
    assert_eq!(init["id"], 1);
    send(
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        false,
    );

    let rev = send(
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "qe_code_quality", "arguments": { "target": "web-fixture" } }
        }),
        true,
    )
    .unwrap();
    let payload: Value = if rev["result"]["structuredContent"].is_object() {
        rev["result"]["structuredContent"].clone()
    } else {
        let rev_text = rev["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("unexpected MCP response: {rev}"));
        serde_json::from_str(rev_text).unwrap_or_else(|e| panic!("{e}; raw={rev}"))
    };
    assert!(
        payload["review"]["snapshot"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "MCP qe_code_quality must include review.snapshot: {payload}"
    );
    assert_eq!(payload["review"]["llm_status"], "deterministic_offline");

    drop(stdin);
    let _ = child.wait();
}
