use std::fs;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use ui_automation::business_oracle::{
    ApprovedTarget, BUSINESS_ORACLE_SCHEMA_VERSION, BusinessOracleRequest, LoopbackOracleServer,
    OracleVerdict, OrderFixtureInputs, UiSuccessObservation, seed_synthetic_sqlite, verify,
    verify_target,
};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let pid = std::process::id();
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("qa_forge_s7c_{prefix}_{pid}_{seq}"));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_request(
    db_path: PathBuf,
    http_port: u16,
    subtotal_minor: i64,
    ui_displayed_total_minor: i64,
) -> BusinessOracleRequest {
    BusinessOracleRequest {
        schema_version: BUSINESS_ORACLE_SCHEMA_VERSION,
        target: ApprovedTarget::SyntheticTauriOrder,
        run_id: "run-s7c-001".to_string(),
        sqlite_path: db_path,
        http_port,
        fixture: OrderFixtureInputs {
            department: "qa".into(),
            subtotal_minor,
            customer: "Customer Alpha".into(),
        },
        ui_observation: UiSuccessObservation {
            order_id: "ord-001".to_string(),
            customer: "Customer Alpha".to_string(),
            department: "qa".to_string(),
            subtotal_minor,
            ui_reported_saved: true,
            ui_displayed_total_minor,
            ui_status_text: format!("saved:ord-001:total={ui_displayed_total_minor}:count=1"),
        },
    }
}

#[test]
fn agreement_on_wrong_input_does_not_verify_and_missing_discount_blocks() {
    let dir = TempDir::new("typed-fixture-inputs");
    let db = dir.path.join("order.db");
    seed_synthetic_sqlite(
        &db,
        "run-s7c-001",
        "ord-001",
        true,
        "qa_user",
        "qa",
        10_000,
        1_000,
        9_000,
    )
    .expect("seed");
    let api = LoopbackOracleServer::spawn(true, Some("qa_user"), "ord-001", 1, 9_000, Some(1_000))
        .expect("api");
    let mut request = make_request(db, api.port(), 10_000, 9_000);
    request.fixture.subtotal_minor = 9_999;
    assert_eq!(
        verify_target(&request).unwrap().verdict,
        OracleVerdict::Mismatch
    );
    request.fixture.subtotal_minor = 10_000;
    request.run_id = "stale-run".into();
    assert_eq!(
        verify_target(&request).unwrap().verdict,
        OracleVerdict::MissingEvidence
    );
    request.run_id = "run-s7c-001".into();
    let api_without_discount =
        LoopbackOracleServer::spawn(true, Some("qa_user"), "ord-001", 1, 9_000, None).expect("api");
    request.http_port = api_without_discount.port();
    assert_eq!(
        verify_target(&request).unwrap().verdict,
        OracleVerdict::MissingEvidence
    );
    request.ui_observation.ui_displayed_total_minor = 9_001;
    assert_eq!(
        verify_target(&request).unwrap().verdict,
        OracleVerdict::Mismatch
    );
}

#[test]
fn verify_entrypoint_passes_and_serializes() {
    let report = verify().expect("verify() should succeed");
    assert!(report.passed);
    assert_eq!(report.verdict, OracleVerdict::Passed);
    assert_eq!(report.requirements.len(), 3);
    assert!(
        report
            .requirements
            .iter()
            .all(|r| r.passed && !r.missing_evidence)
    );
    let json = serde_json::to_string(&report).expect("serialize report");
    assert!(json.contains("REQ-AUTH-001"));
    assert!(json.contains("REQ-DISC-001"));
    assert!(json.contains("REQ-PERSIST-001"));
}

