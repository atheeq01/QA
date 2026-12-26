use super::audit::{AuditExpectation, verify_audit_log};
use super::cursor::LogCursor;
use super::{BackendFramework, LogSeverity, scan_backend_logs, scan_backend_logs_incremental};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_log_file(name: &str, content: &str) -> PathBuf {
    let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "qa-forge-backend-logs-{}-{}",
        std::process::id(),
        seq
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join(name);
    fs::write(&path, content).expect("write log file");
    path
}

#[test]
fn incremental_cursor_reads_only_deltas_and_handles_rotation() {
    let path = temp_log_file(
        "uvicorn.log",
        "INFO:     127.0.0.1:50001 - \"GET /health HTTP/1.1\" 200 OK\n",
    );
    let mut cursor = LogCursor::new(&path);

    let s1 = scan_backend_logs_incremental(&mut cursor, None, None).expect("scan 1");
    assert_eq!(s1.total_events, 1);
    assert!(!s1.rotated);
    let offset_after_1 = cursor.byte_offset;

    // Second scan with no new data reads 0 bytes
    let s2 = scan_backend_logs_incremental(&mut cursor, None, None).expect("scan 2");
    assert_eq!(s2.bytes_read, 0);
    assert_eq!(s2.total_events, 0);

    // Append a 500 error line -> only delta read
    let mut f = OpenOptions::new().append(true).open(&path).expect("append");
    writeln!(
        f,
        "INFO:     127.0.0.1:50002 - \"POST /api/orders HTTP/1.1\" 500 Internal Server Error request_id=req-42"
    )
    .expect("write");
    drop(f);

    let s3 = scan_backend_logs_incremental(&mut cursor, None, None).expect("scan 3");
    assert_eq!(s3.total_events, 1);
    assert_eq!(s3.http_5xx_count, 1);
    assert_eq!(s3.correlated_request_ids, vec!["req-42"]);
    assert!(cursor.byte_offset > offset_after_1);

    // Simulate log rotation (truncate to smaller file)
    fs::write(
        &path,
        "INFO:     127.0.0.1:50003 - \"GET /rotated HTTP/1.1\" 200 OK\n",
    )
    .expect("rotate");
    let s4 = scan_backend_logs_incremental(&mut cursor, None, None).expect("scan 4");
    assert!(s4.rotated);
    assert_eq!(cursor.generation, 1);
    assert_eq!(s4.total_events, 1);

    let _ = fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn parses_python_tracebacks_and_deduplicates_100x_identical_errors() {
    let tb = "\
Traceback (most recent call last):
  File \"/app/routes/orders.py\", line 44, in create_order
    total = compute_total(items)
  File \"/app/services/pricing.py\", line 19, in compute_total
    raise ValueError(\"negative quantity\")
ValueError: negative quantity
";
    let mut body = String::new();
    for _ in 0..100 {
        body.push_str(tb);
    }
    let path = temp_log_file("fastapi.log", &body);
    let summary = scan_backend_logs(&path, Some(BackendFramework::PythonFastApi), None)
        .expect("scan python tracebacks");
    assert_eq!(summary.total_events, 100);
    assert_eq!(summary.traceback_count, 100);
    // All 100 identical tracebacks collapse into 1 incident group!
    assert_eq!(summary.incident_groups.len(), 1);
    assert_eq!(summary.incident_groups[0].count, 100);
    assert_eq!(
        summary.incident_groups[0].exception_type.as_deref(),
        Some("ValueError")
    );
    let _ = fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn parses_rust_tracing_jsonl_panic_django_and_flask_with_request_correlation() {
    let content = "\
{\"timestamp\":\"2026-11-30T10:00:00Z\",\"level\":\"INFO\",\"fields\":{\"message\":\"order accepted\",\"path\":\"/api/orders\",\"status\":201},\"span\":{\"request_id\":\"req-100\"}}\n\
{\"timestamp\":\"2026-11-30T10:00:01Z\",\"level\":\"ERROR\",\"fields\":{\"message\":\"db pool exhausted\",\"path\":\"/api/orders\",\"status\":500},\"span\":{\"request_id\":\"req-101\"}}\n\
2026-11-30T10:00:02Z thread 'tokio-worker' panicked at src/handlers/print.rs:42:5: request_id=req-102\n\
stack backtrace:\n\
   0: app::handlers::print::render_pdf\n\
[30/Nov/2026 10:00:03] ERROR django.request \"POST /orders/ HTTP/1.1\" 500 1450 request_id=req-103\n\
127.0.0.1 - - [30/Nov/2026 10:00:04] \"POST /api/print HTTP/1.1\" 422 - request_id=req-104\n";

    let path = temp_log_file("mixed.log", content);
    let summary = scan_backend_logs(&path, None, None).expect("scan mixed");
    assert_eq!(summary.total_events, 5);
    assert_eq!(summary.http_5xx_count, 2);
    assert_eq!(summary.http_4xx_count, 1);
    assert_eq!(summary.panic_count, 1);
    assert_eq!(summary.incident_groups.len(), 3);
    assert_eq!(
        summary.correlated_request_ids,
        vec!["req-100", "req-101", "req-102", "req-103", "req-104"]
    );

    // Filter to a single request_id
    let filtered = scan_backend_logs(&path, None, Some("req-102")).expect("filtered");
    assert_eq!(filtered.total_events, 1);
    assert_eq!(filtered.panic_count, 1);
    assert_eq!(filtered.incident_groups[0].severity, LogSeverity::Panic);

    let _ = fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn target_audit_log_oracle_detects_missing_events_and_secret_leaks() {
    let valid_path = temp_log_file(
        "audit-valid.jsonl",
        "{\"timestamp\":\"2026-11-30T10:00:00Z\",\"actor\":\"qa_user\",\"action\":\"order.create\",\"resource_id\":\"ord-001\",\"status\":\"success\",\"request_id\":\"req-1\"}\n",
    );
    let exp = AuditExpectation {
        action: "order.create".into(),
        actor: "qa_user".into(),
        resource_id: "ord-001".into(),
        request_id: Some("req-1".into()),
        allowed_statuses: vec!["success".into()],
    };
    let ok_rep = verify_audit_log(&valid_path, std::slice::from_ref(&exp)).expect("verify valid");
    assert!(ok_rep.passed);
    assert_eq!(ok_rep.matched_count, 1);

    // Missing audit event
    let missing_exp = AuditExpectation {
        action: "order.delete".into(),
        ..exp.clone()
    };
    let miss_rep = verify_audit_log(&valid_path, &[missing_exp]).expect("verify missing");
    assert!(!miss_rep.passed);
    assert_eq!(miss_rep.missing_expectations.len(), 1);

    // Secret leak in audit log must fail closed!
    let leak_path = temp_log_file(
        "audit-leak.jsonl",
        "{\"timestamp\":\"2026-11-30T10:00:00Z\",\"actor\":\"qa_user\",\"action\":\"order.create\",\"resource_id\":\"ord-001\",\"status\":\"success\",\"request_id\":\"req-1\",\"metadata\":{\"auth\":\"Bearer SECRET_TOKEN_12345\"}}\n",
    );
    let leak_rep = verify_audit_log(&leak_path, &[exp]).expect("verify leak");
    assert!(!leak_rep.passed);
    assert!(!leak_rep.secret_leak_violations.is_empty());

    let _ = fs::remove_dir_all(valid_path.parent().unwrap());
    let _ = fs::remove_dir_all(leak_path.parent().unwrap());
}

#[test]
fn parses_dotnet_console_logs_and_multiline_exceptions() {
    let content = "info: SpilMcpServer.Program[0]\n      Listening on stdio\nwarn: SpilMcpServer.Tools.OrderTools[0]\n      Missing customerName on create_order\nfail: SpilMcpServer.Tools.OrderTools[0]\n      Microsoft.Data.SqlClient.SqlException (0x80131904): Cannot insert NULL into CustomerName\n         at SpilMcpServer.Tools.OrderTools.CreateOrder(String itemsJson)\n         at SpilMcpServer.Program.Main()\n";
    let path = temp_log_file("dotnet.log", content);
    let summary = scan_backend_logs(&path, None, None).expect("scan dotnet");
    assert_eq!(summary.incident_groups.len(), 1);
    assert_eq!(
        summary.incident_groups[0].framework,
        BackendFramework::DotNet
    );
    assert_eq!(
        summary.incident_groups[0].exception_type.as_deref(),
        Some("Microsoft.Data.SqlClient.SqlException")
    );
    assert_eq!(summary.incident_groups[0].sample_frames.len(), 2);
    assert_eq!(
        summary.events_by_severity.get("warn").copied().unwrap_or(0),
        1
    );
    let _ = fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn parses_tauri_react_pytest_and_cargo_test_logs() {
    let content = "\
[tauri] ERROR ipc_login failed: WebView2 bridge closed\n\
[vite] Internal server error: Failed to resolve import \"./Missing\"\n\
Uncaught TypeError: Cannot read properties of undefined (reading 'map')\n\
FAILED tests/test_orders.py::test_discount_rounding - AssertionError: 89999 != 90000\n\
test universal_qa::tests::loopback_http_probe ... FAILED\n\
test result: FAILED. 10 passed; 1 failed; 0 ignored\n";
    let summary = super::scan_log_text("combined.log", content, None, None);
    assert_eq!(summary.total_events, 6);
    assert_eq!(summary.incident_groups.len(), 6);
    assert!(
        summary
            .incident_groups
            .iter()
            .any(|g| g.framework == BackendFramework::Tauri)
    );
    assert!(
        summary
            .incident_groups
            .iter()
            .any(|g| g.framework == BackendFramework::ReactVite)
    );
    assert!(
        summary
            .incident_groups
            .iter()
            .any(|g| g.framework == BackendFramework::Pytest)
    );
    assert!(
        summary
            .incident_groups
            .iter()
            .any(|g| g.framework == BackendFramework::CargoTest)
    );
}

#[test]
fn ignores_spil_mcp_is_error_false_and_flags_is_error_true() {
    let ok_log = "info: ModelContextProtocol.Server.McpServer[2065726448]\n      \"login\" completed. IsError = False.\ninfo: ModelContextProtocol.Server.McpServer[2065726448]\n      \"get_inventory\" completed. IsError = False.\n";
    let ok_summary = super::scan_log_text("runtime-stderr.log", ok_log, None, None);
    assert_eq!(ok_summary.incident_groups.len(), 0);

    let err_log = "info: ModelContextProtocol.Server.McpServer[2065726448]\n      \"create_order\" completed. IsError = True.\n";
    let err_summary = super::scan_log_text("runtime-stderr.log", err_log, None, None);
    assert_eq!(err_summary.incident_groups.len(), 1);
}
