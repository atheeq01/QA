use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use ui_automation::code_review::{
    FindingStatus, ModelFindingInput, ScannedFile, prepare_llm_excerpts, review_scanned_files,
    trace_symbol_impact, validate_model_findings,
};
use ui_automation::mcp_tools::{McpGroup, McpScope, call_tool};
use ui_automation::qe;
use ui_automation::runtime;
use ui_automation::workspace;

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!(
            "q7-{}-{}",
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

#[test]
fn s01_single_responsibility_vs_cohesive_renderer_and_coordinator() {
    let dir = root().join("s01");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();

    // Long cohesive renderer + thin coordinator: neither should trigger solid_srp.
    fs::write(
        src.join("coordinator.rs"),
        r#"pub fn process_order_coordinated(order_id: u64) {
    let total = pricing::compute(order_id);
    repo::persist(order_id, total);
    notifier::notify(order_id);
}
"#,
    )
    .unwrap();

    // Short handler mixing pricing math, SQL transaction/INSERT, and SMTP/email notification directly.
    fs::write(
        src.join("monolith_handler.rs"),
        r#"pub fn handle_checkout(price: f64, discount: f64) {
    let final_price = price * (1.0 - discount);
    let _ = db_execute("INSERT INTO orders (total) VALUES (?)", final_price);
    send_email("buyer@example.test", final_price);
}
"#,
    )
    .unwrap();

    let summary = qe::boundaries::scan_repo_code_quality(&dir).unwrap();
    let review = summary.review.unwrap();
    assert!(
        !review
            .design_risks
            .iter()
            .any(|f| f.rule == "solid_srp" && f.path.ends_with("coordinator.rs")),
        "coordinator must not trigger solid_srp: {review:?}"
    );
    assert!(
        review
            .design_risks
            .iter()
            .any(|f| f.rule == "solid_srp" && f.path.ends_with("monolith_handler.rs")),
        "mixed pricing+SQL+email handler must trigger solid_srp: {review:?}"
    );
}

#[test]
fn s02_open_closed_parallel_dispatch_vs_exhaustive_match() {
    let dir = root().join("s02");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();

    fs::write(
        src.join("payments.rs"),
        r#"pub enum PaymentMethod {
    Card,
    BankTransfer,
    Voucher,
}

pub fn fee_exhaustive(m: PaymentMethod) -> u32 {
    match m {
        PaymentMethod::Card => 2,
        PaymentMethod::BankTransfer => 1,
        PaymentMethod::Voucher => 0,
    }
}

pub fn label_drops_voucher(m: PaymentMethod) -> &'static str {
    match m {
        PaymentMethod::Card => "card",
        PaymentMethod::BankTransfer => "bank",
        _ => "unknown",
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
            .design_risks
            .iter()
            .any(|f| f.rule == "solid_ocp" && f.symbol_id.ends_with("fee_exhaustive")),
        "exhaustive match must not trigger solid_ocp"
    );
    assert!(
        review
            .design_risks
            .iter()
            .any(|f| f.rule == "solid_ocp" && f.symbol_id.ends_with("label_drops_voucher")),
        "wildcard dropping PaymentMethod::Voucher must trigger solid_ocp: {review:?}"
    );
}

