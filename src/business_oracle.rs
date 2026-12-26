use crate::rules::{
    self, Assertion, BusinessRule, Expr, InputType, Layer, RoundingMode, Value, WorkedExample,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const BUSINESS_ORACLE_SCHEMA_VERSION: u32 = 1;
const MAX_ID_LEN: usize = 64;
const MAX_HTTP_RESP_BYTES: usize = 64 * 1024;
const HTTP_TIMEOUT_MS: u64 = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovedTarget {
    SyntheticTauriOrder,
    SyntheticWebOrder,
}

impl ApprovedTarget {
    pub fn expected_user(self) -> &'static str {
        match self {
            Self::SyntheticTauriOrder | Self::SyntheticWebOrder => "qa_user",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OracleVerdict {
    Passed,
    Mismatch,
    MissingEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegisteredSqlQuery {
    SessionIdentityByRun,
    OrderByRunAndId,
    OrderCountByRun,
}

impl RegisteredSqlQuery {
    fn sql(self) -> &'static str {
        match self {
            Self::SessionIdentityByRun => {
                "SELECT authenticated, authenticated_user FROM qa_sessions WHERE run_id = ?1 LIMIT 1"
            }
            Self::OrderByRunAndId => {
                "SELECT order_id, customer, department, subtotal_minor, discount_bps, saved_total_minor \
                 FROM qa_orders WHERE run_id = ?1 AND order_id = ?2 LIMIT 1"
            }
            Self::OrderCountByRun => "SELECT COUNT(*) FROM qa_orders WHERE run_id = ?1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegisteredHttpEndpoint {
    Identity,
    OrderReadback,
}

impl RegisteredHttpEndpoint {
    fn path(self) -> &'static str {
        match self {
            Self::Identity => "/__qa/identity",
            Self::OrderReadback => "/__qa/order",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiSuccessObservation {
    pub order_id: String,
    pub customer: String,
    pub department: String,
    pub subtotal_minor: i64,
    pub ui_reported_saved: bool,
    pub ui_displayed_total_minor: i64,
    pub ui_status_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BusinessOracleRequest {
    pub schema_version: u32,
    pub target: ApprovedTarget,
    pub run_id: String,
    pub sqlite_path: PathBuf,
    pub http_port: u16,
    pub fixture: OrderFixtureInputs,
    pub ui_observation: UiSuccessObservation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderFixtureInputs {
    pub department: String,
    pub subtotal_minor: i64,
    pub customer: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndependentExpectation {
    pub requirement_version: u32,
    pub expected_authenticated: bool,
    pub expected_user: String,
    pub expected_discount_bps: i64,
    pub expected_total_minor: i64,
    pub expected_order_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequirementCheck {
    pub requirement_id: String,
    pub version: u32,
    pub description: String,
    pub passed: bool,
    pub missing_evidence: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BusinessOracleReport {
    pub schema_version: u32,
    pub target: ApprovedTarget,
    pub run_id: String,
    pub order_id: String,
    pub verdict: OracleVerdict,
    pub passed: bool,
    pub expected: IndependentExpectation,
    pub ui_displayed_total_minor: i64,
    pub sqlite_saved_total_minor: Option<i64>,
    pub http_saved_total_minor: Option<i64>,
    pub requirements: Vec<RequirementCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SqlIdentityRow {
    authenticated: bool,
    authenticated_user: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SqlOrderRow {
    order_id: String,
    customer: String,
    department: String,
    subtotal_minor: i64,
    discount_bps: i64,
    saved_total_minor: i64,
}

#[derive(Debug, Deserialize)]
struct HttpIdentityPayload {
    authenticated: bool,
    authenticated_user: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HttpOrderPayload {
    order_id: String,
    order_count: usize,
    saved_total_minor: i64,
    discount_bps: Option<i64>,
}

pub(crate) fn order_rule(version: u32, live: bool) -> BusinessRule {
    let integer = |value| Expr::Literal(Value::Integer(value));
    let subtotal = Expr::Input("subtotal_minor".into());
    let bps = Expr::If {
        condition: Box::new(Expr::And(vec![
            Expr::Eq(
                Box::new(Expr::Input("department".into())),
                Box::new(Expr::Literal(Value::Text("qa".into()))),
            ),
            Expr::Ge(Box::new(subtotal.clone()), Box::new(integer(10_000))),
        ])),
        then_branch: Box::new(integer(1_000)),
        else_branch: Box::new(integer(0)),
    };
    let total = Expr::Subtract(
        Box::new(subtotal.clone()),
        Box::new(Expr::BasisPoints {
            base: Box::new(subtotal),
            bps: Box::new(bps.clone()),
            rounding: RoundingMode::RoundDown,
        }),
    );
    let layers = if live {
        vec![Layer::Ui, Layer::DurableJson]
    } else {
        vec![Layer::Ui, Layer::Api, Layer::Sqlite]
    };
    BusinessRule {
        schema_version: rules::SUPPORTED_SCHEMA_VERSION,
        rule_id: "ORD-01".into(),
        version,
        target: if live {
            "tauri-fixture"
        } else {
            "synthetic-order-readback"
        }
        .into(),
        ba_version: "CHAT-QA-BA@1".into(),
        story_id: "ORD-01/order-submission".into(),
        source: "docs/CHAT_QA_BA.md · ORD-01".into(),
        open_questions: vec![],
        inputs: BTreeMap::from([
            ("subtotal_minor".into(), InputType::Integer),
            ("department".into(), InputType::Text),
        ]),
        outputs: BTreeMap::from([("discount_bps".into(), bps), ("total_minor".into(), total)]),
        worked_examples: [
            ("below threshold", "qa", 9_999, 0, 9_999),
            ("at threshold", "qa", 10_000, 1_000, 9_000),
            ("round down", "qa", 10_005, 1_000, 9_005),
            ("ineligible department", "ops", 10_000, 0, 10_000),
        ]
        .into_iter()
        .map(|(name, dept, amount, bps, total)| WorkedExample {
            name: name.into(),
            inputs: order_inputs(dept, amount),
            expected_outputs: BTreeMap::from([
                ("discount_bps".into(), Value::Integer(bps)),
                ("total_minor".into(), Value::Integer(total)),
            ]),
        })
        .collect(),
        assertions: layers
            .into_iter()
            .map(|layer| Assertion {
                layer,
                field: "total_minor".into(),
                output: "total_minor".into(),
            })
            .collect(),
    }
}

fn order_inputs(department: &str, subtotal_minor: i64) -> BTreeMap<String, Value> {
    BTreeMap::from([
        ("department".into(), Value::Text(department.into())),
        ("subtotal_minor".into(), Value::Integer(subtotal_minor)),
    ])
}

pub(crate) fn evaluate_order(
    rule: &BusinessRule,
    department: &str,
    subtotal_minor: i64,
) -> Result<BTreeMap<String, Value>, String> {
    if subtotal_minor <= 0 || department.trim().is_empty() {
        return Err("A positive subtotal and department are required.".into());
    }
    rules::evaluate(rule, &order_inputs(department, subtotal_minor))
}

pub(crate) fn integer_output(outputs: &BTreeMap<String, Value>, name: &str) -> Result<i64, String> {
    match outputs.get(name) {
        Some(Value::Integer(value)) => Ok(*value),
        _ => Err(format!("Missing integer rule output {name}")),
    }
}

pub fn compute_expected_discount_bps(department: &str, subtotal_minor: i64) -> Result<i64, String> {
    compute_expected_total_minor(department, subtotal_minor).map(|(bps, _)| bps)
}

pub fn compute_expected_total_minor(
    department: &str,
    subtotal_minor: i64,
) -> Result<(i64, i64), String> {
    let outputs = evaluate_order(&order_rule(1, false), department, subtotal_minor)?;
    Ok((
        integer_output(&outputs, "discount_bps")?,
        integer_output(&outputs, "total_minor")?,
    ))
}

pub fn approved_expectation_for(
    target: ApprovedTarget,
    department: &str,
    subtotal_minor: i64,
) -> Result<IndependentExpectation, String> {
    let (expected_discount_bps, expected_total_minor) =
        compute_expected_total_minor(department, subtotal_minor)?;
    Ok(IndependentExpectation {
        requirement_version: BUSINESS_ORACLE_SCHEMA_VERSION,
        expected_authenticated: true,
        expected_user: target.expected_user().to_string(),
        expected_discount_bps,
        expected_total_minor,
        expected_order_count: 1,
    })
}

fn validate_safe_id(label: &str, value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > MAX_ID_LEN {
        return Err(format!("{label} length must be 1..={MAX_ID_LEN}"));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(format!("{label} contains disallowed characters"));
    }
    Ok(())
}

fn open_readonly_sqlite(path: &Path) -> Result<Connection, String> {
    if !path.is_file() {
        return Err(format!("missing SQLite evidence file: {}", path.display()));
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("failed opening read-only SQLite {}: {e}", path.display()))?;
    conn.pragma_update(None, "query_only", "ON")
        .map_err(|e| format!("failed enforcing SQLite query_only=ON: {e}"))?;
    Ok(conn)
}

fn query_sqlite_identity(
    conn: &Connection,
    run_id: &str,
) -> Result<Option<SqlIdentityRow>, String> {
    conn.query_row(
        RegisteredSqlQuery::SessionIdentityByRun.sql(),
        params![run_id],
        |row| {
            let auth_int: i64 = row.get(0)?;
            let user: Option<String> = row.get(1)?;
            Ok(SqlIdentityRow {
                authenticated: auth_int != 0,
                authenticated_user: user,
            })
        },
    )
    .optional()
    .map_err(|e| format!("SQLite identity query failed: {e}"))
}

fn query_sqlite_order(
    conn: &Connection,
    run_id: &str,
    order_id: &str,
) -> Result<Option<SqlOrderRow>, String> {
    conn.query_row(
        RegisteredSqlQuery::OrderByRunAndId.sql(),
        params![run_id, order_id],
        |row| {
            Ok(SqlOrderRow {
                order_id: row.get(0)?,
                customer: row.get(1)?,
                department: row.get(2)?,
                subtotal_minor: row.get(3)?,
                discount_bps: row.get(4)?,
                saved_total_minor: row.get(5)?,
            })
        },
    )
    .optional()
    .map_err(|e| format!("SQLite order query failed: {e}"))
}

fn query_sqlite_order_count(conn: &Connection, run_id: &str) -> Result<usize, String> {
    let count: i64 = conn
        .query_row(
            RegisteredSqlQuery::OrderCountByRun.sql(),
            params![run_id],
            |row| row.get(0),
        )
        .map_err(|e| format!("SQLite order count query failed: {e}"))?;
    usize::try_from(count).map_err(|_| format!("negative SQLite order count: {count}"))
}

fn loopback_get_json<T: for<'de> Deserialize<'de>>(
    port: u16,
    endpoint: RegisteredHttpEndpoint,
) -> Result<T, String> {
    loopback_get_json_path(port, endpoint.path())
}

pub(crate) fn loopback_get_json_path<T: for<'de> Deserialize<'de>>(
    port: u16,
    path: &'static str,
) -> Result<T, String> {
    let timeout = Duration::from_millis(HTTP_TIMEOUT_MS);
    let addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| format!("loopback HTTP connect failed ({addr}): {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("loopback HTTP write failed: {e}"))?;
    let _ = stream.flush();

    let mut raw = Vec::new();
    let mut chunk = [0u8; 2048];
    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() >= deadline {
            return Err("loopback HTTP response deadline exceeded".to_string());
        }
        if raw.len() > MAX_HTTP_RESP_BYTES {
            return Err("loopback HTTP response exceeded 64 KiB limit".to_string());
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e) => return Err(format!("loopback HTTP read failed: {e}")),
        }
    }

    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response from loopback oracle".to_string())?;
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| "invalid HTTP status line from loopback oracle".to_string())?;
    if status != 200 {
        return Err(format!("loopback oracle {path} returned HTTP {status}"));
    }
    let body = &raw[(sep + 4)..];
    serde_json::from_slice::<T>(body)
        .map_err(|e| format!("invalid JSON from loopback oracle {path}: {e}"))
}

/// Verifies an approved synthetic target against independent requirements,
/// read-only SQLite evidence, bounded loopback HTTP readback, and UI observation.
pub fn verify_target(request: &BusinessOracleRequest) -> Result<BusinessOracleReport, String> {
    if request.schema_version != BUSINESS_ORACLE_SCHEMA_VERSION {
        return Err(format!(
            "unsupported business oracle schema_version {}",
            request.schema_version
        ));
    }
    if request.http_port == 0 {
        return Err("http_port must be non-zero".to_string());
    }
    validate_safe_id("run_id", &request.run_id)?;
    validate_safe_id("order_id", &request.ui_observation.order_id)?;

    let expected = approved_expectation_for(
        request.target,
        &request.fixture.department,
        request.fixture.subtotal_minor,
    )?;

    let conn_res = open_readonly_sqlite(&request.sqlite_path);
    let sql_identity = match &conn_res {
        Ok(conn) => query_sqlite_identity(conn, &request.run_id),
        Err(e) => Err(e.clone()),
    };
    let sql_order = match &conn_res {
        Ok(conn) => query_sqlite_order(conn, &request.run_id, &request.ui_observation.order_id),
        Err(e) => Err(e.clone()),
    };
    let sql_count = match &conn_res {
        Ok(conn) => query_sqlite_order_count(conn, &request.run_id),
        Err(e) => Err(e.clone()),
    };

    let http_identity: Result<HttpIdentityPayload, String> =
        loopback_get_json(request.http_port, RegisteredHttpEndpoint::Identity);
    let http_order: Result<HttpOrderPayload, String> =
        loopback_get_json(request.http_port, RegisteredHttpEndpoint::OrderReadback);

    let req_auth = check_identity_requirement(&expected, &sql_identity, &http_identity);
    let req_discount = check_discount_requirement(
        &expected,
        &request.fixture,
        &request.ui_observation,
        &sql_order,
        &http_order,
    );
    let req_persist = check_persistence_requirement(
        &expected,
        &request.ui_observation,
        &sql_order,
        &sql_count,
        &http_order,
    );

    let sqlite_saved_total_minor = sql_order
        .as_ref()
        .ok()
        .and_then(|opt| opt.as_ref().map(|r| r.saved_total_minor));
    let http_saved_total_minor = http_order.as_ref().ok().map(|o| o.saved_total_minor);

    let observed_totals = [
        (
            Layer::Ui,
            request
                .ui_observation
                .ui_reported_saved
                .then_some(request.ui_observation.ui_displayed_total_minor),
        ),
        (Layer::Sqlite, sqlite_saved_total_minor),
        (Layer::Api, http_saved_total_minor),
    ]
    .into_iter()
    .filter_map(|(layer, value)| {
        value.map(|value| ((layer, "total_minor".into()), Value::Integer(value)))
    })
    .collect();
    let rule = order_rule(1, false);
    let outputs = evaluate_order(
        &rule,
        &request.fixture.department,
        request.fixture.subtotal_minor,
    )?;
    let typed = rules::compare(&rule, &outputs, &observed_totals);
    let requirements = vec![req_auth, req_discount, req_persist];
    let any_missing = requirements.iter().any(|r| r.missing_evidence);
    let all_passed =
        requirements.iter().all(|r| r.passed) && typed.verdict == rules::Verdict::Verified;
    let wrong_inputs = request.ui_observation.department != request.fixture.department
        || request.ui_observation.subtotal_minor != request.fixture.subtotal_minor
        || request.ui_observation.customer != request.fixture.customer;
    let verdict = if all_passed {
        OracleVerdict::Passed
    } else if wrong_inputs
        || typed.verdict == rules::Verdict::Failed
        || requirements
            .iter()
            .any(|check| !check.passed && !check.missing_evidence)
    {
        OracleVerdict::Mismatch
    } else if any_missing {
        OracleVerdict::MissingEvidence
    } else {
        OracleVerdict::Mismatch
    };

    Ok(BusinessOracleReport {
        schema_version: BUSINESS_ORACLE_SCHEMA_VERSION,
        target: request.target,
        run_id: request.run_id.clone(),
        order_id: request.ui_observation.order_id.clone(),
        verdict,
        passed: all_passed,
        expected,
        ui_displayed_total_minor: request.ui_observation.ui_displayed_total_minor,
        sqlite_saved_total_minor,
        http_saved_total_minor,
        requirements,
    })
}

fn check_identity_requirement(
    expected: &IndependentExpectation,
    sql_identity: &Result<Option<SqlIdentityRow>, String>,
    http_identity: &Result<HttpIdentityPayload, String>,
) -> RequirementCheck {
    let mut missing = false;
    let mut passed = false;
    let detail = match (sql_identity, http_identity) {
        (Err(e), _) | (_, Err(e)) => {
            missing = true;
            format!("missing identity evidence: {e}")
        }
        (Ok(None), _) => {
            missing = true;
            "missing SQLite session identity row".to_string()
        }
        (Ok(Some(sql)), Ok(http)) => {
            let sql_ok = sql.authenticated == expected.expected_authenticated
                && sql.authenticated_user.as_deref() == Some(expected.expected_user.as_str());
            let http_ok = http.authenticated == expected.expected_authenticated
                && http.authenticated_user.as_deref() == Some(expected.expected_user.as_str());
            passed = sql_ok && http_ok;
            if passed {
                format!(
                    "SQLite and HTTP agree: authenticated={} user={}",
                    sql.authenticated, expected.expected_user
                )
            } else {
                format!(
                    "identity mismatch: expected user={}, sqlite=({}, {:?}), http=({}, {:?})",
                    expected.expected_user,
                    sql.authenticated,
                    sql.authenticated_user,
                    http.authenticated,
                    http.authenticated_user
                )
            }
        }
    };

    RequirementCheck {
        requirement_id: "REQ-AUTH-001".to_string(),
        version: BUSINESS_ORACLE_SCHEMA_VERSION,
        description: "Authenticated identity agrees across SQLite and loopback HTTP".to_string(),
        passed,
        missing_evidence: missing,
        detail,
    }
}

fn check_discount_requirement(
    expected: &IndependentExpectation,
    fixture: &OrderFixtureInputs,
    ui: &UiSuccessObservation,
    sql_order: &Result<Option<SqlOrderRow>, String>,
    http_order: &Result<HttpOrderPayload, String>,
) -> RequirementCheck {
    let missing;
    let mut passed = false;
    let detail = match (sql_order, http_order) {
        (Err(e), _) | (_, Err(e)) => {
            missing = true;
            format!("missing discount evidence: {e}")
        }
        (Ok(None), _) => {
            missing = true;
            "missing SQLite order row for discount check".to_string()
        }
        (Ok(Some(sql)), Ok(http)) => {
            let sql_bps_ok = sql.discount_bps == expected.expected_discount_bps
                && sql.subtotal_minor == fixture.subtotal_minor
                && sql.department == fixture.department
                && sql.customer == fixture.customer;
            missing = http.discount_bps.is_none();
            passed = sql_bps_ok
                && http.discount_bps == Some(expected.expected_discount_bps)
                && ui.department == fixture.department
                && ui.subtotal_minor == fixture.subtotal_minor
                && ui.customer == fixture.customer;
            if passed {
                format!(
                    "discount boundary verified: dept={} subtotal={} bps={}",
                    ui.department, ui.subtotal_minor, expected.expected_discount_bps
                )
            } else {
                format!(
                    "discount boundary mismatch: expected bps={} (dept={} subtotal={}), sqlite_bps={} http_bps={:?}",
                    expected.expected_discount_bps,
                    ui.department,
                    ui.subtotal_minor,
                    sql.discount_bps,
                    http.discount_bps
                )
            }
        }
    };

    RequirementCheck {
        requirement_id: "REQ-DISC-001".to_string(),
        version: BUSINESS_ORACLE_SCHEMA_VERSION,
        description: "Discount boundary matches independent business rule".to_string(),
        passed,
        missing_evidence: missing,
        detail,
    }
}

fn check_persistence_requirement(
    expected: &IndependentExpectation,
    ui: &UiSuccessObservation,
    sql_order: &Result<Option<SqlOrderRow>, String>,
    sql_count: &Result<usize, String>,
    http_order: &Result<HttpOrderPayload, String>,
) -> RequirementCheck {
    if !ui.ui_reported_saved {
        return RequirementCheck {
            requirement_id: "REQ-PERSIST-001".to_string(),
            version: BUSINESS_ORACLE_SCHEMA_VERSION,
            description:
                "Persisted order total and count match independent expectation despite UI success"
                    .to_string(),
            passed: false,
            missing_evidence: true,
            detail: "UI did not report saved success".to_string(),
        };
    }

    let mut missing = false;
    let mut passed = false;
    let detail = match (sql_order, sql_count, http_order) {
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
            missing = true;
            format!("missing persistence evidence: {e}")
        }
        (Ok(None), _, _) => {
            missing = true;
            "missing SQLite order row despite UI success".to_string()
        }
        (Ok(Some(sql)), Ok(count), Ok(http)) => {
            let ui_ok = ui.ui_displayed_total_minor == expected.expected_total_minor;
            let sql_ok = sql.order_id == ui.order_id
                && sql.customer == ui.customer
                && sql.saved_total_minor == expected.expected_total_minor
                && *count == expected.expected_order_count;
            let http_ok = http.order_id == ui.order_id
                && http.order_count == expected.expected_order_count
                && http.saved_total_minor == expected.expected_total_minor;
            passed = ui_ok && sql_ok && http_ok;
            if passed {
                format!(
                    "persisted order verified: order_id={} total={} count={} (ui='{}')",
                    ui.order_id, expected.expected_total_minor, count, ui.ui_status_text
                )
            } else {
                format!(
                    "persisted total mismatch despite UI success: expected={} ui={} sqlite={} (count={}) http={} (count={})",
                    expected.expected_total_minor,
                    ui.ui_displayed_total_minor,
                    sql.saved_total_minor,
                    count,
                    http.saved_total_minor,
                    http.order_count
                )
            }
        }
    };

    RequirementCheck {
        requirement_id: "REQ-PERSIST-001".to_string(),
        version: BUSINESS_ORACLE_SCHEMA_VERSION,
        description:
            "Persisted order total and count match independent expectation despite UI success"
                .to_string(),
        passed,
        missing_evidence: missing,
        detail,
    }
}

/// Runs a bounded synthetic SQLite + loopback HTTP oracle verification workload
/// and returns a serializable report.
pub fn verify() -> Result<BusinessOracleReport, String> {
    let temp_dir = std::env::temp_dir().join(format!("qa_forge_s7c_verify_{}", std::process::id()));
    std::fs::create_dir(&temp_dir)
        .map_err(|e| format!("failed creating temp dir for verify: {e}"))?;
    let db_path = temp_dir.join("synthetic_oracle.db");
    let run_id = "s7c-verify-run-001";
    let order_id = "ord-001";

    seed_synthetic_sqlite(
        &db_path, run_id, order_id, true, "qa_user", "qa", 10_000, 1_000, 9_000,
    )?;
    let server =
        LoopbackOracleServer::spawn(true, Some("qa_user"), order_id, 1, 9_000, Some(1_000))?;

    let req = BusinessOracleRequest {
        schema_version: BUSINESS_ORACLE_SCHEMA_VERSION,
        target: ApprovedTarget::SyntheticTauriOrder,
        run_id: run_id.to_string(),
        sqlite_path: db_path.clone(),
        http_port: server.port(),
        fixture: OrderFixtureInputs {
            department: "qa".into(),
            subtotal_minor: 10_000,
            customer: "Customer Alpha".into(),
        },
        ui_observation: UiSuccessObservation {
            order_id: order_id.to_string(),
            customer: "Customer Alpha".to_string(),
            department: "qa".to_string(),
            subtotal_minor: 10_000,
            ui_reported_saved: true,
            ui_displayed_total_minor: 9_000,
            ui_status_text: "saved:ord-001:total=9000:count=1".to_string(),
        },
    };

    let mut result = verify_target(&req);
    server.stop();
    if let Err(err) = std::fs::remove_file(&db_path).and_then(|()| std::fs::remove_dir(&temp_dir))
        && result.is_ok()
    {
        result = Err(format!("failed removing synthetic oracle directory: {err}"));
    }

    let report = result?;
    if !report.passed {
        return Err(format!(
            "self-verification failed unexpectedly: {:?}",
            report.requirements
        ));
    }
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
pub fn seed_synthetic_sqlite(
    path: &Path,
    run_id: &str,
    order_id: &str,
    authenticated: bool,
    user: &str,
    department: &str,
    subtotal_minor: i64,
    discount_bps: i64,
    saved_total_minor: i64,
) -> Result<(), String> {
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    let conn = Connection::open(path).map_err(|e| format!("failed creating SQLite DB: {e}"))?;
    conn.execute_batch(
        "CREATE TABLE qa_sessions (
            run_id TEXT PRIMARY KEY,
            authenticated INTEGER NOT NULL,
            authenticated_user TEXT
        );
        CREATE TABLE qa_orders (
            order_id TEXT PRIMARY KEY,
            run_id TEXT NOT NULL,
            customer TEXT NOT NULL,
            department TEXT NOT NULL,
            subtotal_minor INTEGER NOT NULL,
            discount_bps INTEGER NOT NULL,
            saved_total_minor INTEGER NOT NULL
        );",
    )
    .map_err(|e| format!("failed creating synthetic tables: {e}"))?;
    conn.execute(
        "INSERT INTO qa_sessions (run_id, authenticated, authenticated_user) VALUES (?1, ?2, ?3)",
        params![run_id, i64::from(authenticated), user],
    )
    .map_err(|e| format!("failed inserting synthetic session: {e}"))?;
    conn.execute(
        "INSERT INTO qa_orders (order_id, run_id, customer, department, subtotal_minor, discount_bps, saved_total_minor) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            order_id,
            run_id,
            "Customer Alpha",
            department,
            subtotal_minor,
            discount_bps,
            saved_total_minor
        ],
    )
    .map_err(|e| format!("failed inserting synthetic order: {e}"))?;
    Ok(())
}

pub struct LoopbackOracleServer {
    port: u16,
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl LoopbackOracleServer {
    pub fn spawn(
        authenticated: bool,
        authenticated_user: Option<&str>,
        order_id: &str,
        order_count: usize,
        saved_total_minor: i64,
        discount_bps: Option<i64>,
    ) -> Result<Self, String> {
        Self::spawn_routes(vec![
            ("/__qa/identity", "application/json", serde_json::json!({
                "authenticated": authenticated, "authenticated_user": authenticated_user,
            }).to_string()),
            ("/__qa/order", "application/json", serde_json::json!({
                "order_id": order_id, "order_count": order_count, "saved_total_minor": saved_total_minor,
                "discount_bps": discount_bps,
            }).to_string()),
        ])
    }

    pub(crate) fn spawn_routes(
        routes: Vec<(&'static str, &'static str, String)>,
    ) -> Result<Self, String> {
        Self::spawn_handler(move |stream| {
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.strip_prefix("GET "))
                .and_then(|l| l.split_whitespace().next());
            let (status, content_type, body) =
                match routes.iter().find(|(route, _, _)| Some(*route) == path) {
                    Some((_, content_type, body)) => ("200 OK", *content_type, body.as_str()),
                    None => (
                        "404 Not Found",
                        "application/json",
                        r#"{"error":"not_found"}"#,
                    ),
                };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        })
    }

    pub(crate) fn spawn_handler(
        mut respond: impl FnMut(&mut TcpStream) + Send + 'static,
    ) -> Result<Self, String> {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
            .map_err(|e| format!("failed binding loopback test server: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("failed reading local_addr: {e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("failed setting nonblocking: {e}"))?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let handle = thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let timeout = Some(Duration::from_millis(500));
                        let _ = stream.set_read_timeout(timeout);
                        let _ = stream.set_write_timeout(timeout);
                        respond(&mut stream);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            port,
            stop_flag,
            handle: Some(handle),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn stop(mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for LoopbackOracleServer {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