#[test]
fn discount_boundaries_pass_below_and_at_threshold_and_reject_wrong_bps() {
    let dir = TempDir::new("discount");

    // Below boundary: 9999 -> 0 bps -> 9999
    let db_below = dir.path.join("below.db");
    seed_synthetic_sqlite(
        &db_below,
        "run-s7c-001",
        "ord-001",
        true,
        "qa_user",
        "qa",
        9_999,
        0,
        9_999,
    )
    .expect("seed below");
    let srv_below =
        LoopbackOracleServer::spawn(true, Some("qa_user"), "ord-001", 1, 9_999, Some(0))
            .expect("srv below");
    let rep_below = verify_target(&make_request(db_below, srv_below.port(), 9_999, 9_999))
        .expect("verify below");
    assert!(rep_below.passed);
    assert_eq!(rep_below.expected.expected_discount_bps, 0);

    // At boundary: 10000 -> 1000 bps -> 9000
    let db_at = dir.path.join("at.db");
    seed_synthetic_sqlite(
        &db_at,
        "run-s7c-001",
        "ord-001",
        true,
        "qa_user",
        "qa",
        10_000,
        1_000,
        9_000,
    )
    .expect("seed at");
    let srv_at =
        LoopbackOracleServer::spawn(true, Some("qa_user"), "ord-001", 1, 9_000, Some(1_000))
            .expect("srv at");
    let rep_at =
        verify_target(&make_request(db_at, srv_at.port(), 10_000, 9_000)).expect("verify at");
    assert!(rep_at.passed);
    assert_eq!(rep_at.expected.expected_discount_bps, 1_000);

    // Wrong discount at boundary: 10000 with 0 bps persisted
    let db_bad = dir.path.join("bad_disc.db");
    seed_synthetic_sqlite(
        &db_bad,
        "run-s7c-001",
        "ord-001",
        true,
        "qa_user",
        "qa",
        10_000,
        0,
        10_000,
    )
    .expect("seed bad");
    let srv_bad = LoopbackOracleServer::spawn(true, Some("qa_user"), "ord-001", 1, 10_000, Some(0))
        .expect("srv bad");
    let rep_bad =
        verify_target(&make_request(db_bad, srv_bad.port(), 10_000, 9_000)).expect("verify bad");
    assert!(!rep_bad.passed);
    assert_eq!(rep_bad.verdict, OracleVerdict::Mismatch);
    assert!(
        !rep_bad
            .requirements
            .iter()
            .find(|r| r.requirement_id == "REQ-DISC-001")
            .unwrap()
            .passed
    );
}

#[test]
fn wrong_persisted_total_fails_despite_ui_success() {
    let dir = TempDir::new("wrong_total");
    let db = dir.path.join("wrong_total.db");
    // UI claims 9000 saved, but SQLite and HTTP persisted 10000.
    seed_synthetic_sqlite(
        &db,
        "run-s7c-001",
        "ord-001",
        true,
        "qa_user",
        "qa",
        10_000,
        1_000,
        10_000,
    )
    .expect("seed wrong total");
    let srv = LoopbackOracleServer::spawn(true, Some("qa_user"), "ord-001", 1, 10_000, Some(1_000))
        .expect("srv wrong total");

    let rep = verify_target(&make_request(db, srv.port(), 10_000, 9_000)).expect("verify");
    assert!(!rep.passed);
    assert_eq!(rep.verdict, OracleVerdict::Mismatch);
    assert_eq!(rep.ui_displayed_total_minor, 9_000);
    assert_eq!(rep.sqlite_saved_total_minor, Some(10_000));
    assert_eq!(rep.http_saved_total_minor, Some(10_000));
    let persist = rep
        .requirements
        .iter()
        .find(|r| r.requirement_id == "REQ-PERSIST-001")
        .unwrap();
    assert!(!persist.passed);
    assert!(persist.detail.contains("despite UI success"));
}

#[test]
fn identity_mismatch_fails_closed() {
    let dir = TempDir::new("auth_mismatch");
    let db = dir.path.join("auth.db");
    seed_synthetic_sqlite(
        &db,
        "run-s7c-001",
        "ord-001",
        true,
        "impostor",
        "qa",
        10_000,
        1_000,
        9_000,
    )
    .expect("seed auth");
    let srv = LoopbackOracleServer::spawn(false, None, "ord-001", 1, 9_000, Some(1_000))
        .expect("srv auth");

    let rep = verify_target(&make_request(db, srv.port(), 10_000, 9_000)).expect("verify");
    assert!(!rep.passed);
    assert_eq!(rep.verdict, OracleVerdict::Mismatch);
    let auth = rep
        .requirements
        .iter()
        .find(|r| r.requirement_id == "REQ-AUTH-001")
        .unwrap();
    assert!(!auth.passed);
    assert!(!auth.missing_evidence);
}

#[test]
fn missing_sqlite_or_http_evidence_fails_closed() {
    let dir = TempDir::new("missing");
    let missing_db = dir.path.join("does_not_exist.db");

    // Bind and immediately drop a listener to get an unused loopback port.
    let unused_port = {
        let l = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind");
        l.local_addr().expect("addr").port()
    };

    let rep = verify_target(&make_request(missing_db, unused_port, 10_000, 9_000)).expect("verify");
    assert!(!rep.passed);
    assert_eq!(rep.verdict, OracleVerdict::MissingEvidence);
    assert!(
        rep.requirements
            .iter()
            .all(|r| !r.passed && r.missing_evidence)
    );
}

#[test]
fn rejects_unsafe_query_inputs_and_zero_port() {
    let dir = TempDir::new("unsafe_input");
    let db = dir.path.join("x.db");

    let mut bad_run = make_request(db.clone(), 4173, 10_000, 9_000);
    bad_run.run_id = "run-1; DROP TABLE qa_orders;--".to_string();
    assert!(verify_target(&bad_run).is_err());

    let mut bad_port = make_request(db, 0, 10_000, 9_000);
    bad_port.http_port = 0;
    assert!(verify_target(&bad_port).is_err());
}