#[test]
fn s03_s04_s05_lsp_isp_and_dip_controls() {
    let dir = root().join("s03-s05");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();

    // S03 LSP: one adapter returns Err on invalid/rejected write, sibling returns Ok(())
    fs::write(
        src.join("strict_store.rs"),
        r#"pub fn write_record(valid: bool) -> Result<(), &'static str> {
    if !valid { return Err("rejected"); }
    Ok(())
}
"#,
    )
    .unwrap();
    fs::write(
        src.join("silent_store.rs"),
        r#"pub fn write_record(valid: bool) -> Result<(), &'static str> {
    if !valid { /* rejected */ return Ok(()); }
    Ok(())
}
"#,
    )
    .unwrap();

    // S04 ISP: read-only implementer forced to stub unsupported write
    fs::write(
        src.join("readonly_repo.rs"),
        r#"pub fn save_item() -> Result<(), &'static str> {
    Err("unsupported in readonly")
}
"#,
    )
    .unwrap();

    // S05 DIP: policy module directly importing concrete rusqlite::Connection
    fs::write(
        src.join("refund_policy.rs"),
        r#"use rusqlite::Connection;
pub fn check_refund_window(days: u32) -> bool { days <= 7 }
"#,
    )
    .unwrap();

    let review = qe::boundaries::scan_repo_code_quality(&dir)
        .unwrap()
        .review
        .unwrap();
    assert!(
        review
            .design_risks
            .iter()
            .any(|f| f.rule == "solid_lsp" && f.path.ends_with("silent_store.rs")),
        "LSP violation missing: {review:?}"
    );
    assert!(
        review
            .design_risks
            .iter()
            .any(|f| f.rule == "solid_isp" && f.path.ends_with("readonly_repo.rs")),
        "ISP violation missing: {review:?}"
    );
    assert!(
        review
            .design_risks
            .iter()
            .any(|f| f.rule == "solid_dip" && f.path.ends_with("refund_policy.rs")),
        "DIP violation missing: {review:?}"
    );
}

#[test]
fn s06_long_cohesive_renderer_vs_short_false_pass_and_corrected_twin() {
    let dir = root().join("s06");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();

    fs::write(
        src.join("renderer.ts"),
        r#"export function renderInvoiceSummary(inv: any): string {
  const parts: string[] = [];
  if (inv.id) parts.push(`id:${inv.id}`);
  if (inv.status) parts.push(`status:${inv.status}`);
  if (inv.customer) parts.push(`customer:${inv.customer}`);
  if (inv.currency) parts.push(`currency:${inv.currency}`);
  if (inv.total) parts.push(`total:${inv.total}`);
  if (inv.discount) parts.push(`discount:${inv.discount}`);
  if (inv.tax) parts.push(`tax:${inv.tax}`);
  if (inv.shipping) parts.push(`shipping:${inv.shipping}`);
  if (inv.note) parts.push(`note:${inv.note}`);
  if (inv.coupon) parts.push(`coupon:${inv.coupon}`);
  if (inv.gift) parts.push("gift");
  return parts.join(" | ");
}
"#,
    )
    .unwrap();

    fs::write(
        src.join("verifier.rs"),
        r#"pub fn verify_invoice_saved(ok: Result<(), &str>) -> &'static str {
    match ok {
        Ok(()) => "passed",
        Err(_) => "passed",
    }
}
"#,
    )
    .unwrap();

    let summary = qe::boundaries::scan_repo_code_quality(&dir).unwrap();
    let review = summary.review.unwrap();
    assert!(
        !review
            .findings
            .iter()
            .any(|f| f.path.ends_with("renderer.ts"))
    );
    assert!(
        review
            .findings
            .iter()
            .any(|f| f.path.ends_with("verifier.rs") && f.rule == "false_pass_verdict")
    );

    // Corrected twin removes the finding!
    fs::write(
        src.join("verifier.rs"),
        r#"pub fn verify_invoice_saved(ok: Result<(), &str>) -> &'static str {
    match ok {
        Ok(()) => "passed",
        Err(_) => "failed",
    }
}
"#,
    )
    .unwrap();
    let corrected = qe::boundaries::scan_repo_code_quality(&dir)
        .unwrap()
        .review
        .unwrap();
    assert!(
        !corrected
            .findings
            .iter()
            .any(|f| f.path.ends_with("verifier.rs") && f.rule == "false_pass_verdict"),
        "corrected twin must clear false_pass_verdict: {corrected:?}"
    );
}

#[test]
fn s07_impact_trace_ignores_decoy_and_refuses_stale_snapshot() {
    let dir = root().join("s07");
    let src = dir.join("src");
    let tests_dir = dir.join("tests");
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&tests_dir).unwrap();

    fs::write(
        src.join("billing.rs"),
        "pub fn settle_invoice(id: u64) -> u64 { id }\n",
    )
    .unwrap();
    fs::write(
        tests_dir.join("billing_test.rs"),
        "use crate::billing;\n#[test]\nfn test_settle() { assert_eq!(billing::settle_invoice(1), 1); }\n",
    )
    .unwrap();
    // Unrelated same-name decoy with no import/module link to billing
    fs::write(
        src.join("unrelated.rs"),
        "fn settle_invoice() {}\nfn caller() { settle_invoice(); }\n",
    )
    .unwrap();

    let review = qe::boundaries::scan_repo_code_quality(&dir)
        .unwrap()
        .review
        .unwrap();
    let trace =
        trace_symbol_impact(&dir, "src/billing.rs::settle_invoice", &review.snapshot, 2).unwrap();
    assert!(
        trace
            .affected_tests
            .iter()
            .any(|t| t.contains("billing_test.rs")),
        "{trace:?}"
    );
    assert!(
        !trace.callers.iter().any(|c| c.contains("unrelated.rs")),
        "must ignore same-name decoy: {trace:?}"
    );

    // Stale snapshot refusal
    let stale_err =
        trace_symbol_impact(&dir, "src/billing.rs::settle_invoice", "stale-0000", 2).unwrap_err();
    assert!(stale_err.contains("Stale snapshot"), "{stale_err}");
}

#[test]
fn s08_swallowed_error_retry_cancellation_and_cross_file_dedup() {
    let dir = root().join("s08");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();

    fs::write(
        src.join("worker_a.rs"),
        r#"pub fn retry_charge(cancel: bool) {
    for _ in 0..3 {
        let _ = save_charge();
    }
}
"#,
    )
    .unwrap();
    fs::write(
        src.join("worker_b.rs"),
        r#"pub fn retry_charge(cancel: bool) {
    for _ in 0..3 {
        let _ = save_charge();
    }
}
"#,
    )
    .unwrap();

    let review = qe::boundaries::scan_repo_code_quality(&dir)
        .unwrap()
        .review
        .unwrap();
    let swallowed = review
        .findings
        .iter()
        .find(|f| f.rule == "swallowed_error")
        .expect("swallowed_error");
    assert_eq!(
        swallowed.occurrence_count, 2,
        "cross-file duplicate root cause should deduplicate with occurrence_count=2"
    );
    assert!(
        review
            .findings
            .iter()
            .any(|f| f.rule == "lost_cancellation"),
        "lost_cancellation should be detected: {review:?}"
    );
}

#[test]
fn s09_gaps_for_zero_files_parse_error_and_dynamic_dispatch() {
    let empty_report = review_scanned_files(&[], "workspace", &[], &[], true);
    assert!(empty_report.gaps.iter().any(|g| g.kind == "zero_files"));
    assert!(
        empty_report
            .gaps
            .iter()
            .any(|g| g.kind == "truncated_graph")
    );

    let funcs = vec![ui_automation::code_quality::FunctionReport {
        name: "dispatch".into(),
        kind: "function".into(),
        visibility: ui_automation::code_quality::Visibility::Public,
        start_line: 1,
        end_line: 3,
        line_count: 3,
        start_byte: 0,
        end_byte: 40,
        cyclomatic_complexity: 1,
        body_fingerprint: String::new(),
    }];
    let scanned = vec![ScannedFile {
        rel_path: "src/dyn.rs",
        source: "pub fn dispatch(x: &dyn Fn()) {\n  x();\n}\n",
        functions: &funcs,
    }];
    let gap_report = review_scanned_files(
        &scanned,
        "workspace",
        &["src/broken.rs".into()],
        &["src/ignored.xyz".into()],
        false,
    );
    assert!(gap_report.gaps.iter().any(|g| g.kind == "parse_error"));
    assert!(
        gap_report
            .gaps
            .iter()
            .any(|g| g.kind == "skipped_or_unsupported")
    );
    assert!(
        gap_report
            .gaps
            .iter()
            .any(|g| g.kind == "unresolved_dynamic_call")
    );
}

#[test]
fn s10_s11_llm_excerpts_redact_secrets_and_reject_fabricated_citations() {
    let funcs = vec![ui_automation::code_quality::FunctionReport {
        name: "call_api".into(),
        kind: "function".into(),
        visibility: ui_automation::code_quality::Visibility::Public,
        start_line: 1,
        end_line: 3,
        line_count: 3,
        start_byte: 0,
        end_byte: 50,
        cyclomatic_complexity: 1,
        body_fingerprint: String::new(),
    }];
    let scanned = vec![ScannedFile {
        rel_path: "src/client.rs",
        source: "pub fn call_api() {\n  let _ = \"sk-live-secret99999\";\n}\n",
        functions: &funcs,
    }];
    let excerpts = prepare_llm_excerpts(&scanned, "snap-1");
    assert_eq!(excerpts.len(), 1);
    assert!(!excerpts[0].excerpt.contains("sk-live-secret99999"));
    assert!(excerpts[0].excerpt.contains("[REDACTED]"));

    let proposed = vec![
        // Fabricated evidence ID -> must be rejected!
        ModelFindingInput {
            rule: "fake_bug".into(),
            symbol_id: "src/client.rs::call_api".into(),
            snapshot: "snap-1".into(),
            path: "src/client.rs".into(),
            lines: [1, 3],
            evidence_ids: vec!["EV-FAKE-999".into()],
            edge_ids: Vec::new(),
            trigger: "t".into(),
            expected: "e".into(),
            impact: "i".into(),
            counterevidence: "c".into(),
            suggested_fix: "f".into(),
            regression_test: String::new(),
        },
        // Valid evidence ID & bounds -> accepted as UnverifiedHypothesis only!
        ModelFindingInput {
            rule: "potential_timeout".into(),
            symbol_id: "src/client.rs::call_api".into(),
            snapshot: "snap-1".into(),
            path: "src/client.rs".into(),
            lines: [1, 3],
            evidence_ids: vec!["EV-1".into()],
            edge_ids: Vec::new(),
            trigger: "slow network".into(),
            expected: "timeout enforced".into(),
            impact: "hangs".into(),
            counterevidence: "check caller".into(),
            suggested_fix: "add timeout".into(),
            regression_test: String::new(),
        },
    ];
    let validated = validate_model_findings(&proposed, &excerpts, "snap-1");
    assert_eq!(validated.len(), 1);
    assert_eq!(validated[0].rule, "potential_timeout");
    assert_eq!(validated[0].status, FindingStatus::UnverifiedHypothesis);
}

#[test]
fn s12_mcp_project_review_source_and_trace_roundtrip() {
    let dir = root().join("s12-mcp");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("verifier.rs"),
        "pub fn verify_x(ok: Result<(), &str>) -> &'static str { match ok { Ok(()) => \"passed\", Err(_) => \"passed\" } }\n",
    )
    .unwrap();
    let ws = workspace::register(&dir).unwrap();
    let id = serde_json::to_value(ws).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let res: Value = call_tool(
        McpGroup::Full,
        McpScope::Qa,
        "project_review_source",
        &json!({ "workspace_id": id }),
    )
    .unwrap();
    let snapshot = res["review"]["snapshot"].as_str().unwrap().to_string();
    assert!(
        !res["review"]["findings"].as_array().unwrap().is_empty(),
        "MCP project_review_source must return review findings: {res}"
    );

    let trace: Value = call_tool(
        McpGroup::Full,
        McpScope::Qa,
        "project_review_trace",
        &json!({
            "workspace_id": id,
            "symbol_id": "src/verifier.rs::verify_x",
            "snapshot": snapshot,
            "max_depth": 2
        }),
    )
    .unwrap();
    assert_eq!(trace["symbol_id"], "src/verifier.rs::verify_x");
}
